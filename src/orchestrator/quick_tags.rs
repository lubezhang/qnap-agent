//! Adaptive Per-Bot Quick Tags Engine (above the chat composer).
//!
//! Enforces three product rules while protecting QNAP NAS HDD spindown & RAM budget:
//! 1. **Bot-specific**: Tags are derived from each Bot's actual specialization (SOUL,
//!    role summary, authorized specialist tools, bound custom MCP servers & Composio apps).
//! 2. **Periodic high-frequency conversation distillation**: A low-overhead background
//!    worker listens to `EventBus` activity and periodically summarizes each active Bot's
//!    recent user messages (combining local frequency clustering + LLM semantic summary
//!    when a provider is configured) to surface the most frequently used prompts.
//! 3. **Strict quality gate (empty allowed)**: Blank/onboarding or unspecialized Bots with
//!    no recurring high-frequency prompts produce `[]`, so the UI renders nothing.
//!
//! Idle-disk safety: When no Bot has new messages or profile changes, periodic sweeps
//! stay strictly in-memory without touching SQLite.

use crate::adapters::llm::{
    LlmGateway, LlmMessage, LlmRequest, LlmRole, LlmStreamDelta, LlmUsage, estimate_llm_usage,
};
use crate::adapters::security::SandboxVault;
use crate::contracts::{
    BotProfile, BotQuickTagsRecord, ComposioAppRecord, McpServerRecord, ProviderRecord, QuickTag,
    QuickTagSource, ThreadKind, UsageSource,
};
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::memory_layers::{MemoryLayers, sha256_hex};
use crate::orchestrator::pressure::PressureMonitor;
use crate::orchestrator::usage::{BudgetDecision, RecordUsageInput, UsageTracker};
use crate::storage::messages_repo::UserPromptSample;
use crate::storage::{Storage, core_repo, messages_repo};
use anyhow::{Result, anyhow};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use dashmap::DashMap;
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Notify, mpsc};

const MAX_QUICK_TAGS: usize = 4;
const MAX_LABEL_CHARS: usize = 14;
const MIN_LABEL_CHARS: usize = 2;
const MAX_PROMPT_CHARS: usize = 140;
const MIN_PROMPT_CHARS: usize = 3;
const LOOKBACK_DAYS: i64 = 90;
const MAX_USER_MESSAGES_SCANNED: usize = 120;
const PERIODIC_SWEEP_SECS: u64 = 6 * 3600;
const TURN_BATCH_THRESHOLD: u32 = 3;
const MIN_TURN_REFRESH_GAP_SECS: i64 = 15 * 60;
const PROFILE_DEBOUNCE_MS: u64 = 2500;
const STARTUP_WARM_SUMMARY_DELAY_SECS: u64 = 45;

/// Generic baseline tools granted to almost every bot; having ONLY these does NOT
/// qualify a blank bot for auto-generated profile tags (Rule 3).
const GENERIC_BASELINE_TOOLS: &[&str] = &[
    "memory_update",
    "session_search",
    "ask_user",
    "list_bots",
    "coordinate_bots",
    "manage_routines",
    "create_bot",
];

/// Low-value greetings / one-off acknowledgements excluded from quick tags (Rule 3).
const LOW_VALUE_PHRASES: &[&str] = &[
    "你好",
    "您好",
    "在吗",
    "在不在",
    "嗨",
    "哈喽",
    "hello",
    "hi",
    "hey",
    "谢谢",
    "感谢",
    "多谢",
    "thanks",
    "thank you",
    "好的",
    "好",
    "好滴",
    "行",
    "可以",
    "收到",
    "明白",
    "知道了",
    "ok",
    "okay",
    "yes",
    "no",
    "确认",
    "同意",
    "取消",
    "不用了",
    "算了",
    "继续",
    "下一步",
    "然后呢",
    "帮我一下",
    "帮帮我",
    "聊聊天",
    "随便聊聊",
    "测试",
    "test",
    "1",
    "2",
    "3",
    "a",
    "b",
    "c",
];

#[derive(Debug, Clone, Default)]
struct BotActivityState {
    profile_dirty: bool,
    new_turns: u32,
    last_activity_at: Option<DateTime<Utc>>,
}

