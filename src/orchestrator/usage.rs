//! Token usage ledger, model cost estimator, and spend-guard circuit breaker.
//!
//! Tracks every LLM invocation across Web chat, Telegram, scheduled routines,
//! cross-bot delegation, and background quick-tag synthesis. Enforces hard spend
//! & token caps BEFORE sending upstream LLM requests so runaway routines or tool
//! loops cannot burn API balance.

use crate::adapters::llm::LlmUsage;
use crate::contracts::{
    BudgetLimitItem, LlmUsageEvent, ModelPriceOverride, ProviderRecord, UsageBotBreakdown,
    UsageBudgetConfig, UsageBudgetStatus, UsageDailyPoint, UsageModelBreakdown,
    UsageSource, UsageSourceBreakdown, UsageSummary, UsageWindowStats,
};
use crate::orchestrator::bus::EventBus;
use crate::storage::{Storage, core_repo};
use anyhow::{Result, bail};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone, Utc};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const RETENTION_DAYS: i64 = 90;

#[derive(Debug, Clone)]
pub struct RecordUsageInput {
    pub source: UsageSource,
    pub bot_id: String,
    pub thread_id: Option<String>,
    pub assignment_id: Option<String>,
    pub routine_id: Option<String>,
    pub provider: ProviderRecord,
    pub model: String,
    pub usage: LlmUsage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BudgetDecision {
    Allow { warning: Option<String> },
    Block { rule: String, reason: String },
}

#[derive(Debug, Clone, Copy)]
pub struct ModelPricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
    pub cached_input_per_million: f64,
    pub cache_creation_per_million: f64,
}

pub struct UsageTracker {
    storage: Arc<Storage>,
    bus: Arc<EventBus>,
    write_counter: AtomicU64,
    /// Tracks the local date (`YYYY-MM-DD`) on which we already emitted a warning toast
    /// so repeated calls do not spam SSE notifications.
    last_warn_date: Mutex<Option<String>>,
}

impl UsageTracker {
    pub fn new(storage: Arc<Storage>, bus: Arc<EventBus>) -> Arc<Self> {
        Arc::new(Self {
            storage,
            bus,
            write_counter: AtomicU64::new(0),
            last_warn_date: Mutex::new(None),
        })
    }

    pub fn get_budget_config(&self) -> Result<UsageBudgetConfig> {
        self.storage.with_core_read(core_repo::get_usage_budget_config)
    }

    pub fn update_budget_config(
        &self,
        mut cfg: UsageBudgetConfig,
        actor: &str,
    ) -> Result<(UsageBudgetConfig, UsageBudgetStatus)> {
        validate_and_normalize_budget(&mut cfg)?;
        self.storage
            .with_core_write(|c| core_repo::set_usage_budget_config(c, &cfg))?;
        let _ = self.storage.with_core_write(|c| {
            core_repo::append_audit(
                c,
                actor,
                "usage.budget_updated",
                "usage_budget_config",
                "ok",
                &format!(
                    "enabled={}, daily_usd={:?}, monthly_usd={:?}, daily_tokens={:?}, routine_daily_usd={:?}, routine_calls={:?}, per_turn_tokens={:?}",
                    cfg.enabled,
                    cfg.daily_cost_limit_usd,
                    cfg.monthly_cost_limit_usd,
                    cfg.daily_token_limit,
                    cfg.routine_daily_cost_limit_usd,
                    cfg.routine_daily_call_limit,
                    cfg.per_turn_max_tokens
                ),
            )
        });
        // Reset warning de-dup so new threshold takes effect immediately
        if let Ok(mut g) = self.last_warn_date.lock() {
            *g = None;
        }
        let status = self.get_budget_status()?;
        self.bus.emit(
            "usage.budget_updated",
            None,
            None,
            json!({
                "budget": cfg,
                "status": status,
            }),
        );
        Ok((cfg, status))
    }

    pub fn clear_history(&self, actor: &str) -> Result<usize> {
        let deleted = self
            .storage
            .with_core_write(core_repo::clear_llm_usage_events)?;
        let _ = self.storage.with_core_write(|c| {
            core_repo::append_audit(
                c,
                actor,
                "usage.history_cleared",
                "llm_usage_events",
                "ok",
                &format!("cleared {deleted} usage records"),
            )
        });
        if let Ok(mut g) = self.last_warn_date.lock() {
            *g = None;
        }
        if let Ok(status) = self.get_budget_status() {
            self.bus.emit("usage.updated", None, None, json!({ "status": status }));
        }
        Ok(deleted)
    }

