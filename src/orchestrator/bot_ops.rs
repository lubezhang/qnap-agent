//! Shared Bot provisioning service used by both REST (`POST /api/bots`) and
//! the Agent built-in `create_bot` tool so validation, Safety Floor checks,
//! SOUL.md threat scanning, UndoLedger recording, and SSE broadcasting stay
//! strictly consistent.

use crate::contracts::{
    ApprovalMode, BotProfile, MemoryGrant, MessageRecord, MessageRole, Thread, ThreadKind,
    UndoAction,
};
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::memory_layers::MemoryLayers;
use crate::orchestrator::undo::UndoManager;
use crate::storage::{Storage, core_repo, messages_repo};
use chrono::Utc;
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

pub const DEFAULT_BOT_TOOLS: &[&str] = &[
    "memory_update",
    "session_search",
    "ask_user",
    "list_bots",
    "coordinate_bots",
    "manage_routines",
];

#[derive(Debug, Error)]
pub enum BotCreateError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    Internal(String),
}

#[derive(Debug, Clone)]
pub enum CreateBotActor {
    Owner,
    Agent {
        bot_id: String,
        thread_id: String,
        approval_mode: ApprovalMode,
    },
}

impl CreateBotActor {
    fn audit_actor(&self) -> &str {
        match self {
            Self::Owner => "owner",
            Self::Agent { bot_id, .. } => bot_id.as_str(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CreateBotParams {
    pub name: String,
    pub emoji: Option<String>,
    pub color: Option<String>,
    pub role_summary: Option<String>,
    pub group_name: Option<String>,
    pub soul_md: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub approval_mode: Option<ApprovalMode>,
    pub allowed_tools: Vec<String>,
    pub allowed_roots: Vec<String>,
    pub memory_grants: Vec<MemoryGrant>,
    pub pinned: bool,
    pub join_room_ids: Vec<String>,
    pub onboarding: bool,
}

#[derive(Debug, Clone)]
pub struct CreatedBotOutcome {
    pub bot: BotProfile,
    pub main_thread: Thread,
    pub joined_rooms: Vec<String>,
    pub undo_id: String,
}

#[allow(clippy::too_many_arguments)]
pub fn create_bot_flow(
    storage: &Arc<Storage>,
    memory: &Arc<MemoryLayers>,
    undo: &Arc<UndoManager>,
    bus: &Arc<EventBus>,
    valid_tools: &[String],
    actor: CreateBotActor,
    params: CreateBotParams,
) -> Result<CreatedBotOutcome, BotCreateError> {
    let name = params.name.trim().to_string();
    if name.is_empty() {
        return Err(BotCreateError::BadRequest("角色名称不能为空".into()));
    }
    if name.chars().count() > 32 {
        return Err(BotCreateError::BadRequest("角色名称不能超过 32 个字符".into()));
    }

    // Check duplicate active name (prevents ambiguous @mention routing)
    let existing_bots = storage
        .with_core_read(core_repo::list_bots)
        .map_err(|e| BotCreateError::Internal(e.to_string()))?;
    if existing_bots
        .iter()
        .any(|b| !b.hidden && b.name.trim().eq_ignore_ascii_case(&name))
    {
        return Err(BotCreateError::BadRequest(format!(
            "角色名称「{name}」已存在，请换一个名称"
        )));
    }

    // Normalize optional presentation fields
    let emoji = params
        .emoji
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("🤖")
        .chars()
        .take(4)
        .collect::<String>();

    let color = match params
        .color
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) if is_valid_hex_color(raw) => raw.to_string(),
        Some(raw) => {
            return Err(BotCreateError::BadRequest(format!(
                "主题色 `{raw}` 格式无效，请使用 #RRGGBB 十六进制色值"
            )));
        }
        None => "#818CF8".to_string(),
    };

    let role_summary = params
        .role_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("自定义家庭助理角色")
        .to_string();

    // Validate provider_id if explicitly specified
    let provider_id = params
        .provider_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    if let Some(ref pid) = provider_id {
        let providers = storage
            .with_core_read(core_repo::list_providers)
            .map_err(|e| BotCreateError::Internal(e.to_string()))?;
        if !providers.iter().any(|p| &p.id == pid) {
            return Err(BotCreateError::BadRequest(format!(
                "未找到指定的模型服务商 `{pid}`"
            )));
        }
    }

    let model = params
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    // Resolve calling Agent profile & effective approval mode for strict privilege-subset enforcement
    let agent_caller: Option<(&BotProfile, ApprovalMode)> = match &actor {
        CreateBotActor::Owner => None,
        CreateBotActor::Agent {
            bot_id,
            thread_id,
            approval_mode,
        } => {
            let caller = existing_bots
                .iter()
                .find(|b| &b.id == bot_id)
                .ok_or_else(|| {
                    BotCreateError::Forbidden(format!("未找到发起创建请求的调用方角色 `{bot_id}`"))
                })?;
            let thread_override = storage
                .with_core_read(|c| core_repo::get_thread(c, thread_id))
                .ok()
                .flatten()
                .and_then(|t| t.approval_override);
            let effective_caller_mode = if *approval_mode == ApprovalMode::Ask
                || caller.approval_mode == ApprovalMode::Ask
                || thread_override == Some(ApprovalMode::Ask)
            {
                ApprovalMode::Ask
            } else {
                ApprovalMode::Full
            };
            Some((caller, effective_caller_mode))
        }
    };

    // Validate allowed_roots must be a subset of global allowed_roots (and caller's roots for Agents)
    let global_roots = storage
        .with_core_read(core_repo::get_allowed_roots)
        .unwrap_or_default();
    let allowed_roots = dedup_preserve(params.allowed_roots);
    for r in &allowed_roots {
        if !global_roots.contains(r) {
            return Err(BotCreateError::Forbidden(format!(
                "目录 `{r}` 不在全局白名单共享目录中"
            )));
        }
        if let Some((caller, _)) = agent_caller
            && !caller.allowed_roots.iter().any(|cr| cr == r)
        {
            return Err(BotCreateError::Forbidden(format!(
                "安全策略禁止 Agent 授予超出自身目录权限的路径 `{r}`"
            )));
        }
    }

    // Validate allowed_tools against registry, prevent recursive bot spawning, and enforce caller subset for Agents
    let requested_tools = dedup_preserve(params.allowed_tools);
    let allowed_tools = if requested_tools.is_empty() {
        if let Some((caller, _)) = agent_caller {
            DEFAULT_BOT_TOOLS
                .iter()
                .filter(|&&t| t != "create_bot" && caller.allowed_tools.iter().any(|ct| ct == t))
                .map(|s| (*s).to_string())
                .collect()
        } else {
            DEFAULT_BOT_TOOLS.iter().map(|s| (*s).to_string()).collect()
        }
    } else {
        for t in &requested_tools {
            if !valid_tools.iter().any(|v| v == t) {
                return Err(BotCreateError::BadRequest(format!(
                    "未知工具 `{t}`，可用工具：{}",
                    valid_tools.join(", ")
                )));
            }
            if let Some((caller, _)) = agent_caller {
                if t == "create_bot" {
                    return Err(BotCreateError::Forbidden(
                        "安全策略禁止由 Agent 递归授予新角色 `create_bot` 权限".into(),
                    ));
                }
                if t == crate::tools::nas_shell::NAS_SHELL_TOOL_NAME {
                    return Err(BotCreateError::Forbidden(
                        "安全策略禁止由 Agent 授予新角色 `nas_shell` 权限，须由主人在机器人设置中单独开启".into(),
                    ));
                }
                if !caller.allowed_tools.iter().any(|ct| ct == t) {
                    return Err(BotCreateError::Forbidden(format!(
                        "安全策略禁止 Agent 授予超出自身权限的工具 `{t}`"
                    )));
                }
            }
        }
        requested_tools
    };

    // Enforce approval_mode cannot be weaker than caller's effective approval_mode for Agents
    let effective_approval_mode = if let Some((_, caller_mode)) = agent_caller {
        match (caller_mode, params.approval_mode) {
            (ApprovalMode::Ask, Some(ApprovalMode::Full)) => {
                return Err(BotCreateError::Forbidden(
                    "安全策略禁止 Ask 审批模式下的 Agent 创建 Full Access 权限的新角色".into(),
                ));
            }
            (ApprovalMode::Ask, _) => ApprovalMode::Ask,
            (ApprovalMode::Full, requested) => requested.unwrap_or(ApprovalMode::Full),
        }
    } else {
        params.approval_mode.unwrap_or(ApprovalMode::Full)
    };

    // Validate target rooms to join and automatically include default Everyone room (`family-hub`)
    let mut join_room_ids = dedup_preserve(params.join_room_ids);
    let existing_rooms = storage
        .with_core_read(core_repo::list_rooms)
        .map_err(|e| BotCreateError::Internal(e.to_string()))?;
    for rid in &join_room_ids {
        if !existing_rooms.iter().any(|r| &r.id == rid) {
            return Err(BotCreateError::BadRequest(format!(
                "未找到指定群聊室 `{rid}`"
            )));
        }
    }
    if existing_rooms.iter().any(|r| r.id == "family-hub")
        && !join_room_ids.iter().any(|r| r == "family-hub")
    {
        join_room_ids.push("family-hub".to_string());
    }

    let group_name = params
        .group_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let id = format!("bot-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let now = Utc::now();
    let bot = BotProfile {
        id: id.clone(),
        name: name.clone(),
        emoji: emoji.clone(),
        color,
        role_summary: role_summary.clone(),
        group_name: group_name.clone(),
        provider_id,
        model,
        thinking_level: None,
        approval_mode: effective_approval_mode,
        allowed_tools,
        allowed_roots,
        memory_grants: params.memory_grants,
        memory_enabled: true,
        auto_upkeep_enabled: false,
        room_capture_enabled: false,
        pinned: params.pinned,
        hidden: false,
        builtin: false,
        created_at: now,
        updated_at: now,
    };

    let main_thread = Thread {
        id: format!("thread-main-{id}"),
        kind: ThreadKind::Direct,
        bot_id: Some(id.clone()),
        room_id: None,
        title: format!("与{}的主会话", bot.name),
        is_main: true,
        pinned: true,
        archived: false,
        provider_override: None,
        model_override: None,
        thinking_override: None,
        approval_override: None,
        context_reset_at: None,
        created_at: now,
        updated_at: now,
    };

    let soul_content = match params
        .soul_md
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(custom) => format!("{custom}\n"),
        None => format!(
            "# {emoji} {name}\n\n你是用户的自定义 AI 助手「{name}」。\n- 职责：{role_summary}\n- 风格：使用简体中文，清晰克制、先给结论再展开细节。\n- 原则：严格遵守安全底线与透明记忆规则；在完全访问模式下自行判断最合理的步骤直接执行，不向用户反复索要确认。\n"
        ),
    };

    // Provision workspace and run SOUL.md through threat scanner + vault redaction
    memory
        .ensure_bot_workspace(&id, None)
        .map_err(|e| BotCreateError::Internal(e.to_string()))?;
    if let Err(e) = memory.write_bot_file(&id, "SOUL.md", &soul_content, None, "bot_create") {
        let _ = std::fs::remove_dir_all(memory.bot_workspace_path(&id));
        return Err(BotCreateError::BadRequest(format!(
            "人设 SOUL.md 未通过安全检查：{e}"
        )));
    }

    let audit_actor = actor.audit_actor().to_string();
    let audit_detail = format!(
        "{} {} (tools={}, roots={}, rooms={})",
        bot.emoji,
        bot.name,
        bot.allowed_tools.len(),
        bot.allowed_roots.len(),
        join_room_ids.len()
    );
    storage
        .with_core_write(|c| {
            if let Some(ref g) = group_name {
                core_repo::ensure_bot_group_exists(c, g)?;
            }
            core_repo::upsert_bot(c, &bot)?;
            core_repo::upsert_thread(c, &main_thread)?;
            for rid in &join_room_ids {
                core_repo::add_room_member(c, rid, &bot.id)?;
            }
            core_repo::append_audit(c, &audit_actor, "bot.create", &bot.id, "ok", &audit_detail)?;
            Ok(())
        })
        .map_err(|e| BotCreateError::Internal(e.to_string()))?;

    if params.onboarding {
        let greeting = MessageRecord {
            id: Uuid::now_v7().to_string(),
            thread_id: main_thread.id.clone(),
            role: MessageRole::Assistant,
            bot_id: Some(bot.id.clone()),
            content: format!("你好，我是 {}。你希望我帮你做什么？", bot.name),
            reasoning: None,
            metadata: json!({ "onboarding_starter": true }),
            pending_req_id: None,
            created_at: now,
        };
        let _ = storage.with_messages_write(|c| messages_repo::insert_message(c, &greeting));
    }

    let (undo_thread_id, undo_bot_id) = match &actor {
        CreateBotActor::Owner => (None, bot.id.clone()),
        CreateBotActor::Agent {
            bot_id, thread_id, ..
        } => (Some(thread_id.clone()), bot_id.clone()),
    };

    let undo_entry = undo
        .record(
            undo_thread_id.clone(),
            &undo_bot_id,
            &format!("创建角色：{} {}", bot.emoji, bot.name),
            UndoAction::BotCreate {
                bot_id: bot.id.clone(),
                bot_name: bot.name.clone(),
            },
        )
        .map_err(|e| BotCreateError::Internal(e.to_string()))?;

    bus.emit(
        "bot.created",
        undo_thread_id,
        Some(bot.id.clone()),
        json!({
            "bot": bot,
            "main_thread": main_thread,
            "joined_rooms": join_room_ids,
            "created_by": audit_actor,
        }),
    );

    Ok(CreatedBotOutcome {
        bot,
        main_thread,
        joined_rooms: join_room_ids,
        undo_id: undo_entry.id,
    })
}

/// Duplicates an existing Bot (profile, tools, allowed roots, and SOUL.md) into a new
/// non-builtin custom Bot with an automatically deduplicated name (`{name} 副本`).
pub fn duplicate_bot_flow(
    storage: &Arc<Storage>,
    memory: &Arc<MemoryLayers>,
    undo: &Arc<UndoManager>,
    bus: &Arc<EventBus>,
    valid_tools: &[String],
    source_bot_id: &str,
) -> Result<CreatedBotOutcome, BotCreateError> {
    let source = storage
        .with_core_read(|c| core_repo::get_bot(c, source_bot_id))
        .map_err(|e| BotCreateError::Internal(e.to_string()))?
        .ok_or_else(|| BotCreateError::BadRequest(format!("未找到要复制的角色 `{source_bot_id}`")))?;

    let existing = storage
        .with_core_read(core_repo::list_bots)
        .map_err(|e| BotCreateError::Internal(e.to_string()))?;

    let mut copy_name = format!("{} 副本", source.name);
    let mut seq = 2usize;
    while existing
        .iter()
        .any(|b| !b.hidden && b.name.trim().eq_ignore_ascii_case(&copy_name))
    {
        copy_name = format!("{} 副本 {seq}", source.name);
        seq += 1;
    }

    let soul_md = memory.read_soul(&source.id).ok().filter(|s| !s.trim().is_empty());
    let global_roots = storage
        .with_core_read(core_repo::get_allowed_roots)
        .unwrap_or_default();
    let valid_roots: Vec<String> = source
        .allowed_roots
        .into_iter()
        .filter(|r| global_roots.contains(r))
        .collect();
    let valid_bot_tools: Vec<String> = source
        .allowed_tools
        .into_iter()
        .filter(|t| {
            t != crate::tools::nas_shell::NAS_SHELL_TOOL_NAME
                && valid_tools.iter().any(|v| v == t)
        })
        .collect();

    create_bot_flow(
        storage,
        memory,
        undo,
        bus,
        valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: copy_name,
            emoji: Some(source.emoji),
            color: Some(source.color),
            role_summary: Some(source.role_summary),
            group_name: source.group_name,
            soul_md,
            provider_id: source.provider_id,
            model: source.model,
            approval_mode: Some(source.approval_mode),
            allowed_tools: valid_bot_tools,
            allowed_roots: valid_roots,
            memory_grants: source.memory_grants,
            pinned: source.pinned,
            join_room_ids: Vec::new(),
            onboarding: false,
        },
    )
}

fn is_valid_hex_color(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 7
        && bytes[0] == b'#'
        && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

fn dedup_preserve(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim().to_string();
        if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
            out.push(trimmed);
        }
    }
    out
}