struct BotContextSnapshot {
    bot: BotProfile,
    soul_md: String,
    custom_mcp: Vec<McpServerRecord>,
    composio_apps: Vec<ComposioAppRecord>,
    fingerprint: String,
    user_messages: Vec<UserPromptSample>,
    latest_message_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
struct FrequencyCluster {
    canonical_prompt: String,
    count: u32,
    latest_at: DateTime<Utc>,
}

pub struct QuickTagManager {
    storage: Arc<Storage>,
    vault: Arc<dyn SandboxVault>,
    llm: Arc<dyn LlmGateway>,
    memory: Arc<MemoryLayers>,
    bus: Arc<EventBus>,
    pressure: Arc<PressureMonitor>,
    usage: Arc<UsageTracker>,
    activity: DashMap<String, BotActivityState>,
    wake: Notify,
    refresh_lock: Mutex<()>,
}

impl QuickTagManager {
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
            activity: DashMap::new(),
            wake: Notify::new(),
            refresh_lock: Mutex::new(()),
        })
    }

    /// Lightweight startup reconciliation (zero LLM calls, fast local pass):
    /// Only initializes visible bots that have never had a `bot_quick_tags` row yet.
    /// Blank/generic bots without specialist tools or recurring prompts stay `[]`.
    pub fn reconcile_on_startup(&self) -> Result<usize> {
        let bots = self.storage.with_core_read(core_repo::list_bots)?;
        let existing: HashSet<String> = self
            .storage
            .with_core_read(core_repo::list_all_bot_quick_tags)?
            .into_iter()
            .map(|r| r.bot_id)
            .collect();

        let mut initialized = 0usize;
        for bot in bots.into_iter().filter(|b| !b.hidden) {
            if existing.contains(&bot.id) {
                continue;
            }
            if let Ok(snapshot) = self.collect_bot_snapshot(&bot) {
                let tags = self.compute_local_tags(&snapshot);
                let rec = BotQuickTagsRecord {
                    bot_id: bot.id.clone(),
                    tags,
                    profile_fingerprint: snapshot.fingerprint,
                    last_message_at: snapshot.latest_message_at,
                    analyzed_message_count: snapshot.user_messages.len() as u32,
                    updated_at: Utc::now(),
                };
                if self
                    .storage
                    .with_core_write(|c| core_repo::upsert_bot_quick_tags(c, &rec))
                    .is_ok()
                {
                    initialized += 1;
                }
            }
        }
        Ok(initialized)
    }

    /// Mark a bot's profile/tools/SOUL as modified so the background worker refreshes it.
    pub fn mark_profile_dirty(&self, bot_id: &str) {
        if bot_id.trim().is_empty() {
            return;
        }
        let mut entry = self.activity.entry(bot_id.to_string()).or_default();
        entry.profile_dirty = true;
        entry.last_activity_at = Some(Utc::now());
        drop(entry);
        self.wake.notify_one();
    }

    /// Mark a completed human turn for periodic frequency distillation.
    pub fn mark_turn_activity(&self, bot_id: &str) {
        if bot_id.trim().is_empty() {
            return;
        }
        let mut entry = self.activity.entry(bot_id.to_string()).or_default();
        entry.new_turns = entry.new_turns.saturating_add(1);
        entry.last_activity_at = Some(Utc::now());
        let should_wake = entry.new_turns >= TURN_BATCH_THRESHOLD;
        drop(entry);
        if should_wake {
            self.wake.notify_one();
        }
    }

    /// Immediately refreshes quick tags for a single bot (used by manual refresh API,
    /// periodic distillation worker, and integration tests).
    pub async fn refresh_bot_now(
        &self,
        bot_id: &str,
        allow_llm: bool,
    ) -> Result<BotQuickTagsRecord> {
        let _guard = self.refresh_lock.lock().await;
        let bot = self
            .storage
            .with_core_read(|c| core_repo::get_bot(c, bot_id))?
            .ok_or_else(|| anyhow!("未找到角色: {bot_id}"))?;
        if bot.hidden {
            let empty = BotQuickTagsRecord {
                bot_id: bot.id.clone(),
                tags: Vec::new(),
                profile_fingerprint: String::new(),
                last_message_at: None,
                analyzed_message_count: 0,
                updated_at: Utc::now(),
            };
            return Ok(empty);
        }

        let prev = self
            .storage
            .with_core_read(|c| core_repo::get_bot_quick_tags(c, &bot.id))?;
        let snapshot = self.collect_bot_snapshot(&bot)?;
        let tags = self.compute_tags_for_snapshot(&snapshot, allow_llm).await;

        let rec = BotQuickTagsRecord {
            bot_id: bot.id.clone(),
            tags,
            profile_fingerprint: snapshot.fingerprint,
            last_message_at: snapshot.latest_message_at,
            analyzed_message_count: snapshot.user_messages.len() as u32,
            updated_at: Utc::now(),
        };

        let changed = prev.as_ref().map(|p| &p.tags) != Some(&rec.tags);
        let meta_changed = prev.as_ref().map(|p| {
            (
                p.profile_fingerprint.as_str(),
                p.last_message_at,
                p.analyzed_message_count,
            )
        }) != Some((
            rec.profile_fingerprint.as_str(),
            rec.last_message_at,
            rec.analyzed_message_count,
        ));

        if changed || meta_changed || prev.is_none() {
            self.storage
                .with_core_write(|c| core_repo::upsert_bot_quick_tags(c, &rec))?;
        }

        self.activity.remove(bot_id);

        if changed || prev.is_none() {
            self.bus.emit(
                "quick_tags.updated",
                None,
                Some(bot.id.clone()),
                json!({
                    "bot_id": bot.id,
                    "tags": rec.tags,
                    "updated_at": rec.updated_at,
                }),
            );
        }

        Ok(rec)
    }

    /// Runs a periodic sweep across all active/dirty bots.
    /// Zero disk writes when nothing changed (protects NAS HDD spindown).
    pub async fn run_periodic_sweep(&self, force_all_with_messages: bool) -> usize {
        let dirty_ids: Vec<(String, BotActivityState)> = self
            .activity
            .iter()
            .map(|e| (e.key().clone(), e.value().clone()))
            .collect();

        let candidate_ids: Vec<String> = if force_all_with_messages {
            match self.storage.with_core_read(core_repo::list_bots) {
                Ok(list) => list
                    .into_iter()
                    .filter(|b| !b.hidden)
                    .map(|b| b.id)
                    .collect(),
                Err(_) => return 0,
            }
        } else if dirty_ids.is_empty() {
            // Strictly idle: zero SQLite reads/writes
            return 0;
        } else {
            dirty_ids.into_iter().map(|(id, _)| id).collect()
        };

        let mut updated_count = 0usize;
        for bot_id in candidate_ids {
            let state_snapshot = self.activity.get(&bot_id).map(|e| e.value().clone());
            let prev = self
                .storage
                .with_core_read(|c| core_repo::get_bot_quick_tags(c, &bot_id))
                .ok()
                .flatten();

            if !force_all_with_messages {
                if let Some(ref st) = state_snapshot {
                    if !st.profile_dirty {
                        let too_soon = prev.as_ref().is_some_and(|p| {
                            (Utc::now() - p.updated_at).num_seconds() < MIN_TURN_REFRESH_GAP_SECS
                        });
                        if st.new_turns < TURN_BATCH_THRESHOLD && too_soon {
                            continue;
                        }
                    }
                }
            }

            let allow_llm = !self.pressure.is_low_memory();
            match self.refresh_bot_now(&bot_id, allow_llm).await {
                Ok(_) => updated_count += 1,
                Err(e) => {
                    tracing::debug!(bot_id = %bot_id, error = %e, "quick tag refresh skipped");
                }
            }
        }
        updated_count
    }

    /// Spawns the lightweight background worker that:
    /// 1) Subscribes to `EventBus` for profile/tool/SOUL changes and user turn completions,
    /// 2) Performs periodic frequency distillation every 6 hours (zero disk I/O when idle).
    pub fn spawn_worker(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let mut rx = mgr.bus.subscribe();
            let mut periodic = tokio::time::interval(Duration::from_secs(PERIODIC_SWEEP_SECS));
            periodic.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            // Consume immediate first tick
            periodic.tick().await;

            // One-shot low-priority warm summary after startup so bots with existing
            // conversation history get distilled without delaying boot.
            let warm_mgr = Arc::clone(&mgr);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(STARTUP_WARM_SUMMARY_DELAY_SECS)).await;
                if !warm_mgr.pressure.is_low_memory() {
                    let _ = warm_mgr.run_periodic_sweep(true).await;
                }
            });

            loop {
                tokio::select! {
                    ev = rx.recv() => {
                        match ev {
                            Ok(env) => {
                                match env.event_type.as_str() {
                                    "bot.created" | "bot.updated" | "memory.updated" => {
                                        if let Some(ref bid) = env.bot_id {
                                            mgr.mark_profile_dirty(bid);
                                        }
                                    }
                                    "bot.deleted" => {
                                        if let Some(ref bid) = env.bot_id {
                                            mgr.activity.remove(bid);
                                        }
                                    }
                                    "turn.completed" => {
                                        // Only count real user turns (skip interrupted or silent routine turns)
                                        let is_interrupted = env.payload.get("interrupted").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let is_routine = env.payload
                                            .get("message")
                                            .and_then(|m| m.get("metadata"))
                                            .and_then(|md| md.get("routine_id"))
                                            .and_then(|v| v.as_str())
                                            .is_some();
                                        if !is_interrupted && !is_routine {
                                            if let Some(ref bid) = env.bot_id {
                                                mgr.mark_turn_activity(bid);
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    _ = mgr.wake.notified() => {
                        // Brief debounce to coalesce rapid edits (e.g. tools + SOUL)
                        tokio::time::sleep(Duration::from_millis(PROFILE_DEBOUNCE_MS)).await;
                        let _ = mgr.run_periodic_sweep(false).await;
                    }
                    _ = periodic.tick() => {
                        // Periodic sweep: only touches DB if there has been any dirty activity
                        let _ = mgr.run_periodic_sweep(false).await;
                    }
                }
            }
        })
    }

    fn collect_bot_snapshot(&self, bot: &BotProfile) -> Result<BotContextSnapshot> {
        let soul_md = self.memory.read_soul(&bot.id).unwrap_or_default();
        let (custom_mcp, composio_apps, direct_thread_ids) =
            self.storage.with_core_read(|c| {
                let mcp = core_repo::list_mcp_servers(c)?
                    .into_iter()
                    .filter(|s| s.enabled && s.allowed_bot_ids.iter().any(|id| id == &bot.id))
                    .collect::<Vec<_>>();
                let composio = core_repo::list_composio_apps(c)?
                    .into_iter()
                    .filter(|a| a.connected && a.allowed_bot_ids.iter().any(|id| id == &bot.id))
                    .collect::<Vec<_>>();
                let tids = core_repo::list_threads(c)?
                    .into_iter()
                    .filter(|t| {
                        t.kind == ThreadKind::Direct
                            && !t.archived
                            && t.bot_id.as_deref() == Some(bot.id.as_str())
                    })
                    .map(|t| t.id)
                    .collect::<Vec<_>>();
                Ok((mcp, composio, tids))
            })?;

        let since = Utc::now() - ChronoDuration::days(LOOKBACK_DAYS);
        let user_messages = self.storage.with_messages_read(|c| {
            messages_repo::list_recent_user_messages_for_threads(
                c,
                &direct_thread_ids,
                since,
                MAX_USER_MESSAGES_SCANNED,
            )
        })?;
        let latest_message_at = user_messages.first().map(|m| m.created_at);

        let fingerprint = compute_profile_fingerprint(bot, &soul_md, &custom_mcp, &composio_apps);
        Ok(BotContextSnapshot {
            bot: bot.clone(),
            soul_md,
            custom_mcp,
            composio_apps,
            fingerprint,
            user_messages,
            latest_message_at,
        })
    }

    async fn compute_tags_for_snapshot(
        &self,
        snapshot: &BotContextSnapshot,
        allow_llm: bool,
    ) -> Vec<QuickTag> {
        let clusters = extract_frequent_user_prompts(&snapshot.user_messages, &*self.vault);
        let has_frequent_history = !clusters.is_empty();
        let has_specialist_identity = has_bot_specialization(snapshot);

        // Rule 3: If the bot has neither clear specialization nor recurring history,
        // return empty immediately (no generic filler tags, no wasted LLM calls).
        if !has_specialist_identity && !has_frequent_history && snapshot.user_messages.len() < 4 {
            return Vec::new();
        }

        if allow_llm && !self.pressure.is_low_memory() {
            if let Ok(Some(llm_tags)) = self.summarize_with_llm(snapshot, &clusters).await {
                return sanitize_quick_tags(llm_tags, &*self.vault);
            }
        }

        self.compute_local_tags(snapshot)
    }

    fn compute_local_tags(&self, snapshot: &BotContextSnapshot) -> Vec<QuickTag> {
        let clusters = extract_frequent_user_prompts(&snapshot.user_messages, &*self.vault);
        let mut tags: Vec<QuickTag> = Vec::new();

        // Rule 2 first: Promote truly recurring user requests (frequency >= 2)
        for cluster in clusters.iter().take(MAX_QUICK_TAGS) {
            let label = shorten_label(&cluster.canonical_prompt);
            if label.chars().count() >= MIN_LABEL_CHARS {
                tags.push(QuickTag {
                    label,
                    prompt: cluster.canonical_prompt.clone(),
                    source: QuickTagSource::Frequency,
                    frequency: cluster.count,
                });
            }
        }

        // Rule 1: Fill remaining slots from the bot's verified specialist tools / integrations
        if tags.len() < MAX_QUICK_TAGS {
            for candidate in derive_profile_tags(snapshot) {
                if tags.len() >= MAX_QUICK_TAGS {
                    break;
                }
                tags.push(candidate);
            }
        }

        sanitize_quick_tags(tags, &*self.vault)
    }

    fn resolve_provider(&self, bot: &BotProfile) -> Result<Option<(ProviderRecord, String, Option<String>)>> {
        let providers = self.storage.with_core_read(core_repo::list_providers)?;
        let provider = if let Some(pid) = bot.provider_id.as_deref() {
            providers
                .into_iter()
                .find(|p| p.id == pid && p.enabled)
                .or_else(|| {
                    self.storage
                        .with_core_read(core_repo::list_providers)
                        .ok()
                        .and_then(|all| all.into_iter().find(|p| p.enabled))
                })
        } else {
            providers.into_iter().find(|p| p.enabled)
        };

        let Some(provider) = provider else {
            return Ok(None);
        };
        let model = bot
            .model
            .clone()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| provider.default_model.clone());
        let api_key = self
            .vault
            .get_secret(&provider.cred_alias)?
            .map(|z| z.as_str().to_string());
        Ok(Some((provider, model, api_key)))
    }

    async fn summarize_with_llm(
        &self,
        snapshot: &BotContextSnapshot,
        clusters: &[FrequencyCluster],
    ) -> Result<Option<Vec<QuickTag>>> {
        let Some((provider, model, api_key)) = self.resolve_provider(&snapshot.bot)? else {
            return Ok(None);
        };

        let system_stable = concat!(
            "你是 QnapAgent 快捷标签提炼器。你的任务是为指定聊天机器人生成显示在输入框上方的「一键发送快捷标签」。\n",
            "必须严格遵守以下 3 条规则：\n",
            "1. 紧扣该 Bot 的真实特点、职责与已授权工具，不编造它不具备的能力；\n",
            "2. 若提供了历史对话样本，优先总结出用户使用频率最高、最可复用的指令（可合并近义表达为一条清晰指令，并估算 frequency 频次）；\n",
            "3. 宁缺毋滥：如果没有足够符合要求的标签（例如空白/未定位 Bot、或对话仅为一次性闲聊/寒暄/含私密单次参数），直接返回空数组 []，绝不硬凑「你好」「帮帮我」「聊聊天」等通用废话。\n",
            "输出格式约束：仅输出合法 JSON 数组（不要 Markdown 代码块、不要解释文字），最多 4 项，每项格式为：\n",
            "{\"label\":\"4到10字短标题\",\"prompt\":\"点击后直接发送给Bot的完整自然语言指令（<=60字）\",\"source\":\"frequency|profile|hybrid\",\"frequency\":0}"
        )
        .to_string();

        let mut user_buf = String::new();
        user_buf.push_str(&format!("Bot 名称：{}\n", snapshot.bot.name));
        user_buf.push_str(&format!("Bot 简介：{}\n", snapshot.bot.role_summary));

        let specialist_tools = collect_specialist_tool_names(snapshot);
        if !specialist_tools.is_empty() {
            user_buf.push_str(&format!(
                "Bot 专属工具与集成：{}\n",
                specialist_tools.join(", ")
            ));
        }
        if !snapshot.bot.allowed_roots.is_empty() {
            user_buf.push_str(&format!(
                "已授权目录数：{}\n",
                snapshot.bot.allowed_roots.len()
            ));
        }

        let soul_excerpt = truncate_chars(snapshot.soul_md.trim(), 900);
        if !soul_excerpt.is_empty() {
            user_buf.push_str("SOUL 设定摘要：\n");
            user_buf.push_str(&soul_excerpt);
            user_buf.push('\n');
        }

        if !clusters.is_empty() {
            user_buf.push_str("\n高频重复提问统计（按频次降序）：\n");
            for c in clusters.iter().take(10) {
                user_buf.push_str(&format!(
                    "- ({}次) {}\n",
                    c.count,
                    truncate_chars(&c.canonical_prompt, 80)
                ));
            }
        }

        let clean_samples = collect_clean_recent_samples(&snapshot.user_messages, &*self.vault, 36);
        if !clean_samples.is_empty() {
            user_buf.push_str("\n近期用户对话消息样本（最新在前）：\n");
            for s in clean_samples {
                user_buf.push_str(&format!("- {}\n", truncate_chars(&s, 90)));
            }
        }

        if matches!(
            self.usage
                .check_budget_before_call(UsageSource::QuickTags, &snapshot.bot.id, 0),
            BudgetDecision::Block { .. }
        ) {
            return Ok(None);
        }

        let provider_for_usage = provider.clone();
        let model_for_usage = model.clone();
        let req = LlmRequest {
            provider,
            api_key,
            model,
            system_stable,
            system_volatile: String::new(),
            messages: vec![LlmMessage {
                role: LlmRole::User,
                content: user_buf,
                images: Vec::new(),
                thinking_blocks: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                name: None,
            }],
            tools: Vec::new(),
            max_tokens: 450,
            thinking_level: Some("off".to_string()),
        };
        let req_for_usage = req.clone();

        let (tx, mut rx) = mpsc::channel::<LlmStreamDelta>(32);
        let llm = Arc::clone(&self.llm);
        let stream_task = tokio::spawn(async move { llm.stream_chat(req, tx).await });

        let mut raw_text = String::new();
        let mut observed_usage: Option<LlmUsage> = None;
        while let Some(delta) = rx.recv().await {
            match delta {
                LlmStreamDelta::Text(chunk) => {
                    if raw_text.len() <= 8192 {
                        raw_text.push_str(&chunk);
                    }
                }
                LlmStreamDelta::Usage(u) => {
                    observed_usage = Some(u);
                }
                _ => {}
            }
        }
        let stream_res = stream_task.await;
        match stream_res {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                tracing::debug!(bot_id = %snapshot.bot.id, error = %e, "quick tag llm stream error");
                return Ok(None);
            }
            Err(e) => {
                tracing::debug!(bot_id = %snapshot.bot.id, error = %e, "quick tag llm task join error");
                return Ok(None);
            }
        }

        let resolved_usage = observed_usage
            .unwrap_or_else(|| estimate_llm_usage(&req_for_usage, &raw_text, "", &[]));
        let _ = self.usage.record_usage(RecordUsageInput {
            source: UsageSource::QuickTags,
            bot_id: snapshot.bot.id.clone(),
            thread_id: None,
            assignment_id: None,
            routine_id: None,
            provider: provider_for_usage,
            model: model_for_usage,
            usage: resolved_usage,
        });

        Ok(parse_llm_quick_tags(&raw_text))
    }
}

fn compute_profile_fingerprint(
    bot: &BotProfile,
    soul_md: &str,
    custom_mcp: &[McpServerRecord],
    composio_apps: &[ComposioAppRecord],
) -> String {
    let mut parts = Vec::new();
    parts.push(bot.name.trim().to_string());
    parts.push(bot.role_summary.trim().to_string());
    let mut tools = bot.allowed_tools.clone();
    tools.sort();
    parts.push(tools.join(","));
    let mut roots = bot.allowed_roots.clone();
    roots.sort();
    parts.push(roots.join(","));
    for m in custom_mcp {
        parts.push(format!("mcp:{}:{}", m.id, m.tools.len()));
    }
    for a in composio_apps {
        parts.push(format!("composio:{}:{}", a.toolkit_slug, a.tools.len()));
    }
    parts.push(soul_md.trim().to_string());
    sha256_hex(&parts.join("\n---\n"))
}

fn collect_specialist_tool_names(snapshot: &BotContextSnapshot) -> Vec<String> {
    let mut out: Vec<String> = snapshot
        .bot
        .allowed_tools
        .iter()
        .filter(|t| !GENERIC_BASELINE_TOOLS.contains(&t.as_str()))
        .cloned()
        .collect();
    for m in &snapshot.custom_mcp {
        out.push(format!("MCP:{}", m.name));
    }
    for a in &snapshot.composio_apps {
        out.push(format!("App:{}", a.display_name));
    }
    out
}

fn has_bot_specialization(snapshot: &BotContextSnapshot) -> bool {
    if !collect_specialist_tool_names(snapshot).is_empty() {
        return true;
    }

    let summary = snapshot.bot.role_summary.trim();
    let is_placeholder_summary = summary.is_empty()
        || summary.contains("你希望我帮你做什么")
        || summary == "自定义家庭助理角色";

    let soul_body = strip_soul_heading(&snapshot.soul_md);
    if !is_placeholder_summary && soul_body.chars().count() >= 25 {
        return true;
    }

    false
}

fn strip_soul_heading(soul: &str) -> String {
    soul.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Derives deterministic bot-specific quick tags strictly from verified specialist
/// capabilities (Rule 1 + Rule 3: returns empty for blank/unspecialized bots).
fn derive_profile_tags(snapshot: &BotContextSnapshot) -> Vec<QuickTag> {
    let tools: HashSet<&str> = snapshot.bot.allowed_tools.iter().map(String::as_str).collect();
    let has_pt = tools.iter().any(|t| t.starts_with("pt_sites_"));
    let has_tr = tools.iter().any(|t| t.starts_with("transmission_"));
    let has_media = tools.iter().any(|t| t.starts_with("media_hub_"));
    let has_nas_health = tools.contains("nas_health");
    let has_qpkg = tools.contains("qpkg_inspect");
    let has_fs_list = tools.contains("fs_list_search");
    let has_fs_dedup = tools.contains("fs_dedup_scan");
    let has_fs_move = tools.contains("fs_organize_move");
    let has_roots = !snapshot.bot.allowed_roots.is_empty();

    let mut out = Vec::new();
    let push_profile = |out: &mut Vec<QuickTag>, label: &str, prompt: &str| {
        if out.len() < MAX_QUICK_TAGS {
            out.push(QuickTag {
                label: label.to_string(),
                prompt: prompt.to_string(),
                source: QuickTagSource::Profile,
                frequency: 0,
            });
        }
    };

    // PT + Transmission specialist
    if has_pt {
        push_profile(
            &mut out,
            "搜片找种",
            "帮我在已配置的 PT 站点搜索近期热门高清资源",
        );
        push_profile(
            &mut out,
            "检查 PT 站点",
            "检查所有已配置 PT 站点的连通状态与账号信息",
        );
    }
    if has_tr {
        push_profile(
            &mut out,
            "查看下载进度",
            "查看 Transmission 当前下载任务、速度与剩余时间",
        );
        if !has_pt {
            push_profile(
                &mut out,
                "做种与已完成",
                "列出 Transmission 中已完成和正在做种的任务概况",
            );
        }
    }

    // MediaHub specialist
    if has_media {
        push_profile(
            &mut out,
            "查看媒体库概况",
            "查看 QnapMediaHub 媒体库统计与最近入库影片",
        );
        push_profile(
            &mut out,
            "检查刮削任务",
            "查看 QnapMediaHub 当前刮削与整理任务状态",
        );
    }

    // NAS ops specialist (avoid flooding chief bot xiaozhi with generic ops if it has everything,
    // keep concise and genuinely useful)
    if has_nas_health {
        push_profile(
            &mut out,
            "NAS 健康巡检",
            "帮我巡检当前 QNAP NAS 的 CPU、内存、存储空间与硬盘健康状态",
        );
    }
    if has_qpkg && !has_pt && !has_tr && !has_media {
        push_profile(
            &mut out,
            "检查插件状态",
            "检查当前 NAS 已安装 QPKG 插件的运行状态",
        );
    }

    // File steward specialist (only when authorized roots actually exist)
    if has_roots {
        if has_fs_dedup {
            push_profile(
                &mut out,
                "扫描重复文件",
                "扫描授权目录中的重复大文件并生成清理建议报告",
            );
        }
        if has_fs_move {
            push_profile(
                &mut out,
                "整理目录文件",
                "检查授权目录中的杂乱文件并给出可逆归档整理方案",
            );
        } else if has_fs_list {
            push_profile(
                &mut out,
                "检索授权目录",
                "帮我查看授权共享目录下的文件结构与大文件分布",
            );
        }
    }

    // Custom MCP servers
    for mcp in &snapshot.custom_mcp {
        if out.len() >= MAX_QUICK_TAGS {
            break;
        }
        let name = truncate_chars(mcp.name.trim(), 8);
        if !name.is_empty() {
            push_profile(
                &mut out,
                &format!("查看 {name}"),
                &format!("使用 {} 查看当前最新状态和关键信息", mcp.name.trim()),
            );
        }
    }

    // Connected Composio apps
    for app in &snapshot.composio_apps {
        if out.len() >= MAX_QUICK_TAGS {
            break;
        }
        let slug = app.toolkit_slug.to_lowercase();
        let (label, prompt) = match slug.as_str() {
            "gmail" => ("查看未读邮件", "帮我总结最近的未读重要邮件"),
            "googlecalendar" => ("今日日程", "查看我今天和明天的日程安排"),
            "github" => ("查看 GitHub 动态", "查看我关注的仓库最新 PR 与 Issue 动态"),
            "notion" => ("检索 Notion", "帮我查找最近更新的 Notion 页面要点"),
            "linear" => ("查看待办 Issue", "列出我当前进行中的 Linear 任务与优先级"),
            _ => continue,
        };
        push_profile(&mut out, label, prompt);
    }

    out
}

fn clean_user_prompt(raw: &str, vault: &dyn SandboxVault) -> Option<String> {
    let redacted = vault.redact_text(raw);
    // Strip leading quote lines (`> ...`) and collapse whitespace
    let mut lines = Vec::new();
    for line in redacted.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('>') {
            continue;
        }
        lines.push(trimmed);
    }
    let joined = lines.join(" ");
    let compact = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = compact
        .trim_matches(|c: char| matches!(c, ' ' | '\t' | '。' | '.' | '!' | '！' | '?' | '？' | ',' | '，'))
        .trim()
        .to_string();

    let char_len = trimmed.chars().count();
    if char_len < 4 || char_len > 120 {
        return None;
    }
    if trimmed.contains("[REDACTED]") {
        return None;
    }
    if is_low_value_phrase(&trimmed) {
        return None;
    }
    Some(trimmed)
}

fn normalize_freq_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || ('\u{4e00}'..='\u{9fff}').contains(c))
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn is_low_value_phrase(s: &str) -> bool {
    let norm = normalize_freq_key(s);
    if norm.chars().count() < 2 {
        return true;
    }
    LOW_VALUE_PHRASES
        .iter()
        .any(|p| normalize_freq_key(p) == norm)
}