    /// Evaluates spend-guard rules BEFORE issuing an upstream LLM request.
    pub fn check_budget_before_call(
        &self,
        source: UsageSource,
        bot_id: &str,
        turn_tokens_so_far: u64,
    ) -> BudgetDecision {
        let cfg = match self.storage.with_core_read(core_repo::get_usage_budget_config) {
            Ok(c) => c,
            Err(_) => return BudgetDecision::Allow { warning: None },
        };
        if !cfg.enabled {
            return BudgetDecision::Allow { warning: None };
        }

        // 1. Per-turn runaway token loop protection (no DB query required)
        if let Some(max_turn) = cfg.per_turn_max_tokens
            && max_turn > 0
            && turn_tokens_so_far >= max_turn
        {
            let reason = format!(
                "单轮对话已累计消耗 {} tokens，触发单轮防烧钱上限（{} tokens）。已终止本轮继续调用模型，可在「设置 → 用量与预算」调整。",
                format_tokens(turn_tokens_so_far),
                format_tokens(max_turn)
            );
            self.record_block_audit(source, bot_id, "per_turn_max_tokens", &reason);
            return BudgetDecision::Block {
                rule: "per_turn_max_tokens".into(),
                reason,
            };
        }

        let has_window_limit = cfg.daily_cost_limit_usd.is_some()
            || cfg.monthly_cost_limit_usd.is_some()
            || cfg.daily_token_limit.is_some()
            || cfg.routine_daily_cost_limit_usd.is_some()
            || cfg.routine_daily_call_limit.is_some();

        if !has_window_limit {
            return BudgetDecision::Allow { warning: None };
        }

        let (today, month, routine_today) = match self.read_window_totals() {
            Ok(v) => v,
            Err(_) => return BudgetDecision::Allow { warning: None },
        };

        let warn_ratio = cfg.warn_ratio.clamp(0.1, 0.99);

        // 2. Scheduled routine specific caps
        if source == UsageSource::Routine {
            if let Some(limit) = cfg.routine_daily_cost_limit_usd
                && limit > 0.0
                && routine_today.cost_usd >= limit
            {
                let reason = format!(
                    "定时任务今日费用已达 {}，触发定时任务每日防烧钱上限（{}），已自动拦截本次运行。",
                    format_usd(routine_today.cost_usd),
                    format_usd(limit)
                );
                self.record_block_audit(source, bot_id, "routine_daily_cost_limit_usd", &reason);
                return BudgetDecision::Block {
                    rule: "routine_daily_cost_limit_usd".into(),
                    reason,
                };
            }
            if let Some(limit) = cfg.routine_daily_call_limit
                && limit > 0
                && routine_today.calls >= limit as u64
            {
                let reason = format!(
                    "定时任务今日模型调用已达 {} 次，触发定时任务每日次数上限（{} 次），已自动拦截本次运行。",
                    routine_today.calls, limit
                );
                self.record_block_audit(source, bot_id, "routine_daily_call_limit", &reason);
                return BudgetDecision::Block {
                    rule: "routine_daily_call_limit".into(),
                    reason,
                };
            }
        }

        // 3. Global daily token cap
        if let Some(limit) = cfg.daily_token_limit
            && limit > 0
            && today.total_tokens >= limit
        {
            let reason = format!(
                "今日总消耗已达 {} tokens，触发每日 Token 上限（{} tokens）。请在「设置 → 用量与预算」提高上限或等待明日零点自动恢复。",
                format_tokens(today.total_tokens),
                format_tokens(limit)
            );
            self.record_block_audit(source, bot_id, "daily_token_limit", &reason);
            return BudgetDecision::Block {
                rule: "daily_token_limit".into(),
                reason,
            };
        }

        // 4. Global daily USD spend cap
        if let Some(limit) = cfg.daily_cost_limit_usd
            && limit > 0.0
            && today.cost_usd >= limit
        {
            let reason = format!(
                "今日预估费用已达 {}，触发每日防烧钱上限（{}）。请在「设置 → 用量与预算」调整限额或等待明日零点恢复。",
                format_usd(today.cost_usd),
                format_usd(limit)
            );
            self.record_block_audit(source, bot_id, "daily_cost_limit_usd", &reason);
            return BudgetDecision::Block {
                rule: "daily_cost_limit_usd".into(),
                reason,
            };
        }

        // 5. Global monthly USD spend cap
        if let Some(limit) = cfg.monthly_cost_limit_usd
            && limit > 0.0
            && month.cost_usd >= limit
        {
            let reason = format!(
                "本月累计预估费用已达 {}，触发每月防烧钱上限（{}）。请在「设置 → 用量与预算」调整限额。",
                format_usd(month.cost_usd),
                format_usd(limit)
            );
            self.record_block_audit(source, bot_id, "monthly_cost_limit_usd", &reason);
            return BudgetDecision::Block {
                rule: "monthly_cost_limit_usd".into(),
                reason,
            };
        }

        // 6. Warning threshold check (optional background shedding for QuickTags / MemoryUpkeep)
        let warning = detect_warning_message(&cfg, &today, &month, &routine_today, warn_ratio);
        if matches!(source, UsageSource::QuickTags | UsageSource::MemoryUpkeep)
            && cfg.pause_background_on_warn
            && warning.is_some()
        {
            return BudgetDecision::Block {
                rule: "background_warn_pause".into(),
                reason: "预算已达到预警线，已自动跳过后台任务调用，将额度保留给正常对话。".into(),
            };
        }

        BudgetDecision::Allow { warning }
    }

