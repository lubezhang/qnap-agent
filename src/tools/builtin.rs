use crate::contracts::{
    ApprovalMode, PendingRequest, QuestionOption, RequestKind, ToolRisk, ToolSpec, UndoAction,
};
use crate::orchestrator::bot_ops::{self, CreateBotActor, CreateBotParams};
use crate::storage::{core_repo, messages_repo};
use crate::tools::{Tool, ToolContext, ToolOutput, ToolRegistry};
use anyhow::{Result, bail};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

pub struct MemoryUpdateTool;

#[async_trait]
impl Tool for MemoryUpdateTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "memory_update".into(),
            description: "显式更新透明 Markdown 记忆（add/replace/prefer/forget/supersede），受防投毒扫描与黑名单保护。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "replace", "prefer", "forget", "supersede"] },
                    "content": { "type": "string", "description": "要写入或遗忘的内容" },
                    "match_text": { "type": "string", "description": "replace/supersede/forget 时用于匹配旧条目的关键词" },
                    "category": { "type": "string", "description": "可选分类标签（如 storage / hardware / files）" }
                },
                "required": ["action", "content"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("add");
        let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
        let match_text = args.get("match_text").and_then(|v| v.as_str());
        let category = args.get("category").and_then(|v| v.as_str());

        if content.trim().is_empty() {
            bail!("content 不能为空");
        }

        // Snapshot before write for UndoLedger
        let (target_bot, rel_path) = if action == "prefer" {
            ("shared".to_string(), "ABOUT_ME.md".to_string())
        } else {
            (ctx.bot.id.clone(), "MEMORY.md".to_string())
        };
        let before_text = if target_bot == "shared" {
            ctx.memory.read_shared_file(&rel_path).map(|v| v.content).unwrap_or_default()
        } else {
            ctx.memory.read_bot_file(&target_bot, &rel_path).map(|v| v.content).unwrap_or_default()
        };

        let msg = ctx
            .memory
            .apply_memory_update(&ctx.bot.id, action, content, match_text, category)
            .await?;

        let after_hash = if target_bot == "shared" {
            ctx.memory.read_shared_file(&rel_path).map(|v| v.hash).unwrap_or_default()
        } else {
            ctx.memory.read_bot_file(&target_bot, &rel_path).map(|v| v.hash).unwrap_or_default()
        };

        let undo_entry = ctx.undo.record(
            Some(ctx.thread_id.clone()),
            &ctx.bot.id,
            &format!("记忆变更({action}): {}", content.chars().take(40).collect::<String>()),
            UndoAction::MemoryEdit {
                bot_id: target_bot,
                rel_path,
                before_text,
                after_hash: after_hash.clone(),
            },
        )?;

        ctx.bus.emit(
            "memory.updated",
            Some(ctx.thread_id.clone()),
            Some(ctx.bot.id.clone()),
            json!({
                "bot_id": ctx.bot.id,
                "action": action,
                "hash": after_hash,
            }),
        );

        Ok(ToolOutput {
            content: msg,
            outward_tag: None,
            undo_id: Some(undo_entry.id),
        })
    }
}

pub struct SessionSearchTool;