/// Extracts recurring human requests (`count >= 2`) ordered by frequency desc, recency desc.
fn extract_frequent_user_prompts(
    messages: &[UserPromptSample],
    vault: &dyn SandboxVault,
) -> Vec<FrequencyCluster> {
    let mut map: HashMap<String, FrequencyCluster> = HashMap::new();
    for msg in messages {
        let Some(cleaned) = clean_user_prompt(&msg.content, vault) else {
            continue;
        };
        let key = normalize_freq_key(&cleaned);
        if key.chars().count() < 3 {
            continue;
        }
        map.entry(key)
            .and_modify(|e| {
                e.count = e.count.saturating_add(1);
                if msg.created_at > e.latest_at {
                    e.latest_at = msg.created_at;
                    e.canonical_prompt = cleaned.clone();
                }
            })
            .or_insert_with(|| FrequencyCluster {
                canonical_prompt: cleaned,
                count: 1,
                latest_at: msg.created_at,
            });
    }

    let mut clusters: Vec<FrequencyCluster> = map
        .into_values()
        .filter(|c| c.count >= 2)
        .collect();
    clusters.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| b.latest_at.cmp(&a.latest_at))
    });
    clusters
}

fn collect_clean_recent_samples(
    messages: &[UserPromptSample],
    vault: &dyn SandboxVault,
    limit: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    for m in messages {
        if out.len() >= limit {
            break;
        }
        if let Some(cleaned) = clean_user_prompt(&m.content, vault) {
            out.push(cleaned);
        }
    }
    out
}