    /// Persists a completed LLM call's token & cost record and emits real-time status updates.
    pub fn record_usage(&self, input: RecordUsageInput) -> Result<LlmUsageEvent> {
        let cfg = self
            .storage
            .with_core_read(core_repo::get_usage_budget_config)
            .unwrap_or_default();
        let usage = input.usage.normalized();
        let cost_usd = estimate_cost_usd(
            &input.model,
            &input.provider.base_url,
            &usage,
            &cfg.price_overrides,
        )
        .unwrap_or(0.0);

        let ev = LlmUsageEvent {
            id: Uuid::now_v7().to_string(),
            source: input.source,
            bot_id: input.bot_id,
            thread_id: input.thread_id,
            assignment_id: input.assignment_id,
            routine_id: input.routine_id,
            provider_id: input.provider.id,
            model: input.model,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cached_input_tokens: usage.cached_input_tokens,
            cache_creation_tokens: usage.cache_creation_tokens,
            total_tokens: usage.total_tokens,
            cost_usd,
            estimated: usage.estimated,
            created_at: Utc::now(),
        };

        self.storage
            .with_core_write(|c| core_repo::insert_llm_usage_event(c, &ev))?;

        // Periodically prune records older than RETENTION_DAYS (every 64 writes) to keep core.db lean on NAS
        if self.write_counter.fetch_add(1, Ordering::Relaxed) % 64 == 0 {
            let cutoff = (Utc::now() - Duration::days(RETENTION_DAYS)).to_rfc3339();
            let _ = self
                .storage
                .with_core_write(|c| core_repo::prune_llm_usage_events_before(c, &cutoff));
        }

        if let Ok(status) = self.get_budget_status() {
            self.bus.emit(
                "usage.updated",
                ev.thread_id.clone(),
                Some(ev.bot_id.clone()),
                json!({
                    "event": ev,
                    "status": status,
                }),
            );
            if status.level == "warning"
                && let Some(msg) = status.message.as_deref()
            {
                let today_key = Local::now().format("%Y-%m-%d").to_string();
                let should_alert = self
                    .last_warn_date
                    .lock()
                    .map(|mut g| {
                        if g.as_deref() == Some(today_key.as_str()) {
                            false
                        } else {
                            *g = Some(today_key);
                            true
                        }
                    })
                    .unwrap_or(false);
                if should_alert {
                    self.bus.emit(
                        "usage.budget_alert",
                        None,
                        Some(ev.bot_id.clone()),
                        json!({
                            "level": "warning",
                            "message": msg,
                            "status": status,
                        }),
                    );
                }
            }
        }

        Ok(ev)
    }

    pub fn get_budget_status(&self) -> Result<UsageBudgetStatus> {
        let cfg = self.storage.with_core_read(core_repo::get_usage_budget_config)?;
        let (today, month, routine_today) = self.read_window_totals()?;
        Ok(build_budget_status(&cfg, &today, &month, &routine_today))
    }

