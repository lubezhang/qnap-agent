use crate::contracts::{PendingRequest, QuestionOption, RequestKind, ToolRisk, ToolSpec, UndoAction};
use crate::storage::{core_repo, messages_repo};
use crate::tools::{Tool, ToolContext, ToolOutput};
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
            description: "列出家庭中枢当前所有已启用角色及其专长职责。".into(),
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
                    "role_summary": b.role_summary,
                    "approval_mode": b.approval_mode,
                    "allowed_tools": b.allowed_tools,
                })
            })
            .collect();
        Ok(ToolOutput::plain(serde_json::to_string_pretty(&summary)?))
    }
}
