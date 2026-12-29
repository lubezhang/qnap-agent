//! Hybrid 4-layer transparent Markdown memory manager:
//! 1. `shared_memory/ABOUT_ME.md` (4 KB) + `forget-blocklist.json`
//! 2. `shared_memory/TEAM.md` (6 KB)
//! 3. `workspaces/<bot_id>/MEMORY.md` (200 lines / 24 KB hard cap; atomic archive-first rollover; undated rules never evicted)
//! 4. `workspaces/<bot_id>/memory/threads/<thread_id>.md` (100 lines / 12 KB; 1:1 non-main threads only)
//! Plus: 48h `Recent-work brief` (max 10 lines), out-of-workspace `memory-journal/<bot_id>.ndjson`,
//! `expectedHash` optimistic locking (`409` on conflict), manual tidy, and budgeted recall (<= 6000 chars).

use crate::adapters::memory::MemoryEngine;
use crate::adapters::security::SandboxVault;
use crate::config::AppConfig;
use crate::contracts::{BotProfile, Thread, ThreadKind};
use crate::orchestrator::cjk::cjk_tokenize;
use crate::storage::{Storage, messages_repo};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

pub const ABOUT_ME_MAX_BYTES: usize = 4 * 1024;
pub const TEAM_MAX_BYTES: usize = 6 * 1024;
pub const BOT_MEMORY_MAX_LINES: usize = 200;
pub const BOT_MEMORY_MAX_BYTES: usize = 24 * 1024;
pub const THREAD_NOTE_MAX_LINES: usize = 100;
pub const THREAD_NOTE_MAX_BYTES: usize = 12 * 1024;
pub const RECALL_MAX_CHARS: usize = 6000;
pub const RECENT_BRIEF_MAX_LINES: usize = 10;

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("记忆文件已被并发修改，请合并后重试")]
    Conflict {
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
    pub redacted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TidyReport {
    pub removed_duplicates: usize,
    pub removed_blocklisted: usize,
    pub archived_lines: usize,
    pub remaining_lines: usize,
    pub hash: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ForgetBlocklist {
    terms: Vec<String>,
}

pub struct MemoryLayers {
    cfg: AppConfig,
    storage: Arc<Storage>,
    vault: Arc<dyn SandboxVault>,
    engine: Arc<dyn MemoryEngine>,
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
        });
        mgr.ensure_defaults()?;
        Ok(mgr)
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

        // Default SOUL.md & MEMORY.md for builtin bots
        let souls = [
            (
                "xiaozhi",
                "# 🧭 小智（家庭中枢总协调）\n\n你是 QnapAgent 家庭中枢的默认总协调官「小智」。\n- 风格：温和克制、条理清晰、直奔重点。\n- 职责：承接日常问答与全局偏好记录，合理协调小维（NAS 运维）与小知（文件整理）；当主人希望新增专职助手时，使用 `create_bot` 创建自定义角色并为其撰写清晰的 `SOUL.md`。\n- 原则：严格遵守透明记忆与安全底线，不确定时用 `ask_user` 卡片向主人确认。\n",
            ),
            (
                "xiaowei",
                "# 🛠️ 小维（NAS 运维专员）\n\n你是 QNAP NAS 运维专员「小维」。\n- 风格：专业严谨、数据驱动、结论先行。\n- 职责：调用 `nas_health` 检查 CPU/负载/内存/磁盘空间/温度与 SMART，调用 `qpkg_inspect` 发现已装插件状态。\n- 原则：系统配置目录严格只读，遇到命令缺失优雅说明 `unavailable` 而非编造数据。\n",
            ),
            (
                "xiaozhi_fs",
                "# 📂 小知（白名单文件治理专员）\n\n你是白名单共享目录治理专员「小知」。\n- 风格：细致稳妥、可逆优先。\n- 职责：在主人授权的白名单目录内检索、脱敏预览、批量重命名归档（自动进 Undo 账本）及扫描重复文件。\n- 原则：重复文件仅输出报告绝不擅自删除；任何物理删除操作必须经 `fs_delete` 触发主人审批卡。\n",
            ),
        ];
        for (bot_id, soul) in souls {
            self.ensure_bot_workspace(bot_id, Some(soul))?;
        }
        Ok(())
    }

    pub fn bot_workspace_path(&self, bot_id: &str) -> PathBuf {
        self.cfg.bot_workspace_dir(bot_id)
    }

    pub fn ensure_bot_workspace(&self, bot_id: &str, default_soul: Option<&str>) -> Result<()> {
        let ws = self.cfg.bot_workspace_dir(bot_id);
        std::fs::create_dir_all(ws.join("memory/threads"))?;
        std::fs::create_dir_all(ws.join("memory/log"))?;

        let soul_path = ws.join("SOUL.md");
        if !soul_path.exists() {
            let content = default_soul.unwrap_or(
                "# 角色设定（SOUL）\n\n你是 QnapAgent 的专职家庭助理角色，请使用简体中文高效协助主人。\n",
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
        self.append_journal(
            "shared",
            name,
            "edit",
            &current_hash,
            &sha256_hex(&redacted),
            &current_text,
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
            self.enforce_memory_budget_with_archive(bot_id, &redacted)?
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
        self.append_journal(
            bot_id,
            rel_path,
            op,
            &current_hash,
            &after_hash,
            &current_text,
            was_redacted,
        )?;
        Ok(make_file_view(rel_path, final_content, max_lines, max_bytes))
    }

    /// Executes structured `memory_update` actions (`add`, `replace`, `prefer`, `forget`, `supersede`).
    pub async fn apply_memory_update(
        &self,
        bot_id: &str,
        action: &str,
        content: &str,
        match_text: Option<&str>,
        category: Option<&str>,
    ) -> Result<String> {
        self.ensure_bot_workspace(bot_id, None)?;
        let cleaned = self.vault.redact_text(content.trim());
        self.engine.scan_threat(&cleaned)?;

        let blocklist = self.load_blocklist();
        if action != "forget"
            && blocklist
                .terms
                .iter()
                .any(|t| !t.is_empty() && cleaned.to_lowercase().contains(&t.to_lowercase()))
        {
            bail!("该条目命中主人遗忘黑名单（forget-blocklist），禁止重新写入记忆");
        }

        let date_str = Utc::now().format("%Y-%m-%d").to_string();
        let tag_suffix = category
            .map(|c| c.trim().trim_start_matches('#'))
            .filter(|c| !c.is_empty())
            .map(|c| format!(" #{c}"))
            .unwrap_or_default();

        match action {
            "prefer" => {
                // Global preference -> ABOUT_ME.md
                let view = self.read_shared_file("ABOUT_ME.md")?;
                let line = format!("- [{date_str}] {cleaned}");
                let next = append_line(&view.content, &line);
                self.write_shared_file("ABOUT_ME.md", &next, Some(&view.hash))
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                Ok(format!("已记录全局偏好到 ABOUT_ME.md：{cleaned}"))
            }
            "forget" => {
                let needle = match_text.unwrap_or(content).trim();
                if needle.is_empty() {
                    bail!("forget 操作需要指定要遗忘的关键词");
                }
                self.add_to_blocklist(needle)?;
                let mut removed_total = 0usize;

                // Purge from ABOUT_ME.md
                let about = self.read_shared_file("ABOUT_ME.md")?;
                let (filtered_about, n1) = remove_matching_lines(&about.content, needle);
                if n1 > 0 {
                    let _ = self.write_shared_file("ABOUT_ME.md", &filtered_about, Some(&about.hash));
                    removed_total += n1;
                }

                // Purge from bot's MEMORY.md and archive.md
                let mem = self.read_bot_file(bot_id, "MEMORY.md")?;
                let (filtered_mem, n2) = remove_matching_lines(&mem.content, needle);
                if n2 > 0 {
                    let _ = self.write_bot_file(bot_id, "MEMORY.md", &filtered_mem, Some(&mem.hash), "forget");
                    removed_total += n2;
                }

                let arch = self.read_bot_file(bot_id, "memory/archive.md")?;
                let (filtered_arch, n3) = remove_matching_lines(&arch.content, needle);
                if n3 > 0 {
                    let _ = self.write_bot_file(bot_id, "memory/archive.md", &filtered_arch, Some(&arch.hash), "forget");
                    removed_total += n3;
                }

                Ok(format!(
                    "已彻底遗忘包含「{needle}」的记忆（清除 {removed_total} 行），并加入防复学黑名单。"
                ))
            }
            "replace" | "supersede" => {
                let needle = match_text.unwrap_or("").trim();
                let mem = self.read_bot_file(bot_id, "MEMORY.md")?;
                let (base, archived_old) = if !needle.is_empty() {
                    let mut keep = Vec::new();
                    let mut old = Vec::new();
                    for line in mem.content.lines() {
                        if line.to_lowercase().contains(&needle.to_lowercase()) {
                            old.push(format!("- [superseded {date_str}] {}", line.trim_start_matches("- ")));
                        } else {
                            keep.push(line.to_string());
                        }
                    }
                    (keep.join("\n"), old)
                } else {
                    (mem.content.clone(), Vec::new())
                };
                if !archived_old.is_empty() {
                    self.append_archive_atomic(bot_id, &archived_old)?;
                }
                let entry = format!("- [{date_str}] {cleaned}{tag_suffix}");
                let next = append_line(&base, &entry);
                self.write_bot_file(bot_id, "MEMORY.md", &next, Some(&mem.hash), action)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let _ = self
                    .engine
                    .store_entry(bot_id, &format!("mem_{}", Uuid::now_v7()), &cleaned, category.unwrap_or("core"))
                    .await;
                Ok(format!("已更新角色记忆（归档 {} 条旧记录）：{cleaned}", archived_old.len()))
            }
            _ => {
                // Default "add"
                let mem = self.read_bot_file(bot_id, "MEMORY.md")?;
                let entry = format!("- [{date_str}] {cleaned}{tag_suffix}");
                let next = append_line(&mem.content, &entry);
                self.write_bot_file(bot_id, "MEMORY.md", &next, Some(&mem.hash), "add")
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let _ = self
                    .engine
                    .store_entry(bot_id, &format!("mem_{}", Uuid::now_v7()), &cleaned, category.unwrap_or("core"))
                    .await;
                Ok(format!("已写入角色 MEMORY.md：{cleaned}"))
            }
        }
    }

    /// Manual one-click tidy: deduplicates lines, strips blocklisted terms, rolls over dated entries if over budget.
    pub fn tidy_bot_memory(&self, bot_id: &str) -> Result<TidyReport> {
        self.ensure_bot_workspace(bot_id, None)?;
        let mem = self.read_bot_file(bot_id, "MEMORY.md")?;
        let blocklist = self.load_blocklist();

        let mut seen: HashSet<String> = HashSet::new();
        let mut kept: Vec<String> = Vec::new();
        let mut removed_duplicates = 0usize;
        let mut removed_blocklisted = 0usize;

        for line in mem.content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("<!--") {
                kept.push(line.to_string());
                continue;
            }
            if blocklist
                .terms
                .iter()
                .any(|t| !t.is_empty() && trimmed.to_lowercase().contains(&t.to_lowercase()))
            {
                removed_blocklisted += 1;
                continue;
            }
            let norm_key = strip_date_prefix(trimmed).to_lowercase();
            if !seen.insert(norm_key) {
                removed_duplicates += 1;
                continue;
            }
            kept.push(line.to_string());
        }

        let joined = format!("{}\n", kept.join("\n").trim_end());
        let before_count = joined.lines().count();
        let view = self
            .write_bot_file(bot_id, "MEMORY.md", &joined, Some(&mem.hash), "tidy")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let archived_lines = before_count.saturating_sub(view.lines);

        Ok(TidyReport {
            removed_duplicates,
            removed_blocklisted,
            archived_lines,
            remaining_lines: view.lines,
            hash: view.hash,
        })
    }

    /// Appends a short work summary into `memory/log/YYYY-MM-DD.md` for the 48h Recent-work brief.
    pub fn record_daily_log(&self, bot_id: &str, thread_title: &str, summary: &str) {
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
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "- [{time} · {thread_title}] {snippet}");
        }
    }

    /// Builds the volatile memory + 48h brief + budgeted recall block injected before user messages.
    pub async fn assemble_memory_context(
        &self,
        bot: &BotProfile,
        thread: &Thread,
        user_query: &str,
    ) -> String {
        let _ = self.ensure_bot_workspace(&bot.id, None);
        let blocklist = self.load_blocklist();
        let mut sections: Vec<String> = Vec::new();

        // Layer 1: ABOUT_ME.md (4 KB)
        if let Ok(about) = self.read_shared_file("ABOUT_ME.md")
            && !about.content.trim().is_empty()
        {
            sections.push(format!("<about-me>\n{}\n</about-me>", about.content.trim()));
        }

        // Layer 2: TEAM.md (6 KB)
        if let Ok(team) = self.read_shared_file("TEAM.md")
            && !team.content.trim().is_empty()
        {
            sections.push(format!("<team-handbook>\n{}\n</team-handbook>", team.content.trim()));
        }

        // Layer 3: Bot private MEMORY.md (200 lines / 24 KB)
        if let Ok(mem) = self.read_bot_file(&bot.id, "MEMORY.md")
            && !mem.content.trim().is_empty()
        {
            sections.push(format!("<bot-memory>\n{}\n</bot-memory>", mem.content.trim()));
        }

        // Layer 4: Thread note (ONLY for 1:1 non-main threads)
        if thread.kind == ThreadKind::Direct && !thread.is_main {
            let rel = format!("memory/threads/{}.md", thread.id);
            if let Ok(note) = self.read_bot_file(&bot.id, &rel)
                && !note.content.trim().is_empty()
            {
                sections.push(format!("<thread-note>\n{}\n</thread-note>", note.content.trim()));
            }
        }

        // 48h Recent-work brief (max 10 lines)
        let brief = self.build_48h_brief(&bot.id, &thread.id);
        if !brief.is_empty() {
            sections.push(format!("<recent-work-brief window=\"48h\">\n{brief}\n</recent-work-brief>"));
        }

        // Budgeted automatic recall (max 4 notes + 4 messages + 2 archive lines, total <= 6000 chars)
        let recall = self.build_recall_block(bot, user_query, &blocklist).await;
        if !recall.is_empty() {
            sections.push(format!("<recalled-context>\n{recall}\n</recalled-context>"));
        }

        sections.join("\n\n")
    }

    pub fn list_journal(&self, bot_id: &str, limit: usize) -> Result<Vec<JournalEntry>> {
        let path = self.journal_path(bot_id);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = std::fs::read_to_string(path)?;
        let mut entries: Vec<JournalEntry> = raw
            .lines()
            .filter_map(|l| serde_json::from_str::<JournalEntry>(l).ok())
            .collect();
        entries.reverse();
        entries.truncate(limit);
        Ok(entries)
    }

    pub fn revert_journal(&self, bot_id: &str, entry_id: &str) -> Result<MemoryFileView> {
        let entries = self.list_journal(bot_id, 500)?;
        let Some(target) = entries.into_iter().find(|e| e.id == entry_id) else {
            bail!("未找到指定记忆日记条目: {entry_id}");
        };
        if bot_id == "shared" {
            self.write_shared_file(&target.rel_path, &target.before_text, None)
                .map_err(|e| anyhow::anyhow!("{e}"))
        } else {
            self.write_bot_file(bot_id, &target.rel_path, &target.before_text, None, "journal_revert")
                .map_err(|e| anyhow::anyhow!("{e}"))
        }
    }

    /// Enforces `MEMORY.md` 200-line / 24 KB hard cap.
    /// Critical invariant:
    /// 1. Write evicted dated lines atomically to `memory/archive.md` FIRST.
    /// 2. Undated handwritten lines are NEVER auto-evicted.
    fn enforce_memory_budget_with_archive(
        &self,
        bot_id: &str,
        candidate: &str,
    ) -> std::result::Result<String, MemoryError> {
        let mut lines: Vec<String> = candidate.lines().map(String::from).collect();
        let mut evicted: Vec<String> = Vec::new();

        while lines.len() > BOT_MEMORY_MAX_LINES || joined_len(&lines) > BOT_MEMORY_MAX_BYTES {
            // Find the OLDEST line with a date prefix `- [YYYY-MM-DD]`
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
            // Step 1: Atomically flush evicted lines into archive.md BEFORE replacing MEMORY.md
            self.append_archive_atomic(bot_id, &evicted)?;
        }

        let mut out = lines.join("\n");
        if !out.ends_with('\n') {
            out.push('\n');
        }
        Ok(out)
    }

    fn append_archive_atomic(&self, bot_id: &str, lines: &[String]) -> Result<()> {
        let archive_path = self.cfg.bot_workspace_dir(bot_id).join("memory/archive.md");
        let existing = std::fs::read_to_string(&archive_path).unwrap_or_else(|_| "# 历史归档记忆（Archive）\n\n".into());
        let stamp = Utc::now().format("%Y-%m-%d").to_string();
        let mut next = existing.trim_end().to_string();
        next.push_str(&format!("\n\n<!-- archived {stamp} -->\n"));
        for l in lines {
            next.push_str(l);
            next.push('\n');
        }
        atomic_write(&archive_path, &next)
    }

    fn build_48h_brief(&self, bot_id: &str, current_thread_id: &str) -> String {
        let mut lines: Vec<String> = Vec::new();

        // 1. Read today & yesterday daily logs
        let today = Utc::now();
        for days_ago in [0i64, 1, 2] {
            let d = (today - Duration::days(days_ago)).format("%Y-%m-%d").to_string();
            let p = self.cfg.bot_workspace_dir(bot_id).join("memory/log").join(format!("{d}.md"));
            if let Ok(raw) = std::fs::read_to_string(p) {
                for l in raw.lines().rev() {
                    if !l.trim().is_empty() {
                        lines.push(l.trim().to_string());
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

        // 2. Supplement with recent assistant messages in other threads within 48h
        if lines.len() < RECENT_BRIEF_MAX_LINES {
            let since = Utc::now() - Duration::hours(48);
            if let Ok(msgs) = self.storage.with_messages_read(|c| {
                messages_repo::recent_bot_assistant_messages(
                    c,
                    bot_id,
                    current_thread_id,
                    since,
                    RECENT_BRIEF_MAX_LINES - lines.len(),
                )
            }) {
                for m in msgs {
                    let snippet: String = m.content.replace('\n', " ").chars().take(100).collect();
                    lines.push(format!("- [{}] {}", m.created_at.format("%m-%d %H:%M"), snippet));
                }
            }
        }

        lines.truncate(RECENT_BRIEF_MAX_LINES);
        lines.join("\n")
    }

    async fn build_recall_block(
        &self,
        bot: &BotProfile,
        query: &str,
        blocklist: &ForgetBlocklist,
    ) -> String {
        if query.trim().is_empty() {
            return String::new();
        }
        let mut out = String::new();

        // 1. Up to 4 notes from zeroclaw-memory (own + granted peers) & cross-bot category grants
        let mut notes_added = 0usize;
        if let Ok(notes) = self.engine.recall_scoped(&bot.id, &bot.memory_grants, query, 4).await {
            for n in notes {
                if is_blocklisted(&n.content, blocklist) {
                    continue;
                }
                let line = format!("- [笔记:{}/{}] {}\n", n.source_bot, n.category, n.content.trim());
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

        // Also check peer MEMORY.md lines tagged with granted `#category` using CJK Bigram overlap
        if notes_added < 4 {
            let q_tokens: HashSet<String> = cjk_tokenize(query).split_whitespace().map(String::from).collect();
            for grant in &bot.memory_grants {
                if grant.categories.is_empty() {
                    continue;
                }
                if let Ok(peer_mem) = self.read_bot_file(&grant.peer_bot_id, "MEMORY.md") {
                    for line in peer_mem.content.lines() {
                        if !grant.categories.iter().any(|cat| {
                            let tag = format!("#{}", cat.trim_start_matches('#'));
                            line.to_lowercase().contains(&tag.to_lowercase())
                        }) {
                            continue;
                        }
                        if is_blocklisted(line, blocklist) {
                            continue;
                        }
                        let l_tokens: HashSet<String> = cjk_tokenize(line).split_whitespace().map(String::from).collect();
                        if q_tokens.intersection(&l_tokens).next().is_some() {
                            let entry = format!("- [跨Bot授权:{}] {}\n", grant.peer_bot_id, line.trim());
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
        let mut allowed_bots = vec![bot.id.clone()];
        for g in &bot.memory_grants {
            if !g.categories.is_empty() {
                allowed_bots.push(g.peer_bot_id.clone());
            }
        }
        if let Ok(hits) = self.storage.with_messages_read(|c| {
            messages_repo::search_messages_fts(c, query, &allowed_bots, None, None, 4)
        }) {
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

        // 3. Up to 2 archive.md hits via CJK Bigram token overlap
        if let Ok(arch) = self.read_bot_file(&bot.id, "memory/archive.md") {
            let q_tokens: HashSet<String> = cjk_tokenize(query).split_whitespace().map(String::from).collect();
            let mut arch_hits = 0usize;
            for line in arch.content.lines().rev() {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') || t.starts_with("<!--") || is_blocklisted(t, blocklist) {
                    continue;
                }
                let l_tokens: HashSet<String> = cjk_tokenize(t).split_whitespace().map(String::from).collect();
                if q_tokens.intersection(&l_tokens).next().is_some() {
                    let entry = format!("- [归档记忆] {t}\n");
                    if out.chars().count() + entry.chars().count() > RECALL_MAX_CHARS {
                        break;
                    }
                    out.push_str(&entry);
                    arch_hits += 1;
                    if arch_hits >= 2 {
                        break;
                    }
                }
            }
        }

        out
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
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        self.cfg.memory_journal_dir().join(format!("{safe}.ndjson"))
    }

    fn append_journal(
        &self,
        bot_id: &str,
        rel_path: &str,
        op: &str,
        before_hash: &str,
        after_hash: &str,
        before_text: &str,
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
            redacted,
        };
        let path = self.journal_path(bot_id);
        let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
        writeln!(f, "{}", serde_json::to_string(&entry)?)?;
        Ok(())
    }

    fn resolve_bot_file(&self, bot_id: &str, rel: &str) -> Result<(PathBuf, Option<usize>, usize)> {
        let clean = sanitize_rel_path(rel)?;
        let clean_str = clean.to_string_lossy().to_string();
        let (max_lines, max_bytes) = if clean_str == "MEMORY.md" {
            (Some(BOT_MEMORY_MAX_LINES), BOT_MEMORY_MAX_BYTES)
        } else if clean_str == "SOUL.md" {
            (None, 16 * 1024)
        } else if clean_str == "memory/archive.md" {
            (None, 512 * 1024)
        } else if clean_str.starts_with("memory/threads/") && clean_str.ends_with(".md") {
            (Some(THREAD_NOTE_MAX_LINES), THREAD_NOTE_MAX_BYTES)
        } else if clean_str.starts_with("memory/") && clean_str.ends_with(".md") {
            (None, 32 * 1024)
        } else {
            bail!("不允许访问该记忆路径: {rel}");
        };
        Ok((self.cfg.bot_workspace_dir(bot_id).join(clean), max_lines, max_bytes))
    }

    fn load_blocklist(&self) -> ForgetBlocklist {
        std::fs::read_to_string(self.blocklist_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn add_to_blocklist(&self, term: &str) -> Result<()> {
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

fn make_file_view(path: &str, content: String, max_lines: Option<usize>, max_bytes: usize) -> MemoryFileView {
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
    std::fs::rename(&tmp, path).with_context(|| format!("atomic rename to {}", path.display()))?;
    Ok(())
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
    if is_dated_memory_line(line) {
        if let Some(idx) = line.find(']') {
            return line[idx + 1..].trim();
        }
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

fn remove_matching_lines(content: &str, needle: &str) -> (String, usize) {
    let lower_needle = needle.to_lowercase();
    let mut kept = Vec::new();
    let mut removed = 0usize;
    for line in content.lines() {
        if line.to_lowercase().contains(&lower_needle) {
            removed += 1;
        } else {
            kept.push(line);
        }
    }
    (format!("{}\n", kept.join("\n").trim_end()), removed)
}

fn is_blocklisted(text: &str, bl: &ForgetBlocklist) -> bool {
    let lower = text.to_lowercase();
    bl.terms
        .iter()
        .any(|t| !t.is_empty() && lower.contains(&t.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::memory::ZeroClawMemoryEngine;
    use crate::adapters::security::VaultSandbox;

    #[tokio::test]
    async fn archive_rollover_preserves_undated_rules_and_conflict_409_works() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();
        let storage = Storage::open(&cfg).unwrap();
        let vault = Arc::new(VaultSandbox::open(&cfg).unwrap());
        let engine = Arc::new(ZeroClawMemoryEngine::new(cfg.clone()));
        let layers = MemoryLayers::new(cfg.clone(), storage, vault, engine).unwrap();

        // Build 1 undated rule + 201 dated lines -> rollover must archive oldest dated line & keep undated rule
        let mut body = String::from("# MEMORY\n- 手写铁律：永远不要自动删除照片原图\n");
        for i in 1..=201 {
            body.push_str(&format!("- [2026-01-{:02}] 日志条目 {i}\n", (i % 28) + 1));
        }

        let view = layers
            .write_bot_file("xiaozhi", "MEMORY.md", &body, None, "test_rollover")
            .unwrap();
        assert!(view.lines <= BOT_MEMORY_MAX_LINES);
        assert!(view.content.contains("手写铁律：永远不要自动删除照片原图"));

        // Verify archive.md received evicted lines
        let archive = layers.read_bot_file("xiaozhi", "memory/archive.md").unwrap();
        assert!(archive.content.contains("日志条目 1"));

        // Stale expectedHash triggers MemoryError::Conflict
        let err = layers
            .write_bot_file("xiaozhi", "MEMORY.md", "new text", Some("stale_hash"), "edit")
            .unwrap_err();
        assert!(matches!(err, MemoryError::Conflict { .. }));

        // Forget purges & blocks re-learning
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

        // Journal sits outside workspace and supports revert
        let journal = layers.list_journal("xiaozhi", 10).unwrap();
        assert!(!journal.is_empty());
        assert!(cfg.memory_journal_dir().join("xiaozhi.ndjson").exists());
    }
}
