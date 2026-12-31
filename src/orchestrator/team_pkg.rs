//! Portable `.md` Team Package Export / Preview / Import (PRD §2.2):
//! - Exports selected bots (profile + SOUL.md), rooms, and routine templates as a single
//!   human-readable, Git-friendly Markdown file.
//! - Hard privacy & security guarantees:
//!   1. NEVER exports chat history, personal/shared memory files, local whitelist paths,
//!      provider bindings, or any vault credentials.
//!   2. Runs vault redaction + secret pattern scrub on all exported text.
//!   3. Import NEVER overwrites existing bots (conflicts receive a fresh ID + `(导入)` suffix).
//!   4. Every imported routine is unconditionally forced to `enabled = false` (paused).

use crate::adapters::security::SandboxVault;
use crate::contracts::{
    ApprovalMode, BotProfile, Room, RoutineDeliveryMode, RoutineOverlapPolicy, RoutineRecord,
    RoutineSchedule, RoutingMode, Thread, ThreadKind,
};
use crate::orchestrator::memory_layers::MemoryLayers;
use crate::storage::{Storage, core_repo};
use crate::tools::ToolRegistry;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use uuid::Uuid;

pub const TEAM_PACKAGE_FORMAT: &str = "qnap-agent-team-v1";
pub const MAX_TEAM_PACKAGE_BYTES: usize = 2 * 1024 * 1024; // 2 MiB
const MAX_BOTS_PER_IMPORT: usize = 40;
const MAX_ROOMS_PER_IMPORT: usize = 30;
const MAX_ROUTINES_PER_IMPORT: usize = 60;

#[derive(Debug, Clone, Deserialize, Default)]
pub struct TeamExportRequest {
    #[serde(default)]
    pub bot_ids: Vec<String>,
    #[serde(default)]
    pub room_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub include_routines: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableBotSpec {
    pub source_id: String,
    pub name: String,
    pub emoji: String,
    pub color: String,
    pub role_summary: String,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub thinking_level: Option<String>,
    #[serde(default = "default_approval_full")]
    pub approval_mode: ApprovalMode,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default = "default_true")]
    pub memory_enabled: bool,
    #[serde(default)]
    pub auto_upkeep_enabled: bool,
    #[serde(default)]
    pub room_capture_enabled: bool,
}