#[async_trait]
impl Tool for SessionSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "session_search".into(),
            description: "基于零词典 CJK Bigram FTS5 检索历史对话（受跨 Bot 只读授权约束）。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "中文、英文、IP 或路径检索词" },
                    "since": { "type": "string", "description": "起始 RFC3339 时间（可选）" },
                    "until": { "type": "string", "description": "截止 RFC3339 时间（可选）" },
                    "limit": { "type": "integer", "default": 6 }
                },
                "required": ["query"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
        let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(6).clamp(1, 20) as usize;
        let since = args
            .get("since")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));
        let until = args
            .get("until")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));

        let mut allowed_bots = vec![ctx.bot.id.clone()];
        for g in &ctx.bot.memory_grants {
            if !g.categories.is_empty() {
                allowed_bots.push(g.peer_bot_id.clone());
            }
        }

        let hits = ctx.storage.with_messages_read(|c| {
            messages_repo::search_messages_fts(c, query, &allowed_bots, since, until, limit)
        })?;

        if hits.is_empty() {
            return Ok(ToolOutput::plain("未在授权历史对话中检索到相关记录。"));
        }

        let lines: Vec<String> = hits
            .into_iter()
            .map(|h| {
                let snippet: String = h.content.replace('\n', " ").chars().take(240).collect();
                format!(
                    "- [{} · thread:{} · bot:{}] {}",
                    h.created_at.format("%Y-%m-%d %H:%M"),
                    h.thread_id,
                    h.bot_id.as_deref().unwrap_or("user"),
                    snippet
                )
            })
            .collect();
        Ok(ToolOutput::plain(lines.join("\n")))
    }
}

pub struct AskUserTool;

#[async_trait]
impl Tool for AskUserTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ask_user".into(),
            description: "向主人弹出结构化单选或多选提问卡片并挂起等待确认，切勿自行猜测。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "问题标题" },
                    "detail": { "type": "string", "description": "补充说明" },
                    "multi_select": { "type": "boolean", "default": false },
                    "options": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "label": { "type": "string" },
                                "description": { "type": "string" }
                            },
                            "required": ["id", "label"]
                        }
                    }
                },
                "required": ["title", "options"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("请确认").to_string();
        let detail = args.get("detail").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let multi_select = args.get("multi_select").and_then(|v| v.as_bool()).unwrap_or(false);
        let options: Vec<QuestionOption> = args
            .get("options")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();

        let req = PendingRequest {
            req_id: Uuid::now_v7().to_string(),
            thread_id: ctx.thread_id.clone(),
            bot_id: ctx.bot.id.clone(),
            assignment_id: ctx.assignment_id.clone(),
            kind: RequestKind::Question,
            title,
            detail,
            tool_name: Some("ask_user".into()),
            tool_args: None,
            options,
            multi_select,
            created_at: Utc::now(),
            expires_at: Utc::now(),
        };

        let outcome = ctx.broker.request_and_wait(req).await?;
        if !outcome.approved {
            return Ok(ToolOutput::plain(format!(
                "主人未回答该提问卡（状态: {}），请勿自行猜测。",
                outcome.decision
            )));
        }

        let res = json!({
            "decision": outcome.decision,
            "selected": outcome.selected,
            "free_text": outcome.free_text,
        });
        Ok(ToolOutput::plain(format!("主人已确认选择: {}", res)))
    }
}

pub struct ListBotsTool;

#[async_trait]
impl Tool for ListBotsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "list_bots".into(),
            description: "列出当前所有已启用的机器人角色、所属分组及其职责。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({ "type": "object", "properties": {} }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let bots = ctx.storage.with_core_read(core_repo::list_bots)?;
        let summary: Vec<Value> = bots
            .into_iter()
            .filter(|b| !b.hidden)
            .map(|b| {
                json!({
                    "id": b.id,
                    "name": b.name,
                    "emoji": b.emoji,
                    "group_name": b.group_name,
                    "role_summary": b.role_summary,
                    "approval_mode": b.approval_mode,
                    "allowed_tools": b.allowed_tools,
                })
            })
            .collect();
        Ok(ToolOutput::plain(serde_json::to_string_pretty(&summary)?))
    }
}

pub struct CreateBotTool;

