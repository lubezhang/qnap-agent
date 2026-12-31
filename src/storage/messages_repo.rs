use crate::contracts::{MessageRecord, MessageRole};
use crate::orchestrator::cjk::{cjk_fts_query, cjk_tokenize};
use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn is_message_visible(role: MessageRole, metadata: &Value) -> i64 {
    if !matches!(role, MessageRole::Activity | MessageRole::Undo) {
        return 1;
    }
    if role == MessageRole::Activity
        && metadata.get("context_boundary").and_then(Value::as_bool) == Some(true)
    {
        return 1;
    }
    0
}

pub fn insert_message(conn: &Connection, msg: &MessageRecord) -> Result<()> {
    let visible = is_message_visible(msg.role, &msg.metadata);
    conn.execute(
        "INSERT OR REPLACE INTO messages
            (thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at, is_visible)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            msg.thread_id,
            msg.id,
            msg.role.as_str(),
            msg.bot_id,
            msg.content,
            msg.reasoning,
            serde_json::to_string(&msg.metadata)?,
            msg.pending_req_id,
            msg.created_at.to_rfc3339(),
            visible,
        ],
    )?;

    if matches!(msg.role, MessageRole::User | MessageRole::Assistant) && !msg.content.trim().is_empty() {
        let tokenized = cjk_tokenize(&msg.content);
        if !tokenized.is_empty() {
            conn.execute(
                "DELETE FROM messages_fts WHERE thread_id = ?1 AND msg_id = ?2",
                params![msg.thread_id, msg.id],
            )?;
            conn.execute(
                "INSERT INTO messages_fts (thread_id, msg_id, bot_id, cjk_text) VALUES (?1, ?2, ?3, ?4)",
                params![
                    msg.thread_id,
                    msg.id,
                    msg.bot_id.as_deref().unwrap_or(""),
                    tokenized,
                ],
            )?;
        }
    }
    Ok(())
}