fn default_approval_full() -> ApprovalMode {
    ApprovalMode::Full
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableRoomSpec {
    pub source_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub group_name: Option<String>,
    pub lead_bot_id: String,
    #[serde(default = "default_routing_lead")]
    pub routing_mode: RoutingMode,
    pub member_bot_ids: Vec<String>,
}

fn default_routing_lead() -> RoutingMode {
    RoutingMode::Lead
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableRoutineSpec {
    pub name: String,
    pub bot_id: String,
    pub schedule: RoutineSchedule,
    pub prompt: String,
    #[serde(default)]
    pub delivery_mode: RoutineDeliveryMode,
    #[serde(default)]
    pub overlap: RoutineOverlapPolicy,
    #[serde(default)]
    pub continuity: bool,
    /// Always serialized as `false`; unconditionally ignored and forced `false` on import.
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PortableManifest {
    format: String,
    exported_at: String,
    #[serde(default)]
    app_version: String,
    #[serde(default)]
    bots: Vec<PortableBotSpec>,
    #[serde(default)]
    rooms: Vec<PortableRoomSpec>,
    #[serde(default)]
    routines: Vec<PortableRoutineSpec>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TeamExportSummary {
    pub bot_count: usize,
    pub room_count: usize,
    pub routine_count: usize,
    pub excludes_chat_history: bool,
    pub excludes_memory_files: bool,
    pub excludes_credentials: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TeamExportResponse {
    pub filename: String,
    pub markdown: String,
    pub summary: TeamExportSummary,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewBotItem {
    pub source_id: String,
    pub target_id: String,
    pub name: String,
    pub target_name: String,
    pub emoji: String,
    pub color: String,
    pub role_summary: String,
    pub allowed_tools: Vec<String>,
    pub dropped_tools: Vec<String>,
    pub soul_chars: usize,
    pub id_conflict: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewRoomItem {
    pub name: String,
    pub routing_mode: RoutingMode,
    pub lead_bot_name: String,
    pub member_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewRoutineItem {
    pub name: String,
    pub bot_name: String,
    pub schedule_summary: String,
    pub forced_paused: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TeamImportSecurityReport {
    pub credentials_stripped: bool,
    pub memory_excluded: bool,
    pub chat_history_excluded: bool,
    pub routines_forced_paused: bool,
    pub suspicious_secret_hits: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TeamImportPreview {
    pub format: String,
    pub bots: Vec<PreviewBotItem>,
    pub rooms: Vec<PreviewRoomItem>,
    pub routines: Vec<PreviewRoutineItem>,
    pub warnings: Vec<String>,
    pub security: TeamImportSecurityReport,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TeamImportApplyRequest {
    pub markdown: String,
    #[serde(default = "default_true")]
    pub import_rooms: bool,
    #[serde(default = "default_true")]
    pub import_routines: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TeamImportApplyResult {
    pub created_bots: Vec<BotProfile>,
    pub created_rooms: Vec<Room>,
    pub created_routines: Vec<RoutineRecord>,
    pub warnings: Vec<String>,
}

struct ParsedPackage {
    manifest: PortableManifest,
    souls: HashMap<String, String>,
    suspicious_secret_hits: usize,
}

fn secret_regexes() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"(?i)\bsk-[a-z0-9_\-]{16,}\b",
            r"(?i)\bsk-ant-[a-z0-9_\-]{16,}\b",
            r"(?i)\bAIza[0-9A-Za-z_\-]{20,}\b",
            r"(?i)\bghp_[A-Za-z0-9]{20,}\b",
            r"(?i)-----BEGIN [A-Z ]*PRIVATE KEY-----",
            r"(?i)\bBearer\s+[A-Za-z0-9._\-]{16,}\b",
            r"(?i)\b(?:cookie|passkey|api[_-]?key)\s*[:=]\s*[^\s,;]{12,}",
        ]
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect()
    })
}

fn scrub_secrets(vault: &dyn SandboxVault, input: &str) -> (String, usize) {
    let mut text = vault.redact_text(input);
    let mut hits = 0usize;
    for re in secret_regexes() {
        let count = re.find_iter(&text).count();
        if count > 0 {
            hits += count;
            text = re.replace_all(&text, "[REDACTED_SECRET]").to_string();
        }
    }
    (text, hits)
}

fn valid_tool_names(tools: &ToolRegistry) -> HashSet<String> {
    tools.all_specs().into_iter().map(|t| t.name).collect()
}

/// Exports selected bots, rooms, and routine templates to a portable Markdown package.
pub fn export_team_package(
    storage: &Storage,
    memory: &MemoryLayers,
    vault: &dyn SandboxVault,
    tools: &ToolRegistry,
    req: &TeamExportRequest,
) -> Result<TeamExportResponse> {
    let all_bots = storage.with_core_read(core_repo::list_bots)?;
    let all_rooms = storage.with_core_read(core_repo::list_rooms)?;
    let all_routines = storage.with_core_read(core_repo::list_routines)?;
    let known_tools = valid_tool_names(tools);

    let selected_bots: Vec<BotProfile> = if req.bot_ids.is_empty() {
        all_bots.into_iter().filter(|b| !b.hidden).collect()
    } else {
        let wanted: HashSet<&str> = req.bot_ids.iter().map(String::as_str).collect();
        all_bots
            .into_iter()
            .filter(|b| wanted.contains(b.id.as_str()))
            .collect()
    };

    if selected_bots.is_empty() {
        bail!("请至少选择 1 个角色用于导出");
    }

    let exported_bot_ids: HashSet<String> = selected_bots.iter().map(|b| b.id.clone()).collect();
    let mut portable_bots = Vec::with_capacity(selected_bots.len());
    let mut souls: Vec<(String, String, String, String)> = Vec::with_capacity(selected_bots.len());

    for b in &selected_bots {
        let (clean_summary, _) = scrub_secrets(vault, &b.role_summary);
        let raw_soul = memory.read_soul(&b.id).unwrap_or_default();
        let (clean_soul, _) = scrub_secrets(vault, &raw_soul);
        let safe_tools: Vec<String> = b
            .allowed_tools
            .iter()
            .filter(|t| known_tools.contains(t.as_str()))
            .cloned()
            .collect();

        portable_bots.push(PortableBotSpec {
            source_id: b.id.clone(),
            name: b.name.clone(),
            emoji: b.emoji.clone(),
            color: b.color.clone(),
            role_summary: clean_summary,
            group_name: b.group_name.clone(),
            thinking_level: b.thinking_level.clone(),
            approval_mode: b.approval_mode,
            allowed_tools: safe_tools,
            memory_enabled: b.memory_enabled,
            auto_upkeep_enabled: b.auto_upkeep_enabled,
            room_capture_enabled: b.room_capture_enabled,
        });
        souls.push((b.id.clone(), b.emoji.clone(), b.name.clone(), clean_soul));
    }

    let selected_rooms: Vec<PortableRoomSpec> = all_rooms
        .into_iter()
        .filter(|r| {
            if !req.room_ids.is_empty() && !req.room_ids.iter().any(|id| id == &r.id) {
                return false;
            }
            r.member_bot_ids.iter().any(|m| exported_bot_ids.contains(m))
        })
        .filter_map(|r| {
            let members: Vec<String> = r
                .member_bot_ids
                .into_iter()
                .filter(|m| exported_bot_ids.contains(m))
                .collect();
            if members.is_empty() {
                return None;
            }
            let lead = if members.iter().any(|m| m == &r.lead_bot_id) {
                r.lead_bot_id
            } else {
                members[0].clone()
            };
            let (clean_desc, _) = scrub_secrets(vault, &r.description);
            Some(PortableRoomSpec {
                source_id: r.id,
                name: r.name,
                description: clean_desc,
                group_name: r.group_name,
                lead_bot_id: lead,
                routing_mode: r.routing_mode,
                member_bot_ids: members,
            })
        })
        .collect();

    let selected_routines: Vec<PortableRoutineSpec> = if req.include_routines {
        all_routines
            .into_iter()
            .filter(|rt| exported_bot_ids.contains(&rt.bot_id))
            .map(|rt| {
                let (clean_prompt, _) = scrub_secrets(vault, &rt.prompt);
                PortableRoutineSpec {
                    name: rt.name,
                    bot_id: rt.bot_id,
                    schedule: rt.schedule,
                    prompt: clean_prompt,
                    delivery_mode: rt.delivery_mode,
                    overlap: rt.overlap,
                    continuity: rt.continuity,
                    enabled: false, // Always exported as paused
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let exported_at = Utc::now().to_rfc3339();
    let manifest = PortableManifest {
        format: TEAM_PACKAGE_FORMAT.into(),
        exported_at: exported_at.clone(),
        app_version: crate::APP_VERSION.into(),
        bots: portable_bots,
        rooms: selected_rooms,
        routines: selected_routines,
    };

    let manifest_json = serde_json::to_string_pretty(&manifest)?;
    let mut md = String::new();
    md.push_str("---\n");
    md.push_str(&format!("format: {TEAM_PACKAGE_FORMAT}\n"));
    md.push_str(&format!("exported_at: {exported_at}\n"));
    md.push_str(&format!("app_version: {}\n", crate::APP_VERSION));
    md.push_str("excludes:\n  - chat_history\n  - memory_files\n  - credentials\n  - local_paths\n");
    md.push_str("---\n\n");
    md.push_str("# QnapAgent 便携团队配置包\n\n");
    md.push_str(
        "> 本文件仅包含角色人设（`SOUL.md`）、群聊编排与定时任务模板，**已彻底剥离全部聊天记录、个人/共享记忆、本机目录白名单与任何密钥凭据**；导入后所有定时任务均默认处于暂停状态。\n\n",
    );
    md.push_str("## 团队清单（Manifest）\n\n");
    md.push_str("````json qnap-agent-manifest\n");
    md.push_str(&manifest_json);
    md.push_str("\n````\n\n");
    md.push_str("## 角色人设（SOUL.md）\n\n");

    for (bot_id, emoji, name, soul) in &souls {
        // Choose fence length strictly longer than any backtick run inside SOUL.md
        let fence = safe_fence_for(soul);
        md.push_str(&format!("### {emoji} {name} (`{bot_id}`)\n\n"));
        md.push_str(&format!("<!-- qnap-agent-soul:{bot_id} -->\n"));
        md.push_str(&format!("{fence}markdown\n"));
        md.push_str(soul.trim_end());
        md.push('\n');
        md.push_str(&format!("{fence}\n\n"));
    }

    let summary = TeamExportSummary {
        bot_count: manifest.bots.len(),
        room_count: manifest.rooms.len(),
        routine_count: manifest.routines.len(),
        excludes_chat_history: true,
        excludes_memory_files: true,
        excludes_credentials: true,
    };
    let date_tag = Utc::now().format("%Y%m%d");
    let filename = format!("qnap-agent-team-{date_tag}.md");

    Ok(TeamExportResponse {
        filename,
        markdown: md,
        summary,
    })
}

fn safe_fence_for(content: &str) -> String {
    let mut max_run = 3usize;
    let mut cur = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            cur += 1;
            if cur > max_run {
                max_run = cur;
            }
        } else {
            cur = 0;
        }
    }
    "`".repeat((max_run + 1).max(4))
}

fn parse_team_markdown(vault: &dyn SandboxVault, markdown: &str) -> Result<ParsedPackage> {
    if markdown.len() > MAX_TEAM_PACKAGE_BYTES {
        bail!("团队配置文件体积超过 2 MB 上限");
    }
    if markdown.trim().is_empty() {
        bail!("团队配置内容为空");
    }

    // Extract the fenced `json qnap-agent-manifest` block (supporting 3+ backticks)
    let manifest_raw = extract_fenced_block_after_tag(markdown, "json qnap-agent-manifest")
        .context("未在 Markdown 中找到 `json qnap-agent-manifest` 清单块，请确认文件为 QnapAgent 导出的团队包")?;

    let mut manifest: PortableManifest =
        serde_json::from_str(&manifest_raw).context("团队清单 JSON 解析失败，请检查格式是否完整")?;

    if manifest.format != TEAM_PACKAGE_FORMAT {
        bail!(
            "不支持的团队包格式版本 `{}`（当前支持 `{}`）",
            manifest.format,
            TEAM_PACKAGE_FORMAT
        );
    }
    if manifest.bots.is_empty() {
        bail!("团队包中不包含任何角色定义");
    }
    if manifest.bots.len() > MAX_BOTS_PER_IMPORT {
        bail!("单次最多导入 {MAX_BOTS_PER_IMPORT} 个角色");
    }
    if manifest.rooms.len() > MAX_ROOMS_PER_IMPORT {
        bail!("单次最多导入 {MAX_ROOMS_PER_IMPORT} 个群聊室");
    }
    if manifest.routines.len() > MAX_ROUTINES_PER_IMPORT {
        bail!("单次最多导入 {MAX_ROUTINES_PER_IMPORT} 个定时任务");
    }

    let mut total_secret_hits = 0usize;
    for b in &mut manifest.bots {
        let (clean, h) = scrub_secrets(vault, &b.role_summary);
        b.role_summary = clean;
        total_secret_hits += h;
    }
    for r in &mut manifest.rooms {
        let (clean, h) = scrub_secrets(vault, &r.description);
        r.description = clean;
        total_secret_hits += h;
    }
    for rt in &mut manifest.routines {
        let (clean, h) = scrub_secrets(vault, &rt.prompt);
        rt.prompt = clean;
        total_secret_hits += h;
        // Unconditionally force paused state
        rt.enabled = false;
    }

    // Extract optional `<!-- qnap-agent-soul:<bot_id> -->` sections
    let mut souls = HashMap::new();
    for b in &manifest.bots {
        let marker = format!("<!-- qnap-agent-soul:{} -->", b.source_id);
        if let Some(pos) = markdown.find(&marker) {
            let after = &markdown[pos + marker.len()..];
            if let Some(body) = extract_next_fenced_block(after) {
                let (clean_soul, h) = scrub_secrets(vault, &body);
                total_secret_hits += h;
                souls.insert(b.source_id.clone(), clean_soul);
            }
        }
    }

    Ok(ParsedPackage {
        manifest,
        souls,
        suspicious_secret_hits: total_secret_hits,
    })
}

fn extract_fenced_block_after_tag(md: &str, tag: &str) -> Option<String> {
    let lines: Vec<&str> = md.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if let Some(rest) = strip_leading_backticks(trimmed) {
            let fence_len = trimmed.len() - rest.len();
            if fence_len >= 3 && rest.trim() == tag {
                let close_fence = "`".repeat(fence_len);
                let mut body = Vec::new();
                i += 1;
                while i < lines.len() {
                    let cur = lines[i].trim();
                    if cur.starts_with(&close_fence) && cur.chars().all(|c| c == '`') {
                        return Some(body.join("\n"));
                    }
                    body.push(lines[i]);
                    i += 1;
                }
                return None;
            }
        }
        i += 1;
    }
    None
}

fn extract_next_fenced_block(slice: &str) -> Option<String> {
    let lines: Vec<&str> = slice.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if let Some(rest) = strip_leading_backticks(trimmed) {
            let fence_len = trimmed.len() - rest.len();
            if fence_len >= 3 {
                let close_fence = "`".repeat(fence_len);
                let mut body = Vec::new();
                i += 1;
                while i < lines.len() {
                    let cur = lines[i].trim();
                    if cur.starts_with(&close_fence) && cur.chars().all(|c| c == '`') {
                        return Some(body.join("\n"));
                    }
                    body.push(lines[i]);
                    i += 1;
                }
                return None;
            }
        }
        // Encountered non-fence content before finding a fence
        return None;
    }
    None
}

fn strip_leading_backticks(s: &str) -> Option<&str> {
    let count = s.chars().take_while(|&c| c == '`').count();
    if count >= 3 {
        Some(&s[count..])
    } else {
        None
    }
}

fn sanitize_imported_bot_id(source_id: &str, existing: &HashSet<String>) -> (String, bool) {
    let base: String = source_id
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(40)
        .collect();
    let valid_base = !base.is_empty()
        && crate::config::is_valid_bot_id(&base)
        && base != "xiaozhi";

    if valid_base && !existing.contains(&base) {
        return (base, false);
    }

    let prefix = if valid_base {
        base.chars().take(28).collect::<String>()
    } else {
        "bot-import".to_string()
    };
    let candidate = format!("{prefix}-{}", &Uuid::new_v4().simple().to_string()[..8]);
    (candidate, true)
}

fn format_schedule_summary(schedule: &RoutineSchedule) -> String {
    match schedule {
        RoutineSchedule::Cron {
            expression,
            timezone,
        } => format!("Cron `{expression}` ({timezone})"),
        RoutineSchedule::Daily { time, timezone, .. } => format!("每日 {time} ({timezone})"),
        RoutineSchedule::Interval { every_minutes, .. } => format!("每 {every_minutes} 分钟"),
        RoutineSchedule::Once { at } => format!("单次 {}", at.format("%Y-%m-%d %H:%M UTC")),
    }
}

/// Validates and previews a team `.md` package without writing anything to storage.
pub fn preview_team_import(
    storage: &Storage,
    vault: &dyn SandboxVault,
    tools: &ToolRegistry,
    markdown: &str,
) -> Result<TeamImportPreview> {
    let parsed = parse_team_markdown(vault, markdown)?;
    let existing_bots = storage.with_core_read(core_repo::list_bots)?;
    let mut occupied_ids: HashSet<String> = existing_bots.iter().map(|b| b.id.clone()).collect();
    let known_tools = valid_tool_names(tools);

    let mut warnings = Vec::new();
    if parsed.suspicious_secret_hits > 0 {
        warnings.push(format!(
            "检测到 {} 处疑似凭据/密钥文本，导入时将自动脱敏替换。",
            parsed.suspicious_secret_hits
        ));
    }

    let mut id_map: HashMap<String, (String, String)> = HashMap::new();
    let mut preview_bots = Vec::new();

    for b in &parsed.manifest.bots {
        let name = b.name.trim();
        let display_name = if name.is_empty() { "未命名角色" } else { name };
        let (target_id, conflict) = sanitize_imported_bot_id(&b.source_id, &occupied_ids);
        occupied_ids.insert(target_id.clone());

        let target_name = if conflict {
            format!("{display_name}（导入）")
        } else {
            display_name.to_string()
        };

        let mut kept_tools = Vec::new();
        let mut dropped_tools = Vec::new();
        let mut stripped_shell = false;
        for t in &b.allowed_tools {
            if t == crate::tools::nas_shell::NAS_SHELL_TOOL_NAME {
                stripped_shell = true;
                dropped_tools.push(t.clone());
            } else if known_tools.contains(t.as_str()) {
                kept_tools.push(t.clone());
            } else {
                dropped_tools.push(t.clone());
            }
        }
        if stripped_shell {
            warnings.push(format!(
                "出于安全策略，角色「{}」中的 `nas_shell` 权限不会随团队包自动授予；导入后如需使用请在机器人设置中单独手动开启。",
                display_name
            ));
        }
        let unknown_dropped: Vec<&String> = dropped_tools
            .iter()
            .filter(|t| t.as_str() != crate::tools::nas_shell::NAS_SHELL_TOOL_NAME)
            .collect();
        if !unknown_dropped.is_empty() {
            warnings.push(format!(
                "角色「{}」包含 {} 个当前环境未注册的工具（{}），导入时将自动忽略。",
                display_name,
                unknown_dropped.len(),
                unknown_dropped
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }

        let soul_chars = parsed
            .souls
            .get(&b.source_id)
            .map(|s| s.chars().count())
            .unwrap_or(0);

        id_map.insert(b.source_id.clone(), (target_id.clone(), target_name.clone()));
        preview_bots.push(PreviewBotItem {
            source_id: b.source_id.clone(),
            target_id,
            name: display_name.to_string(),
            target_name,
            emoji: if b.emoji.trim().is_empty() {
                "🤖".into()
            } else {
                b.emoji.clone()
            },
            color: if b.color.trim().is_empty() {
                "#14B89A".into()
            } else {
                b.color.clone()
            },
            role_summary: b.role_summary.clone(),
            allowed_tools: kept_tools,
            dropped_tools,
            soul_chars,
            id_conflict: conflict,
        });
    }

    let mut preview_rooms = Vec::new();
    for r in &parsed.manifest.rooms {
        let mapped_members: Vec<&(String, String)> = r
            .member_bot_ids
            .iter()
            .filter_map(|mid| id_map.get(mid))
            .collect();
        if mapped_members.is_empty() {
            continue;
        }
        let lead_name = id_map
            .get(&r.lead_bot_id)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| mapped_members[0].1.clone());
        preview_rooms.push(PreviewRoomItem {
            name: r.name.clone(),
            routing_mode: r.routing_mode,
            lead_bot_name: lead_name,
            member_count: mapped_members.len(),
        });
    }

    let mut preview_routines = Vec::new();
    for rt in &parsed.manifest.routines {
        if let Some((_, bname)) = id_map.get(&rt.bot_id) {
            preview_routines.push(PreviewRoutineItem {
                name: rt.name.clone(),
                bot_name: bname.clone(),
                schedule_summary: format_schedule_summary(&rt.schedule),
                forced_paused: true,
            });
        }
    }

    Ok(TeamImportPreview {
        format: parsed.manifest.format,
        bots: preview_bots,
        rooms: preview_rooms,
        routines: preview_routines,
        warnings,
        security: TeamImportSecurityReport {
            credentials_stripped: true,
            memory_excluded: true,
            chat_history_excluded: true,
            routines_forced_paused: true,
            suspicious_secret_hits: parsed.suspicious_secret_hits,
        },
    })
}

/// Applies an import from a portable `.md` team package.
/// Never overwrites existing bots; imported routines are unconditionally paused (`enabled = false`).
pub fn apply_team_import(
    storage: &Storage,
    memory: &MemoryLayers,
    vault: &dyn SandboxVault,
    tools: &ToolRegistry,
    req: &TeamImportApplyRequest,
) -> Result<TeamImportApplyResult> {
    let parsed = parse_team_markdown(vault, &req.markdown)?;
    let existing_bots = storage.with_core_read(core_repo::list_bots)?;
    let mut occupied_ids: HashSet<String> = existing_bots.iter().map(|b| b.id.clone()).collect();
    let known_tools = valid_tool_names(tools);

    let now = Utc::now();
    let mut warnings = Vec::new();
    let mut id_map: HashMap<String, String> = HashMap::new();
    let mut bot_main_threads: HashMap<String, String> = HashMap::new();
    let mut created_bots = Vec::new();
    let mut created_rooms = Vec::new();
    let mut created_routines = Vec::new();

    for b in &parsed.manifest.bots {
        let name = b.name.trim();
        let display_name = if name.is_empty() { "未命名角色" } else { name };
        let (target_id, conflict) = sanitize_imported_bot_id(&b.source_id, &occupied_ids);
        occupied_ids.insert(target_id.clone());

        let target_name = if conflict {
            format!("{display_name}（导入）")
        } else {
            display_name.to_string()
        };

        let safe_tools: Vec<String> = b
            .allowed_tools
            .iter()
            .filter(|t| {
                t.as_str() != crate::tools::nas_shell::NAS_SHELL_TOOL_NAME
                    && known_tools.contains(t.as_str())
            })
            .cloned()
            .collect();

        let group_name = b
            .group_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);

        let bot = BotProfile {
            id: target_id.clone(),
            name: target_name,
            emoji: if b.emoji.trim().is_empty() {
                "🤖".into()
            } else {
                b.emoji.clone()
            },
            color: if b.color.trim().is_empty() {
                "#14B89A".into()
            } else {
                b.color.clone()
            },
            role_summary: b.role_summary.clone(),
            group_name: group_name.clone(),
            provider_id: None,
            model: None,
            thinking_level: b.thinking_level.clone(),
            approval_mode: b.approval_mode,
            allowed_tools: safe_tools,
            allowed_roots: Vec::new(), // Never import host-specific paths
            memory_grants: Vec::new(),
            memory_enabled: b.memory_enabled,
            auto_upkeep_enabled: b.auto_upkeep_enabled,
            room_capture_enabled: b.auto_upkeep_enabled && b.room_capture_enabled,
            pinned: false,
            hidden: false,
            builtin: false,
            created_at: now,
            updated_at: now,
        };

        let thread_id = format!("thread-main-{target_id}");
        let main_thread = Thread {
            id: thread_id.clone(),
            kind: ThreadKind::Direct,
            bot_id: Some(target_id.clone()),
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

        let soul_text = parsed
            .souls
            .get(&b.source_id)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                format!(
                    "# {}\n\n{}\n",
                    bot.name,
                    if bot.role_summary.is_empty() {
                        "专注完成主人的日常与专项任务。"
                    } else {
                        &bot.role_summary
                    }
                )
            });

        memory.ensure_bot_workspace(&bot.id, Some(&soul_text))?;
        storage.with_core_write(|c| {
            if let Some(ref g) = group_name {
                core_repo::ensure_bot_group_exists(c, g)?;
            }
            core_repo::upsert_bot(c, &bot)?;
            core_repo::upsert_thread(c, &main_thread)?;
            Ok(())
        })?;

        id_map.insert(b.source_id.clone(), target_id.clone());
        bot_main_threads.insert(target_id.clone(), thread_id);
        created_bots.push(bot);
    }

    if req.import_rooms {
        for r in &parsed.manifest.rooms {
            let mut members: Vec<String> = r
                .member_bot_ids
                .iter()
                .filter_map(|mid| id_map.get(mid).cloned())
                .collect();
            members.dedup();
            if members.is_empty() {
                continue;
            }
            let lead_id = id_map
                .get(&r.lead_bot_id)
                .filter(|lid| members.contains(*lid))
                .cloned()
                .unwrap_or_else(|| members[0].clone());

            let room_id = format!("room-{}", &Uuid::new_v4().simple().to_string()[..12]);
            let thread_id = format!("thread-{room_id}");
            let room_name = if r.name.trim().is_empty() {
                "导入群聊".to_string()
            } else {
                r.name.trim().to_string()
            };
            let group_name = r
                .group_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);

            let room = Room {
                id: room_id.clone(),
                name: room_name.clone(),
                description: r.description.clone(),
                group_name: group_name.clone(),
                lead_bot_id: lead_id,
                routing_mode: r.routing_mode,
                router_provider_id: None,
                router_model: None,
                member_bot_ids: members,
                thread_id: thread_id.clone(),
                created_at: now,
                updated_at: now,
            };
            let thread = Thread {
                id: thread_id,
                kind: ThreadKind::Room,
                bot_id: None,
                room_id: Some(room_id),
                title: format!("#{room_name}"),
                is_main: true,
                pinned: false,
                archived: false,
                provider_override: None,
                model_override: None,
                thinking_override: None,
                approval_override: None,
                context_reset_at: None,
                created_at: now,
                updated_at: now,
            };

            storage.with_core_write(|c| {
                if let Some(ref g) = group_name {
                    core_repo::ensure_bot_group_exists(c, g)?;
                }
                core_repo::upsert_thread(c, &thread)?;
                core_repo::upsert_room(c, &room)?;
                Ok(())
            })?;
            created_rooms.push(room);
        }
    }

    if req.import_routines {
        for rt in &parsed.manifest.routines {
            let Some(target_bot_id) = id_map.get(&rt.bot_id).cloned() else {
                warnings.push(format!("跳过定时任务「{}」：关联角色未在导入列表中。", rt.name));
                continue;
            };
            let rec = RoutineRecord {
                id: format!("rtn-{}", &Uuid::new_v4().simple().to_string()[..12]),
                name: if rt.name.trim().is_empty() {
                    "导入定时任务".into()
                } else {
                    rt.name.trim().to_string()
                },
                bot_id: target_bot_id.clone(),
                thread_id: bot_main_threads.get(&target_bot_id).cloned(),
                delivery_mode: rt.delivery_mode,
                schedule: rt.schedule.clone(),
                prompt: rt.prompt.clone(),
                enabled: false, // Hard invariant: imported routines start paused
                overlap: rt.overlap,
                continuity: rt.continuity,
                next_run_at: None,
                last_run_at: None,
                last_status: None,
                last_error: None,
                run_count: 0,
                created_by: "team_import".into(),
                created_at: now,
                updated_at: now,
            };
            storage.with_core_write(|c| core_repo::upsert_routine(c, &rec))?;
            created_routines.push(rec);
        }
    }

    let summary_detail = format!(
        "bots={}, rooms={}, routines={} (paused)",
        created_bots.len(),
        created_rooms.len(),
        created_routines.len()
    );
    let _ = storage.with_core_write(|c| {
        core_repo::append_audit(c, "owner", "team.import", "team_pkg", "ok", &summary_detail)
    });

    Ok(TeamImportApplyResult {
        created_bots,
        created_rooms,
        created_routines,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::memory::ZeroClawMemoryEngine;
    use crate::adapters::security::VaultSandbox;
    use crate::config::AppConfig;
    use crate::contracts::{MessageRecord, MessageRole};
    use crate::storage::messages_repo;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn setup_pkg_env() -> (
        PathBuf,
        Arc<Storage>,
        Arc<MemoryLayers>,
        Arc<dyn SandboxVault>,
        Arc<ToolRegistry>,
    ) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-tmp")
            .join(format!("teampkg-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = AppConfig::new(dir.clone(), "127.0.0.1".into(), 8630).unwrap();
        let storage = Storage::open(&cfg).unwrap();
        let vault: Arc<dyn SandboxVault> = Arc::new(VaultSandbox::open(&cfg).unwrap());
        let engine = Arc::new(ZeroClawMemoryEngine::new(cfg.clone()));
        let memory = MemoryLayers::new(cfg, Arc::clone(&storage), Arc::clone(&vault), engine).unwrap();
        let tools = ToolRegistry::with_stage1_tools();
        (dir, storage, memory, vault, tools)
    }

    #[test]
    fn export_excludes_memory_chat_and_secrets_and_import_pauses_routines() {
        let (dir, storage, memory, vault, tools) = setup_pkg_env();

        // Plant a real secret in vault, private memory, and chat history
        vault.set_secret("cred://provider/test", "sk-supersecretkey1234567890").unwrap();
        memory
            .ensure_bot_workspace(
                "xiaozhi",
                Some("# 小智\n\n负责协助 NAS 运维（测试密钥 sk-supersecretkey1234567890 不得泄露）。\n"),
            )
            .unwrap();
        memory
            .write_bot_file(
                "xiaozhi",
                "MEMORY.md",
                "- [2026-12-30] 绝密私人记忆条目_PRIVATE_FACT\n",
                None,
                "edit",
            )
            .unwrap();
        memory
            .write_shared_file("ABOUT_ME.md", "- 绝密主人偏好_OWNER_SECRET\n", None)
            .unwrap();
        let chat_msg = MessageRecord {
            id: Uuid::now_v7().to_string(),
            thread_id: "thread-main-xiaozhi".into(),
            role: MessageRole::User,
            bot_id: None,
            content: "绝密历史对话内容_CHAT_LOG_999".into(),
            reasoning: None,
            metadata: serde_json::json!({}),
            pending_req_id: None,
            created_at: Utc::now(),
        };
        storage
            .with_messages_write(|c| messages_repo::insert_message(c, &chat_msg))
            .unwrap();

        // Add an enabled routine
        let now = Utc::now();
        let rtn = RoutineRecord {
            id: "rtn-daily-check".into(),
            name: "每日硬盘体检".into(),
            bot_id: "xiaozhi".into(),
            thread_id: Some("thread-main-xiaozhi".into()),
            delivery_mode: RoutineDeliveryMode::TargetThread,
            schedule: RoutineSchedule::Interval {
                every_minutes: 60,
                weekdays: vec![],
                window_start: None,
                window_end: None,
                timezone: "Asia/Shanghai".into(),
            },
            prompt: "检查硬盘温度与可用空间".into(),
            enabled: true,
            overlap: RoutineOverlapPolicy::Skip,
            continuity: false,
            next_run_at: Some(now),
            last_run_at: None,
            last_status: None,
            last_error: None,
            run_count: 0,
            created_by: "owner".into(),
            created_at: now,
            updated_at: now,
        };
        storage
            .with_core_write(|c| core_repo::upsert_routine(c, &rtn))
            .unwrap();

        let exported = export_team_package(
            &storage,
            &memory,
            vault.as_ref(),
            &tools,
            &TeamExportRequest {
                bot_ids: vec!["xiaozhi".into()],
                room_ids: vec![],
                include_routines: true,
            },
        )
        .unwrap();

        // Hard privacy assertions: zero secrets, zero memories, zero chat logs
        assert!(!exported.markdown.contains("sk-supersecretkey1234567890"));
        assert!(!exported.markdown.contains("PRIVATE_FACT"));
        assert!(!exported.markdown.contains("OWNER_SECRET"));
        assert!(!exported.markdown.contains("CHAT_LOG_999"));
        assert!(exported.markdown.contains("qnap-agent-team-v1"));
        assert_eq!(exported.summary.bot_count, 1);
        assert_eq!(exported.summary.routine_count, 1);

        // Even if a user hand-edits `"enabled": true` in the markdown, import MUST keep it paused!
        let tampered = exported.markdown.replace("\"enabled\": false", "\"enabled\": true");
        let preview = preview_team_import(&storage, vault.as_ref(), &tools, &tampered).unwrap();
        assert_eq!(preview.bots.len(), 1);
        assert!(preview.bots[0].id_conflict); // xiaozhi already exists -> non-destructive rename
        assert_eq!(preview.routines.len(), 1);
        assert!(preview.routines[0].forced_paused);

        let applied = apply_team_import(
            &storage,
            &memory,
            vault.as_ref(),
            &tools,
            &TeamImportApplyRequest {
                markdown: tampered,
                import_rooms: true,
                import_routines: true,
            },
        )
        .unwrap();
        assert_eq!(applied.created_bots.len(), 1);
        assert_ne!(applied.created_bots[0].id, "xiaozhi");
        assert_eq!(applied.created_routines.len(), 1);
        assert!(!applied.created_routines[0].enabled);

        let _ = std::fs::remove_dir_all(dir);
    }
}
