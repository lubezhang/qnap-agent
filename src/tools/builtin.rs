use crate::contracts::{
    ApprovalMode, PendingRequest, QuestionOption, RequestKind, ThreadKind, ToolRisk, ToolSpec,
    UndoAction,
};
use crate::orchestrator::bot_ops::{self, CreateBotActor, CreateBotParams};
use crate::orchestrator::memory_layers::MemoryUpdateRequest;
use crate::storage::{core_repo, messages_repo};
use crate::tools::{CoordinateRequest, Tool, ToolContext, ToolOutput, ToolRegistry};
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
            description: "显式更新透明 Markdown 记忆（add/replace/prefer/forget/supersede），支持 scope（everywhere/thread/topic）、topic 专题名与 until（YYYY-MM-DD 过期日期），受防投毒扫描与黑名单保护。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "replace", "prefer", "forget", "supersede"] },
                    "content": { "type": "string", "description": "要写入或遗忘的内容" },
                    "match_text": { "type": "string", "description": "replace/supersede/forget 时用于匹配旧条目的关键词" },
                    "category": { "type": "string", "description": "可选分类标签（如 storage / hardware / files）" },
                    "scope": {
                        "type": "string",
                        "enum": ["everywhere", "thread", "topic"],
                        "description": "写入作用域：everywhere=核心 MEMORY.md（默认）；thread=当前 1:1 非主会话专属笔记；topic=专题文件 memory/<topic>.md"
                    },
                    "topic": { "type": "string", "description": "scope='topic' 时的专题文件名（不含路径，如 media-server）" },
                    "until": { "type": "string", "description": "可选过期日期（YYYY-MM-DD），过期后自动不注入并随整理归档" }
                },
                "required": ["action", "content"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        if !ctx.bot.memory_enabled {
            bail!("该助手已关闭记忆功能（memory_enabled=false），禁止写入记忆");
        }
        let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("add");
        let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
        let match_text = args.get("match_text").and_then(|v| v.as_str());
        let category = args.get("category").and_then(|v| v.as_str());
        let scope = args.get("scope").and_then(|v| v.as_str());
        let topic = args.get("topic").and_then(|v| v.as_str());
        let until = args.get("until").and_then(|v| v.as_str());

        if content.trim().is_empty() {
            bail!("content 不能为空");
        }

        let thread_is_direct_non_main = ctx
            .storage
            .with_core_read(|c| core_repo::get_thread(c, &ctx.thread_id))
            .ok()
            .flatten()
            .is_some_and(|t| t.kind == ThreadKind::Direct && !t.is_main);

        let outcome = ctx
            .memory
            .apply_memory_update_scoped(MemoryUpdateRequest {
                bot_id: &ctx.bot.id,
                thread_id: Some(&ctx.thread_id),
                thread_is_direct_non_main,
                action,
                content,
                match_text,
                category,
                scope,
                topic,
                until,
            })
            .await?;

        let undo_entry = ctx.undo.record(
            Some(ctx.thread_id.clone()),
            &ctx.bot.id,
            &format!(
                "记忆变更({action}): {}",
                content.chars().take(40).collect::<String>()
            ),
            UndoAction::MemoryEdit {
                bot_id: outcome.target_bot.clone(),
                rel_path: outcome.rel_path.clone(),
                before_text: outcome.before_text,
                after_hash: outcome.after_hash.clone(),
                after_text: Some(outcome.after_text),
                unblock_term: outcome.added_blocklist_term,
            },
        )?;

        ctx.bus.emit(
            "memory.updated",
            Some(ctx.thread_id.clone()),
            Some(ctx.bot.id.clone()),
            json!({
                "bot_id": ctx.bot.id,
                "action": action,
                "path": outcome.rel_path,
                "hash": outcome.after_hash,
            }),
        );

        Ok(ToolOutput {
            content: outcome.message,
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

        // Strict privacy scoping: only search threads belonging to this bot (and in rooms, only this room).
        // Cross-bot memory grants remain strictly scoped to `#category`-tagged notes, never peer private chats.
        let allowed_threads = match ctx
            .storage
            .with_core_read(|c| core_repo::get_thread(c, &ctx.thread_id))
            .ok()
            .flatten()
        {
            Some(th) => ctx.memory.allowed_recall_threads(&ctx.bot.id, &th),
            None => vec![ctx.thread_id.clone()],
        };

        let hits = ctx.storage.with_messages_read(|c| {
            messages_repo::search_messages_fts_in_threads(
                c,
                query,
                &allowed_threads,
                since,
                until,
                limit,
            )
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
            description: "仅在逐次审批模式且缺少无法推断的关键业务信息或存在重大方案分歧时，向主人弹出结构化单选/多选提问卡片；完全访问模式下无需使用，请自行选择最合理步骤执行。".into(),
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
            description: "列出当前所有已启用的机器人角色、ID、所属分组、职责及可用工具；在使用 coordinate_bots 委派任务前，可先调用此工具确认队友的准确名称或 ID。".into(),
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

        let thread_override = ctx
            .storage
            .with_core_read(|c| crate::storage::core_repo::get_thread(c, &ctx.thread_id))
            .ok()
            .flatten()
            .and_then(|t| t.approval_override);
        let caller_approval_mode = if ctx.bot.approval_mode == ApprovalMode::Ask
            || thread_override == Some(ApprovalMode::Ask)
        {
            ApprovalMode::Ask
        } else {
            ApprovalMode::Full
        };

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
                approval_mode: caller_approval_mode,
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

pub struct CoordinateBotsTool;

#[async_trait]
impl Tool for CoordinateBotsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "coordinate_bots".into(),
            description: "跨 Bot 任务委派与协作（参考 OpenMausBot）：将专职工作委派给 1~4 个来自 list_bots 的队友 Bot，在当前会话中由对方以自身权限与工具执行。对方重点依据你传入的 message、done_when 与必要引用（如 torrent_ref）开展工作。默认 reply=\"wait\" 等待队友执行完成并把结果交回给你（队友不会单独向聊天流发重复回复气泡），由你核对后统一向主人呈现最终结果；设 reply=\"none\" 则单向移交不阻塞等待，队友完成后会直接向主人展示完整回复（此时你仅需简短告知已移交）；设 consult=true 仅向对方只读咨询（禁止对方写操作）。严禁委派给自己、发起方或祖先 Bot（否则将被拒绝）；切勿只在文本里写 @Bot 代替调用本工具。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "bot_ids": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 4,
                        "items": {
                            "type": "string",
                            "description": "队友 Bot 的准确名称（推荐，如 \"PT下载管家\"）或来自 list_bots 的 ID（支持 >=6 位前缀）"
                        },
                        "description": "要委派的 1~4 个队友 Bot 名称或 ID 列表"
                    },
                    "message": {
                        "type": "string",
                        "description": "给队友 Bot 的明确任务指令或咨询问题（最多 12000 字），务必包含必要参数、约束与交接引用（如 torrent_ref）"
                    },
                    "reason": {
                        "type": "string",
                        "description": "可选：一行简短委派原因（最多 200 字），用于聊天记录中展示委派芯片"
                    },
                    "done_when": {
                        "type": "string",
                        "description": "可选：明确完成标准（最多 1000 字），例如：种子已添加到 Transmission 并返回任务 ID"
                    },
                    "reply": {
                        "type": "string",
                        "enum": ["wait", "none"],
                        "description": "可选：wait（默认，等待队友执行完成并返回结果汇总）或 none（单向移交，后台执行不阻塞等待）"
                    },
                    "consult": {
                        "type": "boolean",
                        "description": "可选：设为 true 时仅以只读权限咨询对方意见，禁止对方执行任何写/删操作（默认 false）"
                    }
                },
                "required": ["bot_ids", "message"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let Some(coordinator) = ctx.coordinator.as_ref() else {
            bail!("当前运行上下文未挂载跨 Bot 委派协调器");
        };

        let target_refs: Vec<String> = args
            .get("bot_ids")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow::anyhow!("缺少参数 bot_ids（须为 1~4 个队友 Bot 名称或 ID 数组）"))?
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if target_refs.is_empty() || target_refs.len() > 4 {
            bail!("bot_ids 必须包含 1 到 4 个有效的队友 Bot 名称或 ID");
        }

        let message = args
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("缺少参数 message（委派任务内容不能为空）"))?
            .to_string();
        if message.chars().count() > 12_000 {
            bail!("message 长度不能超过 12000 字符");
        }

        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(200).collect::<String>());
        let done_when = args
            .get("done_when")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(1_000).collect::<String>());
        let wait_for_reply = !matches!(args.get("reply").and_then(Value::as_str), Some("none"));
        let consult = args.get("consult").and_then(Value::as_bool).unwrap_or(false);

        let thread_override = ctx
            .storage
            .with_core_read(|c| crate::storage::core_repo::get_thread(c, &ctx.thread_id))
            .ok()
            .flatten()
            .and_then(|t| t.approval_override);
        let caller_approval_mode = if ctx.bot.approval_mode == ApprovalMode::Ask
            || thread_override == Some(ApprovalMode::Ask)
        {
            ApprovalMode::Ask
        } else {
            ApprovalMode::Full
        };

        let result = coordinator
            .coordinate(CoordinateRequest {
                thread_id: ctx.thread_id.clone(),
                caller_bot_id: ctx.bot.id.clone(),
                caller_bot_name: ctx.bot.name.clone(),
                caller_authority: ctx.authority,
                caller_approval_mode,
                delegation_chain: ctx.delegation_chain.clone(),
                target_refs,
                message,
                reason,
                done_when,
                wait_for_reply,
                consult,
            })
            .await?;

        let target_names: Vec<&str> = result
            .results
            .iter()
            .map(|r| r.bot_name.as_str())
            .collect();
        Ok(ToolOutput {
            content: serde_json::to_string(&result)?,
            outward_tag: Some(format!("coordinate_bots:{}", target_names.join(","))),
            undo_id: None,
        })
    }
}

