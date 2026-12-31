use crate::contracts::{
    ApprovalMode, Assignment, AssignmentStatus, AuditEntry, BotGroup, BotProfile,
    BotQuickTagsRecord, ComposioAppRecord, ComposioConfigRecord, LlmUsageEvent, McpServerRecord,
    McpToolInfo, MediaHubConfigRecord, MemoryGrant, ProviderKind, ProviderRecord,
    PtSitesConfigRecord, QuickTag, Room, RoutineDeliveryMode, RoutineOverlapPolicy, RoutineRecord,
    RoutineRunRecord, RoutineRunStatus, RoutineSchedule, RoutingMode, TelegramChannelConfig,
    Thread, ThreadKind, TransmissionConfigRecord, TurnEvidence, UndoAction, UndoEntry,
    UsageBudgetConfig, UsageSource, UsageWindowStats,
};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

// --- Settings ---

pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<Value>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?;
    match raw {
        Some(s) => Ok(Some(serde_json::from_str(&s)?)),
        None => Ok(None),
    }
}

pub fn set_setting(conn: &Connection, key: &str, value: &Value) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
        params![key, serde_json::to_string(value)?, now],
    )?;
    Ok(())
}

pub fn get_allowed_roots(conn: &Connection) -> Result<Vec<String>> {
    Ok(get_setting(conn, "allowed_roots")?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn set_allowed_roots(conn: &Connection, roots: &[String]) -> Result<()> {
    set_setting(conn, "allowed_roots", &serde_json::to_value(roots)?)
}

// --- Providers ---

pub fn list_providers(conn: &Connection) -> Result<Vec<ProviderRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, kind, base_url, default_model, models_json, cred_alias, has_api_key, enabled, updated_at
         FROM providers ORDER BY name ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        let kind_str: String = r.get(2)?;
        let kind = match kind_str.as_str() {
            "anthropic" => ProviderKind::Anthropic,
            _ => ProviderKind::OpenaiCompat,
        };
        let models_json: String = r.get(5)?;
        let models: Vec<String> = serde_json::from_str(&models_json).unwrap_or_default();
        Ok(ProviderRecord {
            id: r.get(0)?,
            name: r.get(1)?,
            kind,
            base_url: r.get(3)?,
            default_model: r.get(4)?,
            models,
            cred_alias: r.get(6)?,
            has_api_key: r.get::<_, i64>(7)? != 0,
            enabled: r.get::<_, i64>(8)? != 0,
            updated_at: parse_dt(&r.get::<_, String>(9)?),
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_provider(conn: &Connection, id: &str) -> Result<Option<ProviderRecord>> {
    Ok(list_providers(conn)?.into_iter().find(|p| p.id == id))
}

pub fn upsert_provider(conn: &Connection, record: &ProviderRecord) -> Result<()> {
    let kind_str = match record.kind {
        ProviderKind::OpenaiCompat => "openai_compat",
        ProviderKind::Anthropic => "anthropic",
    };
    conn.execute(
        "INSERT INTO providers (id, name, kind, base_url, default_model, models_json, cred_alias, has_api_key, enabled, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
           name = excluded.name,
           kind = excluded.kind,
           base_url = excluded.base_url,
           default_model = excluded.default_model,
           models_json = excluded.models_json,
           cred_alias = excluded.cred_alias,
           has_api_key = excluded.has_api_key,
           enabled = excluded.enabled,
           updated_at = excluded.updated_at",
        params![
            record.id,
            record.name,
            kind_str,
            record.base_url,
            record.default_model,
            serde_json::to_string(&record.models)?,
            record.cred_alias,
            if record.has_api_key { 1 } else { 0 },
            if record.enabled { 1 } else { 0 },
            record.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn delete_provider(conn: &Connection, id: &str) -> Result<bool> {
    let n = conn.execute("DELETE FROM providers WHERE id = ?1", params![id])?;
    Ok(n > 0)
}

// --- Bots ---

fn map_bot_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<BotProfile> {
    let tools_json: String = r.get(8)?;
    let roots_json: String = r.get(9)?;
    let grants_json: String = r.get(10)?;
    Ok(BotProfile {
        id: r.get(0)?,
        name: r.get(1)?,
        emoji: r.get(2)?,
        color: r.get(3)?,
        role_summary: r.get(4)?,
        provider_id: r.get(5)?,
        model: r.get(6)?,
        approval_mode: ApprovalMode::from_str_lossy(&r.get::<_, String>(7)?),
        allowed_tools: serde_json::from_str(&tools_json).unwrap_or_default(),
        allowed_roots: serde_json::from_str(&roots_json).unwrap_or_default(),
        memory_grants: serde_json::from_str::<Vec<MemoryGrant>>(&grants_json).unwrap_or_default(),
        pinned: r.get::<_, i64>(11)? != 0,
        hidden: r.get::<_, i64>(12)? != 0,
        builtin: r.get::<_, i64>(13)? != 0,
        created_at: parse_dt(&r.get::<_, String>(14)?),
        updated_at: parse_dt(&r.get::<_, String>(15)?),
        group_name: r.get(16)?,
        thinking_level: r.get(17)?,
        memory_enabled: r.get::<_, i64>(18).unwrap_or(1) != 0,
        auto_upkeep_enabled: r.get::<_, i64>(19).unwrap_or(0) != 0,
        room_capture_enabled: r.get::<_, i64>(20).unwrap_or(0) != 0,
    })
}

pub fn list_bots(conn: &Connection) -> Result<Vec<BotProfile>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, emoji, color, role_summary, provider_id, model, approval_mode,
                allowed_tools_json, allowed_roots_json, memory_grants_json,
                pinned, hidden, builtin, created_at, updated_at, group_name, thinking_level,
                memory_enabled, auto_upkeep_enabled, room_capture_enabled
         FROM bots ORDER BY pinned DESC, builtin DESC, created_at ASC",
    )?;
    let rows = stmt.query_map([], map_bot_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_bot(conn: &Connection, id: &str) -> Result<Option<BotProfile>> {
    conn.query_row(
        "SELECT id, name, emoji, color, role_summary, provider_id, model, approval_mode,
                allowed_tools_json, allowed_roots_json, memory_grants_json,
                pinned, hidden, builtin, created_at, updated_at, group_name, thinking_level,
                memory_enabled, auto_upkeep_enabled, room_capture_enabled
         FROM bots WHERE id = ?1",
        params![id],
        map_bot_row,
    )
    .optional()
    .map_err(Into::into)
}

pub fn upsert_bot(conn: &Connection, bot: &BotProfile) -> Result<()> {
    conn.execute(
        "INSERT INTO bots
            (id, name, emoji, color, role_summary, provider_id, model, approval_mode,
             allowed_tools_json, allowed_roots_json, memory_grants_json,
             pinned, hidden, builtin, created_at, updated_at, group_name, thinking_level,
             memory_enabled, auto_upkeep_enabled, room_capture_enabled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            emoji = excluded.emoji,
            color = excluded.color,
            role_summary = excluded.role_summary,
            provider_id = excluded.provider_id,
            model = excluded.model,
            approval_mode = excluded.approval_mode,
            allowed_tools_json = excluded.allowed_tools_json,
            allowed_roots_json = excluded.allowed_roots_json,
            memory_grants_json = excluded.memory_grants_json,
            pinned = excluded.pinned,
            hidden = excluded.hidden,
            group_name = excluded.group_name,
            thinking_level = excluded.thinking_level,
            memory_enabled = excluded.memory_enabled,
            auto_upkeep_enabled = excluded.auto_upkeep_enabled,
            room_capture_enabled = excluded.room_capture_enabled,
            updated_at = excluded.updated_at",
        params![
            bot.id,
            bot.name,
            bot.emoji,
            bot.color,
            bot.role_summary,
            bot.provider_id,
            bot.model,
            bot.approval_mode.as_str(),
            serde_json::to_string(&bot.allowed_tools)?,
            serde_json::to_string(&bot.allowed_roots)?,
            serde_json::to_string(&bot.memory_grants)?,
            if bot.pinned { 1 } else { 0 },
            if bot.hidden { 1 } else { 0 },
            if bot.builtin { 1 } else { 0 },
            bot.created_at.to_rfc3339(),
            bot.updated_at.to_rfc3339(),
            bot.group_name,
            bot.thinking_level,
            if bot.memory_enabled { 1 } else { 0 },
            if bot.auto_upkeep_enabled { 1 } else { 0 },
            if bot.room_capture_enabled { 1 } else { 0 },
        ],
    )?;
    Ok(())
}

pub fn delete_bot(conn: &Connection, id: &str) -> Result<bool> {
    let Some(bot) = get_bot(conn, id)? else {
        return Ok(false);
    };
    if bot.id == "xiaozhi" || bot.builtin {
        bail!("主助手不可删除，但可自由修改名称、指令与权限");
    }
    let lead_room: Option<String> = conn
        .query_row(
            "SELECT name FROM rooms WHERE lead_bot_id = ?1 LIMIT 1",
            params![id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(room_name) = lead_room {
        bail!("角色「{}」当前是群聊室「{}」的主管，请先更换主管后再删除", bot.name, room_name);
    }
    conn.execute("DELETE FROM room_members WHERE bot_id = ?1", params![id])?;
    conn.execute(
        "DELETE FROM threads WHERE kind = 'direct' AND bot_id = ?1",
        params![id],
    )?;
    conn.execute("DELETE FROM routine_runs WHERE bot_id = ?1", params![id])?;
    conn.execute("DELETE FROM routines WHERE bot_id = ?1", params![id])?;
    conn.execute("DELETE FROM bot_quick_tags WHERE bot_id = ?1", params![id])?;
    let n = conn.execute("DELETE FROM bots WHERE id = ?1", params![id])?;
    Ok(n > 0)
}

// --- Custom Bot Groups (OpenMausBot-style folders) ---

pub fn list_bot_groups(conn: &Connection) -> Result<Vec<BotGroup>> {
    let val = get_setting(conn, "bot_groups")?;
    let mut groups: Vec<BotGroup> = val
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let mut stmt = conn.prepare(
        "SELECT DISTINCT group_name FROM (
            SELECT group_name FROM bots WHERE group_name IS NOT NULL AND TRIM(group_name) != ''
            UNION
            SELECT group_name FROM rooms WHERE group_name IS NOT NULL AND TRIM(group_name) != ''
         )",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    for r in rows {
        let name = r?;
        if !groups.iter().any(|g| g.name == name) {
            groups.push(BotGroup { name, color: None });
        }
    }
    Ok(groups)
}

pub fn save_bot_groups(conn: &Connection, groups: &[BotGroup]) -> Result<()> {
    set_setting(conn, "bot_groups", &serde_json::to_value(groups)?)
}

pub fn ensure_bot_group_exists(conn: &Connection, name: &str) -> Result<Vec<BotGroup>> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return list_bot_groups(conn);
    }
    let mut groups = list_bot_groups(conn)?;
    if !groups.iter().any(|g| g.name.eq_ignore_ascii_case(trimmed)) {
        groups.push(BotGroup {
            name: trimmed.to_string(),
            color: None,
        });
        save_bot_groups(conn, &groups)?;
    }
    Ok(groups)
}

pub fn create_bot_group(conn: &Connection, name: &str, color: Option<String>) -> Result<Vec<BotGroup>> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        bail!("分组名称不能为空");
    }
    if trimmed.chars().count() > 40 {
        bail!("分组名称不能超过 40 个字符");
    }
    let mut groups = list_bot_groups(conn)?;
    if groups.iter().any(|g| g.name.eq_ignore_ascii_case(trimmed)) {
        bail!("已存在同名分组「{trimmed}」");
    }
    groups.push(BotGroup {
        name: trimmed.to_string(),
        color: color.filter(|c| !c.trim().is_empty()),
    });
    save_bot_groups(conn, &groups)?;
    Ok(groups)
}

pub fn update_bot_group(
    conn: &Connection,
    old_name: &str,
    new_name: Option<String>,
    color: Option<Option<String>>,
) -> Result<Vec<BotGroup>> {
    let mut groups = list_bot_groups(conn)?;
    let Some(idx) = groups.iter().position(|g| g.name == old_name) else {
        bail!("未找到分组「{old_name}」");
    };
    let mut renamed_to: Option<String> = None;
    if let Some(raw_new) = new_name {
        let trimmed = raw_new.trim();
        if trimmed.is_empty() {
            bail!("分组名称不能为空");
        }
        if trimmed.chars().count() > 40 {
            bail!("分组名称不能超过 40 个字符");
        }
        if trimmed != old_name
            && groups
                .iter()
                .enumerate()
                .any(|(i, g)| i != idx && g.name.eq_ignore_ascii_case(trimmed))
        {
            bail!("已存在同名分组「{trimmed}」");
        }
        if trimmed != old_name {
            groups[idx].name = trimmed.to_string();
            renamed_to = Some(trimmed.to_string());
        }
    }
    if let Some(c) = color {
        groups[idx].color = c.filter(|s| !s.trim().is_empty());
    }
    save_bot_groups(conn, &groups)?;
    if let Some(next_name) = renamed_to {
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE bots SET group_name = ?1, updated_at = ?2 WHERE group_name = ?3",
            params![next_name, now, old_name],
        )?;
        conn.execute(
            "UPDATE rooms SET group_name = ?1, updated_at = ?2 WHERE group_name = ?3",
            params![next_name, now, old_name],
        )?;
    }
    Ok(groups)
}

pub fn delete_bot_group(conn: &Connection, name: &str) -> Result<Vec<BotGroup>> {
    let mut groups = list_bot_groups(conn)?;
    groups.retain(|g| g.name != name);
    save_bot_groups(conn, &groups)?;
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE bots SET group_name = NULL, updated_at = ?1 WHERE group_name = ?2",
        params![now, name],
    )?;
    conn.execute(
        "UPDATE rooms SET group_name = NULL, updated_at = ?1 WHERE group_name = ?2",
        params![now, name],
    )?;
    Ok(groups)
}

pub fn reorder_bot_groups(conn: &Connection, order: &[String]) -> Result<Vec<BotGroup>> {
    let current = list_bot_groups(conn)?;
    let mut next: Vec<BotGroup> = Vec::with_capacity(current.len());
    for name in order {
        if let Some(g) = current.iter().find(|item| &item.name == name)
            && !next.iter().any(|item| item.name == g.name)
        {
            next.push(g.clone());
        }
    }
    for g in current {
        if !next.iter().any(|item| item.name == g.name) {
            next.push(g);
        }
    }
    save_bot_groups(conn, &next)?;
    Ok(next)
}

pub fn add_room_member(conn: &Connection, room_id: &str, bot_id: &str) -> Result<bool> {
    let exists: Option<String> = conn
        .query_row("SELECT id FROM rooms WHERE id = ?1", params![room_id], |r| r.get(0))
        .optional()?;
    if exists.is_none() {
        return Ok(false);
    }
    conn.execute(
        "INSERT OR IGNORE INTO room_members (room_id, bot_id) VALUES (?1, ?2)",
        params![room_id, bot_id],
    )?;
    Ok(true)
}

// --- Rooms ---

pub fn list_rooms(conn: &Connection) -> Result<Vec<Room>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, description, lead_bot_id, routing_mode, thread_id, created_at, updated_at, group_name,
                router_provider_id, router_model
         FROM rooms ORDER BY created_at ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Room {
            id: r.get(0)?,
            name: r.get(1)?,
            description: r.get(2)?,
            lead_bot_id: r.get(3)?,
            routing_mode: RoutingMode::from_str_lossy(&r.get::<_, String>(4)?),
            router_provider_id: r.get(9)?,
            router_model: r.get(10)?,
            member_bot_ids: Vec::new(),
            thread_id: r.get(5)?,
            created_at: parse_dt(&r.get::<_, String>(6)?),
            updated_at: parse_dt(&r.get::<_, String>(7)?),
            group_name: r.get(8)?,
        })
    })?;
    let mut rooms = Vec::new();
    for r in rows {
        let mut room = r?;
        let mut mstmt = conn.prepare("SELECT bot_id FROM room_members WHERE room_id = ?1 ORDER BY bot_id ASC")?;
        let mrows = mstmt.query_map(params![room.id], |mr| mr.get::<_, String>(0))?;
        for m in mrows {
            room.member_bot_ids.push(m?);
        }
        rooms.push(room);
    }
    Ok(rooms)
}

