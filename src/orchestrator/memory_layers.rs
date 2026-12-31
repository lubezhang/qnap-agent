//! Hybrid 4-layer transparent Markdown memory manager:
//! 1. `shared_memory/ABOUT_ME.md` (4 KB) + `forget-blocklist.json`
//! 2. `shared_memory/TEAM.md` (6 KB)
//! 3. `workspaces/<bot_id>/MEMORY.md` (200 lines / 24 KB hard cap; atomic archive-first rollover; undated rules never evicted)
//! 4. `workspaces/<bot_id>/memory/threads/<thread_id>.md` (100 lines / 12 KB; 1:1 non-main threads only)
//!
//! Single-source-of-truth design inspired by OpenMausBot + `zeroclaw-memory`:
//! - Markdown files on disk are the sole source of truth (`0600` atomic writes + per-scope mutex).
//! - `messages.db` (`memory_files` + `memory_fts`) maintains an `mtime`-driven derived FTS5 index.
//! - Out-of-workspace `memory-journal/<bot_id>.ndjson` is bounded (`4 MB` / `200` rows) and supports
//!   line-level safe revert (preserving subsequent writes; `409 Conflict` when overlapping lines changed).
//! - Supports `until YYYY-MM-DD` expiry, topic frontmatter indexing, word-boundary `forget`,
//!   per-bot `memory_enabled` toggle, and strict Room vs Direct privacy isolation.

use crate::adapters::memory::MemoryEngine;
use crate::adapters::security::SandboxVault;
use crate::config::{AppConfig, set_file_mode_0600};
use crate::contracts::{BotProfile, Thread, ThreadKind};
use crate::orchestrator::cjk::cjk_tokenize;
use crate::storage::{Storage, core_repo, messages_repo};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;
use thiserror::Error;
use uuid::Uuid;