#[async_trait]
impl Tool for CreateBotTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "create_bot".into(),
            description: "创建一个新的自定义 Bot 角色（自动初始化 SOUL.md 工作区、创建主会话、加入 Everyone 全员群并登记撤销账本，可一键回滚）。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "角色名称（1-32字，不可与现有角色重名）" },
                    "emoji": { "type": "string", "description": "角色图标 Emoji（可选，默认 🤖）" },
                    "color": { "type": "string", "description": "角色专属主题色 #RRGGBB（可选，默认 #818CF8）" },
                    "group_name": { "type": "string", "description": "可选：所属自定义分组/文件夹名称（如：服务器、研究）" },
                    "role_summary": { "type": "string", "description": "一句话职责摘要" },
                    "soul_md": { "type": "string", "description": "角色完整 Markdown 人设指令（SOUL.md），留空将根据职责自动生成" },
                    "approval_mode": { "type": "string", "enum": ["full", "ask"], "description": "默认权限模式（默认 full：可逆操作自动执行并记撤销账本；ask：写操作逐次弹卡确认）" },
                    "allowed_tools": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "授予的工具白名单（留空默认授予 memory_update/session_search/ask_user/list_bots；禁止授予 create_bot）"
                    },
                    "allowed_roots": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "授权的共享目录路径列表（必须是全局白名单共享目录的子集）"
                    },
                    "provider_id": { "type": "string", "description": "可选：绑定的模型服务商 ID，留空跟随默认可用服务商" },
                    "model": { "type": "string", "description": "可选：覆盖默认模型名称" },
                    "pinned": { "type": "boolean", "default": true, "description": "是否置顶展示在侧边栏团队区（默认 true）" },
                    "join_rooms": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：创建后自动加入的群聊室 ID 列表（如 [\"family-hub\"]）"
                    }
                },
                "required": ["name"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let name = args
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let emoji = args.get("emoji").and_then(|v| v.as_str()).map(String::from);
        let color = args.get("color").and_then(|v| v.as_str()).map(String::from);
        let role_summary = args
            .get("role_summary")
            .and_then(|v| v.as_str())
            .map(String::from);
        let group_name = args
            .get("group_name")
            .and_then(|v| v.as_str())
            .map(String::from);
        let soul_md = args.get("soul_md").and_then(|v| v.as_str()).map(String::from);
        let provider_id = args
            .get("provider_id")
            .and_then(|v| v.as_str())
            .map(String::from);
        let model = args.get("model").and_then(|v| v.as_str()).map(String::from);
        let approval_mode = args
            .get("approval_mode")
            .and_then(|v| v.as_str())
            .map(ApprovalMode::from_str_lossy);
        let allowed_tools: Vec<String> = args
            .get("allowed_tools")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let allowed_roots: Vec<String> = args
            .get("allowed_roots")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let pinned = args.get("pinned").and_then(|v| v.as_bool()).unwrap_or(true);
        let join_room_ids: Vec<String> = args
            .get("join_rooms")
            .or_else(|| args.get("join_room_ids"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        let valid_tools = ToolRegistry::known_tool_names();
        let outcome = bot_ops::create_bot_flow(
            &ctx.storage,
            &ctx.memory,
            &ctx.undo,
            &ctx.bus,
            &valid_tools,
            CreateBotActor::Agent {
                bot_id: ctx.bot.id.clone(),
                thread_id: ctx.thread_id.clone(),
            },
            CreateBotParams {
                name,
                emoji,
                color,
                role_summary,
                group_name,
                soul_md,
                provider_id,
                model,
                approval_mode,
                allowed_tools,
                allowed_roots,
                memory_grants: Vec::new(),
                pinned,
                join_room_ids,
                onboarding: false,
            },
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;

        let summary = json!({
            "created": true,
            "bot": {
                "id": outcome.bot.id,
                "name": outcome.bot.name,
                "emoji": outcome.bot.emoji,
                "color": outcome.bot.color,
                "role_summary": outcome.bot.role_summary,
                "approval_mode": outcome.bot.approval_mode,
                "allowed_tools": outcome.bot.allowed_tools,
                "allowed_roots": outcome.bot.allowed_roots,
            },
            "main_thread_id": outcome.main_thread.id,
            "joined_rooms": outcome.joined_rooms,
            "undo_id": outcome.undo_id,
        });
        Ok(ToolOutput {
            content: serde_json::to_string_pretty(&summary)?,
            outward_tag: None,
            undo_id: Some(outcome.undo_id),
        })
    }
}