    pub fn get_summary(&self, days: u32) -> Result<UsageSummary> {
        let clamped_days = days.clamp(1, 90);
        let cfg = self.storage.with_core_read(core_repo::get_usage_budget_config)?;
        let (today, month, routine_today) = self.read_window_totals()?;
        let status = build_budget_status(&cfg, &today, &month, &routine_today);

        let local_today = Local::now().date_naive();
        let start_date = local_today - Duration::days((clamped_days - 1) as i64);
        let since_utc = local_midnight_utc(start_date).to_rfc3339();

        let (events, bots, providers) = self.storage.with_core_read(|c| {
            let evs = core_repo::list_llm_usage_events_since(c, &since_utc, 10_000)?;
            let bots = core_repo::list_bots(c)?;
            let providers = core_repo::list_providers(c)?;
            Ok((evs, bots, providers))
        })?;

        let bot_map: HashMap<String, (String, String)> = bots
            .into_iter()
            .map(|b| (b.id, (b.name, b.emoji)))
            .collect();
        let provider_map: HashMap<String, (String, String)> = providers
            .into_iter()
            .map(|p| (p.id, (p.name, p.base_url)))
            .collect();

        // Pre-seed every day in range so charts always have continuous axes
        let mut daily_map: BTreeMap<String, UsageDailyPoint> = BTreeMap::new();
        for offset in 0..clamped_days {
            let d = start_date + Duration::days(offset as i64);
            let key = d.format("%Y-%m-%d").to_string();
            daily_map.insert(
                key.clone(),
                UsageDailyPoint {
                    date: key,
                    input_tokens: 0,
                    output_tokens: 0,
                    cached_input_tokens: 0,
                    total_tokens: 0,
                    cost_usd: 0.0,
                    calls: 0,
                },
            );
        }

        let mut period = UsageWindowStats::default();
        let mut by_bot_map: HashMap<String, UsageBotBreakdown> = HashMap::new();
        let mut by_model_map: HashMap<(String, String), UsageModelBreakdown> = HashMap::new();
        let mut by_source_map: HashMap<UsageSource, UsageSourceBreakdown> = HashMap::new();

        for ev in &events {
            period.input_tokens = period.input_tokens.saturating_add(ev.input_tokens);
            period.output_tokens = period.output_tokens.saturating_add(ev.output_tokens);
            period.cached_input_tokens =
                period.cached_input_tokens.saturating_add(ev.cached_input_tokens);
            period.cache_creation_tokens = period
                .cache_creation_tokens
                .saturating_add(ev.cache_creation_tokens);
            period.total_tokens = period.total_tokens.saturating_add(ev.total_tokens);
            period.cost_usd += ev.cost_usd;
            period.calls += 1;
            if ev.estimated {
                period.estimated_calls += 1;
            }

            let date_key = ev.created_at.with_timezone(&Local).format("%Y-%m-%d").to_string();
            if let Some(pt) = daily_map.get_mut(&date_key) {
                pt.input_tokens = pt.input_tokens.saturating_add(ev.input_tokens);
                pt.output_tokens = pt.output_tokens.saturating_add(ev.output_tokens);
                pt.cached_input_tokens =
                    pt.cached_input_tokens.saturating_add(ev.cached_input_tokens);
                pt.total_tokens = pt.total_tokens.saturating_add(ev.total_tokens);
                pt.cost_usd += ev.cost_usd;
                pt.calls += 1;
            }

            let (bot_name, bot_emoji) = bot_map
                .get(&ev.bot_id)
                .cloned()
                .unwrap_or_else(|| (ev.bot_id.clone(), "🤖".into()));
            let b_entry = by_bot_map.entry(ev.bot_id.clone()).or_insert_with(|| {
                UsageBotBreakdown {
                    bot_id: ev.bot_id.clone(),
                    bot_name,
                    bot_emoji,
                    total_tokens: 0,
                    input_tokens: 0,
                    output_tokens: 0,
                    cost_usd: 0.0,
                    calls: 0,
                }
            });
            b_entry.total_tokens = b_entry.total_tokens.saturating_add(ev.total_tokens);
            b_entry.input_tokens = b_entry.input_tokens.saturating_add(ev.input_tokens);
            b_entry.output_tokens = b_entry.output_tokens.saturating_add(ev.output_tokens);
            b_entry.cost_usd += ev.cost_usd;
            b_entry.calls += 1;

            let (provider_name, provider_url) = provider_map
                .get(&ev.provider_id)
                .cloned()
                .unwrap_or_else(|| (ev.provider_id.clone(), String::new()));
            let priced = resolve_model_pricing(&ev.model, &provider_url, &cfg.price_overrides).is_some();
            let m_entry = by_model_map
                .entry((ev.provider_id.clone(), ev.model.clone()))
                .or_insert_with(|| UsageModelBreakdown {
                    provider_id: ev.provider_id.clone(),
                    provider_name,
                    model: ev.model.clone(),
                    total_tokens: 0,
                    input_tokens: 0,
                    output_tokens: 0,
                    cached_input_tokens: 0,
                    cost_usd: 0.0,
                    calls: 0,
                    priced,
                });
            m_entry.total_tokens = m_entry.total_tokens.saturating_add(ev.total_tokens);
            m_entry.input_tokens = m_entry.input_tokens.saturating_add(ev.input_tokens);
            m_entry.output_tokens = m_entry.output_tokens.saturating_add(ev.output_tokens);
            m_entry.cached_input_tokens =
                m_entry.cached_input_tokens.saturating_add(ev.cached_input_tokens);
            m_entry.cost_usd += ev.cost_usd;
            m_entry.calls += 1;

            let s_entry = by_source_map.entry(ev.source).or_insert_with(|| {
                UsageSourceBreakdown {
                    source: ev.source,
                    label: ev.source.display_label().to_string(),
                    total_tokens: 0,
                    cost_usd: 0.0,
                    calls: 0,
                }
            });
            s_entry.total_tokens = s_entry.total_tokens.saturating_add(ev.total_tokens);
            s_entry.cost_usd += ev.cost_usd;
            s_entry.calls += 1;
        }

        let mut by_bot: Vec<UsageBotBreakdown> = by_bot_map.into_values().collect();
        by_bot.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
        });

        let mut by_model: Vec<UsageModelBreakdown> = by_model_map.into_values().collect();
        by_model.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
        });

        let mut by_source: Vec<UsageSourceBreakdown> = by_source_map.into_values().collect();
        by_source.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
        });

        let recent_events = events.into_iter().take(50).collect();

        Ok(UsageSummary {
            days: clamped_days,
            today,
            this_month: month,
            period,
            routine_today,
            daily_series: daily_map.into_values().collect(),
            by_bot,
            by_model,
            by_source,
            recent_events,
            budget: cfg,
            status,
        })
    }

    pub fn export_csv(&self, days: u32) -> Result<String> {
        let clamped_days = days.clamp(1, 90);
        let local_today = Local::now().date_naive();
        let start_date = local_today - Duration::days((clamped_days - 1) as i64);
        let since_utc = local_midnight_utc(start_date).to_rfc3339();
        let events = self
            .storage
            .with_core_read(|c| core_repo::list_llm_usage_events_since(c, &since_utc, 50_000))?;

        let mut out = String::with_capacity(events.len() * 120 + 160);
        // UTF-8 BOM for clean Chinese display in Excel
        out.push('\u{FEFF}');
        out.push_str(
            "created_at,source,bot_id,provider_id,model,input_tokens,cached_input_tokens,cache_creation_tokens,output_tokens,total_tokens,cost_usd,estimated,thread_id,routine_id\n",
        );
        for ev in events {
            out.push_str(&format!(
                "{},{},{},{},{},{},{},{},{},{},{:.6},{},{},{}\n",
                csv_escape(&ev.created_at.to_rfc3339()),
                csv_escape(ev.source.as_str()),
                csv_escape(&ev.bot_id),
                csv_escape(&ev.provider_id),
                csv_escape(&ev.model),
                ev.input_tokens,
                ev.cached_input_tokens,
                ev.cache_creation_tokens,
                ev.output_tokens,
                ev.total_tokens,
                ev.cost_usd,
                ev.estimated,
                csv_escape(ev.thread_id.as_deref().unwrap_or("")),
                csv_escape(ev.routine_id.as_deref().unwrap_or("")),
            ));
        }
        Ok(out)
    }

    fn read_window_totals(&self) -> Result<(UsageWindowStats, UsageWindowStats, UsageWindowStats)> {
        let now_local = Local::now();
        let today_start = local_midnight_utc(now_local.date_naive()).to_rfc3339();
        let month_first =
            NaiveDate::from_ymd_opt(now_local.year(), now_local.month(), 1).unwrap_or(now_local.date_naive());
        let month_start = local_midnight_utc(month_first).to_rfc3339();

        self.storage.with_core_read(|c| {
            let today = core_repo::sum_usage_since(c, &today_start, None)?;
            let month = core_repo::sum_usage_since(c, &month_start, None)?;
            let routine_today =
                core_repo::sum_usage_since(c, &today_start, Some(UsageSource::Routine))?;
            Ok((today, month, routine_today))
        })
    }

    fn record_block_audit(&self, source: UsageSource, bot_id: &str, rule: &str, reason: &str) {
        let _ = self.storage.with_core_write(|c| {
            core_repo::append_audit(
                c,
                bot_id,
                "usage.budget_blocked",
                rule,
                "blocked",
                &format!("[{}] {}", source.as_str(), reason),
            )
        });
        let status = self.get_budget_status().ok();
        self.bus.emit(
            "usage.budget_alert",
            None,
            Some(bot_id.to_string()),
            json!({
                "level": "blocked",
                "rule": rule,
                "source": source.as_str(),
                "message": reason,
                "status": status,
            }),
        );
    }
}

