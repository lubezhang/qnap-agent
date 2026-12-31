//! Optional Background Memory Upkeep & Anti-Hallucination Capture (FR-04.7):
//! - Strictly opt-in per bot (`auto_upkeep_enabled = false`, `room_capture_enabled = false` by default)
//!   so out-of-the-box cost is 0 background tokens and 0 extra disk writes.
//! - Direct chats: extracts durable facts/preferences after completed turns when `auto_upkeep_enabled` is on.
//! - Group rooms: requires BOTH `auto_upkeep_enabled` AND `room_capture_enabled`, and enforces strict
//!   verbatim `quote` verification against the owner's actual prompt (or verified tool outputs from this turn)
//!   so peer hallucinations can NEVER pollute long-term memory.
//! - Every write routes through `MemoryLayers::apply_update` (ScannedMemory threat scan, forget-blocklist,
//!   200-line rollover, and reversible `memory-journal` Undo).

use crate::adapters::llm::{
    LlmGateway, LlmMessage, LlmRequest, LlmRole, LlmStreamDelta, LlmUsage,
    estimate_llm_usage_with_input, estimate_request_input_tokens,
};
use crate::adapters::security::SandboxVault;
use crate::contracts::{Authority, BotProfile, ProviderRecord, ThreadKind, UsageSource};
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::memory_layers::{
    BOT_MEMORY_MAX_LINES, MemoryLayers, MemoryUpdateRequest,
};
use crate::orchestrator::pressure::PressureMonitor;
use crate::orchestrator::usage::{BudgetDecision, RecordUsageInput, UsageTracker};
use crate::storage::{Storage, core_repo};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

const MAX_CANDIDATES_PER_TURN: usize = 3;
const MIN_USER_CHARS_FOR_CAPTURE: usize = 8;
const MIN_QUOTE_CHARS: usize = 4;
const BOT_COOLDOWN_SECS: i64 = 20;
const UPKEEP_TIMEOUT_SECS: u64 = 20;
const AUTO_TIDY_THRESHOLD_LINES: usize = (BOT_MEMORY_MAX_LINES * 9) / 10; // 180 lines (90%)

const LOW_VALUE_INPUTS: &[&str] = &[
    "你好", "您好", "在吗", "嗨", "哈喽", "hello", "hi", "hey", "谢谢", "感谢", "好的", "收到",
    "明白", "知道了", "ok", "okay", "yes", "no", "继续", "测试", "test",
];

#[derive(Debug, Clone)]
pub struct TurnCaptureContext {
    pub bot: BotProfile,
    pub thread_id: String,
    pub thread_kind: ThreadKind,
    pub authority: Authority,
    pub user_prompt: String,
    pub assistant_reply: String,
    pub verified_tool_outputs: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UpkeepRunReport {
    pub written_count: usize,
    pub rejected_quote_count: usize,
    pub skipped_reason: Option<String>,
    pub auto_tidied: bool,
}

#[derive(Debug, Deserialize)]
struct UpkeepResponsePayload {
    #[serde(default)]
    facts: Vec<RawCandidateFact>,
}

#[derive(Debug, Deserialize)]
struct RawCandidateFact {
    fact: String,
    #[serde(default = "default_target_memory")]
    target: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default = "default_source_owner")]
    source: String,
    #[serde(default)]
    quote: String,
    #[serde(default)]
    until: Option<String>,
}

fn default_target_memory() -> String {
    "memory".into()
}

fn default_source_owner() -> String {
    "owner".into()
}

pub struct MemoryUpkeepManager {
    storage: Arc<Storage>,
    vault: Arc<dyn SandboxVault>,
    llm: Arc<dyn LlmGateway>,
    memory: Arc<MemoryLayers>,
    bus: Arc<EventBus>,
    pressure: Arc<PressureMonitor>,
    usage: Arc<UsageTracker>,
    in_flight: DashMap<String, ()>,
    last_run_at: DashMap<String, DateTime<Utc>>,
}