pub fn get_room(conn: &Connection, id: &str) -> Result<Option<Room>> {
    Ok(list_rooms(conn)?.into_iter().find(|r| r.id == id))
}

pub fn upsert_room(conn: &Connection, room: &Room) -> Result<()> {
    if room.member_bot_ids.is_empty() {
        bail!("群聊室至少需要包含 1 名成员");
    }
    if !room.member_bot_ids.iter().any(|m| m == &room.lead_bot_id) {
        bail!("主管 Bot 必须在群聊成员列表内");
    }
    conn.execute(
        "INSERT INTO rooms (id, name, description, lead_bot_id, routing_mode, thread_id, created_at, updated_at, group_name, router_provider_id, router_model)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            description = excluded.description,
            lead_bot_id = excluded.lead_bot_id,
            routing_mode = excluded.routing_mode,
            group_name = excluded.group_name,
            router_provider_id = excluded.router_provider_id,
            router_model = excluded.router_model,
            updated_at = excluded.updated_at",
        params![
            room.id,
            room.name,
            room.description,
            room.lead_bot_id,
            room.routing_mode.as_str(),
            room.thread_id,
            room.created_at.to_rfc3339(),
            room.updated_at.to_rfc3339(),
            room.group_name,
            room.router_provider_id,
            room.router_model,
        ],
    )?;
    conn.execute(
        "UPDATE threads SET title = ?1, updated_at = ?2 WHERE id = ?3 AND kind = 'room'",
        params![room.name, room.updated_at.to_rfc3339(), room.thread_id],
    )?;
    conn.execute("DELETE FROM room_members WHERE room_id = ?1", params![room.id])?;
    for bot_id in &room.member_bot_ids {
        conn.execute(
            "INSERT OR IGNORE INTO room_members (room_id, bot_id) VALUES (?1, ?2)",
            params![room.id, bot_id],
        )?;
    }
    Ok(())
}