fn local_midnight_utc(date: NaiveDate) -> DateTime<Utc> {
    let naive = date.and_hms_opt(0, 0, 0).expect("valid midnight");
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| Utc.from_utc_datetime(&naive))
}

fn validate_and_normalize_budget(cfg: &mut UsageBudgetConfig) -> Result<()> {
    if !cfg.usd_to_cny_rate.is_finite() || cfg.usd_to_cny_rate <= 0.0 || cfg.usd_to_cny_rate > 100.0 {
        cfg.usd_to_cny_rate = 7.25;
    }
    if !cfg.warn_ratio.is_finite() {
        cfg.warn_ratio = 0.8;
    }
    cfg.warn_ratio = cfg.warn_ratio.clamp(0.1, 0.99);

    for (name, val) in [
        ("每日费用上限", &mut cfg.daily_cost_limit_usd),
        ("每月费用上限", &mut cfg.monthly_cost_limit_usd),
        ("定时任务每日费用上限", &mut cfg.routine_daily_cost_limit_usd),
    ] {
        if let Some(v) = *val {
            if !v.is_finite() || v < 0.0 {
                bail!("{name}必须为非负数字");
            }
            if v == 0.0 {
                *val = None;
            }
        }
    }
    if cfg.daily_token_limit == Some(0) {
        cfg.daily_token_limit = None;
    }
    if cfg.routine_daily_call_limit == Some(0) {
        cfg.routine_daily_call_limit = None;
    }
    if cfg.per_turn_max_tokens == Some(0) {
        cfg.per_turn_max_tokens = None;
    }

    let mut clean_overrides = Vec::new();
    for mut item in cfg.price_overrides.drain(..) {
        item.model_pattern = item.model_pattern.trim().to_string();
        if item.model_pattern.is_empty() {
            continue;
        }
        if !item.input_per_million.is_finite()
            || item.input_per_million < 0.0
            || !item.output_per_million.is_finite()
            || item.output_per_million < 0.0
        {
            bail!("模型 {} 的单价必须为非负数字", item.model_pattern);
        }
        if let Some(c) = item.cached_input_per_million
            && (!c.is_finite() || c < 0.0)
        {
            bail!("模型 {} 的缓存输入单价必须为非负数字", item.model_pattern);
        }
        clean_overrides.push(item);
        if clean_overrides.len() >= 64 {
            break;
        }
    }
    cfg.price_overrides = clean_overrides;
    Ok(())
}

fn build_budget_status(
    cfg: &UsageBudgetConfig,
    today: &UsageWindowStats,
    month: &UsageWindowStats,
    routine_today: &UsageWindowStats,
) -> UsageBudgetStatus {
    let warn_ratio = cfg.warn_ratio.clamp(0.1, 0.99);
    let mut limits: Vec<BudgetLimitItem> = Vec::new();
    let mut overall_level = "ok".to_string();
    let mut message: Option<String> = None;

    let mut push_limit = |rule: &str, label: &str, current: f64, limit: f64, unit: &str| {
        if limit <= 0.0 {
            return;
        }
        let ratio = (current / limit).max(0.0);
        let item_status = if !cfg.enabled {
            "ok"
        } else if ratio >= 1.0 {
            "blocked"
        } else if ratio >= warn_ratio {
            "warning"
        } else {
            "ok"
        };

        if item_status == "blocked" {
            overall_level = "blocked".into();
            if message.is_none() {
                message = Some(format!(
                    "已触发「{label}」熔断（当前 {} / 上限 {}）",
                    format_limit_value(current, unit),
                    format_limit_value(limit, unit)
                ));
            }
        } else if item_status == "warning" && overall_level != "blocked" {
            overall_level = "warning".into();
            if message.is_none() {
                message = Some(format!(
                    "「{label}」已使用 {:.0}%（{} / {}）",
                    ratio * 100.0,
                    format_limit_value(current, unit),
                    format_limit_value(limit, unit)
                ));
            }
        }

        limits.push(BudgetLimitItem {
            rule: rule.into(),
            label: label.into(),
            current,
            limit,
            ratio,
            unit: unit.into(),
            status: item_status.into(),
        });
    };

    if let Some(lim) = cfg.daily_cost_limit_usd {
        push_limit("daily_cost_limit_usd", "每日总费用", today.cost_usd, lim, "usd");
    }
    if let Some(lim) = cfg.monthly_cost_limit_usd {
        push_limit(
            "monthly_cost_limit_usd",
            "每月总费用",
            month.cost_usd,
            lim,
            "usd",
        );
    }
    if let Some(lim) = cfg.daily_token_limit {
        push_limit(
            "daily_token_limit",
            "每日总 Token",
            today.total_tokens as f64,
            lim as f64,
            "tokens",
        );
    }
    if let Some(lim) = cfg.routine_daily_cost_limit_usd {
        push_limit(
            "routine_daily_cost_limit_usd",
            "定时任务每日费用",
            routine_today.cost_usd,
            lim,
            "usd",
        );
    }
    if let Some(lim) = cfg.routine_daily_call_limit {
        push_limit(
            "routine_daily_call_limit",
            "定时任务每日调用",
            routine_today.calls as f64,
            lim as f64,
            "calls",
        );
    }

    UsageBudgetStatus {
        level: overall_level,
        enabled: cfg.enabled,
        message,
        today_cost_usd: today.cost_usd,
        today_tokens: today.total_tokens,
        today_calls: today.calls,
        month_cost_usd: month.cost_usd,
        month_tokens: month.total_tokens,
        routine_today_cost_usd: routine_today.cost_usd,
        routine_today_calls: routine_today.calls,
        usd_to_cny_rate: cfg.usd_to_cny_rate,
        limits,
    }
}