impl MemoryUpkeepManager {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        storage: Arc<Storage>,
        vault: Arc<dyn SandboxVault>,
        llm: Arc<dyn LlmGateway>,
        memory: Arc<MemoryLayers>,
        bus: Arc<EventBus>,
        pressure: Arc<PressureMonitor>,
        usage: Arc<UsageTracker>,
    ) -> Arc<Self> {
        Arc::new(Self {
            storage,
            vault,
            llm,
            memory,
            bus,
            pressure,
            usage,
            in_flight: DashMap::new(),
            last_run_at: DashMap::new(),
        })
    }

    /// Fire-and-forget hook invoked after a completed turn.
    /// Returns immediately without spawning any work when opt-in switches are disabled.
    pub fn maybe_spawn_capture(self: &Arc<Self>, ctx: TurnCaptureContext) {
        if !should_consider_capture(&ctx) {
            return;
        }
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let _ = mgr.run_turn_capture(ctx, true).await;
        });
    }

    /// Runs memory capture for a single completed turn.
    /// When `enforce_cooldown` is true (production async hook), skips repeated bursts within
    /// `BOT_COOLDOWN_SECS`. Tests may pass `enforce_cooldown = false`.
    pub async fn run_turn_capture(
        &self,
        ctx: TurnCaptureContext,
        enforce_cooldown: bool,
    ) -> UpkeepRunReport {
        if !ctx.bot.memory_enabled {
            return UpkeepRunReport {
                skipped_reason: Some("memory_disabled".into()),
                ..Default::default()
            };
        }
        if !ctx.bot.auto_upkeep_enabled {
            return UpkeepRunReport {
                skipped_reason: Some("auto_upkeep_disabled".into()),
                ..Default::default()
            };
        }
        if ctx.thread_kind == ThreadKind::Room && !ctx.bot.room_capture_enabled {
            return UpkeepRunReport {
                skipped_reason: Some("room_capture_disabled".into()),
                ..Default::default()
            };
        }
        if !has_substantive_input(&ctx.user_prompt) && ctx.verified_tool_outputs.is_empty() {
            return UpkeepRunReport {
                skipped_reason: Some("non_substantive_turn".into()),
                ..Default::default()
            };
        }
        if self.pressure.is_low_memory() {
            return UpkeepRunReport {
                skipped_reason: Some("low_memory".into()),
                ..Default::default()
            };
        }
        if enforce_cooldown
            && let Some(prev) = self.last_run_at.get(&ctx.bot.id)
            && Utc::now() - *prev < ChronoDuration::seconds(BOT_COOLDOWN_SECS)
        {
            return UpkeepRunReport {
                skipped_reason: Some("cooldown".into()),
                ..Default::default()
            };
        }
        if self.in_flight.insert(ctx.bot.id.clone(), ()).is_some() {
            return UpkeepRunReport {
                skipped_reason: Some("already_in_flight".into()),
                ..Default::default()
            };
        }

        let report = self.execute_capture_inner(&ctx).await;
        self.last_run_at.insert(ctx.bot.id.clone(), Utc::now());
        self.in_flight.remove(&ctx.bot.id);
        report
    }

    async fn execute_capture_inner(&self, ctx: &TurnCaptureContext) -> UpkeepRunReport {
        if let BudgetDecision::Block { .. } =
            self.usage
                .check_budget_before_call(UsageSource::MemoryUpkeep, &ctx.bot.id, 600)
        {
            return UpkeepRunReport {
                skipped_reason: Some("budget_blocked".into()),
                ..Default::default()
            };
        }

        let Some((provider, model, api_key)) = self.resolve_provider(&ctx.bot) else {
            return UpkeepRunReport {
                skipped_reason: Some("no_provider".into()),
                ..Default::default()
            };
        };

        let existing_mem = self
            .memory
            .read_bot_file(&ctx.bot.id, "MEMORY.md")
            .map(|v| v.content)
            .unwrap_or_default();
        let existing_preview: String = existing_mem.chars().take(2400).collect();

        let owner_text_redacted: String = self
            .vault
            .redact_text(&ctx.user_prompt)
            .chars()
            .take(1500)
            .collect();
        let reply_preview: String = self
            .vault
            .redact_text(&ctx.assistant_reply)
            .chars()
            .take(900)
            .collect();
        let tool_corpus_redacted: String = ctx
            .verified_tool_outputs
            .iter()
            .map(|s| self.vault.redact_text(s))
            .collect::<Vec<_>>()
            .join("\n---\n")
            .chars()
            .take(2000)
            .collect();

        let room_rule = if ctx.thread_kind == ThreadKind::Room {
            "【群聊严防幻觉规则】本轮发生在多角色群聊中。只允许提取：① 主人本轮原话中明确陈述的偏好/约定/事实（source=\"owner\"）；② 本轮真实工具输出中已核实的结果（source=\"tool_verified\"）。绝不提取同伴发言猜测或未经工具验证的推断。"
        } else {
            "只提取有长期复用价值的稳定事实、偏好、NAS路径/规范或明确待办约定；临时一次性问答或已有相同记忆直接返回空数组。"
        };

        let system_prompt = format!(
            "你是轻量后台记忆提炼器，负责从刚完成的对话中提取 0~{MAX_CANDIDATES_PER_TURN} 条高价值长期记忆。\n\
            {room_rule}\n\
            必须严格只输出单个 JSON 对象（禁止 Markdown 代码块与额外文字）：\n\
            {{\"facts\":[{{\"fact\":\"简明客观的一句话\",\"target\":\"memory|about_me\",\"category\":\"可选短标签\",\"source\":\"owner|tool_verified\",\"quote\":\"必须逐字摘自本轮主人原话或本轮工具输出的连续原文片段(至少4字)\",\"until\":\"可选YYYY-MM-DD\"}}]}}\n\
            规则：\n\
            1. 无值得长期记忆的新信息时返回 {{\"facts\":[]}}；\n\
            2. `quote` 必须是逐字精确子串，不得改写；\n\
            3. `target=\"about_me\"` 仅限主人明确表达的跨角色通用偏好，且 `source` 必须为 `owner`；其余均用 `memory`；\n\
            4. 严禁记录密码、Token、Cookie 等敏感凭据。"
        );

        let mut user_payload = String::new();
        if !existing_preview.trim().is_empty() {
            user_payload.push_str("【已有 MEMORY.md 摘要（避免重复）】\n");
            user_payload.push_str(&existing_preview);
            user_payload.push_str("\n\n");
        }
        user_payload.push_str(&format!(
            "【本轮发送方权威度】{:?}\n【本轮主人/输入原文】\n{}\n\n",
            ctx.authority, owner_text_redacted
        ));
        if !tool_corpus_redacted.trim().is_empty() {
            user_payload.push_str(&format!(
                "【本轮已验证工具输出摘要】\n{}\n\n",
                tool_corpus_redacted
            ));
        }
        if !reply_preview.trim().is_empty() {
            user_payload.push_str(&format!("【本轮助手回复参考（不可作为唯一证据）】\n{}\n", reply_preview));
        }

        let req = LlmRequest {
            provider: provider.clone(),
            api_key,
            model: model.clone(),
            system_stable: system_prompt,
            system_volatile: String::new(),
            messages: vec![LlmMessage {
                role: LlmRole::User,
                content: user_payload,
                images: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                thinking_blocks: Vec::new(),
                name: None,
            }],
            tools: Vec::new(),
            max_tokens: 400,
            thinking_level: None,
        };
        let est_input = estimate_request_input_tokens(&req);

        let (tx, mut rx) = mpsc::channel::<LlmStreamDelta>(32);
        let llm_clone = Arc::clone(&self.llm);
        let handle = tokio::spawn(async move { llm_clone.stream_chat(req, tx).await });

        let collect = async {
            let mut text = String::new();
            let mut reported_usage: Option<LlmUsage> = None;
            while let Some(ev) = rx.recv().await {
                match ev {
                    LlmStreamDelta::Text(t) => text.push_str(&t),
                    LlmStreamDelta::Usage(u) => reported_usage = Some(u),
                    LlmStreamDelta::Done { .. } => break,
                    _ => {}
                }
            }
            let res = handle.await;
            (text, reported_usage, res)
        };

        let (raw_text, reported_usage, stream_res) =
            match tokio::time::timeout(Duration::from_secs(UPKEEP_TIMEOUT_SECS), collect).await {
                Ok(v) => v,
                Err(_) => {
                    return UpkeepRunReport {
                        skipped_reason: Some("timeout".into()),
                        ..Default::default()
                    };
                }
            };

        let final_usage = match reported_usage {
            Some(u) => u,
            None => estimate_llm_usage_with_input(est_input, &raw_text, "", &[]),
        };
        let _ = self.usage.record_usage(RecordUsageInput {
            source: UsageSource::MemoryUpkeep,
            bot_id: ctx.bot.id.clone(),
            thread_id: Some(ctx.thread_id.clone()),
            assignment_id: None,
            routine_id: None,
            provider: provider.clone(),
            model: model.clone(),
            usage: final_usage,
        });

        if !matches!(stream_res, Ok(Ok(()))) {
            return UpkeepRunReport {
                skipped_reason: Some("llm_error".into()),
                ..Default::default()
            };
        }

        let Some(json_slice) = extract_json_object(&raw_text) else {
            return UpkeepRunReport {
                skipped_reason: Some("invalid_json".into()),
                ..Default::default()
            };
        };
        let parsed: UpkeepResponsePayload = match serde_json::from_str(json_slice) {
            Ok(p) => p,
            Err(_) => {
                return UpkeepRunReport {
                    skipped_reason: Some("parse_error".into()),
                    ..Default::default()
                };
            }
        };

        let owner_norm = normalize_for_quote_match(&owner_text_redacted);
        let tool_norm = normalize_for_quote_match(&tool_corpus_redacted);
        let mut report = UpkeepRunReport::default();

        for item in parsed.facts.into_iter().take(MAX_CANDIDATES_PER_TURN) {
            let fact_clean = self.vault.redact_text(item.fact.trim());
            let fact_trimmed = fact_clean.trim();
            if fact_trimmed.chars().count() < 4 || fact_trimmed.chars().count() > 220 {
                continue;
            }

            // Hard quote verification against genuine owner text / verified tool outputs
            let quote_norm = normalize_for_quote_match(item.quote.trim());
            if quote_norm.chars().count() < MIN_QUOTE_CHARS {
                report.rejected_quote_count += 1;
                continue;
            }

            let source_lower = item.source.trim().to_lowercase();
            let verified = match source_lower.as_str() {
                "owner" => {
                    ctx.authority == Authority::Owner && owner_norm.contains(&quote_norm)
                }
                "tool_verified" => {
                    !tool_norm.is_empty() && tool_norm.contains(&quote_norm)
                }
                _ => false,
            };

            if !verified {
                report.rejected_quote_count += 1;
                continue;
            }

            let target_lower = item.target.trim().to_lowercase();
            let action = if target_lower == "about_me" && source_lower == "owner" {
                "prefer"
            } else {
                "add"
            };

            // Avoid near-duplicate writes already present in MEMORY.md
            if action == "add"
                && existing_mem
                    .to_lowercase()
                    .contains(&fact_trimmed.to_lowercase())
            {
                continue;
            }

            let cat_owned = item
                .category
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.chars().count() <= 24)
                .map(String::from);
            let until_owned = item
                .until
                .as_deref()
                .map(str::trim)
                .filter(|s| s.len() == 10 && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
                .map(String::from);

            let req_upd = MemoryUpdateRequest {
                bot_id: &ctx.bot.id,
                thread_id: None,
                thread_is_direct_non_main: false,
                action,
                content: fact_trimmed,
                match_text: None,
                category: cat_owned.as_deref(),
                scope: None,
                topic: None,
                until: until_owned.as_deref(),
            };

            match self.memory.apply_memory_update_scoped(req_upd).await {
                Ok(outcome) => {
                    report.written_count += 1;
                    self.bus.emit(
                        "memory.updated",
                        Some(ctx.thread_id.clone()),
                        Some(ctx.bot.id.clone()),
                        json!({
                            "bot_id": outcome.target_bot,
                            "rel_path": outcome.rel_path,
                            "hash": outcome.after_hash,
                            "source": "auto_upkeep",
                        }),
                    );
                }
                Err(_) => {
                    // Threat-scan or forget-blocklist rejection: silently skip without disturbing chat
                }
            }
        }

        // Auto-tidy locally (0 tokens) if MEMORY.md reaches 90% of the 200-line budget
        if report.written_count > 0
            && let Ok(view) = self.memory.read_bot_file(&ctx.bot.id, "MEMORY.md")
            && view.lines >= AUTO_TIDY_THRESHOLD_LINES
            && self.memory.tidy_bot_memory(&ctx.bot.id).is_ok()
        {
            report.auto_tidied = true;
            self.bus.emit(
                "memory.updated",
                Some(ctx.thread_id.clone()),
                Some(ctx.bot.id.clone()),
                json!({
                    "bot_id": ctx.bot.id,
                    "rel_path": "MEMORY.md",
                    "source": "auto_tidy",
                }),
            );
        }

        report
    }

    fn resolve_provider(&self, bot: &BotProfile) -> Option<(ProviderRecord, String, Option<String>)> {
        let providers = self.storage.with_core_read(core_repo::list_providers).ok()?;
        let provider = if let Some(pid) = bot.provider_id.as_deref().filter(|s| !s.trim().is_empty()) {
            providers
                .iter()
                .find(|p| p.id == pid && p.enabled)
                .cloned()
                .or_else(|| providers.iter().find(|p| p.enabled).cloned())
        } else {
            providers.iter().find(|p| p.enabled).cloned()
        }?;

        let model = bot
            .model
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
            .unwrap_or_else(|| provider.default_model.clone());

        let api_key = self
            .vault
            .get_secret(&provider.cred_alias)
            .ok()
            .flatten()
            .map(|z| z.as_str().to_string());

        if api_key.is_none()
            && !provider.base_url.contains("127.0.0.1")
            && !provider.base_url.contains("localhost")
            && !provider.has_api_key
        {
            return None;
        }

        Some((provider, model, api_key))
    }
}