pub struct ManageRoutinesTool;

#[async_trait]
impl Tool for ManageRoutinesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "manage_routines".into(),
            description: "创建、查看、修改、暂停、恢复、删除或立即运行 Agent 定时任务（参考 OpenMausBot Routines）。支持 4 种调度：once（一次性 RFC3339 带时区偏移）、daily/weekly（每日或指定星期 HH:MM + IANA 时区）、interval（每 N 分钟，可选星期与时段窗口）、cron（标准 5 段表达式 + IANA 时区，支持 L 月末与 MON#2）。所有变更立即生效并记入撤销账本支持一键撤销。需要推算相对时间（如「10分钟后」「明早9点」）时，先调用 action=\"list\" 获取服务器当前时间与时区。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "create", "update", "pause", "resume", "delete", "run_now", "runs"],
                        "description": "操作类型：list（查看任务与当前服务器时钟/时区）、create（创建）、update（修改）、pause（暂停）、resume（恢复）、delete（删除）、run_now（立即运行一次）、runs（查看某任务最近运行历史）"
                    },
                    "routine_id": {
                        "type": "string",
                        "description": "目标定时任务 ID（update / pause / resume / delete / run_now / runs 必填）"
                    },
                    "name": {
                        "type": "string",
                        "description": "定时任务名称（1~80字，如「每日 NAS 健康巡检」）"
                    },
                    "prompt": {
                        "type": "string",
                        "description": "每次定时触发时要求机器人执行的具体指令内容"
                    },
                    "bot_id": {
                        "type": "string",
                        "description": "可选：执行该定时任务的机器人名称或 ID（留空默认为当前机器人；list 时可用于筛选）"
                    },
                    "delivery_mode": {
                        "type": "string",
                        "enum": ["target_thread", "dedicated_thread"],
                        "description": "可选：结果投递方式。target_thread（默认，投递到目标会话或机器人主会话）；dedicated_thread（在独立定时任务会话中执行，避免打扰主对话）"
                    },
                    "same_thread": {
                        "type": "boolean",
                        "description": "可选：设为 true 时将结果固定投递到当前所在会话/群聊"
                    },
                    "thread_id": {
                        "type": "string",
                        "description": "可选：显式指定投递的目标会话 ID"
                    },
                    "continuity": {
                        "type": "boolean",
                        "description": "可选：是否携带上一次成功运行的摘要作为上下文，便于对比变化（默认 false）"
                    },
                    "enabled": {
                        "type": "boolean",
                        "description": "可选：是否启用（create 默认 true）"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "可选：runs 操作返回的最近记录条数（默认 10，最大 30）"
                    },
                    "schedule": {
                        "type": "object",
                        "description": "调度规则 JSON 对象，支持四种类型：{\"type\":\"once\",\"at\":\"2026-12-31T09:00:00+08:00\"}；{\"type\":\"daily\",\"time\":\"09:00\",\"weekdays\":[\"monday\",\"friday\"],\"timezone\":\"Asia/Shanghai\"}（weekdays 留空表示每天）；{\"type\":\"interval\",\"every_minutes\":30,\"weekdays\":[],\"window_start\":\"09:00\",\"window_end\":\"22:00\",\"timezone\":\"Asia/Shanghai\"}；{\"type\":\"cron\",\"expression\":\"0 9 1 * *\",\"timezone\":\"Asia/Shanghai\"}（标准 5 段）"
                    }
                },
                "required": ["action"]
            }),
        }
    }

    fn effective_risk(&self, args: &Value) -> ToolRisk {
        match args
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("list" | "runs") => ToolRisk::ReadOnly,
            _ => ToolRisk::ReversibleWrite,
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let Some(service) = ctx.routines.as_ref() else {
            bail!("当前运行上下文未挂载定时任务服务");
        };
        let res = service
            .handle_tool_action(
                &ctx.bot.id,
                &ctx.thread_id,
                ctx.authority.allows_mutation(),
                args,
            )
            .await?;
        Ok(ToolOutput {
            content: res.content,
            outward_tag: res.outward_tag,
            undo_id: res.undo_id,
        })
    }
}