fn detect_warning_message(
    cfg: &UsageBudgetConfig,
    today: &UsageWindowStats,
    month: &UsageWindowStats,
    routine_today: &UsageWindowStats,
    warn_ratio: f64,
) -> Option<String> {
    if let Some(lim) = cfg.daily_cost_limit_usd
        && lim > 0.0
        && today.cost_usd / lim >= warn_ratio
    {
        return Some(format!(
            "今日费用已达每日上限的 {:.0}%（{} / {}）",
            (today.cost_usd / lim) * 100.0,
            format_usd(today.cost_usd),
            format_usd(lim)
        ));
    }
    if let Some(lim) = cfg.monthly_cost_limit_usd
        && lim > 0.0
        && month.cost_usd / lim >= warn_ratio
    {
        return Some(format!(
            "本月费用已达每月上限的 {:.0}%（{} / {}）",
            (month.cost_usd / lim) * 100.0,
            format_usd(month.cost_usd),
            format_usd(lim)
        ));
    }
    if let Some(lim) = cfg.daily_token_limit
        && lim > 0
        && (today.total_tokens as f64) / (lim as f64) >= warn_ratio
    {
        return Some(format!(
            "今日 Token 已达每日上限的 {:.0}%",
            ((today.total_tokens as f64) / (lim as f64)) * 100.0
        ));
    }
    if let Some(lim) = cfg.routine_daily_cost_limit_usd
        && lim > 0.0
        && routine_today.cost_usd / lim >= warn_ratio
    {
        return Some(format!(
            "定时任务今日费用已达上限的 {:.0}%",
            (routine_today.cost_usd / lim) * 100.0
        ));
    }
    None
}

/// Resolves USD per 1M token pricing for a model.
/// Priority: user `price_overrides` -> local/LAN free check -> built-in reference table.
pub fn resolve_model_pricing(
    model: &str,
    provider_base_url: &str,
    overrides: &[ModelPriceOverride],
) -> Option<ModelPricing> {
    let m = model.trim().to_ascii_lowercase();
    let base = provider_base_url.trim().to_ascii_lowercase();

    // 1. User overrides (exact match first, then longest pattern match)
    let mut best_override: Option<&ModelPriceOverride> = None;
    let mut best_len = 0usize;
    for ov in overrides {
        let pat = ov.model_pattern.trim().to_ascii_lowercase();
        if pat.is_empty() {
            continue;
        }
        if m == pat {
            best_override = Some(ov);
            break;
        }
        if m.contains(&pat) && pat.len() > best_len {
            best_override = Some(ov);
            best_len = pat.len();
        }
    }
    if let Some(ov) = best_override {
        let cached = ov
            .cached_input_per_million
            .unwrap_or(ov.input_per_million * 0.5);
        return Some(ModelPricing {
            input_per_million: ov.input_per_million,
            output_per_million: ov.output_per_million,
            cached_input_per_million: cached,
            cache_creation_per_million: ov.input_per_million * 1.25,
        });
    }

    // 2. Local / LAN inference endpoints (Ollama / vLLM / LM Studio) default to $0
    if is_local_endpoint(&base) || m.contains("ollama") || m.ends_with(":latest") {
        return Some(ModelPricing {
            input_per_million: 0.0,
            output_per_million: 0.0,
            cached_input_per_million: 0.0,
            cache_creation_per_million: 0.0,
        });
    }

    // 3. Built-in reference pricing table (ordered from specific to general)
    let table: &[(&str, f64, f64, f64)] = &[
        // OpenAI
        ("gpt-5-nano", 0.05, 0.40, 0.005),
        ("gpt-5-mini", 0.25, 2.00, 0.025),
        ("gpt-5", 1.25, 10.0, 0.125),
        ("gpt-4.1-nano", 0.10, 0.40, 0.025),
        ("gpt-4.1-mini", 0.40, 1.60, 0.10),
        ("gpt-4.1", 2.00, 8.00, 0.50),
        ("gpt-4o-mini", 0.15, 0.60, 0.075),
        ("gpt-4o", 2.50, 10.0, 1.25),
        ("o4-mini", 1.10, 4.40, 0.275),
        ("o3-mini", 1.10, 4.40, 0.55),
        ("o3", 2.00, 8.00, 0.50),
        ("o1-mini", 1.10, 4.40, 0.55),
        ("o1", 15.0, 60.0, 7.50),
        // Anthropic Claude
        ("claude-3-5-haiku", 0.80, 4.00, 0.08),
        ("claude-haiku-4", 1.00, 5.00, 0.10),
        ("claude-3-haiku", 0.25, 1.25, 0.03),
        ("claude-opus-4", 15.0, 75.0, 1.50),
        ("claude-3-opus", 15.0, 75.0, 1.50),
        ("claude-sonnet-4", 3.00, 15.0, 0.30),
        ("claude-3-7-sonnet", 3.00, 15.0, 0.30),
        ("claude-3-5-sonnet", 3.00, 15.0, 0.30),
        ("claude", 3.00, 15.0, 0.30),
        // DeepSeek
        ("deepseek-reasoner", 0.55, 2.19, 0.14),
        ("deepseek-r1", 0.55, 2.19, 0.14),
        ("deepseek-chat", 0.27, 1.10, 0.07),
        ("deepseek-v3", 0.27, 1.10, 0.07),
        ("deepseek", 0.27, 1.10, 0.07),
        // Google Gemini
        ("gemini-2.5-flash-lite", 0.10, 0.40, 0.025),
        ("gemini-2.5-flash", 0.30, 2.50, 0.075),
        ("gemini-2.0-flash", 0.10, 0.40, 0.025),
        ("gemini-2.5-pro", 1.25, 10.0, 0.31),
        ("gemini-1.5-pro", 1.25, 5.00, 0.31),
        ("gemini-1.5-flash", 0.075, 0.30, 0.018),
        // xAI Grok
        ("grok-3-mini", 0.30, 0.50, 0.075),
        ("grok-3", 3.00, 15.0, 0.75),
        ("grok-4", 3.00, 15.0, 0.75),
        // Qwen / GLM / Moonshot / MiniMax (approximate USD conversion)
        ("qwen-turbo", 0.04, 0.08, 0.02),
        ("qwen-plus", 0.11, 0.28, 0.05),
        ("qwen-max", 0.33, 1.32, 0.16),
        ("qwen3", 0.20, 0.80, 0.10),
        ("qwen", 0.15, 0.60, 0.07),
        ("glm-4-flash", 0.0, 0.0, 0.0),
        ("glm-4", 0.14, 0.14, 0.07),
        ("kimi-k2", 0.60, 2.50, 0.15),
        ("moonshot", 0.60, 2.50, 0.15),
        ("minimax", 0.30, 1.20, 0.08),
    ];

    for &(pattern, inp, outp, cached) in table {
        if m.contains(pattern) {
            return Some(ModelPricing {
                input_per_million: inp,
                output_per_million: outp,
                cached_input_per_million: cached,
                cache_creation_per_million: inp * 1.25,
            });
        }
    }

    None
}