pub fn delete_room(conn: &Connection, id: &str) -> Result<bool> {
    if id == "family-hub" {
        bail!("默认 Everyone 全员群聊室不可删除");
    }
    conn.execute("DELETE FROM room_members WHERE room_id = ?1", params![id])?;
    conn.execute(
        "DELETE FROM threads WHERE kind = 'room' AND room_id = ?1",
        params![id],
    )?;
    let n = conn.execute("DELETE FROM rooms WHERE id = ?1", params![id])?;
    Ok(n > 0)
}

// --- Threads ---

fn map_thread_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Thread> {
    let kind_str: String = r.get(1)?;
    let approval_opt: Option<String> = r.get(10)?;
    let reset_opt: Option<String> = r.get(14)?;
    Ok(Thread {
        id: r.get(0)?,
        kind: match kind_str.as_str() {
            "room" => ThreadKind::Room,
            _ => ThreadKind::Direct,
        },
        bot_id: r.get(2)?,
        room_id: r.get(3)?,
        title: r.get(4)?,
        is_main: r.get::<_, i64>(5)? != 0,
        pinned: r.get::<_, i64>(6)? != 0,
        archived: r.get::<_, i64>(7)? != 0,
        provider_override: r.get(8)?,
        model_override: r.get(9)?,
        approval_override: approval_opt.as_deref().map(ApprovalMode::from_str_lossy),
        context_reset_at: reset_opt.as_deref().map(parse_dt),
        created_at: parse_dt(&r.get::<_, String>(11)?),
        updated_at: parse_dt(&r.get::<_, String>(12)?),
        thinking_override: r.get(13)?,
    })
}

#[derive(Debug, Clone)]
pub struct ThreadPage {
    pub threads: Vec<Thread>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub total_pages: usize,
    pub has_more: bool,
}