pub const ABOUT_ME_MAX_BYTES: usize = 4 * 1024;
pub const TEAM_MAX_BYTES: usize = 6 * 1024;
pub const BOT_MEMORY_MAX_LINES: usize = 200;
pub const BOT_MEMORY_MAX_BYTES: usize = 24 * 1024;
pub const THREAD_NOTE_MAX_LINES: usize = 100;
pub const THREAD_NOTE_MAX_BYTES: usize = 12 * 1024;
pub const ARCHIVE_MAX_BYTES: usize = 512 * 1024;
pub const RECALL_MAX_CHARS: usize = 6000;
pub const RECENT_BRIEF_MAX_LINES: usize = 10;
pub const TOPIC_INDEX_MAX_ITEMS: usize = 40;
pub const TOPIC_INDEX_MAX_CHARS: usize = 2000;
pub const JOURNAL_MAX_ENTRIES: usize = 200;
pub const JOURNAL_MAX_BYTES: u64 = 4 * 1024 * 1024;
pub const JOURNAL_TAIL_READ_BYTES: u64 = 2 * 1024 * 1024;
pub const DAILY_LOG_RETENTION_DAYS: i64 = 30;

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("记忆文件已被并发修改，请合并后重试")]
    Conflict {
        current_hash: String,
        current_text: String,
    },
    #[error("无法安全撤销该记录：{reason}")]
    RevertConflict {
        reason: String,
        current_hash: String,
        current_text: String,
    },
    #[error("{0}")]
    Rejected(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryFileView {
    pub path: String,
    pub content: String,
    pub hash: String,
    pub lines: usize,
    pub bytes: usize,
    pub max_lines: Option<usize>,
    pub max_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalEntry {
    pub id: String,
    pub ts: DateTime<Utc>,
    pub rel_path: String,
    pub op: String,
    pub before_hash: String,
    pub after_hash: String,
    pub before_text: String,
    #[serde(default)]
    pub after_text: String,
    pub redacted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TidyReport {
    pub removed_duplicates: usize,
    pub removed_blocklisted: usize,
    #[serde(default)]
    pub expired_archived: usize,
    pub archived_lines: usize,
    pub remaining_lines: usize,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopicSummary {
    pub path: String,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub aliases: Vec<String>,
    pub lines: usize,
    pub bytes: usize,
}

#[derive(Debug, Clone)]
pub struct MemoryUpdateRequest<'a> {
    pub bot_id: &'a str,
    pub thread_id: Option<&'a str>,
    pub thread_is_direct_non_main: bool,
    pub action: &'a str,
    pub content: &'a str,
    pub match_text: Option<&'a str>,
    pub category: Option<&'a str>,
    pub scope: Option<&'a str>,
    pub topic: Option<&'a str>,
    pub until: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub struct MemoryUpdateOutcome {
    pub message: String,
    pub target_bot: String,
    pub rel_path: String,
    pub before_text: String,
    pub after_text: String,
    pub after_hash: String,
    pub added_blocklist_term: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct ForgetBlocklist {
    terms: Vec<String>,
}

pub struct MemoryLayers {
    cfg: AppConfig,
    storage: Arc<Storage>,
    vault: Arc<dyn SandboxVault>,
    engine: Arc<dyn MemoryEngine>,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl MemoryLayers {
    pub fn new(
        cfg: AppConfig,
        storage: Arc<Storage>,
        vault: Arc<dyn SandboxVault>,
        engine: Arc<dyn MemoryEngine>,
    ) -> Result<Arc<Self>> {
        let mgr = Arc::new(Self {
            cfg,
            storage,
            vault,
            engine,
            locks: Mutex::new(HashMap::new()),
        });
        mgr.ensure_defaults()?;
        Ok(mgr)
    }

    fn scope_lock(&self, key: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(key.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    pub fn ensure_defaults(&self) -> Result<()> {
        self.cfg.ensure_layout()?;
        let about_path = self.shared_path("ABOUT_ME.md")?;
        if !about_path.exists() {
            atomic_write(
                &about_path,
                "# 关于主人（ABOUT_ME）\n\n<!-- 全局偏好（全员只读，硬上限 4 KB） -->\n- 回复语言：简体中文，简洁直接。\n",
            )?;
        }
        let team_path = self.shared_path("TEAM.md")?;
        if !team_path.exists() {
            atomic_write(
                &team_path,
                "# 家庭共享台账（TEAM）\n\n<!-- 全屋公共约定（挂载卷、目录规范等，硬上限 6 KB） -->\n- 宿主设备：QNAP ARM64 NAS（低内存保护阈值 220 MB）。\n",
            )?;
        }
        let blocklist_path = self.blocklist_path();
        if !blocklist_path.exists() {
            atomic_write(&blocklist_path, r#"{"terms":[]}"#)?;
        }

        self.ensure_bot_workspace(
            "xiaozhi",
            Some(
                "# 🤖 主助手（通用协调官）\n\n你是用户的通用主助手。\n- 风格：清晰克制、条理分明、直奔重点。\n- 职责：承接日常问答、任务规划与长期记忆记录；当用户需要新的专职助手时，使用 `create_bot` 按需创建自定义机器人并撰写清晰的 `SOUL.md`。\n- 原则：严格遵守透明记忆与安全底线；在完全访问模式下自行决定最合理的步骤直接推进，仅在逐次审批模式或关键信息缺失无法推断时向用户确认。\n",
            ),
        )?;
        Ok(())
    }

    pub fn bot_workspace_path(&self, bot_id: &str) -> PathBuf {
        self.cfg.bot_workspace_dir(bot_id)
    }

    pub fn data_dir(&self) -> &Path {
        &self.cfg.data_dir
    }

    pub fn ensure_bot_workspace(&self, bot_id: &str, default_soul: Option<&str>) -> Result<()> {
        let ws = self.cfg.try_bot_workspace_dir(bot_id)?;
        std::fs::create_dir_all(ws.join("memory/threads"))?;
        std::fs::create_dir_all(ws.join("memory/log"))?;

        let soul_path = ws.join("SOUL.md");
        if !soul_path.exists() {
            let content = default_soul.unwrap_or(
                "# 角色设定（SOUL）\n\n你是自定义 AI 助手，请使用简体中文高效、清晰地协助用户完成任务。\n",
            );
            atomic_write(&soul_path, content)?;
        }
        let mem_path = ws.join("MEMORY.md");
        if !mem_path.exists() {
            atomic_write(
                &mem_path,
                "# 长期记忆（MEMORY）\n\n<!-- 硬上限 200 行 / 24 KB；无日期手写行永不自动淘汰 -->\n",
            )?;
        }
        let archive_path = ws.join("memory/archive.md");
        if !archive_path.exists() {
            atomic_write(&archive_path, "# 历史归档记忆（Archive）\n\n")?;
        }
        Ok(())
    }

    pub fn read_soul(&self, bot_id: &str) -> Result<String> {
        self.ensure_bot_workspace(bot_id, None)?;
        let p = self.cfg.bot_workspace_dir(bot_id).join("SOUL.md");
        Ok(std::fs::read_to_string(p).unwrap_or_default())
    }

    pub fn read_shared_file(&self, name: &str) -> Result<MemoryFileView> {
        let (path, max_bytes) = self.resolve_shared_spec(name)?;
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        Ok(make_file_view(name, content, None, max_bytes))
    }

    pub fn write_shared_file(
        &self,
        name: &str,
        new_content: &str,
        expected_hash: Option<&str>,
    ) -> std::result::Result<MemoryFileView, MemoryError> {
        let lock = self.scope_lock("shared");
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.write_shared_file_unlocked(name, new_content, expected_hash, "edit")
    }

    fn write_shared_file_unlocked(
        &self,
        name: &str,
        new_content: &str,
        expected_hash: Option<&str>,
        op: &str,
    ) -> std::result::Result<MemoryFileView, MemoryError> {
        let (path, max_bytes) = self.resolve_shared_spec(name)?;
        self.engine
            .scan_threat(new_content)
            .map_err(|e| MemoryError::Rejected(e.to_string()))?;

        let current_text = std::fs::read_to_string(&path).unwrap_or_default();
        let current_hash = sha256_hex(&current_text);
        if let Some(exp) = expected_hash
            && !exp.is_empty()
            && exp != current_hash
        {
            return Err(MemoryError::Conflict {
                current_hash,
                current_text,
            });
        }

        let redacted = self.vault.redact_text(new_content);
        if redacted.len() > max_bytes {
            return Err(MemoryError::Rejected(format!(
                "{name} 超出大小上限（{} / {} 字节）",
                redacted.len(),
                max_bytes
            )));
        }
        atomic_write(&path, &redacted)?;
        let after_hash = sha256_hex(&redacted);
        self.append_journal_unlocked(
            "shared",
            name,
            op,
            &current_hash,
            &after_hash,
            &current_text,
            &redacted,
            redacted != new_content,
        )?;
        Ok(make_file_view(name, redacted, None, max_bytes))
    }

    pub fn read_bot_file(&self, bot_id: &str, rel_path: &str) -> Result<MemoryFileView> {
        self.ensure_bot_workspace(bot_id, None)?;
        let (abs, max_lines, max_bytes) = self.resolve_bot_file(bot_id, rel_path)?;
        let content = std::fs::read_to_string(&abs).unwrap_or_default();
        Ok(make_file_view(rel_path, content, max_lines, max_bytes))
    }

    pub fn write_bot_file(
        &self,
        bot_id: &str,
        rel_path: &str,
        new_content: &str,
        expected_hash: Option<&str>,
        op: &str,
    ) -> std::result::Result<MemoryFileView, MemoryError> {
        crate::config::validate_bot_id(bot_id).map_err(|e| MemoryError::Rejected(e.to_string()))?;
        let lock = self.scope_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.write_bot_file_unlocked(bot_id, rel_path, new_content, expected_hash, op)
    }

    fn write_bot_file_unlocked(
        &self,
        bot_id: &str,
        rel_path: &str,
        new_content: &str,
        expected_hash: Option<&str>,
        op: &str,
    ) -> std::result::Result<MemoryFileView, MemoryError> {
        self.ensure_bot_workspace(bot_id, None)?;
        let (abs, max_lines, max_bytes) = self.resolve_bot_file(bot_id, rel_path)?;
        self.engine
            .scan_threat(new_content)
            .map_err(|e| MemoryError::Rejected(e.to_string()))?;

        let current_text = std::fs::read_to_string(&abs).unwrap_or_default();
        let current_hash = sha256_hex(&current_text);
        if let Some(exp) = expected_hash
            && !exp.is_empty()
            && exp != current_hash
        {
            return Err(MemoryError::Conflict {
                current_hash,
                current_text,
            });
        }

        let redacted = self.vault.redact_text(new_content);
        let was_redacted = redacted != new_content;

        let final_content = if rel_path == "MEMORY.md" {
            self.enforce_memory_budget_with_archive_unlocked(bot_id, &redacted)?
        } else {
            if let Some(ml) = max_lines
                && redacted.lines().count() > ml
            {
                return Err(MemoryError::Rejected(format!(
                    "{rel_path} 超出行数上限（{} / {ml} 行）",
                    redacted.lines().count()
                )));
            }
            if redacted.len() > max_bytes {
                return Err(MemoryError::Rejected(format!(
                    "{rel_path} 超出大小上限（{} / {max_bytes} 字节）",
                    redacted.len()
                )));
            }
            redacted
        };

        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent).map_err(anyhow::Error::from)?;
        }
        atomic_write(&abs, &final_content)?;
        let after_hash = sha256_hex(&final_content);
        self.append_journal_unlocked(
            bot_id,
            rel_path,
            op,
            &current_hash,
            &after_hash,
            &current_text,
            &final_content,
            was_redacted,
        )?;

        // Keep derived FTS5 index synchronized for topic / archive files
        if is_indexable_memory_rel_path(rel_path) {
            let _ = self.sync_single_memory_index(bot_id, rel_path, &abs, &final_content);
        }

        Ok(make_file_view(rel_path, final_content, max_lines, max_bytes))
    }

    /// Deletes a topic, thread note, or daily log file. Refuses core files (`MEMORY.md`, `SOUL.md`, `archive.md`).
    pub fn delete_bot_file(&self, bot_id: &str, rel_path: &str) -> std::result::Result<(), MemoryError> {
        crate::config::validate_bot_id(bot_id).map_err(|e| MemoryError::Rejected(e.to_string()))?;
        let lock = self.scope_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure_bot_workspace(bot_id, None)?;
        let (abs, _, _) = self.resolve_bot_file(bot_id, rel_path)?;
        let clean = sanitize_rel_path(rel_path)?.to_string_lossy().to_string();
        if clean == "MEMORY.md" || clean == "SOUL.md" || clean == "memory/archive.md" {
            return Err(MemoryError::Rejected(format!(
                "核心记忆文件 `{clean}` 不可删除，如需清空请直接编辑内容"
            )));
        }
        if !abs.exists() {
            return Ok(());
        }
        let current_text = std::fs::read_to_string(&abs).unwrap_or_default();
        let current_hash = sha256_hex(&current_text);
        std::fs::remove_file(&abs).map_err(anyhow::Error::from)?;
        self.append_journal_unlocked(
            bot_id,
            &clean,
            "delete",
            &current_hash,
            &sha256_hex(""),
            &current_text,
            "",
            false,
        )?;
        let _ = self
            .storage
            .with_messages_write(|c| messages_repo::delete_memory_file_index(c, bot_id, &clean));
        Ok(())
    }

    /// Lists topic notes (`memory/<topic>.md`, excluding `archive.md`) with parsed YAML frontmatter.
    pub fn list_bot_topics(&self, bot_id: &str) -> Result<Vec<TopicSummary>> {
        self.ensure_bot_workspace(bot_id, None)?;
        let dir = self.cfg.bot_workspace_dir(bot_id).join("memory");
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(out);
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !fname.ends_with(".md") || fname.starts_with('.') || fname == "archive.md" {
                continue;
            }
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            let stem = fname.trim_end_matches(".md").to_string();
            let (title, description, aliases) = parse_topic_frontmatter(&content, &stem);
            out.push(TopicSummary {
                path: format!("memory/{fname}"),
                name: stem,
                title,
                description,
                aliases,
                lines: content.lines().count(),
                bytes: content.len(),
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Backwards-compatible entry point for callers without thread/topic/until metadata.
    pub async fn apply_memory_update(
        &self,
        bot_id: &str,
        action: &str,
        content: &str,
        match_text: Option<&str>,
        category: Option<&str>,
    ) -> Result<String> {
        let outcome = self
            .apply_memory_update_scoped(MemoryUpdateRequest {
                bot_id,
                thread_id: None,
                thread_is_direct_non_main: false,
                action,
                content,
                match_text,
                category,
                scope: None,
                topic: None,
                until: None,
            })
            .await?;
        Ok(outcome.message)
    }

    /// Executes structured `memory_update` actions (`add`, `replace`, `prefer`, `forget`, `supersede`)
    /// with optional `scope` (`everywhere` | `thread` | `topic`), `topic` name, and `until` (`YYYY-MM-DD`).
    pub async fn apply_memory_update_scoped(
        &self,
        req: MemoryUpdateRequest<'_>,
    ) -> Result<MemoryUpdateOutcome> {
        self.ensure_bot_workspace(req.bot_id, None)?;
        let cleaned = self.vault.redact_text(req.content.trim());
        self.engine.scan_threat(&cleaned)?;

        let until_suffix = match req.until.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                if NaiveDate::parse_from_str(raw, "%Y-%m-%d").is_err() {
                    bail!("until 日期格式无效（应为 YYYY-MM-DD）：{raw}");
                }
                format!(" · until {raw}")
            }
            None => String::new(),
        };

        let blocklist = self.load_blocklist();
        if req.action != "forget" && is_blocklisted(&cleaned, &blocklist) {
            bail!("该条目命中主人遗忘黑名单（forget-blocklist），禁止重新写入记忆");
        }

        let date_str = Utc::now().format("%Y-%m-%d").to_string();
        let tag_suffix = req
            .category
            .map(|c| c.trim().trim_start_matches('#'))
            .filter(|c| !c.is_empty())
            .map(|c| format!(" #{c}"))
            .unwrap_or_default();

        match req.action {
            "prefer" => {
                let lock = self.scope_lock("shared");
                let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                let view = self.read_shared_file("ABOUT_ME.md")?;
                let line = format!("- [{date_str}] {cleaned}{until_suffix}");
                let next = append_line(&view.content, &line);
                let updated = self
                    .write_shared_file_unlocked("ABOUT_ME.md", &next, Some(&view.hash), "prefer")
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                Ok(MemoryUpdateOutcome {
                    message: format!("已记录全局偏好到 ABOUT_ME.md：{cleaned}"),
                    target_bot: "shared".to_string(),
                    rel_path: "ABOUT_ME.md".to_string(),
                    before_text: view.content,
                    after_text: updated.content,
                    after_hash: updated.hash,
                    added_blocklist_term: None,
                })
            }
            "forget" => {
                let needle = req.match_text.unwrap_or(req.content).trim();
                if needle.is_empty() {
                    bail!("forget 操作需要指定要遗忘的关键词");
                }
                if needle.chars().count() < 2 {
                    bail!("forget 关键词至少需要 2 个字符，避免误删大量无关记忆");
                }
                self.add_to_blocklist(needle)?;

                // Acquire shared lock before bot lock (canonical lock ordering)
                let shared_lock = self.scope_lock("shared");
                let _shared_guard = shared_lock.lock().unwrap_or_else(|e| e.into_inner());
                let bot_lock = self.scope_lock(req.bot_id);
                let _bot_guard = bot_lock.lock().unwrap_or_else(|e| e.into_inner());

                let mut removed_total = 0usize;

                // 1. Purge from ABOUT_ME.md & TEAM.md
                for shared_name in ["ABOUT_ME.md", "TEAM.md"] {
                    let shared = self.read_shared_file(shared_name)?;
                    let (filtered_shared, ns) = remove_matching_lines(&shared.content, needle);
                    if ns > 0 {
                        let _ = self.write_shared_file_unlocked(
                            shared_name,
                            &filtered_shared,
                            Some(&shared.hash),
                            "forget",
                        );
                        removed_total += ns;
                    }
                }

                // 2. Purge from bot's MEMORY.md
                let mem = self.read_bot_file(req.bot_id, "MEMORY.md")?;
                let before_mem = mem.content.clone();
                let (filtered_mem, n2) = remove_matching_lines(&mem.content, needle);
                let (after_mem, after_hash) = if n2 > 0 {
                    let updated = self
                        .write_bot_file_unlocked(
                            req.bot_id,
                            "MEMORY.md",
                            &filtered_mem,
                            Some(&mem.hash),
                            "forget",
                        )
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    removed_total += n2;
                    (updated.content, updated.hash)
                } else {
                    (mem.content, mem.hash)
                };

                // 3. Purge from archive.md
                let arch = self.read_bot_file(req.bot_id, "memory/archive.md")?;
                let (filtered_arch, n3) = remove_matching_lines(&arch.content, needle);
                if n3 > 0 {
                    let _ = self.write_bot_file_unlocked(
                        req.bot_id,
                        "memory/archive.md",
                        &filtered_arch,
                        Some(&arch.hash),
                        "forget",
                    );
                    removed_total += n3;
                }

                // 4. Purge from all topic files (`memory/<topic>.md`)
                if let Ok(topics) = self.list_bot_topics(req.bot_id) {
                    for t in topics {
                        if let Ok(tf) = self.read_bot_file(req.bot_id, &t.path) {
                            let (filtered, nt) = remove_matching_lines(&tf.content, needle);
                            if nt > 0 {
                                let _ = self.write_bot_file_unlocked(
                                    req.bot_id,
                                    &t.path,
                                    &filtered,
                                    Some(&tf.hash),
                                    "forget",
                                );
                                removed_total += nt;
                            }
                        }
                    }
                }

                // 5. Purge from all thread notes (`memory/threads/*.md`)
                let threads_dir = self.cfg.bot_workspace_dir(req.bot_id).join("memory/threads");
                if let Ok(entries) = std::fs::read_dir(threads_dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if let Some(fname) = p.file_name().and_then(|n| n.to_str())
                            && fname.ends_with(".md")
                        {
                            let rel = format!("memory/threads/{fname}");
                            if let Ok(tn) = self.read_bot_file(req.bot_id, &rel) {
                                let (filtered, nn) = remove_matching_lines(&tn.content, needle);
                                if nn > 0 {
                                    let _ = self.write_bot_file_unlocked(
                                        req.bot_id,
                                        &rel,
                                        &filtered,
                                        Some(&tn.hash),
                                        "forget",
                                    );
                                    removed_total += nn;
                                }
                            }
                        }
                    }
                }

                // 6. Purge from recent daily logs (`memory/log/*.md`) so 48h brief never resurfaces forgotten facts
                let log_dir = self.cfg.bot_workspace_dir(req.bot_id).join("memory/log");
                if let Ok(entries) = std::fs::read_dir(log_dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.extension().and_then(|e| e.to_str()) == Some("md")
                            && let Ok(raw) = std::fs::read_to_string(&p)
                        {
                            let (filtered, nl) = remove_matching_lines(&raw, needle);
                            if nl > 0 {
                                let _ = atomic_write(&p, &filtered);
                                removed_total += nl;
                            }
                        }
                    }
                }

                Ok(MemoryUpdateOutcome {
                    message: format!(
                        "已彻底遗忘包含「{needle}」的记忆（全层清除 {removed_total} 行），并加入防复学黑名单。"
                    ),
                    target_bot: req.bot_id.to_string(),
                    rel_path: "MEMORY.md".to_string(),
                    before_text: before_mem,
                    after_text: after_mem,
                    after_hash,
                    added_blocklist_term: Some(needle.to_string()),
                })
            }
            "replace" | "supersede" => {
                let target_rel = resolve_update_target_path(&req)?;
                let (mem, updated, archived_count) = {
                    let lock = self.scope_lock(req.bot_id);
                    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    let needle = req.match_text.unwrap_or("").trim();
                    let mem = self.read_bot_file(req.bot_id, &target_rel)?;
                    let (base, archived_old) = if !needle.is_empty() {
                        let mut keep = Vec::new();
                        let mut old = Vec::new();
                        for line in mem.content.lines() {
                            if matches_forget_term(line, needle) {
                                old.push(format!(
                                    "- [superseded {date_str}] {}",
                                    line.trim_start_matches("- ")
                                ));
                            } else {
                                keep.push(line.to_string());
                            }
                        }
                        (keep.join("\n"), old)
                    } else {
                        (mem.content.clone(), Vec::new())
                    };
                    let archived_count = archived_old.len();
                    if !archived_old.is_empty() {
                        self.append_archive_atomic_unlocked(req.bot_id, &archived_old)?;
                    }
                    let entry = format!("- [{date_str}] {cleaned}{tag_suffix}{until_suffix}");
                    let next = append_line(&base, &entry);
                    let updated = self
                        .write_bot_file_unlocked(
                            req.bot_id,
                            &target_rel,
                            &next,
                            Some(&mem.hash),
                            req.action,
                        )
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    (mem, updated, archived_count)
                };
                let _ = self
                    .engine
                    .store_entry(
                        req.bot_id,
                        &format!("mem_{}", Uuid::now_v7()),
                        &cleaned,
                        req.category.unwrap_or("core"),
                    )
                    .await;
                Ok(MemoryUpdateOutcome {
                    message: format!(
                        "已更新 {target_rel}（归档 {archived_count} 条旧记录）：{cleaned}",
                    ),
                    target_bot: req.bot_id.to_string(),
                    rel_path: target_rel,
                    before_text: mem.content,
                    after_text: updated.content,
                    after_hash: updated.hash,
                    added_blocklist_term: None,
                })
            }
            _ => {
                // Default "add"
                let target_rel = resolve_update_target_path(&req)?;
                let (mem, updated) = {
                    let lock = self.scope_lock(req.bot_id);
                    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    let mem = self.read_bot_file(req.bot_id, &target_rel)?;
                    let entry = format!("- [{date_str}] {cleaned}{tag_suffix}{until_suffix}");
                    let next = if mem.content.trim().is_empty()
                        && target_rel.starts_with("memory/")
                        && !target_rel.starts_with("memory/threads/")
                    {
                        let topic_stem = target_rel
                            .trim_start_matches("memory/")
                            .trim_end_matches(".md");
                        format!("---\ntitle: {topic_stem}\n---\n\n{entry}\n")
                    } else {
                        append_line(&mem.content, &entry)
                    };
                    let updated = self
                        .write_bot_file_unlocked(req.bot_id, &target_rel, &next, Some(&mem.hash), "add")
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    (mem, updated)
                };
                let _ = self
                    .engine
                    .store_entry(
                        req.bot_id,
                        &format!("mem_{}", Uuid::now_v7()),
                        &cleaned,
                        req.category.unwrap_or("core"),
                    )
                    .await;
                Ok(MemoryUpdateOutcome {
                    message: format!("已写入 {target_rel}：{cleaned}"),
                    target_bot: req.bot_id.to_string(),
                    rel_path: target_rel,
                    before_text: mem.content,
                    after_text: updated.content,
                    after_hash: updated.hash,
                    added_blocklist_term: None,
                })
            }
        }
    }

    /// Manual one-click tidy: archives expired entries (`until YYYY-MM-DD`), deduplicates lines,
    /// strips blocklisted terms, rolls over dated entries if over budget, and prunes old daily logs.
    pub fn tidy_bot_memory(&self, bot_id: &str) -> Result<TidyReport> {
        crate::config::validate_bot_id(bot_id)?;
        let lock = self.scope_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure_bot_workspace(bot_id, None)?;
        let mem = self.read_bot_file(bot_id, "MEMORY.md")?;
        let blocklist = self.load_blocklist();
        let today = Utc::now().date_naive();

        let mut seen: HashSet<String> = HashSet::new();
        let mut kept: Vec<String> = Vec::new();
        let mut expired: Vec<String> = Vec::new();
        let mut removed_duplicates = 0usize;
        let mut removed_blocklisted = 0usize;

        for line in mem.content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("<!--") {
                kept.push(line.to_string());
                continue;
            }
            if is_blocklisted(trimmed, &blocklist) {
                removed_blocklisted += 1;
                continue;
            }
            if is_expired_line(trimmed, today) {
                expired.push(line.to_string());
                continue;
            }
            let norm_key = strip_date_prefix(trimmed).to_lowercase();
            if !seen.insert(norm_key) {
                removed_duplicates += 1;
                continue;
            }
            kept.push(line.to_string());
        }

        let expired_archived = expired.len();
        if !expired.is_empty() {
            self.append_archive_atomic_unlocked(bot_id, &expired)?;
        }

        let joined = format!("{}\n", kept.join("\n").trim_end());
        let before_count = joined.lines().count();
        let view = self
            .write_bot_file_unlocked(bot_id, "MEMORY.md", &joined, Some(&mem.hash), "tidy")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let archived_lines = expired_archived + before_count.saturating_sub(view.lines);

        // Opportunistically prune >30d daily logs and sync FTS5 index (scope_lock already held)
        self.prune_old_daily_logs(bot_id);
        let _ = self.sync_bot_memory_index_unlocked(bot_id);

        Ok(TidyReport {
            removed_duplicates,
            removed_blocklisted,
            expired_archived,
            archived_lines,
            remaining_lines: view.lines,
            hash: view.hash,
        })
    }

    /// Appends a short work summary into `memory/log/YYYY-MM-DD.md` for the 48h Recent-work brief.
    pub fn record_daily_log(&self, bot_id: &str, thread_title: &str, summary: &str) {
        let lock = self.scope_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.ensure_bot_workspace(bot_id, None).is_err() {
            return;
        }
        let date = Utc::now().format("%Y-%m-%d").to_string();
        let time = Utc::now().format("%H:%M").to_string();
        let path = self
            .cfg
            .bot_workspace_dir(bot_id)
            .join("memory/log")
            .join(format!("{date}.md"));
        let clean = self.vault.redact_text(summary.trim());
        let snippet: String = clean.replace('\n', " ").chars().take(120).collect();
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = set_file_mode_0600(&path);
            let _ = writeln!(f, "- [{time} · {thread_title}] {snippet}");
        }
        self.prune_old_daily_logs(bot_id);
    }

    /// Builds the volatile memory + topic index + 48h brief + budgeted recall block injected before user messages.
    /// Returns empty string when `bot.memory_enabled` is false.
    pub async fn assemble_memory_context(
        self: &Arc<Self>,
        bot: &BotProfile,
        thread: &Thread,
        user_query: &str,
    ) -> String {
        if !bot.memory_enabled {
            return String::new();
        }
        let mgr = Arc::clone(self);
        let bot_cl = bot.clone();
        let thread_cl = thread.clone();
        let query_cl = user_query.to_string();

        // Offload synchronous filesystem & SQLite sync I/O off the 2 tokio worker threads
        let (base_sections, blocklist) = tokio::task::spawn_blocking(move || {
            mgr.collect_static_and_sync_index(&bot_cl, &thread_cl)
        })
        .await
        .unwrap_or_default();

        let mut sections = base_sections;

        // Budgeted automatic recall (max 4 notes + 4 messages + 2 archive hits, total <= 6000 chars)
        let recall = self
            .build_recall_block(bot, thread, &query_cl, &blocklist)
            .await;
        if !recall.is_empty() {
            sections.push(format!("<recalled-context>\n{recall}\n</recalled-context>"));
        }

        sections.join("\n\n")
    }

    fn collect_static_and_sync_index(
        &self,
        bot: &BotProfile,
        thread: &Thread,
    ) -> (Vec<String>, ForgetBlocklist) {
        let _ = self.ensure_bot_workspace(&bot.id, None);
        let _ = self.sync_bot_memory_index(&bot.id);
        let blocklist = self.load_blocklist();
        let today = Utc::now().date_naive();
        let mut sections: Vec<String> = Vec::new();

        // Layer 1: ABOUT_ME.md (4 KB) — filter expired entries
        if let Ok(about) = self.read_shared_file("ABOUT_ME.md") {
            let active = strip_expired_lines(&about.content, today);
            if !active.trim().is_empty() {
                sections.push(format!("<about-me>\n{}\n</about-me>", active.trim()));
            }
        }

        // Layer 2: TEAM.md (6 KB)
        if let Ok(team) = self.read_shared_file("TEAM.md") {
            let active = strip_expired_lines(&team.content, today);
            if !active.trim().is_empty() {
                sections.push(format!("<team-handbook>\n{}\n</team-handbook>", active.trim()));
            }
        }

        // Layer 3: Bot private MEMORY.md (200 lines / 24 KB, expired lines hidden)
        if let Ok(mem) = self.read_bot_file(&bot.id, "MEMORY.md") {
            let active = strip_expired_lines(&mem.content, today);
            if !active.trim().is_empty() {
                sections.push(format!("<bot-memory>\n{}\n</bot-memory>", active.trim()));
            }
        }

        // Topic index (up to 40 topics / 2,000 chars; bodies stay on-demand)
        let topic_idx = self.build_topic_index(&bot.id);
        if !topic_idx.is_empty() {
            sections.push(format!("<topic-index>\n{topic_idx}\n</topic-index>"));
        }

        // Layer 4: Thread note (ONLY for 1:1 non-main threads)
        if thread.kind == ThreadKind::Direct && !thread.is_main {
            let rel = format!("memory/threads/{}.md", thread.id);
            if let Ok(note) = self.read_bot_file(&bot.id, &rel) {
                let active = strip_expired_lines(&note.content, today);
                if !active.trim().is_empty() {
                    sections.push(format!("<thread-note>\n{}\n</thread-note>", active.trim()));
                }
            }
        }

        // 48h Recent-work brief (max 10 lines; respects forget-blocklist and isolates rooms)
        let brief = self.build_48h_brief(&bot.id, thread, &blocklist);
        if !brief.is_empty() {
            sections.push(format!(
                "<recent-work-brief window=\"48h\">\n{brief}\n</recent-work-brief>"
            ));
        }

        (sections, blocklist)
    }

    fn build_topic_index(&self, bot_id: &str) -> String {
        let Ok(topics) = self.list_bot_topics(bot_id) else {
            return String::new();
        };
        if topics.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        for t in topics.into_iter().take(TOPIC_INDEX_MAX_ITEMS) {
            let mut line = format!("- `{}`: {}", t.path, t.title);
            if let Some(desc) = t.description
                && !desc.is_empty()
            {
                line.push_str(&format!(" — {desc}"));
            }
            if !t.aliases.is_empty() {
                line.push_str(&format!(" (aliases: {})", t.aliases.join(", ")));
            }
            line.push('\n');
            if out.chars().count() + line.chars().count() > TOPIC_INDEX_MAX_CHARS {
                break;
            }
            out.push_str(&line);
        }
        out.trim_end().to_string()
    }

    /// Reads the tail of `memory-journal/<botId>.ndjson` (at most `JOURNAL_TAIL_READ_BYTES`).
    pub fn list_journal(&self, bot_id: &str, limit: usize) -> Result<Vec<JournalEntry>> {
        if bot_id != "shared" {
            crate::config::validate_bot_id(bot_id)?;
        }
        let path = self.journal_path(bot_id);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = read_file_tail_utf8(&path, JOURNAL_TAIL_READ_BYTES)?;
        let mut entries: Vec<JournalEntry> = raw
            .lines()
            .filter_map(|l| serde_json::from_str::<JournalEntry>(l).ok())
            .collect();
        entries.reverse();
        entries.truncate(limit);
        Ok(entries)
    }

    /// Line-level safe revert of a specific journal entry: preserves later writes on untouched lines
    /// and returns `MemoryError::RevertConflict` (HTTP 409) when overlapping lines were modified later.
    pub fn revert_journal(
        &self,
        bot_id: &str,
        entry_id: &str,
    ) -> std::result::Result<MemoryFileView, MemoryError> {
        let entries = self.list_journal(bot_id, JOURNAL_MAX_ENTRIES)?;
        let Some(target) = entries.into_iter().find(|e| e.id == entry_id) else {
            return Err(MemoryError::Rejected(format!(
                "未找到指定记忆日记条目: {entry_id}"
            )));
        };
        self.revert_memory_edit_safely(
            bot_id,
            &target.rel_path,
            &target.before_text,
            if target.after_text.is_empty() {
                None
            } else {
                Some(target.after_text.as_str())
            },
            &target.after_hash,
            "journal_revert",
        )
    }

    /// Shared safe-revert engine used by both `revert_journal` and `UndoAction::MemoryEdit`.
    pub fn revert_memory_edit_safely(
        &self,
        bot_id: &str,
        rel_path: &str,
        before_text: &str,
        after_text: Option<&str>,
        after_hash: &str,
        op: &str,
    ) -> std::result::Result<MemoryFileView, MemoryError> {
        let lock = self.scope_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

        let current_text = if bot_id == "shared" {
            self.read_shared_file(rel_path)
                .map(|v| v.content)
                .unwrap_or_default()
        } else {
            self.read_bot_file(bot_id, rel_path)
                .map(|v| v.content)
                .unwrap_or_default()
        };
        let current_hash = sha256_hex(&current_text);

        let reverted_text = compute_safe_revert(
            &current_text,
            &current_hash,
            before_text,
            after_text,
            after_hash,
        )?;

        if bot_id == "shared" {
            self.write_shared_file_unlocked(rel_path, &reverted_text, Some(&current_hash), op)
        } else {
            self.write_bot_file_unlocked(bot_id, rel_path, &reverted_text, Some(&current_hash), op)
        }
    }

    pub fn list_blocklist(&self) -> Vec<String> {
        self.load_blocklist().terms
    }

    pub fn remove_from_blocklist(&self, term: &str) -> Result<bool> {
        let lock = self.scope_lock("blocklist");
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut bl = self.load_blocklist();
        let needle = term.trim();
        let before = bl.terms.len();
        bl.terms.retain(|x| !x.eq_ignore_ascii_case(needle));
        let removed = bl.terms.len() < before;
        if removed {
            atomic_write(&self.blocklist_path(), &serde_json::to_string_pretty(&bl)?)?;
        }
        Ok(removed)
    }

    /// Removes workspace files, journal file, and derived FTS5 index when a bot is deleted.
    pub fn cleanup_bot_files(&self, bot_id: &str) {
        let lock = self.scope_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let ws = self.cfg.bot_workspace_dir(bot_id);
        if ws.exists() {
            let _ = std::fs::remove_dir_all(&ws);
        }
        let j = self.journal_path(bot_id);
        if j.exists() {
            let _ = std::fs::remove_file(&j);
        }
        let _ = self
            .storage
            .with_messages_write(|c| messages_repo::delete_bot_memory_index(c, bot_id));
    }

    /// Removes the scoped thread note (`memory/threads/<thread_id>.md`) when a thread is deleted.
    pub fn cleanup_thread_note(&self, bot_id: &str, thread_id: &str) {
        let lock = self.scope_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let rel = format!("memory/threads/{thread_id}.md");
        if let Ok((abs, _, _)) = self.resolve_bot_file(bot_id, &rel)
            && abs.exists()
        {
            let _ = std::fs::remove_file(&abs);
        }
    }

    /// Incrementally synchronizes disk Markdown files under `workspaces/<bot_id>/memory/`
    /// into `messages.db`'s derived `memory_files` + `memory_fts` tables based on `(mtime_ms, bytes)`.
    pub fn sync_bot_memory_index(&self, bot_id: &str) -> Result<()> {
        crate::config::validate_bot_id(bot_id)?;
        let lock = self.scope_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.sync_bot_memory_index_unlocked(bot_id)
    }

    fn sync_bot_memory_index_unlocked(&self, bot_id: &str) -> Result<()> {
        let mem_dir = self.cfg.try_bot_workspace_dir(bot_id)?.join("memory");
        if !mem_dir.exists() {
            return Ok(());
        }

        let mut disk_files: HashMap<String, (PathBuf, i64, i64)> = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(&mem_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !fname.ends_with(".md") || fname.starts_with('.') {
                    continue;
                }
                if let Ok(meta) = p.metadata() {
                    let mtime_ms = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let bytes = meta.len() as i64;
                    disk_files.insert(format!("memory/{fname}"), (p, mtime_ms, bytes));
                }
            }
        }

        let indexed = self
            .storage
            .with_messages_read(|c| messages_repo::list_bot_memory_index_metas(c, bot_id))
            .unwrap_or_default();

        let mut to_upsert: Vec<(String, String, i64, i64)> = Vec::new();
        for (rel, (abs, mtime_ms, bytes)) in &disk_files {
            let needs_update = match indexed.get(rel) {
                Some(meta) => meta.mtime_ms != *mtime_ms || meta.bytes != *bytes,
                None => true,
            };
            if needs_update
                && let Ok(content) = std::fs::read_to_string(abs)
            {
                to_upsert.push((rel.clone(), content, *mtime_ms, *bytes));
            }
        }

        let to_delete: Vec<String> = indexed
            .keys()
            .filter(|k| !disk_files.contains_key(*k))
            .cloned()
            .collect();

        if !to_upsert.is_empty() || !to_delete.is_empty() {
            self.storage.with_messages_write(|c| {
                for (rel, content, mtime_ms, bytes) in &to_upsert {
                    messages_repo::upsert_memory_file_index(
                        c, bot_id, rel, content, *mtime_ms, *bytes,
                    )?;
                }
                for rel in &to_delete {
                    messages_repo::delete_memory_file_index(c, bot_id, rel)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn sync_single_memory_index(
        &self,
        bot_id: &str,
        rel_path: &str,
        abs: &Path,
        content: &str,
    ) -> Result<()> {
        let meta = abs.metadata()?;
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let bytes = meta.len() as i64;
        self.storage.with_messages_write(|c| {
            messages_repo::upsert_memory_file_index(c, bot_id, rel_path, content, mtime_ms, bytes)
        })
    }

    /// Enforces `MEMORY.md` 200-line / 24 KB hard cap.
    /// Critical invariant:
    /// 1. Write evicted dated lines atomically to `memory/archive.md` FIRST.
    /// 2. Undated handwritten lines are NEVER auto-evicted.
    fn enforce_memory_budget_with_archive_unlocked(
        &self,
        bot_id: &str,
        candidate: &str,
    ) -> std::result::Result<String, MemoryError> {
        let mut lines: Vec<String> = candidate.lines().map(String::from).collect();
        let mut evicted: Vec<String> = Vec::new();

        while lines.len() > BOT_MEMORY_MAX_LINES || joined_len(&lines) > BOT_MEMORY_MAX_BYTES {
            let dated_idx = lines.iter().position(|l| is_dated_memory_line(l));
            match dated_idx {
                Some(idx) => {
                    evicted.push(lines.remove(idx));
                }
                None => {
                    return Err(MemoryError::Rejected(format!(
                        "MEMORY.md 超出预算（{} 行 / {} 字节），但全部为无日期手写规则（永不自动淘汰），请先手动精简",
                        lines.len(),
                        joined_len(&lines)
                    )));
                }
            }
        }

        if !evicted.is_empty() {
            self.append_archive_atomic_unlocked(bot_id, &evicted)?;
        }

        let mut out = lines.join("\n");
        if !out.ends_with('\n') {
            out.push('\n');
        }
        Ok(out)
    }

    fn append_archive_atomic_unlocked(&self, bot_id: &str, lines: &[String]) -> Result<()> {
        let archive_path = self.cfg.bot_workspace_dir(bot_id).join("memory/archive.md");
        let existing = std::fs::read_to_string(&archive_path)
            .unwrap_or_else(|_| "# 历史归档记忆（Archive）\n\n".into());
        let stamp = Utc::now().format("%Y-%m-%d").to_string();
        let mut next = existing.trim_end().to_string();
        next.push_str(&format!("\n\n<!-- archived {stamp} -->\n"));
        for l in lines {
            next.push_str(l);
            next.push('\n');
        }
        let trimmed = trim_archive_to_budget(&next, ARCHIVE_MAX_BYTES);
        atomic_write(&archive_path, &trimmed)?;
        let _ = self.sync_single_memory_index(bot_id, "memory/archive.md", &archive_path, &trimmed);
        Ok(())
    }

    fn prune_old_daily_logs(&self, bot_id: &str) {
        let log_dir = self.cfg.bot_workspace_dir(bot_id).join("memory/log");
        let Ok(entries) = std::fs::read_dir(log_dir) else {
            return;
        };
        let cutoff = Utc::now().date_naive() - Duration::days(DAILY_LOG_RETENTION_DAYS);
        for entry in entries.flatten() {
            let p = entry.path();
            if let Some(fname) = p.file_name().and_then(|n| n.to_str())
                && let Some(stem) = fname.strip_suffix(".md")
                && let Ok(day) = NaiveDate::parse_from_str(stem, "%Y-%m-%d")
                && day < cutoff
            {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    fn build_48h_brief(
        &self,
        bot_id: &str,
        current_thread: &Thread,
        blocklist: &ForgetBlocklist,
    ) -> String {
        let mut lines: Vec<String> = Vec::new();
        let is_room = current_thread.kind == ThreadKind::Room;

        // Room isolation: never leak 1:1 private daily logs OR other rooms' snippets into a group room.
        // The current room's recent history is already present directly in conversation messages.
        if is_room {
            return String::new();
        }

        // In 1:1 chats, read recent daily logs first (filtering forget-blocklist terms)
        let today = Utc::now();
        for days_ago in [0i64, 1, 2] {
            let d = (today - Duration::days(days_ago))
                .format("%Y-%m-%d")
                .to_string();
            let p = self
                .cfg
                .bot_workspace_dir(bot_id)
                .join("memory/log")
                .join(format!("{d}.md"));
            if let Ok(raw) = std::fs::read_to_string(p) {
                for l in raw.lines().rev() {
                    let trimmed = l.trim();
                    if !trimmed.is_empty() && !is_blocklisted(trimmed, blocklist) {
                        lines.push(trimmed.to_string());
                        if lines.len() >= RECENT_BRIEF_MAX_LINES {
                            break;
                        }
                    }
                }
            }
            if lines.len() >= RECENT_BRIEF_MAX_LINES {
                break;
            }
        }

        // Supplement with recent assistant messages within 48h (filtered by forget-blocklist)
        if lines.len() < RECENT_BRIEF_MAX_LINES {
            let since = Utc::now() - Duration::hours(48);
            if let Ok(msgs) = self.storage.with_messages_read(|c| {
                messages_repo::recent_bot_assistant_messages(
                    c,
                    bot_id,
                    &current_thread.id,
                    since,
                    (RECENT_BRIEF_MAX_LINES - lines.len()) * 2,
                )
            }) {
                for m in msgs {
                    if is_blocklisted(&m.content, blocklist) {
                        continue;
                    }
                    let snippet: String = m.content.replace('\n', " ").chars().take(100).collect();
                    lines.push(format!(
                        "- [{}] {}",
                        m.created_at.format("%m-%d %H:%M"),
                        snippet
                    ));
                    if lines.len() >= RECENT_BRIEF_MAX_LINES {
                        break;
                    }
                }
            }
        }

        lines.truncate(RECENT_BRIEF_MAX_LINES);
        lines.join("\n")
    }

    async fn build_recall_block(
        &self,
        bot: &BotProfile,
        thread: &Thread,
        query: &str,
        blocklist: &ForgetBlocklist,
    ) -> String {
        let trimmed_q = query.trim();
        if trimmed_q.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        let today = Utc::now().date_naive();

        // 1. Up to 4 notes: derived FTS5 topic files + cross-bot category grants
        let mut notes_added = 0usize;

        // 1a. Own topic files via BM25 FTS5 (`memory/<topic>.md`, excluding archive.md)
        if let Ok(topic_hits) = self.storage.with_messages_read(|c| {
            messages_repo::search_memory_fts(c, &bot.id, trimmed_q, false, 4)
        }) {
            for h in topic_hits {
                let active = strip_expired_lines(&h.content, today);
                let best = pick_best_matching_lines(&active, trimmed_q, blocklist, 2);
                if best.is_empty() {
                    continue;
                }
                for snippet in best {
                    let line = format!("- [主题:{}] {}\n", h.path, snippet);
                    if out.chars().count() + line.chars().count() > RECALL_MAX_CHARS {
                        break;
                    }
                    out.push_str(&line);
                    notes_added += 1;
                    if notes_added >= 4 {
                        break;
                    }
                }
                if notes_added >= 4 {
                    break;
                }
            }
        }

        // 1b. Cross-bot granted notes via AgentScopedMarkdownMemory (ScannedMemory)
        if notes_added < 4 && !bot.memory_grants.is_empty() {
            if let Ok(notes) = self
                .engine
                .recall_scoped(&bot.id, &bot.memory_grants, trimmed_q, 4 - notes_added)
                .await
            {
                for n in notes {
                    if n.source_bot == bot.id || is_blocklisted(&n.content, blocklist) {
                        continue;
                    }
                    let line = format!(
                        "- [笔记:{}/{}] {}\n",
                        n.source_bot,
                        n.category,
                        n.content.trim()
                    );
                    if out.chars().count() + line.chars().count() > RECALL_MAX_CHARS {
                        break;
                    }
                    out.push_str(&line);
                    notes_added += 1;
                    if notes_added >= 4 {
                        break;
                    }
                }
            }
        }

        // 1c. Peer MEMORY.md lines tagged with granted `#category` (requires meaningful token score)
        if notes_added < 4 && !bot.memory_grants.is_empty() {
            let q_tokens = significant_tokens(trimmed_q);
            let min_hits = if q_tokens.len() >= 4 { 2 } else { 1 };
            for grant in &bot.memory_grants {
                if grant.categories.is_empty() || grant.peer_bot_id == bot.id {
                    continue;
                }
                if let Ok(peer_mem) = self.read_bot_file(&grant.peer_bot_id, "MEMORY.md") {
                    for line in peer_mem.content.lines() {
                        let t = line.trim();
                        if t.is_empty()
                            || t.starts_with('#')
                            || t.starts_with("<!--")
                            || is_expired_line(t, today)
                            || is_blocklisted(t, blocklist)
                        {
                            continue;
                        }
                        if !grant.categories.iter().any(|cat| {
                            let tag = format!("#{}", cat.trim_start_matches('#'));
                            t.to_lowercase().contains(&tag.to_lowercase())
                        }) {
                            continue;
                        }
                        let l_tokens = significant_tokens(t);
                        let overlap = q_tokens.intersection(&l_tokens).count();
                        if overlap >= min_hits {
                            let entry = format!("- [跨Bot授权:{}] {t}\n", grant.peer_bot_id);
                            if out.chars().count() + entry.chars().count() <= RECALL_MAX_CHARS {
                                out.push_str(&entry);
                                notes_added += 1;
                                if notes_added >= 4 {
                                    break;
                                }
                            }
                        }
                    }
                }
                if notes_added >= 4 {
                    break;
                }
            }
        }

        // 2. Up to 4 historical conversation hits via CJK Bigram FTS5
        // Strictly scoped:
        // - In Direct chats: only this bot's own direct threads + rooms it belongs to (NEVER peer bots' private chats).
        // - In Rooms: ONLY this room's thread (prevents private 1:1 conversations leaking into group rooms).
        let allowed_threads = self.allowed_recall_threads(&bot.id, thread);
        if !allowed_threads.is_empty()
            && let Ok(hits) = self.storage.with_messages_read(|c| {
                messages_repo::search_messages_fts_in_threads(
                    c,
                    trimmed_q,
                    &allowed_threads,
                    None,
                    None,
                    4,
                )
            })
        {
            for h in hits {
                if is_blocklisted(&h.content, blocklist) {
                    continue;
                }
                let snippet: String = h.content.replace('\n', " ").chars().take(240).collect();
                let line = format!("- [历史对话:{}] {}\n", h.created_at.format("%Y-%m-%d"), snippet);
                if out.chars().count() + line.chars().count() > RECALL_MAX_CHARS {
                    break;
                }
                out.push_str(&line);
            }
        }

        // 3. Up to 2 archive.md hits via dedicated archive-scoped FTS5 query (never starved by topic hits)
        if let Ok(arch_hits) = self.storage.with_messages_read(|c| {
            messages_repo::search_memory_archive_fts(c, &bot.id, trimmed_q, 2)
        }) {
            for h in arch_hits {
                let best = pick_best_matching_lines(&h.content, trimmed_q, blocklist, 2);
                for snippet in best {
                    let entry = format!("- [归档记忆] {snippet}\n");
                    if out.chars().count() + entry.chars().count() > RECALL_MAX_CHARS {
                        break;
                    }
                    out.push_str(&entry);
                }
            }
        }

        out
    }

    /// Computes threads a bot is permitted to search for conversation history.
    pub fn allowed_recall_threads(&self, bot_id: &str, current_thread: &Thread) -> Vec<String> {
        if current_thread.kind == ThreadKind::Room {
            return vec![current_thread.id.clone()];
        }
        let Ok(all_threads) = self.storage.with_core_read(core_repo::list_threads) else {
            return vec![current_thread.id.clone()];
        };
        let member_rooms: HashSet<String> = self
            .storage
            .with_core_read(core_repo::list_rooms)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.lead_bot_id == bot_id || r.member_bot_ids.iter().any(|m| m == bot_id))
            .map(|r| r.id)
            .collect();

        all_threads
            .into_iter()
            .filter(|t| {
                (t.kind == ThreadKind::Direct && t.bot_id.as_deref() == Some(bot_id))
                    || (t.kind == ThreadKind::Room
                        && t.room_id
                            .as_deref()
                            .is_some_and(|rid| member_rooms.contains(rid)))
            })
            .map(|t| t.id)
            .collect()
    }

    fn resolve_shared_spec(&self, name: &str) -> Result<(PathBuf, usize)> {
        match name {
            "ABOUT_ME.md" => Ok((self.shared_path("ABOUT_ME.md")?, ABOUT_ME_MAX_BYTES)),
            "TEAM.md" => Ok((self.shared_path("TEAM.md")?, TEAM_MAX_BYTES)),
            other => bail!("不允许访问的共享记忆文件: {other}"),
        }
    }

    fn shared_path(&self, name: &str) -> Result<PathBuf> {
        Ok(self.cfg.shared_memory_dir().join(name))
    }

    fn blocklist_path(&self) -> PathBuf {
        self.cfg.shared_memory_dir().join("forget-blocklist.json")
    }

    fn journal_path(&self, bot_id: &str) -> PathBuf {
        let safe: String = bot_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.cfg.memory_journal_dir().join(format!("{safe}.ndjson"))
    }

    #[allow(clippy::too_many_arguments)]
    fn append_journal_unlocked(
        &self,
        bot_id: &str,
        rel_path: &str,
        op: &str,
        before_hash: &str,
        after_hash: &str,
        before_text: &str,
        after_text: &str,
        redacted: bool,
    ) -> Result<()> {
        let entry = JournalEntry {
            id: Uuid::now_v7().to_string(),
            ts: Utc::now(),
            rel_path: rel_path.to_string(),
            op: op.to_string(),
            before_hash: before_hash.to_string(),
            after_hash: after_hash.to_string(),
            before_text: before_text.to_string(),
            after_text: after_text.to_string(),
            redacted,
        };
        let path = self.journal_path(bot_id);
        let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
        let _ = set_file_mode_0600(&path);
        writeln!(f, "{}", serde_json::to_string(&entry)?)?;
        drop(f);

        // Enforce bounded journal size/row count for low-RAM NAS safety
        if let Ok(meta) = path.metadata()
            && meta.len() > JOURNAL_MAX_BYTES
        {
            let _ = compact_journal_file(&path, JOURNAL_MAX_ENTRIES);
        }
        Ok(())
    }

    fn resolve_bot_file(&self, bot_id: &str, rel: &str) -> Result<(PathBuf, Option<usize>, usize)> {
        let ws = self.cfg.try_bot_workspace_dir(bot_id)?;
        let clean = sanitize_rel_path(rel)?;
        let clean_str = clean.to_string_lossy().to_string();
        let (max_lines, max_bytes) = if clean_str == "MEMORY.md" {
            (Some(BOT_MEMORY_MAX_LINES), BOT_MEMORY_MAX_BYTES)
        } else if clean_str == "SOUL.md" {
            (None, 16 * 1024)
        } else if clean_str == "memory/archive.md" {
            (None, ARCHIVE_MAX_BYTES)
        } else if clean_str.starts_with("memory/threads/") && clean_str.ends_with(".md") {
            (Some(THREAD_NOTE_MAX_LINES), THREAD_NOTE_MAX_BYTES)
        } else if clean_str.starts_with("memory/") && clean_str.ends_with(".md") {
            (None, 32 * 1024)
        } else {
            bail!("不允许访问该记忆路径: {rel}");
        };
        Ok((ws.join(clean), max_lines, max_bytes))
    }

    fn load_blocklist(&self) -> ForgetBlocklist {
        std::fs::read_to_string(self.blocklist_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn add_to_blocklist(&self, term: &str) -> Result<()> {
        let lock = self.scope_lock("blocklist");
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut bl = self.load_blocklist();
        let t = term.trim().to_string();
        if !t.is_empty() && !bl.terms.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
            bl.terms.push(t);
            atomic_write(&self.blocklist_path(), &serde_json::to_string_pretty(&bl)?)?;
        }
        Ok(())
    }
}

pub fn sha256_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

fn is_indexable_memory_rel_path(rel_path: &str) -> bool {
    rel_path.starts_with("memory/")
        && rel_path.ends_with(".md")
        && !rel_path.starts_with("memory/threads/")
        && !rel_path.starts_with("memory/log/")
}

fn resolve_update_target_path(req: &MemoryUpdateRequest<'_>) -> Result<String> {
    let scope = req.scope.map(str::trim).filter(|s| !s.is_empty());
    match scope {
        Some("thread") => {
            if let Some(tid) = req.thread_id
                && req.thread_is_direct_non_main
            {
                Ok(format!("memory/threads/{tid}.md"))
            } else {
                Ok("MEMORY.md".to_string())
            }
        }
        Some("topic") => {
            let raw = req.topic.map(str::trim).unwrap_or("");
            if raw.is_empty() {
                bail!("scope='topic' 时必须指定 topic 文件名");
            }
            let safe: String = raw
                .trim_end_matches(".md")
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.'))
                .collect();
            let safe = safe.trim().trim_start_matches('.');
            if safe.is_empty() || safe.eq_ignore_ascii_case("archive") {
                bail!("无效的主题文件名: {raw}");
            }
            Ok(format!("memory/{safe}.md"))
        }
        _ => Ok("MEMORY.md".to_string()),
    }
}

fn make_file_view(
    path: &str,
    content: String,
    max_lines: Option<usize>,
    max_bytes: usize,
) -> MemoryFileView {
    let lines = content.lines().count();
    let bytes = content.len();
    let hash = sha256_hex(&content);
    MemoryFileView {
        path: path.to_string(),
        content,
        hash,
        lines,
        bytes,
        max_lines,
        max_bytes,
    }
}

fn atomic_write(path: &Path, content: &str) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", Uuid::now_v7()));
    std::fs::write(&tmp, content).with_context(|| format!("write temp {}", tmp.display()))?;
    set_file_mode_0600(&tmp)?;
    std::fs::rename(&tmp, path).with_context(|| format!("atomic rename to {}", path.display()))?;
    Ok(())
}

fn read_file_tail_utf8(path: &Path, max_bytes: u64) -> Result<String> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let truncated = len > max_bytes;
    if truncated {
        f.seek(SeekFrom::End(-(max_bytes as i64)))?;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    let raw = String::from_utf8_lossy(&buf);
    if truncated {
        // Skip first potentially cut-off line
        if let Some(idx) = raw.find('\n') {
            return Ok(raw[idx + 1..].to_string());
        }
    }
    Ok(raw.into_owned())
}

fn compact_journal_file(path: &Path, keep_last: usize) -> Result<()> {
    let raw = read_file_tail_utf8(path, JOURNAL_TAIL_READ_BYTES)?;
    let mut rows: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    if rows.len() > keep_last {
        rows = rows.split_off(rows.len() - keep_last);
    }
    let compacted = format!("{}\n", rows.join("\n"));
    atomic_write(path, &compacted)
}

/// Computes a safe line-level revert of `before_text -> after_text` against `current_text`.
/// - If `current_hash == after_hash`, restores `before_text` verbatim.
/// - Otherwise locates the exact changed hunk `[prefix..after_end]` in `current_text` and replaces
///   only that hunk back with `before_hunk`, preserving all later edits elsewhere in the file.
/// - Returns `MemoryError::RevertConflict` when the target lines were overwritten or cannot be cleanly separated.
fn compute_safe_revert(
    current_text: &str,
    current_hash: &str,
    before_text: &str,
    after_text: Option<&str>,
    after_hash: &str,
) -> std::result::Result<String, MemoryError> {
    if !after_hash.is_empty() && current_hash == after_hash {
        return Ok(before_text.to_string());
    }

    let Some(after_raw) = after_text else {
        return Err(MemoryError::RevertConflict {
            reason: "该历史记录缺少变更后快照，且文件之后已有新写入，为避免覆盖后续内容已中止撤销".into(),
            current_hash: current_hash.to_string(),
            current_text: current_text.to_string(),
        });
    };

    let before_lines: Vec<&str> = before_text.lines().collect();
    let after_lines: Vec<&str> = after_raw.lines().collect();
    let current_lines: Vec<&str> = current_text.lines().collect();

    // Compute minimal changed hunk via common prefix & suffix
    let mut prefix = 0usize;
    while prefix < before_lines.len()
        && prefix < after_lines.len()
        && before_lines[prefix] == after_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < (before_lines.len() - prefix)
        && suffix < (after_lines.len() - prefix)
        && before_lines[before_lines.len() - 1 - suffix]
            == after_lines[after_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let before_hunk = &before_lines[prefix..before_lines.len() - suffix];
    let after_hunk = &after_lines[prefix..after_lines.len() - suffix];

    if before_hunk == after_hunk {
        return Ok(current_text.to_string());
    }

    let mut next_lines: Vec<&str> = current_lines.clone();

    if !after_hunk.is_empty() {
        // Find occurrences of `after_hunk` in `current_lines`
        let mut matches: Vec<usize> = Vec::new();
        if current_lines.len() >= after_hunk.len() {
            for i in 0..=(current_lines.len() - after_hunk.len()) {
                if &current_lines[i..i + after_hunk.len()] == after_hunk {
                    matches.push(i);
                }
            }
        }
        let pos = if matches.len() == 1 {
            matches[0]
        } else if matches.len() > 1 {
            // Disambiguate using the preceding anchor line when available
            let anchor_before = prefix.checked_sub(1).and_then(|i| before_lines.get(i)).copied();
            matches
                .into_iter()
                .find(|&idx| {
                    anchor_before.is_none()
                        || (idx > 0 && current_lines.get(idx - 1).copied() == anchor_before)
                })
                .ok_or_else(|| MemoryError::RevertConflict {
                    reason: "文件存在多处重复片段，无法唯一确定撤销位置".into(),
                    current_hash: current_hash.to_string(),
                    current_text: current_text.to_string(),
                })?
        } else {
            return Err(MemoryError::RevertConflict {
                reason: "目标记录写入的行已被后续编辑修改或删除，无法在不覆盖新内容的情况下撤销".into(),
                current_hash: current_hash.to_string(),
                current_text: current_text.to_string(),
            });
        };

        next_lines.splice(pos..pos + after_hunk.len(), before_hunk.iter().copied());
    } else {
        // Pure deletion (`after_hunk` empty, `before_hunk` non-empty): re-insert removed lines at anchor
        if before_hunk.iter().any(|line| {
            !line.trim().is_empty() && current_lines.iter().any(|cur| cur == line)
        }) {
            return Err(MemoryError::RevertConflict {
                reason: "待恢复的行在后续编辑中已重新存在，无需重复撤销".into(),
                current_hash: current_hash.to_string(),
                current_text: current_text.to_string(),
            });
        }
        let insert_at = if prefix == 0 {
            0
        } else {
            let anchor = before_lines[prefix - 1];
            current_lines
                .iter()
                .position(|&l| l == anchor)
                .map(|i| i + 1)
                .ok_or_else(|| MemoryError::RevertConflict {
                    reason: "原删除位置的上下文行已被修改，无法安全插回已删除内容".into(),
                    current_hash: current_hash.to_string(),
                    current_text: current_text.to_string(),
                })?
        };
        next_lines.splice(insert_at..insert_at, before_hunk.iter().copied());
    }

    let mut out = next_lines.join("\n");
    if (current_text.ends_with('\n') || before_text.ends_with('\n')) && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn trim_archive_to_budget(content: &str, max_bytes: usize) -> String {
    if content.len() <= max_bytes {
        return content.to_string();
    }
    let header = "# 历史归档记忆（Archive）\n\n";
    let body_lines: Vec<&str> = content
        .lines()
        .filter(|l| !l.trim_start().starts_with("# 历史归档记忆"))
        .collect();
    let mut kept_rev: Vec<&str> = Vec::new();
    let mut total = header.len();
    for line in body_lines.into_iter().rev() {
        let need = line.len() + 1;
        if total + need > max_bytes {
            break;
        }
        kept_rev.push(line);
        total += need;
    }
    kept_rev.reverse();
    let mut out = String::from(header);
    out.push_str(&kept_rev.join("\n"));
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn parse_topic_frontmatter(content: &str, fallback_stem: &str) -> (String, Option<String>, Vec<String>) {
    let mut title = fallback_stem.to_string();
    let mut description: Option<String> = None;
    let mut aliases: Vec<String> = Vec::new();

    let mut lines = content.lines();
    if lines.next().map(str::trim) == Some("---") {
        for line in lines {
            let t = line.trim();
            if t == "---" {
                break;
            }
            if let Some(v) = t.strip_prefix("title:") {
                let s = v.trim().trim_matches('"').trim_matches('\'');
                if !s.is_empty() {
                    title = s.to_string();
                }
            } else if let Some(v) = t.strip_prefix("description:") {
                let s = v.trim().trim_matches('"').trim_matches('\'');
                if !s.is_empty() {
                    description = Some(s.to_string());
                }
            } else if let Some(v) = t.strip_prefix("aliases:") {
                let s = v.trim().trim_matches('[').trim_matches(']');
                for item in s.split(',') {
                    let a = item.trim().trim_matches('"').trim_matches('\'');
                    if !a.is_empty() {
                        aliases.push(a.to_string());
                    }
                }
            }
        }
    }
    (title, description, aliases)
}

fn extract_until_date(line: &str) -> Option<NaiveDate> {
    let lower = line.to_ascii_lowercase();
    let idx = lower.rfind("until ")?;
    let rest = line.get(idx + 6..)?.trim();
    let date_prefix = rest.get(..10)?;
    NaiveDate::parse_from_str(date_prefix, "%Y-%m-%d").ok()
}

fn is_expired_line(line: &str, today: NaiveDate) -> bool {
    extract_until_date(line).is_some_and(|d| d < today)
}

fn strip_expired_lines(content: &str, today: NaiveDate) -> String {
    let kept: Vec<&str> = content
        .lines()
        .filter(|l| !is_expired_line(l, today))
        .collect();
    kept.join("\n")
}

fn sanitize_rel_path(rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel.trim());
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            _ => bail!("非法记忆相对路径: {rel}"),
        }
    }
    if out.as_os_str().is_empty() {
        bail!("记忆路径不能为空");
    }
    Ok(out)
}

fn is_dated_memory_line(line: &str) -> bool {
    let t = line.trim();
    if let Some(rest) = t.strip_prefix("- [") {
        let bytes = rest.as_bytes();
        return bytes.len() >= 11
            && bytes[0..4].iter().all(|b| b.is_ascii_digit())
            && bytes[4] == b'-'
            && bytes[5..7].iter().all(|b| b.is_ascii_digit())
            && bytes[7] == b'-'
            && bytes[8..10].iter().all(|b| b.is_ascii_digit())
            && bytes[10] == b']';
    }
    false
}

fn strip_date_prefix(line: &str) -> &str {
    if is_dated_memory_line(line)
        && let Some(idx) = line.find(']')
    {
        return line[idx + 1..].trim();
    }
    line.trim()
}

fn joined_len(lines: &[String]) -> usize {
    lines.iter().map(|l| l.len() + 1).sum()
}

fn append_line(existing: &str, new_line: &str) -> String {
    let mut s = existing.trim_end().to_string();
    if !s.is_empty() {
        s.push('\n');
    }
    s.push_str(new_line);
    s.push('\n');
    s
}

/// Whole-word boundary matching for ASCII terms (prevents `"ip"` from matching `"script"` or `"https"`),
/// and case-insensitive substring matching for CJK/non-ASCII terms.
fn matches_forget_term(text: &str, needle: &str) -> bool {
    let n = needle.trim();
    if n.is_empty() {
        return false;
    }
    let lower_text = text.to_lowercase();
    let lower_needle = n.to_lowercase();
    if !n.is_ascii() {
        return lower_text.contains(&lower_needle);
    }

    let bytes = lower_text.as_bytes();
    let nlen = lower_needle.len();
    let mut start = 0usize;
    while let Some(rel) = lower_text[start..].find(&lower_needle) {
        let pos = start + rel;
        let end = pos + nlen;
        let left_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn remove_matching_lines(content: &str, needle: &str) -> (String, usize) {
    let mut kept = Vec::new();
    let mut removed = 0usize;
    for line in content.lines() {
        if matches_forget_term(line, needle) {
            removed += 1;
        } else {
            kept.push(line);
        }
    }
    (format!("{}\n", kept.join("\n").trim_end()), removed)
}

fn is_blocklisted(text: &str, bl: &ForgetBlocklist) -> bool {
    bl.terms
        .iter()
        .any(|t| !t.is_empty() && matches_forget_term(text, t))
}

fn significant_tokens(text: &str) -> HashSet<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "from", "are", "was", "have", "you", "your",
        "的", "了", "是", "在", "我", "有", "和", "就", "不", "人", "都", "一", "一个", "我们",
        "一下", "什么", "怎么", "可以", "帮我", "请问",
    ];
    cjk_tokenize(text)
        .split_whitespace()
        .filter(|tok| tok.chars().count() >= 2 && !STOP.contains(tok))
        .map(String::from)
        .collect()
}

fn pick_best_matching_lines(
    content: &str,
    query: &str,
    blocklist: &ForgetBlocklist,
    max_lines: usize,
) -> Vec<String> {
    let q_tokens = significant_tokens(query);
    if q_tokens.is_empty() {
        return Vec::new();
    }
    let min_hits = if q_tokens.len() >= 4 { 2 } else { 1 };
    let mut scored: Vec<(usize, usize, String)> = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with('#')
            || t.starts_with("<!--")
            || t == "---"
            || is_blocklisted(t, blocklist)
        {
            continue;
        }
        let l_tokens = significant_tokens(t);
        let hits = q_tokens.intersection(&l_tokens).count();
        if hits >= min_hits {
            scored.push((hits, idx, t.chars().take(260).collect()));
        }
    }
    // Highest overlap first, then newest line (larger line index)
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    scored.into_iter().take(max_lines).map(|x| x.2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::memory::ZeroClawMemoryEngine;
    use crate::adapters::security::VaultSandbox;

    fn test_layers() -> (tempfile::TempDir, AppConfig, Arc<Storage>, Arc<MemoryLayers>) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();
        let storage = Storage::open(&cfg).unwrap();
        let vault = Arc::new(VaultSandbox::open(&cfg).unwrap());
        let engine = Arc::new(ZeroClawMemoryEngine::new(cfg.clone()));
        let layers = MemoryLayers::new(cfg.clone(), Arc::clone(&storage), vault, engine).unwrap();
        (dir, cfg, storage, layers)
    }

    #[tokio::test]
    async fn archive_rollover_preserves_undated_rules_and_conflict_409_works() {
        let (_dir, cfg, _storage, layers) = test_layers();

        let mut body = String::from("# MEMORY\n- 手写铁律：永远不要自动删除照片原图\n");
        for i in 1..=201 {
            body.push_str(&format!("- [2026-01-{:02}] 日志条目 {i}\n", (i % 28) + 1));
        }

        let view = layers
            .write_bot_file("xiaozhi", "MEMORY.md", &body, None, "test_rollover")
            .unwrap();
        assert!(view.lines <= BOT_MEMORY_MAX_LINES);
        assert!(view.content.contains("手写铁律：永远不要自动删除照片原图"));

        let archive = layers.read_bot_file("xiaozhi", "memory/archive.md").unwrap();
        assert!(archive.content.contains("日志条目 1"));

        let err = layers
            .write_bot_file("xiaozhi", "MEMORY.md", "new text", Some("stale_hash"), "edit")
            .unwrap_err();
        assert!(matches!(err, MemoryError::Conflict { .. }));

        // Forget purges & blocks re-learning, and can be unblocked
        layers
            .apply_memory_update("xiaozhi", "add", "主人最讨厌吃香菜", None, None)
            .await
            .unwrap();
        layers
            .apply_memory_update("xiaozhi", "forget", "香菜", None, None)
            .await
            .unwrap();
        assert!(
            layers
                .apply_memory_update("xiaozhi", "add", "主人喜欢吃香菜", None, None)
                .await
                .is_err()
        );
        assert!(layers.list_blocklist().iter().any(|t| t == "香菜"));
        assert!(layers.remove_from_blocklist("香菜").unwrap());
        assert!(
            layers
                .apply_memory_update("xiaozhi", "add", "主人偶尔吃香菜", None, None)
                .await
                .is_ok()
        );

        let journal = layers.list_journal("xiaozhi", 10).unwrap();
        assert!(!journal.is_empty());
        assert!(cfg.memory_journal_dir().join("xiaozhi.ndjson").exists());
    }

    #[tokio::test]
    async fn line_level_revert_preserves_subsequent_writes() {
        let (_dir, _cfg, _storage, layers) = test_layers();

        layers
            .apply_memory_update("xiaozhi", "add", "第一条记录：喜欢 4K 电影", None, None)
            .await
            .unwrap();
        let j_first = layers.list_journal("xiaozhi", 1).unwrap()[0].id.clone();

        layers
            .apply_memory_update("xiaozhi", "add", "第二条记录：NAS 盘位温度报警阈值 50 度", None, None)
            .await
            .unwrap();

        // Revert first entry ONLY — second entry MUST survive!
        let reverted = layers.revert_journal("xiaozhi", &j_first).unwrap();
        assert!(!reverted.content.contains("第一条记录"));
        assert!(reverted.content.contains("第二条记录：NAS 盘位温度报警阈值 50 度"));
    }

    #[tokio::test]
    async fn forget_word_boundary_does_not_corrupt_unrelated_ascii_words() {
        let (_dir, _cfg, _storage, layers) = test_layers();

        layers
            .apply_memory_update("xiaozhi", "add", "内网网关 IP 地址 192.168.1.1", None, None)
            .await
            .unwrap();
        layers
            .apply_memory_update("xiaozhi", "add", "部署脚本 script 位于 /share/scripts", None, None)
            .await
            .unwrap();

        layers
            .apply_memory_update("xiaozhi", "forget", "ip", None, None)
            .await
            .unwrap();

        let mem = layers.read_bot_file("xiaozhi", "MEMORY.md").unwrap();
        assert!(!mem.content.contains("192.168.1.1"));
        assert!(mem.content.contains("script"));
    }

    #[tokio::test]
    async fn until_expiry_filters_prompt_and_archives_on_tidy() {
        let (_dir, _cfg, _storage, layers) = test_layers();

        layers
            .apply_memory_update_scoped(MemoryUpdateRequest {
                bot_id: "xiaozhi",
                thread_id: None,
                thread_is_direct_non_main: false,
                action: "add",
                content: "临时任务：周五前检查备份盘",
                match_text: None,
                category: None,
                scope: None,
                topic: None,
                until: Some("2020-01-01"),
            })
            .await
            .unwrap();

        let report = layers.tidy_bot_memory("xiaozhi").unwrap();
        assert_eq!(report.expired_archived, 1);

        let mem = layers.read_bot_file("xiaozhi", "MEMORY.md").unwrap();
        assert!(!mem.content.contains("检查备份盘"));
        let arch = layers.read_bot_file("xiaozhi", "memory/archive.md").unwrap();
        assert!(arch.content.contains("检查备份盘"));
    }

    #[tokio::test]
    async fn derived_fts5_index_syncs_topics_and_cleans_deleted_files() {
        let (_dir, _cfg, storage, layers) = test_layers();

        layers
            .apply_memory_update_scoped(MemoryUpdateRequest {
                bot_id: "xiaozhi",
                thread_id: None,
                thread_is_direct_non_main: false,
                action: "add",
                content: "家庭影院使用 Jellyfin 硬解转码",
                match_text: None,
                category: None,
                scope: Some("topic"),
                topic: Some("media-server"),
                until: None,
            })
            .await
            .unwrap();

        let hits = storage
            .with_messages_read(|c| messages_repo::search_memory_fts(c, "xiaozhi", "Jellyfin 硬解", false, 4))
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "memory/media-server.md");

        // Deleting the topic file must immediately remove it from FTS5 index (no ghost recall)
        layers.delete_bot_file("xiaozhi", "memory/media-server.md").unwrap();
        let hits_after = storage
            .with_messages_read(|c| messages_repo::search_memory_fts(c, "xiaozhi", "Jellyfin 硬解", false, 4))
            .unwrap();
        assert!(hits_after.is_empty());
    }

    #[test]
    fn extract_until_date_handles_multibyte_utf8_without_panic() {
        assert_eq!(extract_until_date("- 记得提醒我 until 明天晚上再去处理"), None);
        assert_eq!(extract_until_date("- 备注 until 中文12345678"), None);
        assert_eq!(
            extract_until_date("- 临时任务 until 2026-12-31 到期"),
            NaiveDate::from_ymd_opt(2026, 12, 31)
        );
        let stripped = strip_expired_lines(
            "- 记住 until 明天晚上再看\n- 过期 until 2020-01-01\n",
            NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        );
        assert!(stripped.contains("明天晚上再看"));
        assert!(!stripped.contains("2020-01-01"));
    }

    #[test]
    fn rejects_invalid_bot_id_traversal() {
        let (_dir, _cfg, _storage, layers) = test_layers();
        assert!(layers.read_bot_file("/etc", "MEMORY.md").is_err());
        assert!(layers.read_bot_file("../escape", "MEMORY.md").is_err());
        assert!(layers.write_bot_file("/tmp/pwn", "MEMORY.md", "bad", None, "edit").is_err());
        assert!(layers.delete_bot_file("../escape", "memory/foo.md").is_err());
        assert!(layers.list_bot_topics("../escape").is_err());
        assert!(layers.tidy_bot_memory("../escape").is_err());
        assert!(layers.sync_bot_memory_index("../escape").is_err());
    }
}