pub fn estimate_cost_usd(
    model: &str,
    provider_base_url: &str,
    usage: &LlmUsage,
    overrides: &[ModelPriceOverride],
) -> Option<f64> {
    let pricing = resolve_model_pricing(model, provider_base_url, overrides)?;
    // If cached_input_tokens is already counted inside input_tokens (OpenAI style),
    // subtract cached from non-cached; for Anthropic, input_tokens is already non-cached,
    // which we distinguish by checking total_tokens vs input+output.
    let uncached_input = if usage.cached_input_tokens > 0
        && usage.input_tokens >= usage.cached_input_tokens
        && usage.total_tokens <= usage.input_tokens.saturating_add(usage.output_tokens).saturating_add(usage.cache_creation_tokens)
    {
        usage.input_tokens.saturating_sub(usage.cached_input_tokens)
    } else {
        usage.input_tokens
    };

    let cost = (uncached_input as f64 / 1_000_000.0) * pricing.input_per_million
        + (usage.cached_input_tokens as f64 / 1_000_000.0) * pricing.cached_input_per_million
        + (usage.cache_creation_tokens as f64 / 1_000_000.0) * pricing.cache_creation_per_million
        + (usage.output_tokens as f64 / 1_000_000.0) * pricing.output_per_million;
    Some(cost.max(0.0))
}

fn is_local_endpoint(base_url_lower: &str) -> bool {
    let stripped = base_url_lower
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let host = stripped.split('/').next().unwrap_or("");
    let host_no_port = if host.starts_with('[') {
        host.split(']').next().unwrap_or(host)
    } else {
        host.split(':').next().unwrap_or(host)
    };
    matches!(host_no_port, "localhost" | "127.0.0.1" | "[::1" | "::1")
        || host_no_port.starts_with("192.168.")
        || host_no_port.starts_with("10.")
        || host_no_port.ends_with(".local")
}

fn format_usd(v: f64) -> String {
    if v >= 1.0 {
        format!("${v:.2}")
    } else if v >= 0.01 {
        format!("${v:.3}")
    } else {
        format!("${v:.4}")
    }
}

fn format_tokens(t: u64) -> String {
    if t >= 1_000_000 {
        format!("{:.2}M", t as f64 / 1_000_000.0)
    } else if t >= 1_000 {
        format!("{:.1}K", t as f64 / 1_000.0)
    } else {
        t.to_string()
    }
}

