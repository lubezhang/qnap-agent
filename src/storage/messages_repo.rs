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

pub fn insert_message(conn: &Connection, msg: &MessageRecord) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO messages
            (thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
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

pub fn list_messages(conn: &Connection, thread_id: &str, limit: usize) -> Result<Vec<MessageRecord>> {
    let mut stmt = conn.prepare(
        "SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
         FROM (
            SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
            FROM messages WHERE thread_id = ?1 ORDER BY created_at DESC, id DESC LIMIT ?2
         ) ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![thread_id, limit as i64], |r| {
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
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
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