fn shorten_label(prompt: &str) -> String {
    let cleaned = prompt
        .trim()
        .trim_start_matches("帮我")
        .trim_start_matches("请帮我")
        .trim_start_matches("请")
        .trim_start_matches("给我")
        .trim_start_matches("帮忙")
        .trim();
    let base = if cleaned.chars().count() >= MIN_LABEL_CHARS {
        cleaned
    } else {
        prompt.trim()
    };
    truncate_chars(base, 10)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

#[derive(Debug, Deserialize)]
struct RawLlmTag {
    #[serde(default)]
    label: String,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    frequency: u32,
}

fn parse_llm_quick_tags(raw: &str) -> Option<Vec<QuickTag>> {
    let trimmed = raw.trim();
    let json_slice = if let Some(start) = trimmed.find('[') {
        let end = trimmed.rfind(']')?;
        if end < start {
            return None;
        }
        &trimmed[start..=end]
    } else {
        return None;
    };

    let parsed: Vec<RawLlmTag> = serde_json::from_str(json_slice).ok()?;
    let mut out = Vec::new();
    for item in parsed {
        let source = match item.source.trim().to_ascii_lowercase().as_str() {
            "frequency" => QuickTagSource::Frequency,
            "hybrid" => QuickTagSource::Hybrid,
            _ => QuickTagSource::Profile,
        };
        out.push(QuickTag {
            label: item.label,
            prompt: item.prompt,
            source,
            frequency: item.frequency,
        });
    }
    Some(out)
}

fn sanitize_quick_tags(raw_tags: Vec<QuickTag>, vault: &dyn SandboxVault) -> Vec<QuickTag> {
    let mut seen_labels = HashSet::new();
    let mut seen_prompts = HashSet::new();
    let mut out = Vec::new();

    for tag in raw_tags {
        if out.len() >= MAX_QUICK_TAGS {
            break;
        }
        let label = vault
            .redact_text(&tag.label)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let prompt = vault
            .redact_text(&tag.prompt)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        if label.contains("[REDACTED]") || prompt.contains("[REDACTED]") {
            continue;
        }
        let label_trimmed = truncate_chars(label.trim(), MAX_LABEL_CHARS);
        let prompt_trimmed = truncate_chars(prompt.trim(), MAX_PROMPT_CHARS);

        let l_len = label_trimmed.chars().count();
        let p_len = prompt_trimmed.chars().count();
        if l_len < MIN_LABEL_CHARS || p_len < MIN_PROMPT_CHARS {
            continue;
        }
        if is_low_value_phrase(&label_trimmed) || is_low_value_phrase(&prompt_trimmed) {
            continue;
        }

        let l_key = normalize_freq_key(&label_trimmed);
        let p_key = normalize_freq_key(&prompt_trimmed);
        if l_key.is_empty()
            || p_key.is_empty()
            || !seen_labels.insert(l_key)
            || !seen_prompts.insert(p_key)
        {
            continue;
        }

        out.push(QuickTag {
            label: label_trimmed,
            prompt: prompt_trimmed,
            source: tag.source,
            frequency: tag.frequency,
        });
    }
    out
}

pub fn quick_tags_map(records: Vec<BotQuickTagsRecord>) -> BTreeMap<String, Vec<QuickTag>> {
    let mut map = BTreeMap::new();
    for rec in records {
        if !rec.tags.is_empty() {
            map.insert(rec.bot_id, rec.tags);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::ApprovalMode;

    struct DummyVault;
    impl SandboxVault for DummyVault {
        fn set_secret(&self, _alias: &str, _value: &str) -> Result<()> {
            Ok(())
        }
        fn get_secret(&self, _alias: &str) -> Result<Option<zeroize::Zeroizing<String>>> {
            Ok(None)
        }
        fn delete_secret(&self, _alias: &str) -> Result<bool> {
            Ok(false)
        }
        fn has_secret(&self, _alias: &str) -> bool {
            false
        }
        fn resolve_cred_ref(&self, value: &str) -> Result<zeroize::Zeroizing<String>> {
            Ok(zeroize::Zeroizing::new(value.to_string()))
        }
        fn redact_text(&self, input: &str) -> String {
            input.replace("SECRET_KEY_123", "[REDACTED]")
        }
        fn open_scoped_dir(&self, _root: &std::path::Path) -> Result<cap_std::fs::Dir> {
            anyhow::bail!("unused in unit test")
        }
    }

    fn make_bot(id: &str, name: &str, summary: &str, tools: &[&str]) -> BotProfile {
        let now = Utc::now();
        BotProfile {
            id: id.into(),
            name: name.into(),
            emoji: "🤖".into(),
            color: "#14B89A".into(),
            role_summary: summary.into(),
            group_name: None,
            provider_id: None,
            model: None,
            thinking_level: None,
            approval_mode: ApprovalMode::Full,
            allowed_tools: tools.iter().map(|s| s.to_string()).collect(),
            allowed_roots: Vec::new(),
            memory_grants: Vec::new(),
            memory_enabled: true,
            auto_upkeep_enabled: false,
            room_capture_enabled: false,
            pinned: false,
            hidden: false,
            builtin: false,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn rule3_blank_bot_generates_no_tags() {
        let bot = make_bot(
            "bot-blank",
            "Maple",
            "你好，我是 Maple。你希望我帮你做什么？",
            GENERIC_BASELINE_TOOLS,
        );
        let snap = BotContextSnapshot {
            bot,
            soul_md: "# 🍁 Maple\n".into(),
            custom_mcp: Vec::new(),
            composio_apps: Vec::new(),
            fingerprint: "fp".into(),
            user_messages: vec![UserPromptSample {
                content: "你好".into(),
                created_at: Utc::now(),
            }],
            latest_message_at: None,
        };
        assert!(!has_bot_specialization(&snap));
        assert!(derive_profile_tags(&snap).is_empty());
        assert!(extract_frequent_user_prompts(&snap.user_messages, &DummyVault).is_empty());
    }

    #[test]
    fn rule1_pt_bot_derives_specialist_tags() {
        let bot = make_bot(
            "bot-pt",
            "PT下载管家",
            "搜索 PT 站点并管理 Transmission 下载任务",
            &[
                "memory_update",
                "pt_sites_search",
                "transmission_list",
            ],
        );
        let snap = BotContextSnapshot {
            bot,
            soul_md: "# PT下载管家\n负责搜种与下载管理".into(),
            custom_mcp: Vec::new(),
            composio_apps: Vec::new(),
            fingerprint: "fp".into(),
            user_messages: Vec::new(),
            latest_message_at: None,
        };
        let tags = derive_profile_tags(&snap);
        assert!(tags.len() >= 3);
        assert!(tags.iter().any(|t| t.label.contains("搜片")));
        assert!(tags.iter().any(|t| t.label.contains("下载进度")));
    }

    #[test]
    fn rule2_frequency_extractor_ranks_recurring_prompts_and_filters_noise() {
        let now = Utc::now();
        let samples = vec![
            UserPromptSample {
                content: "好的".into(),
                created_at: now,
            },
            UserPromptSample {
                content: "好的".into(),
                created_at: now,
            },
            UserPromptSample {
                content: "帮我看看当前下载速度".into(),
                created_at: now,
            },
            UserPromptSample {
                content: "帮我看看当前下载速度！".into(),
                created_at: now,
            },
            UserPromptSample {
                content: "帮我看看当前下载速度".into(),
                created_at: now,
            },
            UserPromptSample {
                content: "检查一下磁盘空间".into(),
                created_at: now,
            },
            UserPromptSample {
                content: "检查一下磁盘空间".into(),
                created_at: now,
            },
            UserPromptSample {
                content: "我的密钥是 SECRET_KEY_123 请查一下".into(),
                created_at: now,
            },
            UserPromptSample {
                content: "我的密钥是 SECRET_KEY_123 请查一下".into(),
                created_at: now,
            },
        ];
        let clusters = extract_frequent_user_prompts(&samples, &DummyVault);
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].count, 3);
        assert!(clusters[0].canonical_prompt.contains("下载速度"));
        assert_eq!(clusters[1].count, 2);
        assert!(clusters[1].canonical_prompt.contains("磁盘空间"));
    }

    #[test]
    fn llm_parser_handles_empty_and_fenced_json_and_sanitizes() {
        let empty = parse_llm_quick_tags("[]").unwrap();
        assert!(empty.is_empty());

        let fenced = r#"```json
[
  {"label": "你好", "prompt": "你好", "source": "profile", "frequency": 0},
  {"label": "下载速度", "prompt": "查看当前所有任务的下载速度", "source": "frequency", "frequency": 5},
  {"label": "下载速度", "prompt": "重复项", "source": "frequency", "frequency": 2},
  {"label": "隐私泄露", "prompt": "使用 SECRET_KEY_123 登录", "source": "profile", "frequency": 0}
]
```"#;
        let parsed = parse_llm_quick_tags(fenced).unwrap();
        let cleaned = sanitize_quick_tags(parsed, &DummyVault);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned[0].label, "下载速度");
        assert_eq!(cleaned[0].source, QuickTagSource::Frequency);
        assert_eq!(cleaned[0].frequency, 5);
    }
}