pub fn list_threads(conn: &Connection) -> Result<Vec<Thread>> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, bot_id, room_id, title, is_main, pinned, archived,
                provider_override, model_override, approval_override, created_at, updated_at,
                thinking_override, context_reset_at
         FROM threads ORDER BY pinned DESC, updated_at DESC",
    )?;
    let rows = stmt.query_map([], map_thread_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn list_bot_threads_page(
    conn: &Connection,
    bot_id: &str,
    query: Option<&str>,
    include_archived: bool,
    page: usize,
    page_size: usize,
) -> Result<ThreadPage> {
    let page_size = page_size.clamp(1, 100);
    let requested_page = page.max(1);
    let q_trimmed = query.map(str::trim).filter(|s| !s.is_empty());

    let mut where_parts = vec!["kind = 'direct'".to_string(), "bot_id = ?1".to_string()];
    let mut filter_params: Vec<rusqlite::types::Value> =
        vec![rusqlite::types::Value::Text(bot_id.to_string())];

    if !include_archived {
        where_parts.push("archived = 0".to_string());
    }
    if let Some(q) = q_trimmed {
        let idx = filter_params.len() + 1;
        let like_pattern = format!("%{}%", q.to_lowercase());
        let matches_main_label = "主线程".contains(q);
        if matches_main_label {
            where_parts.push(format!("(LOWER(title) LIKE ?{idx} OR is_main = 1)"));
        } else {
            where_parts.push(format!("LOWER(title) LIKE ?{idx}"));
        }
        filter_params.push(rusqlite::types::Value::Text(like_pattern));
    }

    let where_sql = where_parts.join(" AND ");
    let count_sql = format!("SELECT COUNT(*) FROM threads WHERE {where_sql}");
    let total: usize = conn
        .query_row(
            &count_sql,
            rusqlite::params_from_iter(filter_params.iter().cloned()),
            |r| r.get::<_, i64>(0),
        )?
        .max(0) as usize;

    let total_pages = if total == 0 {
        1
    } else {
        total.div_ceil(page_size)
    };
    let effective_page = requested_page.min(total_pages);
    let offset = (effective_page - 1) * page_size;

    let limit_idx = filter_params.len() + 1;
    let offset_idx = filter_params.len() + 2;
    let mut list_params = filter_params;
    list_params.push(rusqlite::types::Value::Integer(page_size as i64));
    list_params.push(rusqlite::types::Value::Integer(offset as i64));

    let list_sql = format!(
        "SELECT id, kind, bot_id, room_id, title, is_main, pinned, archived,
                provider_override, model_override, approval_override, created_at, updated_at,
                thinking_override, context_reset_at
         FROM threads
         WHERE {where_sql}
         ORDER BY is_main DESC, pinned DESC, updated_at DESC, id DESC
         LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
    );
    let mut stmt = conn.prepare(&list_sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(list_params), map_thread_row)?;
    let mut threads = Vec::new();
    for r in rows {
        threads.push(r?);
    }

    let has_more = effective_page * page_size < total;
    Ok(ThreadPage {
        threads,
        total,
        page: effective_page,
        page_size,
        total_pages,
        has_more,
    })
}

pub fn get_thread(conn: &Connection, id: &str) -> Result<Option<Thread>> {
    conn.query_row(
        "SELECT id, kind, bot_id, room_id, title, is_main, pinned, archived,
                provider_override, model_override, approval_override, created_at, updated_at,
                thinking_override, context_reset_at
         FROM threads WHERE id = ?1",
        params![id],
        map_thread_row,
    )
    .optional()
    .map_err(Into::into)
}

pub fn upsert_thread(conn: &Connection, thread: &Thread) -> Result<()> {
    let kind_str = match thread.kind {
        ThreadKind::Direct => "direct",
        ThreadKind::Room => "room",
    };
    conn.execute(
        "INSERT INTO threads
            (id, kind, bot_id, room_id, title, is_main, pinned, archived,
             provider_override, model_override, approval_override, created_at, updated_at,
             thinking_override, context_reset_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT(id) DO UPDATE SET
            title = excluded.title,
            pinned = excluded.pinned,
            archived = excluded.archived,
            provider_override = excluded.provider_override,
            model_override = excluded.model_override,
            approval_override = excluded.approval_override,
            thinking_override = excluded.thinking_override,
            context_reset_at = excluded.context_reset_at,
            updated_at = excluded.updated_at",
        params![
            thread.id,
            kind_str,
            thread.bot_id,
            thread.room_id,
            thread.title,
            if thread.is_main { 1 } else { 0 },
            if thread.pinned { 1 } else { 0 },
            if thread.archived { 1 } else { 0 },
            thread.provider_override,
            thread.model_override,
            thread.approval_override.map(|m| m.as_str().to_string()),
            thread.created_at.to_rfc3339(),
            thread.updated_at.to_rfc3339(),
            thread.thinking_override,
            thread.context_reset_at.map(|d| d.to_rfc3339()),
        ],
    )?;
    Ok(())
}

pub fn set_thread_context_reset(
    conn: &Connection,
    thread_id: &str,
    reset_at: Option<DateTime<Utc>>,
) -> Result<()> {
    conn.execute(
        "UPDATE threads SET context_reset_at = ?2, updated_at = ?3 WHERE id = ?1",
        params![
            thread_id,
            reset_at.map(|d| d.to_rfc3339()),
            Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn touch_thread(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "UPDATE threads SET updated_at = ?2 WHERE id = ?1",
        params![id, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

pub fn delete_thread(conn: &Connection, id: &str) -> Result<bool> {
    let Some(t) = get_thread(conn, id)? else {
        return Ok(false);
    };
    if t.is_main {
        bail!("主会话线程不可删除");
    }
    let n = conn.execute("DELETE FROM threads WHERE id = ?1", params![id])?;
    Ok(n > 0)
}

// --- Assignments ---

pub fn upsert_assignment(conn: &Connection, a: &Assignment) -> Result<()> {
    conn.execute(
        "INSERT INTO assignments
            (id, thread_id, bot_id, status, prompt, question_json, evidence_json, error, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
            status = excluded.status,
            question_json = excluded.question_json,
            evidence_json = excluded.evidence_json,
            error = excluded.error,
            updated_at = excluded.updated_at",
        params![
            a.id,
            a.thread_id,
            a.bot_id,
            a.status.as_str(),
            a.prompt,
            a.question_json.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            serde_json::to_string(&a.evidence)?,
            a.error,
            a.created_at.to_rfc3339(),
            a.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn list_unfinished_assignments(conn: &Connection) -> Result<Vec<Assignment>> {
    let mut stmt = conn.prepare(
        "SELECT id, thread_id, bot_id, status, prompt, question_json, evidence_json, error, created_at, updated_at
         FROM assignments WHERE status NOT IN ('completed', 'failed', 'cancelled') ORDER BY created_at ASC",
    )?;
    let rows = stmt.query_map([], map_assignment_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn list_recent_assignments(conn: &Connection, limit: usize) -> Result<Vec<Assignment>> {
    let mut stmt = conn.prepare(
        "SELECT id, thread_id, bot_id, status, prompt, question_json, evidence_json, error, created_at, updated_at
         FROM assignments
         ORDER BY updated_at DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit as i64], map_assignment_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn map_assignment_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Assignment> {
    let q_opt: Option<String> = r.get(5)?;
    let ev_str: String = r.get(6)?;
    Ok(Assignment {
        id: r.get(0)?,
        thread_id: r.get(1)?,
        bot_id: r.get(2)?,
        status: AssignmentStatus::from_str_lossy(&r.get::<_, String>(3)?),
        prompt: r.get(4)?,
        question_json: q_opt.and_then(|s| serde_json::from_str(&s).ok()),
        evidence: serde_json::from_str::<TurnEvidence>(&ev_str).unwrap_or_default(),
        error: r.get(7)?,
        created_at: parse_dt(&r.get::<_, String>(8)?),
        updated_at: parse_dt(&r.get::<_, String>(9)?),
    })
}

// --- Hash-Chained Audit Log ---

pub fn append_audit(
    conn: &Connection,
    actor: &str,
    action: &str,
    target: &str,
    outcome: &str,
    detail: &str,
) -> Result<AuditEntry> {
    let prev_hash: String = conn
        .query_row(
            "SELECT hash FROM audit_log ORDER BY seq DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_else(|| "GENESIS".to_string());

    let id = Uuid::now_v7().to_string();
    let now = Utc::now();
    let now_str = now.to_rfc3339();

    let mut hasher = Sha256::new();
    hasher.update(prev_hash.as_bytes());
    hasher.update(b"|");
    hasher.update(id.as_bytes());
    hasher.update(b"|");
    hasher.update(actor.as_bytes());
    hasher.update(b"|");
    hasher.update(action.as_bytes());
    hasher.update(b"|");
    hasher.update(target.as_bytes());
    hasher.update(b"|");
    hasher.update(outcome.as_bytes());
    hasher.update(b"|");
    hasher.update(detail.as_bytes());
    hasher.update(b"|");
    hasher.update(now_str.as_bytes());
    let hash = hex::encode(hasher.finalize());

    conn.execute(
        "INSERT INTO audit_log (id, actor, action, target, outcome, detail, prev_hash, hash, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![id, actor, action, target, outcome, detail, prev_hash, hash, now_str],
    )?;
    let seq = conn.last_insert_rowid();

    Ok(AuditEntry {
        seq,
        id,
        actor: actor.to_string(),
        action: action.to_string(),
        target: target.to_string(),
        outcome: outcome.to_string(),
        detail: detail.to_string(),
        prev_hash,
        hash,
        created_at: now,
    })
}

pub fn list_audit(conn: &Connection, limit: usize) -> Result<Vec<AuditEntry>> {
    let mut stmt = conn.prepare(
        "SELECT seq, id, actor, action, target, outcome, detail, prev_hash, hash, created_at
         FROM audit_log ORDER BY seq DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit as i64], |r| {
        Ok(AuditEntry {
            seq: r.get(0)?,
            id: r.get(1)?,
            actor: r.get(2)?,
            action: r.get(3)?,
            target: r.get(4)?,
            outcome: r.get(5)?,
            detail: r.get(6)?,
            prev_hash: r.get(7)?,
            hash: r.get(8)?,
            created_at: parse_dt(&r.get::<_, String>(9)?),
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn verify_audit_chain(conn: &Connection) -> Result<bool> {
    let mut stmt = conn.prepare(
        "SELECT id, actor, action, target, outcome, detail, prev_hash, hash, created_at
         FROM audit_log ORDER BY seq ASC",
    )?;
    let mut expected_prev = "GENESIS".to_string();
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, String>(8)?,
        ))
    })?;
    for row in rows {
        let (id, actor, action, target, outcome, detail, prev_hash, hash, created_at) = row?;
        if prev_hash != expected_prev {
            return Ok(false);
        }
        let mut hasher = Sha256::new();
        hasher.update(prev_hash.as_bytes());
        hasher.update(b"|");
        hasher.update(id.as_bytes());
        hasher.update(b"|");
        hasher.update(actor.as_bytes());
        hasher.update(b"|");
        hasher.update(action.as_bytes());
        hasher.update(b"|");
        hasher.update(target.as_bytes());
        hasher.update(b"|");
        hasher.update(outcome.as_bytes());
        hasher.update(b"|");
        hasher.update(detail.as_bytes());
        hasher.update(b"|");
        hasher.update(created_at.as_bytes());
        let computed = hex::encode(hasher.finalize());
        if computed != hash {
            return Ok(false);
        }
        expected_prev = hash;
    }
    Ok(true)
}

// --- Undo Ledger ---

pub fn insert_undo(conn: &Connection, entry: &UndoEntry) -> Result<()> {
    conn.execute(
        "INSERT INTO undo_ledger (id, thread_id, bot_id, summary, action_json, reverted, reverted_at, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            entry.id,
            entry.thread_id,
            entry.bot_id,
            entry.summary,
            serde_json::to_string(&entry.action)?,
            if entry.reverted { 1 } else { 0 },
            entry.reverted_at.map(|t| t.to_rfc3339()),
            entry.created_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn list_undo(conn: &Connection, limit: usize) -> Result<Vec<UndoEntry>> {
    let mut stmt = conn.prepare(
        "SELECT id, thread_id, bot_id, summary, action_json, reverted, reverted_at, created_at
         FROM undo_ledger ORDER BY created_at DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit as i64], |r| {
        let action_json: String = r.get(4)?;
        let action: UndoAction = serde_json::from_str(&action_json)
            .unwrap_or(UndoAction::BotPatch {
                bot_id: String::new(),
                before_json: Value::Null,
            });
        let rev_at: Option<String> = r.get(6)?;
        Ok(UndoEntry {
            id: r.get(0)?,
            thread_id: r.get(1)?,
            bot_id: r.get(2)?,
            summary: r.get(3)?,
            action,
            reverted: r.get::<_, i64>(5)? != 0,
            reverted_at: rev_at.as_deref().map(parse_dt),
            created_at: parse_dt(&r.get::<_, String>(7)?),
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_undo(conn: &Connection, id: &str) -> Result<Option<UndoEntry>> {
    let mut stmt = conn.prepare(
        "SELECT id, thread_id, bot_id, summary, action_json, reverted, reverted_at, created_at
         FROM undo_ledger WHERE id = ?1",
    )?;
    let entry = stmt
        .query_row(params![id], |r| {
            let action_json: String = r.get(4)?;
            let action: UndoAction = serde_json::from_str(&action_json)
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
            let rev_at: Option<String> = r.get(6)?;
            Ok(UndoEntry {
                id: r.get(0)?,
                thread_id: r.get(1)?,
                bot_id: r.get(2)?,
                summary: r.get(3)?,
                action,
                reverted: r.get::<_, i64>(5)? != 0,
                reverted_at: rev_at.as_deref().map(parse_dt),
                created_at: parse_dt(&r.get::<_, String>(7)?),
            })
        })
        .optional()
        .context("fetch undo entry")?;
    Ok(entry)
}

pub fn mark_undo_reverted(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "UPDATE undo_ledger SET reverted = 1, reverted_at = ?2 WHERE id = ?1",
        params![id, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

// --- App Center: MCP Servers ---

fn map_mcp_server_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<McpServerRecord> {
    let headers_json: String = r.get(7)?;
    let allowed_json: String = r.get(9)?;
    let tools_json: String = r.get(10)?;
    let last_synced: Option<String> = r.get(13)?;
    Ok(McpServerRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        endpoint_url: r.get(3)?,
        transport: r.get(4)?,
        cred_alias: r.get(5)?,
        has_auth_token: r.get::<_, i64>(6)? != 0,
        headers: serde_json::from_str::<BTreeMap<String, String>>(&headers_json).unwrap_or_default(),
        enabled: r.get::<_, i64>(8)? != 0,
        allowed_bot_ids: serde_json::from_str::<Vec<String>>(&allowed_json).unwrap_or_default(),
        tools: serde_json::from_str::<Vec<McpToolInfo>>(&tools_json).unwrap_or_default(),
        status: r.get(11)?,
        last_error: r.get(12)?,
        last_synced_at: last_synced.as_deref().map(parse_dt),
        created_at: parse_dt(&r.get::<_, String>(14)?),
        updated_at: parse_dt(&r.get::<_, String>(15)?),
    })
}

pub fn list_mcp_servers(conn: &Connection) -> Result<Vec<McpServerRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, description, endpoint_url, transport, cred_alias, has_auth_token,
                headers_json, enabled, allowed_bot_ids_json, tools_json, status, last_error,
                last_synced_at, created_at, updated_at
         FROM mcp_servers ORDER BY created_at DESC",
    )?;
    let rows = stmt.query_map([], map_mcp_server_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_mcp_server(conn: &Connection, id: &str) -> Result<Option<McpServerRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, description, endpoint_url, transport, cred_alias, has_auth_token,
                headers_json, enabled, allowed_bot_ids_json, tools_json, status, last_error,
                last_synced_at, created_at, updated_at
         FROM mcp_servers WHERE id = ?1",
    )?;
    Ok(stmt.query_row(params![id], map_mcp_server_row).optional()?)
}

pub fn upsert_mcp_server(conn: &Connection, rec: &McpServerRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO mcp_servers (
            id, name, description, endpoint_url, transport, cred_alias, has_auth_token,
            headers_json, enabled, allowed_bot_ids_json, tools_json, status, last_error,
            last_synced_at, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            description = excluded.description,
            endpoint_url = excluded.endpoint_url,
            transport = excluded.transport,
            cred_alias = excluded.cred_alias,
            has_auth_token = excluded.has_auth_token,
            headers_json = excluded.headers_json,
            enabled = excluded.enabled,
            allowed_bot_ids_json = excluded.allowed_bot_ids_json,
            tools_json = excluded.tools_json,
            status = excluded.status,
            last_error = excluded.last_error,
            last_synced_at = excluded.last_synced_at,
            updated_at = excluded.updated_at",
        params![
            rec.id,
            rec.name,
            rec.description,
            rec.endpoint_url,
            rec.transport,
            rec.cred_alias,
            if rec.has_auth_token { 1 } else { 0 },
            serde_json::to_string(&rec.headers)?,
            if rec.enabled { 1 } else { 0 },
            serde_json::to_string(&rec.allowed_bot_ids)?,
            serde_json::to_string(&rec.tools)?,
            rec.status,
            rec.last_error,
            rec.last_synced_at.map(|t| t.to_rfc3339()),
            rec.created_at.to_rfc3339(),
            rec.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn delete_mcp_server(conn: &Connection, id: &str) -> Result<bool> {
    let n = conn.execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])?;
    Ok(n > 0)
}

// --- App Center: Composio Config & Apps ---

pub fn get_composio_config(conn: &Connection) -> Result<ComposioConfigRecord> {
    match get_setting(conn, "composio_config")? {
        Some(v) => Ok(serde_json::from_value(v).unwrap_or_default()),
        None => Ok(ComposioConfigRecord::default()),
    }
}

pub fn set_composio_config(conn: &Connection, cfg: &ComposioConfigRecord) -> Result<()> {
    set_setting(conn, "composio_config", &serde_json::to_value(cfg)?)
}

// --- App Center: QnapMediaHub Plugin MCP Config ---

pub fn get_media_hub_config(conn: &Connection) -> Result<MediaHubConfigRecord> {
    match get_setting(conn, "media_hub_config")? {
        Some(v) => Ok(serde_json::from_value(v).unwrap_or_default()),
        None => Ok(MediaHubConfigRecord::default()),
    }
}

pub fn set_media_hub_config(conn: &Connection, cfg: &MediaHubConfigRecord) -> Result<()> {
    set_setting(conn, "media_hub_config", &serde_json::to_value(cfg)?)
}

// --- App Center: Transmission PT Download MCP Config ---

pub fn get_transmission_config(conn: &Connection) -> Result<TransmissionConfigRecord> {
    match get_setting(conn, "transmission_config")? {
        Some(v) => Ok(serde_json::from_value(v).unwrap_or_default()),
        None => Ok(TransmissionConfigRecord::default()),
    }
}

pub fn set_transmission_config(conn: &Connection, cfg: &TransmissionConfigRecord) -> Result<()> {
    set_setting(conn, "transmission_config", &serde_json::to_value(cfg)?)
}

// --- App Center: PT Sites Scraping MCP Config ---

pub fn get_pt_sites_config(conn: &Connection) -> Result<PtSitesConfigRecord> {
    match get_setting(conn, "pt_sites_config")? {
        Some(v) => Ok(serde_json::from_value(v).unwrap_or_default()),
        None => Ok(PtSitesConfigRecord::default()),
    }
}

pub fn set_pt_sites_config(conn: &Connection, cfg: &PtSitesConfigRecord) -> Result<()> {
    set_setting(conn, "pt_sites_config", &serde_json::to_value(cfg)?)
}

fn map_composio_app_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ComposioAppRecord> {
    let allowed_json: String = r.get(9)?;
    let tools_json: String = r.get(10)?;
    Ok(ComposioAppRecord {
        toolkit_slug: r.get(0)?,
        display_name: r.get(1)?,
        category: r.get(2)?,
        description: r.get(3)?,
        icon: r.get(4)?,
        connected: r.get::<_, i64>(5)? != 0,
        connected_account_id: r.get(6)?,
        account_label: r.get(7)?,
        status: r.get(8)?,
        allowed_bot_ids: serde_json::from_str::<Vec<String>>(&allowed_json).unwrap_or_default(),
        tools: serde_json::from_str::<Vec<McpToolInfo>>(&tools_json).unwrap_or_default(),
        updated_at: parse_dt(&r.get::<_, String>(11)?),
    })
}

pub fn list_composio_apps(conn: &Connection) -> Result<Vec<ComposioAppRecord>> {
    let mut stmt = conn.prepare(
        "SELECT toolkit_slug, display_name, category, description, icon, connected,
                connected_account_id, account_label, status, allowed_bot_ids_json,
                tools_json, updated_at
         FROM composio_apps ORDER BY connected DESC, display_name ASC",
    )?;
    let rows = stmt.query_map([], map_composio_app_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_composio_app(conn: &Connection, slug: &str) -> Result<Option<ComposioAppRecord>> {
    let mut stmt = conn.prepare(
        "SELECT toolkit_slug, display_name, category, description, icon, connected,
                connected_account_id, account_label, status, allowed_bot_ids_json,
                tools_json, updated_at
         FROM composio_apps WHERE toolkit_slug = ?1",
    )?;
    Ok(stmt.query_row(params![slug], map_composio_app_row).optional()?)
}

pub fn upsert_composio_app(conn: &Connection, rec: &ComposioAppRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO composio_apps (
            toolkit_slug, display_name, category, description, icon, connected,
            connected_account_id, account_label, status, allowed_bot_ids_json,
            tools_json, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(toolkit_slug) DO UPDATE SET
            display_name = excluded.display_name,
            category = excluded.category,
            description = excluded.description,
            icon = excluded.icon,
            connected = excluded.connected,
            connected_account_id = excluded.connected_account_id,
            account_label = excluded.account_label,
            status = excluded.status,
            allowed_bot_ids_json = excluded.allowed_bot_ids_json,
            tools_json = excluded.tools_json,
            updated_at = excluded.updated_at",
        params![
            rec.toolkit_slug,
            rec.display_name,
            rec.category,
            rec.description,
            rec.icon,
            if rec.connected { 1 } else { 0 },
            rec.connected_account_id,
            rec.account_label,
            rec.status,
            serde_json::to_string(&rec.allowed_bot_ids)?,
            serde_json::to_string(&rec.tools)?,
            rec.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

// --- Scheduled Routines & Execution Runs ---

fn map_routine_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RoutineRecord> {
    let delivery_s: String = r.get(4)?;
    let schedule_json: String = r.get(5)?;
    let overlap_s: String = r.get(8)?;
    let next_run_s: Option<String> = r.get(10)?;
    let last_run_s: Option<String> = r.get(11)?;
    let created_s: String = r.get(16)?;
    let updated_s: String = r.get(17)?;

    let schedule: RoutineSchedule = serde_json::from_str(&schedule_json).unwrap_or_else(|_| {
        RoutineSchedule::Daily {
            time: "09:00".into(),
            weekdays: Vec::new(),
            timezone: crate::contracts::DEFAULT_ROUTINE_TIMEZONE.into(),
        }
    });

    Ok(RoutineRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        bot_id: r.get(2)?,
        thread_id: r.get(3)?,
        delivery_mode: RoutineDeliveryMode::from_str_lossy(&delivery_s),
        schedule,
        prompt: r.get(6)?,
        enabled: r.get::<_, i64>(7)? != 0,
        overlap: RoutineOverlapPolicy::from_str_lossy(&overlap_s),
        continuity: r.get::<_, i64>(9)? != 0,
        next_run_at: next_run_s.as_deref().map(parse_dt),
        last_run_at: last_run_s.as_deref().map(parse_dt),
        last_status: r.get(12)?,
        last_error: r.get(13)?,
        run_count: r.get::<_, i64>(14)?.max(0) as u64,
        created_by: r.get(15)?,
        created_at: parse_dt(&created_s),
        updated_at: parse_dt(&updated_s),
    })
}

pub fn list_routines(conn: &Connection) -> Result<Vec<RoutineRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, bot_id, thread_id, delivery_mode, schedule_json, prompt, enabled,
                overlap, continuity, next_run_at, last_run_at, last_status, last_error,
                run_count, created_by, created_at, updated_at
         FROM routines
         ORDER BY enabled DESC, COALESCE(next_run_at, '9999-12-31T00:00:00Z') ASC, created_at DESC",
    )?;
    let rows = stmt.query_map([], map_routine_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_routine(conn: &Connection, id: &str) -> Result<Option<RoutineRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, bot_id, thread_id, delivery_mode, schedule_json, prompt, enabled,
                overlap, continuity, next_run_at, last_run_at, last_status, last_error,
                run_count, created_by, created_at, updated_at
         FROM routines WHERE id = ?1",
    )?;
    Ok(stmt.query_row(params![id], map_routine_row).optional()?)
}

pub fn upsert_routine(conn: &Connection, rec: &RoutineRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO routines (
            id, name, bot_id, thread_id, delivery_mode, schedule_json, prompt, enabled,
            overlap, continuity, next_run_at, last_run_at, last_status, last_error,
            run_count, created_by, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            bot_id = excluded.bot_id,
            thread_id = excluded.thread_id,
            delivery_mode = excluded.delivery_mode,
            schedule_json = excluded.schedule_json,
            prompt = excluded.prompt,
            enabled = excluded.enabled,
            overlap = excluded.overlap,
            continuity = excluded.continuity,
            next_run_at = excluded.next_run_at,
            last_run_at = excluded.last_run_at,
            last_status = excluded.last_status,
            last_error = excluded.last_error,
            run_count = excluded.run_count,
            created_by = excluded.created_by,
            updated_at = excluded.updated_at",
        params![
            rec.id,
            rec.name,
            rec.bot_id,
            rec.thread_id,
            rec.delivery_mode.as_str(),
            serde_json::to_string(&rec.schedule)?,
            rec.prompt,
            if rec.enabled { 1 } else { 0 },
            rec.overlap.as_str(),
            if rec.continuity { 1 } else { 0 },
            rec.next_run_at.map(|d| d.to_rfc3339()),
            rec.last_run_at.map(|d| d.to_rfc3339()),
            rec.last_status,
            rec.last_error,
            rec.run_count as i64,
            rec.created_by,
            rec.created_at.to_rfc3339(),
            rec.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn delete_routine(conn: &Connection, id: &str) -> Result<bool> {
    conn.execute("DELETE FROM routine_runs WHERE routine_id = ?1", params![id])?;
    let n = conn.execute("DELETE FROM routines WHERE id = ?1", params![id])?;
    Ok(n > 0)
}

fn map_routine_run_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RoutineRunRecord> {
    let status_s: String = r.get(7)?;
    let started_s: String = r.get(10)?;
    let finished_s: Option<String> = r.get(11)?;
    Ok(RoutineRunRecord {
        id: r.get(0)?,
        routine_id: r.get(1)?,
        routine_name: r.get(2)?,
        bot_id: r.get(3)?,
        thread_id: r.get(4)?,
        assignment_id: r.get(5)?,
        trigger: r.get(6)?,
        status: RoutineRunStatus::from_str_lossy(&status_s),
        summary: r.get(8)?,
        error: r.get(9)?,
        started_at: parse_dt(&started_s),
        finished_at: finished_s.as_deref().map(parse_dt),
    })
}

pub fn upsert_routine_run(conn: &Connection, run: &RoutineRunRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO routine_runs (
            id, routine_id, routine_name, bot_id, thread_id, assignment_id,
            trigger, status, summary, error, started_at, finished_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
            assignment_id = excluded.assignment_id,
            status = excluded.status,
            summary = excluded.summary,
            error = excluded.error,
            finished_at = excluded.finished_at",
        params![
            run.id,
            run.routine_id,
            run.routine_name,
            run.bot_id,
            run.thread_id,
            run.assignment_id,
            run.trigger,
            run.status.as_str(),
            run.summary,
            run.error,
            run.started_at.to_rfc3339(),
            run.finished_at.map(|d| d.to_rfc3339()),
        ],
    )?;
    Ok(())
}

pub fn list_routine_runs(
    conn: &Connection,
    routine_id: &str,
    limit: usize,
) -> Result<Vec<RoutineRunRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, routine_id, routine_name, bot_id, thread_id, assignment_id,
                trigger, status, summary, error, started_at, finished_at
         FROM routine_runs
         WHERE routine_id = ?1
         ORDER BY started_at DESC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![routine_id, limit as i64], map_routine_run_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn list_recent_routine_runs(conn: &Connection, limit: usize) -> Result<Vec<RoutineRunRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, routine_id, routine_name, bot_id, thread_id, assignment_id,
                trigger, status, summary, error, started_at, finished_at
         FROM routine_runs
         ORDER BY started_at DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit as i64], map_routine_run_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn list_running_routine_runs(conn: &Connection) -> Result<Vec<RoutineRunRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, routine_id, routine_name, bot_id, thread_id, assignment_id,
                trigger, status, summary, error, started_at, finished_at
         FROM routine_runs
         WHERE status = 'running'",
    )?;
    let rows = stmt.query_map([], map_routine_run_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_last_completed_routine_run(
    conn: &Connection,
    routine_id: &str,
) -> Result<Option<RoutineRunRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, routine_id, routine_name, bot_id, thread_id, assignment_id,
                trigger, status, summary, error, started_at, finished_at
         FROM routine_runs
         WHERE routine_id = ?1 AND status = 'completed' AND TRIM(summary) != ''
         ORDER BY started_at DESC
         LIMIT 1",
    )?;
    Ok(stmt
        .query_row(params![routine_id], map_routine_run_row)
        .optional()?)
}

pub fn prune_routine_runs(conn: &Connection, routine_id: &str, keep: usize) -> Result<usize> {
    let n = conn.execute(
        "DELETE FROM routine_runs
         WHERE routine_id = ?1
           AND id NOT IN (
               SELECT id FROM routine_runs
               WHERE routine_id = ?1
               ORDER BY started_at DESC
               LIMIT ?2
           )",
        params![routine_id, keep as i64],
    )?;
    Ok(n)
}

// --- Per-Bot Adaptive Quick Tags ---

fn map_quick_tags_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<BotQuickTagsRecord> {
    let tags_json: String = r.get(1)?;
    let last_msg: Option<String> = r.get(3)?;
    let analyzed: i64 = r.get(4)?;
    let updated_s: String = r.get(5)?;
    Ok(BotQuickTagsRecord {
        bot_id: r.get(0)?,
        tags: serde_json::from_str::<Vec<QuickTag>>(&tags_json).unwrap_or_default(),
        profile_fingerprint: r.get(2)?,
        last_message_at: last_msg.as_deref().map(parse_dt),
        analyzed_message_count: analyzed.max(0) as u32,
        updated_at: parse_dt(&updated_s),
    })
}

pub fn get_bot_quick_tags(conn: &Connection, bot_id: &str) -> Result<Option<BotQuickTagsRecord>> {
    let mut stmt = conn.prepare(
        "SELECT bot_id, tags_json, profile_fingerprint, last_message_at, analyzed_message_count, updated_at
         FROM bot_quick_tags WHERE bot_id = ?1",
    )?;
    Ok(stmt
        .query_row(params![bot_id], map_quick_tags_row)
        .optional()?)
}

pub fn list_all_bot_quick_tags(conn: &Connection) -> Result<Vec<BotQuickTagsRecord>> {
    let mut stmt = conn.prepare(
        "SELECT bot_id, tags_json, profile_fingerprint, last_message_at, analyzed_message_count, updated_at
         FROM bot_quick_tags",
    )?;
    let rows = stmt.query_map([], map_quick_tags_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn upsert_bot_quick_tags(conn: &Connection, rec: &BotQuickTagsRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO bot_quick_tags (
            bot_id, tags_json, profile_fingerprint, last_message_at, analyzed_message_count, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(bot_id) DO UPDATE SET
            tags_json = excluded.tags_json,
            profile_fingerprint = excluded.profile_fingerprint,
            last_message_at = excluded.last_message_at,
            analyzed_message_count = excluded.analyzed_message_count,
            updated_at = excluded.updated_at",
        params![
            rec.bot_id,
            serde_json::to_string(&rec.tags)?,
            rec.profile_fingerprint,
            rec.last_message_at.map(|d| d.to_rfc3339()),
            rec.analyzed_message_count as i64,
            rec.updated_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn delete_bot_quick_tags(conn: &Connection, bot_id: &str) -> Result<()> {
    conn.execute("DELETE FROM bot_quick_tags WHERE bot_id = ?1", params![bot_id])?;
    Ok(())
}

// --- Native Telegram Messaging Channel ---

pub fn get_telegram_channel_config(conn: &Connection) -> Result<TelegramChannelConfig> {
    match get_setting(conn, "telegram_channel")? {
        Some(v) => Ok(serde_json::from_value(v).unwrap_or_default()),
        None => Ok(TelegramChannelConfig::default()),
    }
}

pub fn set_telegram_channel_config(conn: &Connection, cfg: &TelegramChannelConfig) -> Result<()> {
    set_setting(conn, "telegram_channel", &serde_json::to_value(cfg)?)
}

// --- Token Usage Ledger & Spend-Guard Budget ---

pub fn get_usage_budget_config(conn: &Connection) -> Result<UsageBudgetConfig> {
    match get_setting(conn, "usage_budget_config")? {
        Some(v) => Ok(serde_json::from_value(v).unwrap_or_default()),
        None => Ok(UsageBudgetConfig::default()),
    }
}

pub fn set_usage_budget_config(conn: &Connection, cfg: &UsageBudgetConfig) -> Result<()> {
    set_setting(conn, "usage_budget_config", &serde_json::to_value(cfg)?)
}

pub fn insert_llm_usage_event(conn: &Connection, ev: &LlmUsageEvent) -> Result<()> {
    conn.execute(
        "INSERT INTO llm_usage_events (
            id, source, bot_id, thread_id, assignment_id, routine_id,
            provider_id, model, input_tokens, output_tokens,
            cached_input_tokens, cache_creation_tokens, total_tokens,
            cost_usd, estimated, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            ev.id,
            ev.source.as_str(),
            ev.bot_id,
            ev.thread_id,
            ev.assignment_id,
            ev.routine_id,
            ev.provider_id,
            ev.model,
            ev.input_tokens as i64,
            ev.output_tokens as i64,
            ev.cached_input_tokens as i64,
            ev.cache_creation_tokens as i64,
            ev.total_tokens as i64,
            ev.cost_usd,
            if ev.estimated { 1 } else { 0 },
            ev.created_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

fn map_usage_event_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<LlmUsageEvent> {
    let source_s: String = r.get(1)?;
    let created_s: String = r.get(15)?;
    Ok(LlmUsageEvent {
        id: r.get(0)?,
        source: UsageSource::from_str_lossy(&source_s),
        bot_id: r.get(2)?,
        thread_id: r.get(3)?,
        assignment_id: r.get(4)?,
        routine_id: r.get(5)?,
        provider_id: r.get(6)?,
        model: r.get(7)?,
        input_tokens: r.get::<_, i64>(8)?.max(0) as u64,
        output_tokens: r.get::<_, i64>(9)?.max(0) as u64,
        cached_input_tokens: r.get::<_, i64>(10)?.max(0) as u64,
        cache_creation_tokens: r.get::<_, i64>(11)?.max(0) as u64,
        total_tokens: r.get::<_, i64>(12)?.max(0) as u64,
        cost_usd: r.get::<_, f64>(13)?.max(0.0),
        estimated: r.get::<_, i64>(14)? != 0,
        created_at: parse_dt(&created_s),
    })
}

pub fn list_llm_usage_events_since(
    conn: &Connection,
    since_rfc3339: &str,
    limit: usize,
) -> Result<Vec<LlmUsageEvent>> {
    let mut stmt = conn.prepare(
        "SELECT id, source, bot_id, thread_id, assignment_id, routine_id,
                provider_id, model, input_tokens, output_tokens,
                cached_input_tokens, cache_creation_tokens, total_tokens,
                cost_usd, estimated, created_at
         FROM llm_usage_events
         WHERE created_at >= ?1
         ORDER BY created_at DESC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![since_rfc3339, limit as i64], map_usage_event_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn sum_usage_since(
    conn: &Connection,
    since_rfc3339: &str,
    source_filter: Option<UsageSource>,
) -> Result<UsageWindowStats> {
    let row = if let Some(src) = source_filter {
        conn.query_row(
            "SELECT
                COALESCE(SUM(input_tokens), 0),
                COALESCE(SUM(output_tokens), 0),
                COALESCE(SUM(cached_input_tokens), 0),
                COALESCE(SUM(cache_creation_tokens), 0),
                COALESCE(SUM(total_tokens), 0),
                COALESCE(SUM(cost_usd), 0.0),
                COUNT(*),
                COALESCE(SUM(CASE WHEN estimated != 0 THEN 1 ELSE 0 END), 0)
             FROM llm_usage_events
             WHERE created_at >= ?1 AND source = ?2",
            params![since_rfc3339, src.as_str()],
            |r| {
                Ok(UsageWindowStats {
                    input_tokens: r.get::<_, i64>(0)?.max(0) as u64,
                    output_tokens: r.get::<_, i64>(1)?.max(0) as u64,
                    cached_input_tokens: r.get::<_, i64>(2)?.max(0) as u64,
                    cache_creation_tokens: r.get::<_, i64>(3)?.max(0) as u64,
                    total_tokens: r.get::<_, i64>(4)?.max(0) as u64,
                    cost_usd: r.get::<_, f64>(5)?.max(0.0),
                    calls: r.get::<_, i64>(6)?.max(0) as u64,
                    estimated_calls: r.get::<_, i64>(7)?.max(0) as u64,
                })
            },
        )?
    } else {
        conn.query_row(
            "SELECT
                COALESCE(SUM(input_tokens), 0),
                COALESCE(SUM(output_tokens), 0),
                COALESCE(SUM(cached_input_tokens), 0),
                COALESCE(SUM(cache_creation_tokens), 0),
                COALESCE(SUM(total_tokens), 0),
                COALESCE(SUM(cost_usd), 0.0),
                COUNT(*),
                COALESCE(SUM(CASE WHEN estimated != 0 THEN 1 ELSE 0 END), 0)
             FROM llm_usage_events
             WHERE created_at >= ?1",
            params![since_rfc3339],
            |r| {
                Ok(UsageWindowStats {
                    input_tokens: r.get::<_, i64>(0)?.max(0) as u64,
                    output_tokens: r.get::<_, i64>(1)?.max(0) as u64,
                    cached_input_tokens: r.get::<_, i64>(2)?.max(0) as u64,
                    cache_creation_tokens: r.get::<_, i64>(3)?.max(0) as u64,
                    total_tokens: r.get::<_, i64>(4)?.max(0) as u64,
                    cost_usd: r.get::<_, f64>(5)?.max(0.0),
                    calls: r.get::<_, i64>(6)?.max(0) as u64,
                    estimated_calls: r.get::<_, i64>(7)?.max(0) as u64,
                })
            },
        )?
    };
    Ok(row)
}

pub fn prune_llm_usage_events_before(conn: &Connection, cutoff_rfc3339: &str) -> Result<usize> {
    let n = conn.execute(
        "DELETE FROM llm_usage_events WHERE created_at < ?1",
        params![cutoff_rfc3339],
    )?;
    Ok(n)
}

pub fn clear_llm_usage_events(conn: &Connection) -> Result<usize> {
    let n = conn.execute("DELETE FROM llm_usage_events", [])?;
    Ok(n)
}

/// Returns `(input_tokens, output_tokens, created_at)` from the most recent LLM call
/// in `thread_id` after `since` (if any), used to anchor the Context Gauge accurately.
pub fn latest_thread_usage_since(
    conn: &Connection,
    thread_id: &str,
    since: Option<DateTime<Utc>>,
) -> Result<Option<(u64, u64, DateTime<Utc>, bool)>> {
    let row = if let Some(after) = since {
        conn.query_row(
            "SELECT input_tokens, output_tokens, created_at, estimated
             FROM llm_usage_events
             WHERE thread_id = ?1 AND created_at > ?2
             ORDER BY created_at DESC
             LIMIT 1",
            params![thread_id, after.to_rfc3339()],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?.max(0) as u64,
                    r.get::<_, i64>(1)?.max(0) as u64,
                    parse_dt(&r.get::<_, String>(2)?),
                    r.get::<_, i64>(3)? != 0,
                ))
            },
        )
        .optional()?
    } else {
        conn.query_row(
            "SELECT input_tokens, output_tokens, created_at, estimated
             FROM llm_usage_events
             WHERE thread_id = ?1
             ORDER BY created_at DESC
             LIMIT 1",
            params![thread_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?.max(0) as u64,
                    r.get::<_, i64>(1)?.max(0) as u64,
                    parse_dt(&r.get::<_, String>(2)?),
                    r.get::<_, i64>(3)? != 0,
                ))
            },
        )
        .optional()?
    };
    Ok(row)
}