fn should_consider_capture(ctx: &TurnCaptureContext) -> bool {
    if !ctx.bot.memory_enabled || !ctx.bot.auto_upkeep_enabled {
        return false;
    }
    if ctx.thread_kind == ThreadKind::Room && !ctx.bot.room_capture_enabled {
        return false;
    }
    has_substantive_input(&ctx.user_prompt) || !ctx.verified_tool_outputs.is_empty()
}

fn has_substantive_input(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() < MIN_USER_CHARS_FOR_CAPTURE {
        return false;
    }
    let lower = trimmed.to_lowercase();
    !LOW_VALUE_INPUTS.iter().any(|p| *p == lower)
}

fn normalize_for_quote_match(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        return Some(trimmed);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end > start {
        Some(&trimmed[start..=end])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::llm::ProbeResult;
    use crate::adapters::memory::ZeroClawMemoryEngine;
    use crate::adapters::security::VaultSandbox;
    use crate::config::AppConfig;
    use crate::contracts::{ApprovalMode, ProviderKind};
    use async_trait::async_trait;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use uuid::Uuid;

    struct CountingMockLlm {
        response: String,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl LlmGateway for CountingMockLlm {
        async fn stream_chat(
            &self,
            _req: LlmRequest,
            tx: mpsc::Sender<LlmStreamDelta>,
        ) -> anyhow::Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let _ = tx.send(LlmStreamDelta::Text(self.response.clone())).await;
            let _ = tx
                .send(LlmStreamDelta::Done {
                    finish_reason: "stop".into(),
                })
                .await;
            Ok(())
        }

        async fn probe(&self, _provider: &ProviderRecord, _api_key: Option<&str>) -> ProbeResult {
            ProbeResult {
                ok: true,
                latency_ms: 1,
                message: "ok".into(),
                models: vec!["mini".into()],
            }
        }
    }

    fn setup_upkeep(
        llm_resp: &str,
    ) -> (
        PathBuf,
        Arc<MemoryUpkeepManager>,
        Arc<MemoryLayers>,
        Arc<AtomicUsize>,
        BotProfile,
    ) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-tmp")
            .join(format!("upkeep-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = AppConfig::new(dir.clone(), "127.0.0.1".into(), 8630).unwrap();
        let storage = Storage::open(&cfg).unwrap();
        let vault: Arc<dyn SandboxVault> = Arc::new(VaultSandbox::open(&cfg).unwrap());
        let engine = Arc::new(ZeroClawMemoryEngine::new(cfg.clone()));
        let memory = MemoryLayers::new(cfg.clone(), Arc::clone(&storage), Arc::clone(&vault), engine).unwrap();
        let bus = EventBus::new(&cfg, Arc::clone(&vault));
        let pressure = PressureMonitor::new();
        let usage = UsageTracker::new(Arc::clone(&storage), Arc::clone(&bus));
        let calls = Arc::new(AtomicUsize::new(0));
        let llm: Arc<dyn LlmGateway> = Arc::new(CountingMockLlm {
            response: llm_resp.into(),
            calls: Arc::clone(&calls),
        });

        let now = Utc::now();
        let prov = ProviderRecord {
            id: "prov-upkeep".into(),
            name: "Local".into(),
            kind: ProviderKind::OpenaiCompat,
            base_url: "http://127.0.0.1:11434/v1".into(),
            default_model: "mini".into(),
            models: vec!["mini".into()],
            cred_alias: "cred://provider/prov-upkeep".into(),
            has_api_key: false,
            enabled: true,
            updated_at: now,
        };
        storage
            .with_core_write(|c| core_repo::upsert_provider(c, &prov))
            .unwrap();

        let bot = BotProfile {
            id: "xiaozhi".into(),
            name: "小智".into(),
            emoji: "🤖".into(),
            color: "#14B89A".into(),
            role_summary: "总协调".into(),
            group_name: None,
            provider_id: Some("prov-upkeep".into()),
            model: Some("mini".into()),
            thinking_level: None,
            approval_mode: ApprovalMode::Full,
            allowed_tools: vec![],
            allowed_roots: vec![],
            memory_grants: vec![],
            memory_enabled: true,
            auto_upkeep_enabled: false,
            room_capture_enabled: false,
            pinned: true,
            hidden: false,
            builtin: true,
            created_at: now,
            updated_at: now,
        };
        let mgr = MemoryUpkeepManager::new(
            storage,
            vault,
            llm,
            Arc::clone(&memory),
            bus,
            pressure,
            usage,
        );
        (dir, mgr, memory, calls, bot)
    }

    #[tokio::test]
    async fn upkeep_disabled_by_default_uses_zero_llm_calls() {
        let (dir, mgr, _mem, calls, bot) = setup_upkeep(
            r#"{"facts":[{"fact":"偏好4K电影","target":"memory","source":"owner","quote":"以后找电影默认优先4K"}]}"#,
        );
        let report = mgr
            .run_turn_capture(
                TurnCaptureContext {
                    bot,
                    thread_id: "t1".into(),
                    thread_kind: ThreadKind::Direct,
                    authority: Authority::Owner,
                    user_prompt: "以后找电影默认优先4K中字版本".into(),
                    assistant_reply: "好的，已记住。".into(),
                    verified_tool_outputs: vec![],
                },
                false,
            )
            .await;
        assert_eq!(report.written_count, 0);
        assert_eq!(report.skipped_reason.as_deref(), Some("auto_upkeep_disabled"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn room_capture_blocks_unverified_hallucinated_quotes_and_accepts_owner_quotes() {
        let llm_resp = r#"{
            "facts": [
                {
                    "fact": "主人明确要求硬盘温度超过 50 度立刻告警",
                    "target": "memory",
                    "category": "nas",
                    "source": "owner",
                    "quote": "硬盘温度超过50度立刻提醒我"
                },
                {
                    "fact": "主人打算下周更换全部四块 16TB 硬盘（同伴猜测）",
                    "target": "memory",
                    "category": "nas",
                    "source": "owner",
                    "quote": "下周更换四块16TB硬盘"
                }
            ]
        }"#;
        let (dir, mgr, memory, calls, mut bot) = setup_upkeep(llm_resp);
        bot.auto_upkeep_enabled = true;
        bot.room_capture_enabled = true;

        let report = mgr
            .run_turn_capture(
                TurnCaptureContext {
                    bot: bot.clone(),
                    thread_id: "thread-room-family-hub".into(),
                    thread_kind: ThreadKind::Room,
                    authority: Authority::Owner,
                    user_prompt: "记住，NAS 硬盘温度超过 50 度立刻提醒我。".into(),
                    assistant_reply: "收到，已记下温度阈值。另外同伴提到可能要换 16TB 盘。".into(),
                    verified_tool_outputs: vec![],
                },
                false,
            )
            .await;

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(report.written_count, 1);
        assert_eq!(report.rejected_quote_count, 1);

        let mem = memory.read_bot_file(&bot.id, "MEMORY.md").unwrap();
        assert!(mem.content.contains("硬盘温度超过 50 度立刻告警"));
        assert!(!mem.content.contains("16TB"));

        // Must be recorded in memory-journal so the user can Undo it anytime
        let journal = memory.list_journal(&bot.id, 10).unwrap();
        assert!(!journal.is_empty());

        let _ = std::fs::remove_dir_all(dir);
    }
}