fn format_limit_value(v: f64, unit: &str) -> String {
    match unit {
        "usd" => format_usd(v),
        "tokens" => format!("{} tokens", format_tokens(v.round().max(0.0) as u64)),
        "calls" => format!("{} 次", v.round().max(0.0) as u64),
        _ => format!("{v:.2}"),
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::security::VaultSandbox;
    use crate::config::AppConfig;
    use crate::contracts::ProviderKind;

    fn test_tempdir() -> tempfile::TempDir {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-tmp");
        std::fs::create_dir_all(&base).expect("create target/test-tmp");
        tempfile::tempdir_in(base).expect("tempdir")
    }

    fn make_provider(base_url: &str, model: &str) -> ProviderRecord {
        ProviderRecord {
            id: "prov-1".into(),
            name: "Test Provider".into(),
            kind: ProviderKind::OpenaiCompat,
            base_url: base_url.into(),
            default_model: model.into(),
            models: vec![model.into()],
            cred_alias: "prov-1".into(),
            has_api_key: true,
            enabled: true,
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn pricing_prefers_overrides_and_treats_local_as_free() {
        let usage = LlmUsage {
            input_tokens: 1_000_000,
            output_tokens: 500_000,
            cached_input_tokens: 500_000,
            cache_creation_tokens: 0,
            total_tokens: 1_500_000,
            estimated: false,
        };
        // Built-in gpt-4o: 0.5M * 2.5 + 0.5M * 1.25 + 0.5M * 10 = 1.25 + 0.625 + 5.0 = 6.875
        let cost = estimate_cost_usd("gpt-4o", "https://api.openai.com/v1", &usage, &[]).unwrap();
        assert!((cost - 6.875).abs() < 1e-6);

        // Local Ollama endpoint is $0
        let local_cost =
            estimate_cost_usd("gpt-4o", "http://127.0.0.1:11434/v1", &usage, &[]).unwrap();
        assert_eq!(local_cost, 0.0);

        // Custom override takes precedence over local & built-in
        let overrides = vec![ModelPriceOverride {
            model_pattern: "gpt-4o".into(),
            input_per_million: 1.0,
            output_per_million: 2.0,
            cached_input_per_million: Some(0.2),
        }];
        let ov_cost =
            estimate_cost_usd("gpt-4o", "http://127.0.0.1:11434/v1", &usage, &overrides).unwrap();
        // 0.5M * 1.0 + 0.5M * 0.2 + 0.5M * 2.0 = 1.6
        assert!((ov_cost - 1.6).abs() < 1e-6);
    }

    #[test]
    fn enforces_daily_routine_per_turn_and_background_warn_rules() {
        let dir = test_tempdir();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 0).unwrap();
        cfg.ensure_layout().unwrap();
        let storage = Storage::open(&cfg).unwrap();
        let vault = Arc::new(VaultSandbox::open(&cfg).unwrap());
        let bus = EventBus::new(&cfg, vault);
        let tracker = UsageTracker::new(Arc::clone(&storage), bus);

        // Configure tight caps
        let budget = UsageBudgetConfig {
            enabled: true,
            daily_cost_limit_usd: Some(0.10),
            routine_daily_cost_limit_usd: Some(0.02),
            routine_daily_call_limit: Some(2),
            per_turn_max_tokens: Some(5_000),
            warn_ratio: 0.8,
            pause_background_on_warn: true,
            ..UsageBudgetConfig::default()
        };
        tracker.update_budget_config(budget, "owner").unwrap();

        // Per-turn token guard triggers immediately when turn_tokens_so_far >= 5000
        let d = tracker.check_budget_before_call(UsageSource::Chat, "xiaozhi", 5_000);
        assert!(matches!(d, BudgetDecision::Block { ref rule, .. } if rule == "per_turn_max_tokens"));

        // Record 2 routine calls costing $0.005 each (reaches routine_daily_call_limit=2)
        let prov = make_provider("https://api.openai.com/v1", "gpt-4o");
        for _ in 0..2 {
            tracker
                .record_usage(RecordUsageInput {
                    source: UsageSource::Routine,
                    bot_id: "xiaozhi".into(),
                    thread_id: Some("t1".into()),
                    assignment_id: None,
                    routine_id: Some("r1".into()),
                    provider: prov.clone(),
                    model: "gpt-4o".into(),
                    usage: LlmUsage {
                        input_tokens: 1_000,
                        output_tokens: 250,
                        cached_input_tokens: 0,
                        cache_creation_tokens: 0,
                        total_tokens: 1_250,
                        estimated: false,
                    },
                })
                .unwrap();
        }
        // Routine should now be blocked by call limit, while normal Chat is still allowed
        let d_routine = tracker.check_budget_before_call(UsageSource::Routine, "xiaozhi", 0);
        assert!(
            matches!(d_routine, BudgetDecision::Block { ref rule, .. } if rule == "routine_daily_call_limit")
        );
        let d_chat = tracker.check_budget_before_call(UsageSource::Chat, "xiaozhi", 0);
        assert!(matches!(d_chat, BudgetDecision::Allow { .. }));

        // Push daily cost to $0.085 (85% >= 80% warn_ratio): Chat allowed with warning, QuickTags paused
        tracker
            .record_usage(RecordUsageInput {
                source: UsageSource::Chat,
                bot_id: "xiaozhi".into(),
                thread_id: Some("t1".into()),
                assignment_id: None,
                routine_id: None,
                provider: prov.clone(),
                model: "gpt-4o".into(),
                usage: LlmUsage {
                    input_tokens: 10_000,
                    output_tokens: 5_000, // 0.025 + 0.05 = 0.075 => total = 0.085
                    cached_input_tokens: 0,
                    cache_creation_tokens: 0,
                    total_tokens: 15_000,
                    estimated: false,
                },
            })
            .unwrap();
        let d_chat_warn = tracker.check_budget_before_call(UsageSource::Chat, "xiaozhi", 0);
        assert!(matches!(d_chat_warn, BudgetDecision::Allow { warning: Some(_) }));
        let d_qt = tracker.check_budget_before_call(UsageSource::QuickTags, "xiaozhi", 0);
        assert!(matches!(d_qt, BudgetDecision::Block { ref rule, .. } if rule == "background_warn_pause"));

        // Push daily cost past $0.10 -> Chat blocked
        tracker
            .record_usage(RecordUsageInput {
                source: UsageSource::Chat,
                bot_id: "xiaozhi".into(),
                thread_id: Some("t1".into()),
                assignment_id: None,
                routine_id: None,
                provider: prov,
                model: "gpt-4o".into(),
                usage: LlmUsage {
                    input_tokens: 10_000,
                    output_tokens: 2_000,
                    cached_input_tokens: 0,
                    cache_creation_tokens: 0,
                    total_tokens: 12_000,
                    estimated: false,
                },
            })
            .unwrap();
        let d_chat_block = tracker.check_budget_before_call(UsageSource::Chat, "xiaozhi", 0);
        assert!(matches!(d_chat_block, BudgetDecision::Block { ref rule, .. } if rule == "daily_cost_limit_usd"));

        // CSV export contains header + 4 rows
        let csv = tracker.export_csv(7).unwrap();
        assert!(csv.starts_with('\u{FEFF}'));
        assert_eq!(csv.lines().count(), 5);
    }
}