pub fn clear_pending_req(conn: &Connection, req_id: &str, resolution_meta: &Value) -> Result<()> {
    let existing: Option<(String, String, String)> = conn
        .query_row(
            "SELECT thread_id, id, metadata_json FROM messages WHERE pending_req_id = ?1 LIMIT 1",
            params![req_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((thread_id, id, meta_str)) = existing {
        let mut meta: Value = serde_json::from_str(&meta_str).unwrap_or_else(|_| Value::Object(Default::default()));
        if let Some(obj) = meta.as_object_mut() {
            obj.insert("resolved".to_string(), resolution_meta.clone());
        }
        conn.execute(
            "UPDATE messages SET pending_req_id = NULL, metadata_json = ?3 WHERE thread_id = ?1 AND id = ?2",
            params![thread_id, id, serde_json::to_string(&meta)?],
        )?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct MessagePage {
    pub messages: Vec<MessageRecord>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
    pub total_count: usize,
    pub remaining_count: usize,
}

fn decode_message_cursor(raw: &str) -> Option<(String, Option<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((ts, id)) = trimmed.split_once('|') {
        let ts = ts.trim();
        let id = id.trim();
        if ts.is_empty() {
            return None;
        }
        return Some((
            ts.to_string(),
            if id.is_empty() {
                None
            } else {
                Some(id.to_string())
            },
        ));
    }
    Some((trimmed.to_string(), None))
}

pub fn list_messages(conn: &Connection, thread_id: &str, limit: usize) -> Result<Vec<MessageRecord>> {
    list_messages_since(conn, thread_id, None, limit)
}

/// Cursor-paginated history query returning messages in ascending chronological order.
/// Uses a composite `(created_at, id)` cursor from the raw DB timestamp string so
/// same-millisecond messages never duplicate or skip across pages.
pub fn list_messages_page(
    conn: &Connection,
    thread_id: &str,
    before_cursor: Option<&str>,
    limit: usize,
    visible_only: bool,
) -> Result<MessagePage> {
    let page_limit = limit.clamp(1, 500);
    let fetch_limit = (page_limit + 1) as i64;
    let vis_clause = if visible_only {
        " AND is_visible = 1"
    } else {
        ""
    };

    let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(MessageRecord, String)> {
        let meta_str: String = r.get(6)?;
        let raw_created: String = r.get(8)?;
        let rec = MessageRecord {
            thread_id: r.get(0)?,
            id: r.get(1)?,
            role: MessageRole::from_str_lossy(&r.get::<_, String>(2)?),
            bot_id: r.get(3)?,
            content: r.get(4)?,
            reasoning: r.get(5)?,
            metadata: serde_json::from_str(&meta_str).unwrap_or(Value::Null),
            pending_req_id: r.get(7)?,
            created_at: parse_dt(&raw_created),
        };
        Ok((rec, raw_created))
    };

    let parsed_cursor = before_cursor.and_then(decode_message_cursor);
    let mut desc_rows: Vec<(MessageRecord, String)> = Vec::with_capacity(page_limit + 1);
    match &parsed_cursor {
        Some((before_ts, Some(before_id))) => {
            let sql = format!(
                "SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
                 FROM messages
                 WHERE thread_id = ?1{vis_clause}
                   AND (created_at < ?2 OR (created_at = ?2 AND id < ?3))
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?4"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![thread_id, before_ts, before_id, fetch_limit], map_row)?;
            for r in rows {
                desc_rows.push(r?);
            }
        }
        Some((before_ts, None)) => {
            let sql = format!(
                "SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
                 FROM messages
                 WHERE thread_id = ?1{vis_clause}
                   AND created_at < ?2
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?3"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![thread_id, before_ts, fetch_limit], map_row)?;
            for r in rows {
                desc_rows.push(r?);
            }
        }
        None => {
            let sql = format!(
                "SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
                 FROM messages
                 WHERE thread_id = ?1{vis_clause}
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![thread_id, fetch_limit], map_row)?;
            for r in rows {
                desc_rows.push(r?);
            }
        }
    }

    let has_more = desc_rows.len() > page_limit;
    if has_more {
        desc_rows.truncate(page_limit);
    }

    // Fast-path counts using covering partial index `idx_messages_visible_page`:
    // - First page with no more rows: 0 COUNT(*) queries needed!
    // - First page with more rows: 1 COUNT(*) query gives both `total_count` and `remaining_count`!
    // - Subsequent cursor pages: covering partial index keeps COUNT(*) sub-millisecond.
    let total_sql = format!(
        "SELECT COUNT(*) FROM messages WHERE thread_id = ?1{vis_clause}"
    );
    let (total_count, next_cursor, remaining_count) = if parsed_cursor.is_none() {
        if !has_more {
            (desc_rows.len(), None, 0)
        } else {
            let total: usize = conn
                .query_row(&total_sql, params![thread_id], |r| r.get::<_, i64>(0))?
                .max(0) as usize;
            let cursor = desc_rows
                .last()
                .map(|(oldest_msg, oldest_raw_ts)| format!("{oldest_raw_ts}|{}", oldest_msg.id));
            let rem = total.saturating_sub(desc_rows.len());
            (total, cursor, rem)
        }
    } else {
        let total: usize = conn
            .query_row(&total_sql, params![thread_id], |r| r.get::<_, i64>(0))?
            .max(0) as usize;
        if has_more {
            if let Some((oldest_msg, oldest_raw_ts)) = desc_rows.last() {
                let cursor = format!("{oldest_raw_ts}|{}", oldest_msg.id);
                let rem_sql = format!(
                    "SELECT COUNT(*) FROM messages
                     WHERE thread_id = ?1{vis_clause}
                       AND (created_at < ?2 OR (created_at = ?2 AND id < ?3))"
                );
                let rem: usize = conn
                    .query_row(&rem_sql, params![thread_id, oldest_raw_ts, &oldest_msg.id], |r| {
                        r.get::<_, i64>(0)
                    })?
                    .max(0) as usize;
                (total, Some(cursor), rem)
            } else {
                (total, None, 0)
            }
        } else {
            (total, None, 0)
        }
    };

    desc_rows.reverse();
    let messages = desc_rows.into_iter().map(|(m, _)| m).collect();

    Ok(MessagePage {
        messages,
        has_more,
        next_cursor,
        total_count,
        remaining_count,
    })
}

pub fn list_messages_since(
    conn: &Connection,
    thread_id: &str,
    after: Option<DateTime<Utc>>,
    limit: usize,
) -> Result<Vec<MessageRecord>> {
    let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<MessageRecord> {
        let meta_str: String = r.get(6)?;
        Ok(MessageRecord {
            thread_id: r.get(0)?,
            id: r.get(1)?,
            role: MessageRole::from_str_lossy(&r.get::<_, String>(2)?),
            bot_id: r.get(3)?,
            content: r.get(4)?,
            reasoning: r.get(5)?,
            metadata: serde_json::from_str(&meta_str).unwrap_or(Value::Null),
            pending_req_id: r.get(7)?,
            created_at: parse_dt(&r.get::<_, String>(8)?),
        })
    };

    let mut out = Vec::new();
    if let Some(since) = after {
        let mut stmt = conn.prepare(
            "SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
             FROM (
                SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
                FROM messages
                WHERE thread_id = ?1 AND created_at > ?2
                ORDER BY created_at DESC, id DESC
                LIMIT ?3
             ) ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![thread_id, since.to_rfc3339(), limit as i64], map_row)?;
        for r in rows {
            out.push(r?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
             FROM (
                SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
                FROM messages WHERE thread_id = ?1 ORDER BY created_at DESC, id DESC LIMIT ?2
             ) ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![thread_id, limit as i64], map_row)?;
        for r in rows {
            out.push(r?);
        }
    }
    Ok(out)
}

pub fn count_thread_messages_total(conn: &Connection, thread_id: &str) -> Result<usize> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE thread_id = ?1 AND role IN ('user', 'assistant')",
        params![thread_id],
        |r| r.get(0),
    )?;
    Ok(n.max(0) as usize)
}

#[derive(Debug, Clone)]
pub struct GlobalFtsHit {
    pub thread_id: String,
    pub msg_id: String,
    pub role: MessageRole,
    pub bot_id: Option<String>,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

/// Global command-palette search over `messages_fts` (CJK Bigram FTS5) with automatic
/// substring fallback for very short or symbolic queries that FTS5 skips.
pub fn search_messages_global(
    conn: &Connection,
    query: &str,
    limit: usize,
) -> Result<Vec<GlobalFtsHit>> {
    let trimmed = query.trim();
    if trimmed.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let mut hits = Vec::new();
    let fts_q = cjk_fts_query(trimmed);
    if !fts_q.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT m.thread_id, m.id, m.role, m.bot_id, m.content, m.created_at
             FROM messages_fts f
             JOIN messages m ON m.thread_id = f.thread_id AND m.id = f.msg_id
             WHERE messages_fts MATCH ?1
             ORDER BY bm25(messages_fts), m.created_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![fts_q, limit as i64], |r| {
            Ok(GlobalFtsHit {
                thread_id: r.get(0)?,
                msg_id: r.get(1)?,
                role: MessageRole::from_str_lossy(&r.get::<_, String>(2)?),
                bot_id: r.get(3)?,
                content: r.get(4)?,
                created_at: parse_dt(&r.get::<_, String>(5)?),
            })
        })?;
        for r in rows {
            hits.push(r?);
        }
    }

    if hits.is_empty() {
        let like_pat = format!("%{}%", trimmed.replace('%', "\\%").replace('_', "\\_"));
        let mut stmt = conn.prepare(
            "SELECT thread_id, id, role, bot_id, content, created_at
             FROM messages
             WHERE role IN ('user', 'assistant')
               AND content LIKE ?1 ESCAPE '\\'
             ORDER BY created_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![like_pat, limit as i64], |r| {
            Ok(GlobalFtsHit {
                thread_id: r.get(0)?,
                msg_id: r.get(1)?,
                role: MessageRole::from_str_lossy(&r.get::<_, String>(2)?),
                bot_id: r.get(3)?,
                content: r.get(4)?,
                created_at: parse_dt(&r.get::<_, String>(5)?),
            })
        })?;
        for r in rows {
            hits.push(r?);
        }
    }
    Ok(hits)
}

pub fn delete_thread_messages(conn: &Connection, thread_id: &str) -> Result<()> {
    conn.execute("DELETE FROM messages WHERE thread_id = ?1", params![thread_id])?;
    conn.execute("DELETE FROM messages_fts WHERE thread_id = ?1", params![thread_id])?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct FtsHit {
    pub thread_id: String,
    pub msg_id: String,
    pub bot_id: Option<String>,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

/// Full-text search over `messages_fts` using CJK Bigram tokenization with optional
/// bot filter and time bounds (`since` / `until`).
pub fn search_messages_fts(
    conn: &Connection,
    query: &str,
    allowed_bot_ids: &[String],
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    limit: usize,
) -> Result<Vec<FtsHit>> {
    let fts_q = cjk_fts_query(query);
    if fts_q.is_empty() {
        return Ok(Vec::new());
    }

    let mut stmt = conn.prepare(
        "SELECT m.thread_id, m.id, m.bot_id, m.content, m.created_at
         FROM messages_fts f
         JOIN messages m ON m.thread_id = f.thread_id AND m.id = f.msg_id
         WHERE messages_fts MATCH ?1
         ORDER BY bm25(messages_fts), m.created_at DESC
         LIMIT ?2",
    )?;
    let overfetch = (limit * 6).max(24) as i64;
    let rows = stmt.query_map(params![fts_q, overfetch], |r| {
        Ok(FtsHit {
            thread_id: r.get(0)?,
            msg_id: r.get(1)?,
            bot_id: r.get(2)?,
            content: r.get(3)?,
            created_at: parse_dt(&r.get::<_, String>(4)?),
        })
    })?;

    let mut hits = Vec::new();
    for r in rows {
        let hit = r?;
        if let Some(s) = since
            && hit.created_at < s
        {
            continue;
        }
        if let Some(u) = until
            && hit.created_at > u
        {
            continue;
        }
        if !allowed_bot_ids.is_empty() {
            if let Some(ref bid) = hit.bot_id {
                if !allowed_bot_ids.iter().any(|a| a == bid) {
                    continue;
                }
            }
        }
        hits.push(hit);
        if hits.len() >= limit {
            break;
        }
    }
    Ok(hits)
}

pub fn recent_bot_assistant_messages(
    conn: &Connection,
    bot_id: &str,
    exclude_thread_id: &str,
    since: DateTime<Utc>,
    limit: usize,
) -> Result<Vec<MessageRecord>> {
    let mut stmt = conn.prepare(
        "SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
         FROM messages
         WHERE bot_id = ?1 AND role = 'assistant' AND thread_id != ?2 AND created_at >= ?3
         ORDER BY created_at DESC LIMIT ?4",
    )?;
    let rows = stmt.query_map(
        params![bot_id, exclude_thread_id, since.to_rfc3339(), limit as i64],
        |r| {
            let meta_str: String = r.get(6)?;
            Ok(MessageRecord {
                thread_id: r.get(0)?,
                id: r.get(1)?,
                role: MessageRole::from_str_lossy(&r.get::<_, String>(2)?),
                bot_id: r.get(3)?,
                content: r.get(4)?,
                reasoning: r.get(5)?,
                metadata: serde_json::from_str(&meta_str).unwrap_or(Value::Null),
                pending_req_id: r.get(7)?,
                created_at: parse_dt(&r.get::<_, String>(8)?),
            })
        },
    )?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct UserPromptSample {
    pub content: String,
    pub created_at: DateTime<Utc>,
}

/// Lists recent human-authored user messages across the given direct thread IDs,
/// excluding automated routine triggers (`metadata.routine_id`).
pub fn list_recent_user_messages_for_threads(
    conn: &Connection,
    thread_ids: &[String],
    since: DateTime<Utc>,
    limit: usize,
) -> Result<Vec<UserPromptSample>> {
    if thread_ids.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let placeholders = (0..thread_ids.len())
        .map(|i| format!("?{}", i + 1))
        .collect::<Vec<_>>()
        .join(", ");
    let since_idx = thread_ids.len() + 1;
    let limit_idx = thread_ids.len() + 2;
    let sql = format!(
        "SELECT content, metadata_json, created_at
         FROM messages
         WHERE role = 'user'
           AND thread_id IN ({placeholders})
           AND created_at >= ?{since_idx}
           AND TRIM(content) != ''
         ORDER BY created_at DESC
         LIMIT ?{limit_idx}"
    );
    let mut dyn_params: Vec<rusqlite::types::Value> = thread_ids
        .iter()
        .map(|t| rusqlite::types::Value::Text(t.clone()))
        .collect();
    dyn_params.push(rusqlite::types::Value::Text(since.to_rfc3339()));
    dyn_params.push(rusqlite::types::Value::Integer(limit as i64));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(dyn_params), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (content, meta_str, created_s) = r?;
        let is_routine = serde_json::from_str::<Value>(&meta_str)
            .ok()
            .and_then(|v| v.get("routine_id").and_then(|id| id.as_str()).map(|s| !s.is_empty()))
            .unwrap_or(false);
        if is_routine {
            continue;
        }
        out.push(UserPromptSample {
            content,
            created_at: parse_dt(&created_s),
        });
    }
    Ok(out)
}

// --- Command Receipts (sendId idempotency) ---

pub fn get_command_receipt(conn: &Connection, send_id: &str) -> Result<Option<Value>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT response_json FROM command_receipts WHERE send_id = ?1",
            params![send_id],
            |r| r.get(0),
        )
        .optional()?;
    match raw {
        Some(s) => Ok(Some(serde_json::from_str(&s)?)),
        None => Ok(None),
    }
}

pub fn insert_command_receipt(conn: &Connection, send_id: &str, thread_id: &str, resp: &Value) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO command_receipts (send_id, thread_id, response_json, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            send_id,
            thread_id,
            serde_json::to_string(resp)?,
            Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

// --- Scoped message FTS search (strict thread isolation) ---

/// Searches `messages_fts` strictly limited to an explicit set of thread IDs.
/// Unlike `search_messages_fts`, user messages (`bot_id IS NULL`) from unrelated threads
/// can never leak across bot or room privacy boundaries.
pub fn search_messages_fts_in_threads(
    conn: &Connection,
    query: &str,
    allowed_thread_ids: &[String],
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    limit: usize,
) -> Result<Vec<FtsHit>> {
    if allowed_thread_ids.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let fts_q = cjk_fts_query(query);
    if fts_q.is_empty() {
        return Ok(Vec::new());
    }

    let allowed_set: std::collections::HashSet<&str> =
        allowed_thread_ids.iter().map(|s| s.as_str()).collect();
    let overfetch = (limit * 10).max(40) as i64;
    let mut stmt = conn.prepare(
        "SELECT m.thread_id, m.id, m.bot_id, m.content, m.created_at
         FROM messages_fts f
         JOIN messages m ON m.thread_id = f.thread_id AND m.id = f.msg_id
         WHERE messages_fts MATCH ?1
         ORDER BY bm25(messages_fts), m.created_at DESC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![fts_q, overfetch], |r| {
        Ok(FtsHit {
            thread_id: r.get(0)?,
            msg_id: r.get(1)?,
            bot_id: r.get(2)?,
            content: r.get(3)?,
            created_at: parse_dt(&r.get::<_, String>(4)?),
        })
    })?;

    let mut hits = Vec::new();
    for r in rows {
        let hit = r?;
        if !allowed_set.contains(hit.thread_id.as_str()) {
            continue;
        }
        if let Some(s) = since
            && hit.created_at < s
        {
            continue;
        }
        if let Some(u) = until
            && hit.created_at > u
        {
            continue;
        }
        hits.push(hit);
        if hits.len() >= limit {
            break;
        }
    }
    Ok(hits)
}

// --- Derived Memory FTS5 Index (Markdown is single source of truth) ---

#[derive(Debug, Clone)]
pub struct MemoryIndexMeta {
    pub path: String,
    pub mtime_ms: i64,
    pub bytes: i64,
}

#[derive(Debug, Clone)]
pub struct MemoryFtsHit {
    pub bot_id: String,
    pub path: String,
    pub content: String,
    pub rank: f64,
}

pub fn list_bot_memory_index_metas(
    conn: &Connection,
    bot_id: &str,
) -> Result<std::collections::HashMap<String, MemoryIndexMeta>> {
    let mut stmt = conn.prepare(
        "SELECT path, mtime_ms, bytes FROM memory_files WHERE bot_id = ?1",
    )?;
    let rows = stmt.query_map(params![bot_id], |r| {
        Ok(MemoryIndexMeta {
            path: r.get(0)?,
            mtime_ms: r.get(1)?,
            bytes: r.get(2)?,
        })
    })?;
    let mut map = std::collections::HashMap::new();
    for r in rows {
        let m = r?;
        map.insert(m.path.clone(), m);
    }
    Ok(map)
}

pub fn upsert_memory_file_index(
    conn: &Connection,
    bot_id: &str,
    path: &str,
    content: &str,
    mtime_ms: i64,
    bytes: i64,
) -> Result<()> {
    let cjk = cjk_tokenize(content);
    conn.execute(
        "INSERT INTO memory_files (bot_id, path, content, mtime_ms, bytes)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(bot_id, path) DO UPDATE SET
            content = excluded.content,
            mtime_ms = excluded.mtime_ms,
            bytes = excluded.bytes",
        params![bot_id, path, content, mtime_ms, bytes],
    )?;
    conn.execute(
        "DELETE FROM memory_fts WHERE bot_id = ?1 AND path = ?2",
        params![bot_id, path],
    )?;
    if !cjk.is_empty() {
        conn.execute(
            "INSERT INTO memory_fts (bot_id, path, cjk_text) VALUES (?1, ?2, ?3)",
            params![bot_id, path, cjk],
        )?;
    }
    Ok(())
}

pub fn delete_memory_file_index(conn: &Connection, bot_id: &str, path: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM memory_files WHERE bot_id = ?1 AND path = ?2",
        params![bot_id, path],
    )?;
    conn.execute(
        "DELETE FROM memory_fts WHERE bot_id = ?1 AND path = ?2",
        params![bot_id, path],
    )?;
    Ok(())
}

pub fn delete_bot_memory_index(conn: &Connection, bot_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM memory_files WHERE bot_id = ?1",
        params![bot_id],
    )?;
    conn.execute(
        "DELETE FROM memory_fts WHERE bot_id = ?1",
        params![bot_id],
    )?;
    Ok(())
}

/// Searches derived `memory_fts` entries for a bot using BM25 ranking.
/// Excludes `MEMORY.md` (already loaded in prompt) and `memory/threads/` (scoped per conversation).
pub fn search_memory_fts(
    conn: &Connection,
    bot_id: &str,
    query: &str,
    include_archive: bool,
    limit: usize,
) -> Result<Vec<MemoryFtsHit>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let fts_q = cjk_fts_query(query);
    if fts_q.is_empty() {
        return Ok(Vec::new());
    }
    let overfetch = (limit * 6).max(20) as i64;
    let mut stmt = conn.prepare(
        "SELECT f.bot_id, f.path, m.content, bm25(memory_fts) AS rank
         FROM memory_fts f
         JOIN memory_files m ON m.bot_id = f.bot_id AND m.path = f.path
         WHERE memory_fts MATCH ?1 AND f.bot_id = ?2
         ORDER BY rank ASC
         LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![fts_q, bot_id, overfetch], |r| {
        Ok(MemoryFtsHit {
            bot_id: r.get(0)?,
            path: r.get(1)?,
            content: r.get(2)?,
            rank: r.get(3)?,
        })
    })?;

    let mut out = Vec::new();
    for r in rows {
        let hit = r?;
        if hit.path == "MEMORY.md"
            || hit.path == "SOUL.md"
            || hit.path.starts_with("memory/threads/")
            || hit.path.starts_with("memory/log/")
        {
            continue;
        }
        if !include_archive && hit.path == "memory/archive.md" {
            continue;
        }
        out.push(hit);
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// Searches strictly inside `memory/archive.md` via derived `memory_fts` so archive recall
/// is never starved by higher-ranking topic files.
pub fn search_memory_archive_fts(
    conn: &Connection,
    bot_id: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<MemoryFtsHit>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let fts_q = cjk_fts_query(query);
    if fts_q.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT f.bot_id, f.path, m.content, bm25(memory_fts) AS rank
         FROM memory_fts f
         JOIN memory_files m ON m.bot_id = f.bot_id AND m.path = f.path
         WHERE memory_fts MATCH ?1 AND f.bot_id = ?2 AND f.path = 'memory/archive.md'
         ORDER BY rank ASC
         LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![fts_q, bot_id, limit as i64], |r| {
        Ok(MemoryFtsHit {
            bot_id: r.get(0)?,
            path: r.get(1)?,
            content: r.get(2)?,
            rank: r.get(3)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Collects all upload IDs currently referenced by persisted message attachments so background GC
/// only removes unreferenced orphan files under `${DATA_DIR}/uploads/`.
pub fn list_referenced_upload_ids(conn: &Connection) -> Result<std::collections::HashSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT metadata_json FROM messages WHERE metadata_json LIKE '%/api/uploads/%'",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut ids = std::collections::HashSet::new();
    for row in rows {
        let raw = row?;
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(arr) = val.get("attachments").and_then(|v| v.as_array())
        {
            for att in arr {
                if let Some(id) = att.get("id").and_then(|v| v.as_str())
                    && !id.is_empty()
                {
                    ids.insert(id.to_string());
                }
                if let Some(url) = att.get("url").and_then(|v| v.as_str())
                    && let Some(tail) = url.strip_prefix("/api/uploads/")
                {
                    let clean = tail.split('?').next().unwrap_or(tail);
                    if !clean.is_empty() {
                        ids.insert(clean.to_string());
                    }
                }
            }
        }
    }
    Ok(ids)
}
