//! Native Telegram Bot Messaging Channel (direct BotFather Token, no Composio required).
//!
//! Security & NAS resource guarantees:
//! - Bot token is encrypted in `vault.bin` (`telegram_bot_token`) and redacted from all errors/logs.
//! - One-time 8-char pairing code binds a single owner private chat (`linked_chat_id`); any other
//!   sender is ignored and audited so strangers can never drive the NAS.
//! - Inbound photos are validated by magic bytes (<= 15 MB) and saved strictly under
//!   `${DATA_DIR}/uploads/` (zero `/tmp` writes).
//! - When disabled or unconfigured, the background task sleeps purely on `Notify` (zero network,
//!   zero SQLite I/O, preserving NAS HDD spindown).

use crate::adapters::security::SandboxVault;
use crate::config::AppConfig;
use crate::contracts::{
    AssignmentStatus, ImageAttachment, TelegramChannelConfig, TelegramChannelView, Thread,
    ThreadKind,
};
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::router::route_direct_message;
use crate::orchestrator::runtime::{RuntimeEngine, SubmitError};
use crate::storage::{Storage, core_repo};
use anyhow::{Context, Result, anyhow, bail};
use chrono::{Duration as ChronoDuration, Utc};
use rand::RngExt;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::Notify;
use uuid::Uuid;

pub const TELEGRAM_BOT_TOKEN_ALIAS: &str = "telegram_bot_token";
const DEFAULT_TELEGRAM_API_BASE: &str = "https://api.telegram.org";
const MAX_TELEGRAM_IMAGE_BYTES: usize = 15 * 1024 * 1024;
const MAX_TELEGRAM_CHUNK_CHARS: usize = 4000;
const PAIRING_TTL_HOURS: i64 = 24;

#[derive(Debug, Clone)]
struct TelegramBotIdentity {
    id: i64,
    username: Option<String>,
    first_name: String,
}

#[derive(Debug, Clone)]
pub struct TelegramUpdateSettings {
    pub enabled: Option<bool>,
    pub default_bot_id: Option<String>,
    pub proxy_url: Option<Option<String>>,
}

pub struct TelegramBridgeService {
    cfg: AppConfig,
    storage: Arc<Storage>,
    vault: Arc<dyn SandboxVault>,
    bus: Arc<EventBus>,
    runtime: Arc<RuntimeEngine>,
    api_base: String,
    wake: Notify,
    generation: AtomicU64,
}

impl TelegramBridgeService {
    pub fn new(
        cfg: AppConfig,
        storage: Arc<Storage>,
        vault: Arc<dyn SandboxVault>,
        bus: Arc<EventBus>,
        runtime: Arc<RuntimeEngine>,
    ) -> Arc<Self> {
        Self::with_api_base(
            cfg,
            storage,
            vault,
            bus,
            runtime,
            DEFAULT_TELEGRAM_API_BASE.to_string(),
        )
    }

    pub fn with_api_base(
        cfg: AppConfig,
        storage: Arc<Storage>,
        vault: Arc<dyn SandboxVault>,
        bus: Arc<EventBus>,
        runtime: Arc<RuntimeEngine>,
        api_base: String,
    ) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            storage,
            vault,
            bus,
            runtime,
            api_base: api_base.trim_end_matches('/').to_string(),
            wake: Notify::new(),
            generation: AtomicU64::new(1),
        })
    }

    pub fn status_view(&self) -> Result<TelegramChannelView> {
        let cfg = self
            .storage
            .with_core_read(core_repo::get_telegram_channel_config)?;
        let has_token = self.vault.has_secret(TELEGRAM_BOT_TOKEN_ALIAS);
        Ok(build_view(&cfg, has_token))
    }

    /// Validates a BotFather token via `getMe`, stores it encrypted in `vault.bin`,
    /// clears any stale webhook, and generates a one-time pairing code when unlinked.
    pub async fn configure_token(
        &self,
        raw_token: &str,
        proxy_url: Option<&str>,
        default_bot_id: Option<&str>,
    ) -> Result<TelegramChannelView> {
        let token = raw_token.trim();
        validate_bot_token_format(token)?;

        let normalized_proxy = normalize_proxy_url(proxy_url)?;
        let client = build_http_client(normalized_proxy.as_deref(), 20)?;

        // Verify token with Telegram `getMe`
        let me = fetch_get_me(&client, &self.api_base, token)
            .await
            .map_err(|e| anyhow!("{}", redact_token(&e.to_string(), token)))?;

        // Best-effort deleteWebhook so long-polling `getUpdates` is never blocked
        let _ = delete_webhook(&client, &self.api_base, token).await;

        let mut cfg = self
            .storage
            .with_core_read(core_repo::get_telegram_channel_config)?;

        let bot_changed = cfg.bot_id != Some(me.id);
        self.vault.set_secret(TELEGRAM_BOT_TOKEN_ALIAS, token)?;

        if let Some(bid) = default_bot_id.map(str::trim).filter(|s| !s.is_empty()) {
            let exists = self
                .storage
                .with_core_read(|c| core_repo::get_bot(c, bid))?
                .is_some_and(|b| !b.hidden);
            if !exists {
                bail!("指定的默认机器人 `{bid}` 不存在");
            }
            cfg.default_bot_id = bid.to_string();
        } else if cfg.default_bot_id.trim().is_empty() {
            cfg.default_bot_id = "xiaozhi".to_string();
        }

        cfg.enabled = true;
        cfg.bot_id = Some(me.id);
        cfg.bot_username = me.username.clone();
        cfg.bot_name = Some(me.first_name.clone());
        cfg.proxy_url = normalized_proxy;
        cfg.last_error = None;
        cfg.updated_at = Utc::now();

        if bot_changed || cfg.linked_chat_id.is_none() {
            cfg.linked_chat_id = None;
            cfg.linked_user_id = None;
            cfg.linked_username = None;
            cfg.linked_display_name = None;
            cfg.linked_at = None;
            cfg.last_update_id = 0;
            cfg.pairing_code = Some(generate_pairing_code());
            cfg.pairing_expires_at = Some(Utc::now() + ChronoDuration::hours(PAIRING_TTL_HOURS));
            cfg.status = "pairing".into();
        } else {
            cfg.status = "connected".into();
        }

        self.save_config_and_emit(
            &cfg,
            "telegram.configure",
            &format!(
                "bot=@{}",
                cfg.bot_username.as_deref().unwrap_or("unknown")
            ),
        )?;
        self.bump_worker();

        Ok(build_view(&cfg, true))
    }

    pub fn regenerate_pairing_code(&self) -> Result<TelegramChannelView> {
        if !self.vault.has_secret(TELEGRAM_BOT_TOKEN_ALIAS) {
            bail!("请先配置 Telegram Bot Token");
        }
        let mut cfg = self
            .storage
            .with_core_read(core_repo::get_telegram_channel_config)?;
        cfg.linked_chat_id = None;
        cfg.linked_user_id = None;
        cfg.linked_username = None;
        cfg.linked_display_name = None;
        cfg.linked_at = None;
        cfg.pairing_code = Some(generate_pairing_code());
        cfg.pairing_expires_at = Some(Utc::now() + ChronoDuration::hours(PAIRING_TTL_HOURS));
        cfg.enabled = true;
        cfg.status = "pairing".into();
        cfg.last_error = None;
        cfg.updated_at = Utc::now();

        self.save_config_and_emit(&cfg, "telegram.regenerate_code", "new_pairing_code")?;
        self.bump_worker();
        Ok(build_view(&cfg, true))
    }

    pub fn update_settings(&self, patch: TelegramUpdateSettings) -> Result<TelegramChannelView> {
        let has_token = self.vault.has_secret(TELEGRAM_BOT_TOKEN_ALIAS);
        let mut cfg = self
            .storage
            .with_core_read(core_repo::get_telegram_channel_config)?;

        if let Some(bid) = patch.default_bot_id {
            let trimmed = bid.trim();
            if trimmed.is_empty() {
                bail!("默认机器人 ID 不能为空");
            }
            let exists = self
                .storage
                .with_core_read(|c| core_repo::get_bot(c, trimmed))?
                .is_some_and(|b| !b.hidden);
            if !exists {
                bail!("未找到指定的机器人 `{trimmed}`");
            }
            if cfg.default_bot_id != trimmed {
                cfg.default_bot_id = trimmed.to_string();
                cfg.active_thread_id = None;
            }
        }

        if let Some(proxy_opt) = patch.proxy_url {
            cfg.proxy_url = normalize_proxy_url(proxy_opt.as_deref())?;
        }

        if let Some(en) = patch.enabled {
            if en && !has_token {
                bail!("请先填写 Telegram Bot Token 后再启用");
            }
            cfg.enabled = en;
            cfg.status = if !has_token {
                "unconfigured".into()
            } else if !en {
                "paused".into()
            } else if cfg.linked_chat_id.is_some() {
                "connected".into()
            } else {
                "pairing".into()
            };
        }

        cfg.last_error = None;
        cfg.updated_at = Utc::now();
        self.save_config_and_emit(
            &cfg,
            "telegram.update",
            &format!("enabled={} bot={}", cfg.enabled, cfg.default_bot_id),
        )?;
        self.bump_worker();
        Ok(build_view(&cfg, has_token))
    }

    pub async fn send_test_message(&self) -> Result<TelegramChannelView> {
        let Some(token) = self.vault.get_secret(TELEGRAM_BOT_TOKEN_ALIAS)? else {
            bail!("尚未配置 Telegram Bot Token");
        };
        let mut cfg = self
            .storage
            .with_core_read(core_repo::get_telegram_channel_config)?;
        let client = build_http_client(cfg.proxy_url.as_deref(), 20)?;

        let me = fetch_get_me(&client, &self.api_base, token.as_str())
            .await
            .map_err(|e| anyhow!("{}", redact_token(&e.to_string(), token.as_str())))?;
        cfg.bot_id = Some(me.id);
        cfg.bot_username = me.username;
        cfg.bot_name = Some(me.first_name);

        if let Some(chat_id) = cfg.linked_chat_id {
            send_text_message(
                &client,
                &self.api_base,
                token.as_str(),
                chat_id,
                "✅ QnapAgent 连接测试成功！你可以直接在此发送文字或图片与 NAS 助手对话。",
            )
            .await
            .map_err(|e| anyhow!("{}", redact_token(&e.to_string(), token.as_str())))?;
            cfg.last_message_at = Some(Utc::now());
            cfg.status = if cfg.enabled {
                "connected".into()
            } else {
                "paused".into()
            };
        }
        cfg.last_error = None;
        cfg.updated_at = Utc::now();
        self.save_config_and_emit(&cfg, "telegram.test", "ok")?;
        Ok(build_view(&cfg, true))
    }

    pub fn disconnect(&self) -> Result<TelegramChannelView> {
        let _ = self.vault.delete_secret(TELEGRAM_BOT_TOKEN_ALIAS)?;
        let cfg = TelegramChannelConfig::default();
        self.save_config_and_emit(&cfg, "telegram.disconnect", "cleared")?;
        self.bump_worker();
        Ok(build_view(&cfg, false))
    }

    fn bump_worker(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.wake.notify_one();
    }

    fn save_config_and_emit(
        &self,
        cfg: &TelegramChannelConfig,
        audit_action: &str,
        audit_detail: &str,
    ) -> Result<()> {
        let has_token = self.vault.has_secret(TELEGRAM_BOT_TOKEN_ALIAS);
        self.storage.with_core_write(|c| {
            core_repo::set_telegram_channel_config(c, cfg)?;
            core_repo::append_audit(c, "owner", audit_action, "telegram", "ok", audit_detail)?;
            Ok(())
        })?;
        let view = build_view(cfg, has_token);
        self.bus.emit(
            "telegram.status",
            None,
            None,
            serde_json::to_value(&view).unwrap_or(Value::Null),
        );
        Ok(())
    }

    /// Background long-polling worker. Sleeps purely on `Notify` when disabled/unconfigured.
    pub fn spawn_worker(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let svc = Arc::clone(self);
        tokio::spawn(async move {
            let mut backoff_secs: u64 = 2;
            loop {
                let gen_before = svc.generation.load(Ordering::SeqCst);
                let cfg = match svc
                    .storage
                    .with_core_read(core_repo::get_telegram_channel_config)
                {
                    Ok(c) => c,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        continue;
                    }
                };
                let token = match svc.vault.get_secret(TELEGRAM_BOT_TOKEN_ALIAS) {
                    Ok(Some(t)) if !t.trim().is_empty() => t,
                    _ => {
                        svc.wake.notified().await;
                        backoff_secs = 2;
                        continue;
                    }
                };

                if !cfg.enabled {
                    svc.wake.notified().await;
                    backoff_secs = 2;
                    continue;
                }

                let client = match build_http_client(cfg.proxy_url.as_deref(), 40) {
                    Ok(c) => c,
                    Err(e) => {
                        svc.record_runtime_error(&format!("代理配置错误: {e}"));
                        tokio::select! {
                            _ = svc.wake.notified() => {}
                            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                        }
                        continue;
                    }
                };

                let poll_fut = fetch_updates(
                    &client,
                    &svc.api_base,
                    token.as_str(),
                    cfg.last_update_id + 1,
                    25,
                );

                let poll_res = tokio::select! {
                    res = poll_fut => Some(res),
                    _ = svc.wake.notified() => None,
                };

                let Some(res) = poll_res else {
                    backoff_secs = 2;
                    continue;
                };

                if svc.generation.load(Ordering::SeqCst) != gen_before {
                    backoff_secs = 2;
                    continue;
                }

                match res {
                    Ok(updates) => {
                        backoff_secs = 2;
                        if !updates.is_empty() {
                            if let Err(e) = svc
                                .process_updates(&client, token.as_str(), updates)
                                .await
                            {
                                let safe = svc
                                    .vault
                                    .redact_text(&redact_token(&e.to_string(), token.as_str()));
                                tracing::warn!(error = %safe, "telegram process_updates failed");
                            }
                        }
                    }
                    Err(e) => {
                        let safe = svc
                            .vault
                            .redact_text(&redact_token(&e.to_string(), token.as_str()));
                        tracing::warn!(error = %safe, backoff_secs, "telegram getUpdates failed");
                        svc.record_runtime_error(&safe);
                        tokio::select! {
                            _ = svc.wake.notified() => { backoff_secs = 2; }
                            _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {
                                backoff_secs = (backoff_secs * 2).min(30);
                            }
                        }
                    }
                }
            }
        })
    }

    fn record_runtime_error(&self, err_msg: &str) {
        if let Ok(mut cfg) = self
            .storage
            .with_core_read(core_repo::get_telegram_channel_config)
        {
            if cfg.last_error.as_deref() == Some(err_msg) && cfg.status == "error" {
                return;
            }
            cfg.last_error = Some(err_msg.chars().take(260).collect());
            cfg.status = "error".into();
            cfg.updated_at = Utc::now();
            let _ = self
                .storage
                .with_core_write(|c| core_repo::set_telegram_channel_config(c, &cfg));
            let view = build_view(&cfg, self.vault.has_secret(TELEGRAM_BOT_TOKEN_ALIAS));
            self.bus.emit(
                "telegram.status",
                None,
                None,
                serde_json::to_value(&view).unwrap_or(Value::Null),
            );
        }
    }

    /// Processes a batch of Telegram updates (also callable directly from tests).
    pub async fn process_updates(
        &self,
        client: &reqwest::Client,
        token: &str,
        updates: Vec<Value>,
    ) -> Result<()> {
        let mut max_uid: Option<i64> = None;
        for upd in updates {
            let uid = upd.get("update_id").and_then(Value::as_i64).unwrap_or(0);
            max_uid = Some(max_uid.map_or(uid, |prev| prev.max(uid)));
            if let Some(msg) = upd.get("message") {
                if let Err(e) = self.handle_single_message(client, token, msg).await {
                    let safe = self
                        .vault
                        .redact_text(&redact_token(&e.to_string(), token));
                    tracing::warn!(update_id = uid, error = %safe, "telegram handle message error");
                }
            }
        }

        if let Some(uid) = max_uid {
            let mut cfg = self
                .storage
                .with_core_read(core_repo::get_telegram_channel_config)?;
            if uid > cfg.last_update_id {
                cfg.last_update_id = uid;
                if cfg.last_error.is_some() {
                    cfg.last_error = None;
                    if cfg.enabled {
                        cfg.status = if cfg.linked_chat_id.is_some() {
                            "connected".into()
                        } else {
                            "pairing".into()
                        };
                    }
                }
                cfg.updated_at = Utc::now();
                self.storage
                    .with_core_write(|c| core_repo::set_telegram_channel_config(c, &cfg))?;
            }
        }
        Ok(())
    }

    async fn handle_single_message(
        &self,
        client: &reqwest::Client,
        token: &str,
        msg: &Value,
    ) -> Result<()> {
        let chat = msg.get("chat").ok_or_else(|| anyhow!("missing chat"))?;
        let chat_type = chat.get("type").and_then(Value::as_str).unwrap_or("");
        if chat_type != "private" {
            // Strictly private owner chats only (never expose NAS tools to public groups)
            return Ok(());
        }
        let chat_id = chat
            .get("id")
            .and_then(Value::as_i64)
            .ok_or_else(|| anyhow!("missing chat.id"))?;

        let from = msg.get("from");
        let user_id = from.and_then(|f| f.get("id")).and_then(Value::as_i64);
        let username = from
            .and_then(|f| f.get("username"))
            .and_then(Value::as_str)
            .map(String::from);
        let display_name = from.map(|f| {
            let first = f.get("first_name").and_then(Value::as_str).unwrap_or("");
            let last = f.get("last_name").and_then(Value::as_str).unwrap_or("");
            format!("{first} {last}").trim().to_string()
        });

        let text = msg
            .get("text")
            .or_else(|| msg.get("caption"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();

        let mut cfg = self
            .storage
            .with_core_read(core_repo::get_telegram_channel_config)?;

        // Phase A: Pairing flow (when no owner account is linked yet)
        if cfg.linked_chat_id.is_none() {
            let expected = cfg.pairing_code.as_deref().unwrap_or("");
            let expired = cfg
                .pairing_expires_at
                .is_some_and(|exp| Utc::now() > exp);
            if !expected.is_empty() && !expired && matches_pairing_code(&text, expected) {
                cfg.linked_chat_id = Some(chat_id);
                cfg.linked_user_id = user_id;
                cfg.linked_username = username.clone();
                cfg.linked_display_name = display_name.filter(|s| !s.is_empty());
                cfg.linked_at = Some(Utc::now());
                cfg.pairing_code = None;
                cfg.pairing_expires_at = None;
                cfg.status = "connected".into();
                cfg.last_error = None;
                cfg.last_message_at = Some(Utc::now());
                cfg.updated_at = Utc::now();

                self.save_config_and_emit(
                    &cfg,
                    "telegram.paired",
                    &format!("chat_id={chat_id}"),
                )?;

                let bot_label = self
                    .storage
                    .with_core_read(|c| core_repo::get_bot(c, &cfg.default_bot_id))
                    .ok()
                    .flatten()
                    .map(|b| format!("{} {}", b.emoji, b.name))
                    .unwrap_or_else(|| cfg.default_bot_id.clone());

                let welcome = format!(
                    "✅ 已成功绑定 QnapAgent！\n\n当前对话角色：{bot_label}\n你可以直接发送文字或图片与我聊天，常用命令：\n• /bots — 查看全部机器人角色\n• /use <名称> — 切换当前聊天角色\n• /new — 开启新对话线程\n• 也可以在消息开头用 @角色名 临时指定角色"
                );
                let _ = send_text_message(client, &self.api_base, token, chat_id, &welcome).await;
                return Ok(());
            }

            if text.starts_with("/start") {
                let hint = if expired {
                    "配对码已过期，请在 QnapAgent「设置 → 消息通道」中重新生成配对码。"
                } else {
                    "请从 QnapAgent「设置 → 消息通道」点击配对链接，或直接发送页面显示的 8 位配对码完成绑定。"
                };
                let _ = send_text_message(client, &self.api_base, token, chat_id, hint).await;
            }
            return Ok(());
        }

        // Phase B: Strict single-owner access control
        if cfg.linked_chat_id != Some(chat_id) {
            let _ = self.storage.with_core_write(|c| {
                core_repo::append_audit(
                    c,
                    "telegram",
                    "telegram.unauthorized_blocked",
                    &chat_id.to_string(),
                    "blocked",
                    username.as_deref().unwrap_or("unknown"),
                )
            });
            return Ok(());
        }

        // Phase C: Built-in slash commands for linked owner
        if text == "/help" || text == "/start" {
            let bot_label = self
                .storage
                .with_core_read(|c| core_repo::get_bot(c, &cfg.default_bot_id))
                .ok()
                .flatten()
                .map(|b| format!("{} {}", b.emoji, b.name))
                .unwrap_or_else(|| cfg.default_bot_id.clone());
            let help = format!(
                "🤖 QnapAgent Telegram 助手\n当前角色：{bot_label}\n\n• /bots — 列出可用角色\n• /use <名称或ID> — 切换当前对话角色\n• /new — 为当前角色开启新会话\n• 直接发送文字、图片，或用 @角色名 指定回复"
            );
            let _ = send_text_message(client, &self.api_base, token, chat_id, &help).await;
            return Ok(());
        }

        if text == "/bots" {
            let bots = self
                .storage
                .with_core_read(core_repo::list_bots)
                .unwrap_or_default();
            let mut lines = vec!["可用机器人角色：".to_string()];
            for b in bots.into_iter().filter(|b| !b.hidden) {
                let mark = if b.id == cfg.default_bot_id { " ✓（当前）" } else { "" };
                lines.push(format!("• {} {}{mark} — {}", b.emoji, b.name, b.role_summary));
            }
            lines.push("\n发送 /use 角色名称 即可切换。".into());
            let _ = send_text_message(client, &self.api_base, token, chat_id, &lines.join("\n")).await;
            return Ok(());
        }

        if let Some(rest) = text.strip_prefix("/use") {
            let target = rest.trim();
            if target.is_empty() {
                let _ = send_text_message(
                    client,
                    &self.api_base,
                    token,
                    chat_id,
                    "用法：/use 角色名称（可先发送 /bots 查看列表）",
                )
                .await;
                return Ok(());
            }
            let bots = self
                .storage
                .with_core_read(core_repo::list_bots)
                .unwrap_or_default();
            let matched = bots.into_iter().find(|b| {
                !b.hidden
                    && (b.id.eq_ignore_ascii_case(target)
                        || b.name.eq_ignore_ascii_case(target)
                        || b.name.to_lowercase().contains(&target.to_lowercase()))
            });
            if let Some(b) = matched {
                cfg.default_bot_id = b.id.clone();
                cfg.active_thread_id = None;
                cfg.updated_at = Utc::now();
                self.save_config_and_emit(&cfg, "telegram.switch_bot", &b.id)?;
                let _ = send_text_message(
                    client,
                    &self.api_base,
                    token,
                    chat_id,
                    &format!("已切换当前对话角色为：{} {}", b.emoji, b.name),
                )
                .await;
            } else {
                let _ = send_text_message(
                    client,
                    &self.api_base,
                    token,
                    chat_id,
                    &format!("未找到名称匹配「{target}」的角色，请发送 /bots 查看全部角色。"),
                )
                .await;
            }
            return Ok(());
        }

        if text == "/new" {
            let new_thread = Thread {
                id: format!("thread-{}", Uuid::now_v7().simple()),
                kind: ThreadKind::Direct,
                bot_id: Some(cfg.default_bot_id.clone()),
                room_id: None,
                title: "Telegram 新对话".into(),
                is_main: false,
                pinned: false,
                archived: false,
                provider_override: None,
                model_override: None,
                thinking_override: None,
                approval_override: None,
                context_reset_at: None,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            };
            self.storage
                .with_core_write(|c| core_repo::upsert_thread(c, &new_thread))?;
            self.bus.emit(
                "thread.created",
                Some(new_thread.id.clone()),
                Some(cfg.default_bot_id.clone()),
                serde_json::to_value(&new_thread).unwrap_or(Value::Null),
            );
            cfg.active_thread_id = Some(new_thread.id);
            cfg.updated_at = Utc::now();
            self.storage
                .with_core_write(|c| core_repo::set_telegram_channel_config(c, &cfg))?;
            let _ = send_text_message(
                client,
                &self.api_base,
                token,
                chat_id,
                "✨ 已开启新的独立对话线程，请直接发送你的问题。",
            )
            .await;
            return Ok(());
        }

        // Phase D: Download optional photo/image attachment into ${DATA_DIR}/uploads/
        let mut attachments = Vec::new();
        if let Some(att) = self.download_inbound_photo(client, token, msg).await? {
            attachments.push(att);
        }

        if text.is_empty() && attachments.is_empty() {
            // Unsupported message type (e.g. voice note without STT or sticker)
            if msg.get("voice").is_some() || msg.get("audio").is_some() {
                let _ = send_text_message(
                    client,
                    &self.api_base,
                    token,
                    chat_id,
                    "当前版本暂支持文字与图片消息，语音转写功能尚未开启，请直接发送文字或图片。",
                )
                .await;
            }
            return Ok(());
        }

        // Resolve target bot (supports inline `@BotName` routing) and direct thread
        let all_bots = self.storage.with_core_read(core_repo::list_bots)?;
        let all_rooms = self.storage.with_core_read(core_repo::list_rooms)?;
        let fallback_bot_id = if all_bots
            .iter()
            .any(|b| !b.hidden && b.id == cfg.default_bot_id)
        {
            cfg.default_bot_id.clone()
        } else {
            "xiaozhi".to_string()
        };
        let routed_bots = route_direct_message(&fallback_bot_id, &all_bots, &all_rooms, &text);
        let target_bot_id = routed_bots
            .first()
            .cloned()
            .unwrap_or_else(|| fallback_bot_id.clone());

        let thread = self.resolve_or_create_direct_thread(
            &target_bot_id,
            if target_bot_id == cfg.default_bot_id {
                cfg.active_thread_id.as_deref()
            } else {
                None
            },
        )?;

        let _ = send_chat_action(client, &self.api_base, token, chat_id, "typing").await;

        let outcome = self
            .runtime
            .execute_channel_turn(&thread, &target_bot_id, &text, attachments, "telegram")
            .await;

        let reply_text = match outcome {
            Ok(out) => {
                if !out.reply_text.trim().is_empty() {
                    out.reply_text
                } else if let Some(err) = out.error {
                    format!("⚠️ 执行未完成：{err}")
                } else if out.status == AssignmentStatus::Completed {
                    "已完成处理。".into()
                } else {
                    "当前任务需要你在 Web 管理界面查看或确认。".into()
                }
            }
            Err(SubmitError::LowMemory(m)) => format!("⚠️ {m}"),
            Err(SubmitError::BadRequest(m))
            | Err(SubmitError::NotFound(m))
            | Err(SubmitError::Internal(m)) => format!("⚠️ 处理失败：{m}"),
        };

        let safe_reply = self.vault.redact_text(&redact_token(&reply_text, token));
        for chunk in split_telegram_chunks(&safe_reply, MAX_TELEGRAM_CHUNK_CHARS) {
            let _ = send_text_message(client, &self.api_base, token, chat_id, &chunk).await;
        }

        cfg.last_message_at = Some(Utc::now());
        cfg.last_error = None;
        cfg.status = "connected".into();
        cfg.updated_at = Utc::now();
        let _ = self
            .storage
            .with_core_write(|c| core_repo::set_telegram_channel_config(c, &cfg));
        let view = build_view(&cfg, true);
        self.bus.emit(
            "telegram.status",
            None,
            None,
            serde_json::to_value(&view).unwrap_or(Value::Null),
        );

        Ok(())
    }

    fn resolve_or_create_direct_thread(
        &self,
        bot_id: &str,
        preferred_thread_id: Option<&str>,
    ) -> Result<Thread> {
        let threads = self.storage.with_core_read(core_repo::list_threads)?;
        if let Some(pid) = preferred_thread_id {
            if let Some(t) = threads.iter().find(|t| {
                t.id == pid
                    && !t.archived
                    && t.kind == ThreadKind::Direct
                    && t.bot_id.as_deref() == Some(bot_id)
            }) {
                return Ok(t.clone());
            }
        }
        if let Some(main) = threads.iter().find(|t| {
            t.kind == ThreadKind::Direct
                && t.bot_id.as_deref() == Some(bot_id)
                && t.is_main
                && !t.archived
        }) {
            return Ok(main.clone());
        }
        let created = Thread {
            id: format!("thread-main-{bot_id}"),
            kind: ThreadKind::Direct,
            bot_id: Some(bot_id.to_string()),
            room_id: None,
            title: "主会话".into(),
            is_main: true,
            pinned: true,
            archived: false,
            provider_override: None,
            model_override: None,
            thinking_override: None,
            approval_override: None,
            context_reset_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        self.storage
            .with_core_write(|c| core_repo::upsert_thread(c, &created))?;
        Ok(created)
    }

    async fn download_inbound_photo(
        &self,
        client: &reqwest::Client,
        token: &str,
        msg: &Value,
    ) -> Result<Option<ImageAttachment>> {
        let file_id = msg
            .get("photo")
            .and_then(Value::as_array)
            .and_then(|arr| arr.last())
            .and_then(|p| p.get("file_id"))
            .and_then(Value::as_str)
            .or_else(|| {
                let doc = msg.get("document")?;
                let mime = doc.get("mime_type").and_then(Value::as_str)?;
                if mime.starts_with("image/") {
                    doc.get("file_id").and_then(Value::as_str)
                } else {
                    None
                }
            });

        let Some(fid) = file_id else {
            return Ok(None);
        };

        let meta_resp = client
            .post(format!("{}/bot{token}/getFile", self.api_base))
            .json(&json!({ "file_id": fid }))
            .send()
            .await
            .context("请求 Telegram getFile 失败")?;
        if !meta_resp.status().is_success() {
            return Ok(None);
        }
        let meta_val: Value = meta_resp.json().await?;
        let Some(file_path) = meta_val
            .pointer("/result/file_path")
            .and_then(Value::as_str)
        else {
            return Ok(None);
        };

        let dl_resp = client
            .get(format!("{}/file/bot{token}/{file_path}", self.api_base))
            .send()
            .await
            .context("下载 Telegram 图片失败")?;
        if !dl_resp.status().is_success() {
            return Ok(None);
        }
        let bytes = dl_resp.bytes().await?;
        if bytes.is_empty() || bytes.len() > MAX_TELEGRAM_IMAGE_BYTES {
            return Ok(None);
        }

        let Some((mime_type, ext)) = detect_image_magic(&bytes) else {
            return Ok(None);
        };

        let id = format!("{}.{ext}", Uuid::now_v7().simple());
        let uploads_dir = self.cfg.uploads_dir();
        let dst = uploads_dir.join(&id);
        let data = bytes.clone();
        tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            std::fs::create_dir_all(&uploads_dir)?;
            std::fs::write(&dst, &data)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o600));
            }
            Ok(())
        })
        .await
        .context("save telegram attachment task failed")??;

        Ok(Some(ImageAttachment {
            id: id.clone(),
            filename: format!("telegram.{ext}"),
            mime_type: mime_type.to_string(),
            size: bytes.len() as u64,
            url: format!("/api/uploads/{id}"),
        }))
    }
}

fn build_view(cfg: &TelegramChannelConfig, has_token: bool) -> TelegramChannelView {
    let pairing_link = match (cfg.bot_username.as_deref(), cfg.pairing_code.as_deref()) {
        (Some(user), Some(code)) if !user.is_empty() && !code.is_empty() => {
            Some(format!("https://t.me/{user}?start={code}"))
        }
        _ => None,
    };
    TelegramChannelView {
        configured: has_token,
        enabled: has_token && cfg.enabled,
        status: if !has_token {
            "unconfigured".into()
        } else {
            cfg.status.clone()
        },
        bot_id: cfg.bot_id,
        bot_username: cfg.bot_username.clone(),
        bot_name: cfg.bot_name.clone(),
        proxy_url: cfg.proxy_url.clone(),
        default_bot_id: cfg.default_bot_id.clone(),
        linked: cfg.linked_chat_id.is_some(),
        linked_chat_id: cfg.linked_chat_id,
        linked_username: cfg.linked_username.clone(),
        linked_display_name: cfg.linked_display_name.clone(),
        linked_at: cfg.linked_at,
        pairing_code: cfg.pairing_code.clone(),
        pairing_link,
        pairing_expires_at: cfg.pairing_expires_at,
        last_error: cfg.last_error.clone(),
        last_message_at: cfg.last_message_at,
        updated_at: cfg.updated_at,
    }
}

fn validate_bot_token_format(token: &str) -> Result<()> {
    let Some((id_part, secret_part)) = token.split_once(':') else {
        bail!("Bot Token 格式无效，应为 BotFather 提供的 `数字ID:密钥` 格式");
    };
    if id_part.is_empty()
        || !id_part.chars().all(|c| c.is_ascii_digit())
        || secret_part.len() < 20
        || secret_part.chars().any(char::is_whitespace)
    {
        bail!("Bot Token 格式无效，请检查是否完整复制了 BotFather 提供的 Token");
    }
    Ok(())
}

fn normalize_proxy_url(raw: Option<&str>) -> Result<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let lower = s.to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://"))
    {
        bail!("代理地址必须以 http://、https://、socks5:// 或 socks5h:// 开头");
    }
    Ok(Some(s.to_string()))
}

fn build_http_client(proxy_url: Option<&str>, timeout_secs: u64) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(format!("QnapAgent/{}", crate::APP_VERSION));
    if let Some(p) = proxy_url {
        let proxy = reqwest::Proxy::all(p).context("无效的代理 URL")?;
        builder = builder.proxy(proxy);
    }
    builder.build().context("构建 Telegram HTTP 客户端失败")
}

async fn fetch_get_me(
    client: &reqwest::Client,
    api_base: &str,
    token: &str,
) -> Result<TelegramBotIdentity> {
    let resp = client
        .get(format!("{api_base}/bot{token}/getMe"))
        .send()
        .await
        .context("无法连接到 Telegram API（国内网络请填写代理地址）")?;
    let status = resp.status();
    let val: Value = resp
        .json()
        .await
        .unwrap_or_else(|_| json!({ "ok": false, "description": "invalid JSON" }));
    if !status.is_success() || val.get("ok").and_then(Value::as_bool) != Some(true) {
        let desc = val
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("Bot Token 验证失败");
        bail!("Telegram 校验失败 (HTTP {}): {desc}", status.as_u16());
    }
    let res = val
        .get("result")
        .ok_or_else(|| anyhow!("Telegram getMe 缺少 result"))?;
    let id = res
        .get("id")
        .and_then(Value::as_i64)
        .ok_or_else(|| anyhow!("Telegram getMe 缺少 bot id"))?;
    let username = res
        .get("username")
        .and_then(Value::as_str)
        .map(String::from);
    let first_name = res
        .get("first_name")
        .and_then(Value::as_str)
        .unwrap_or("Telegram Bot")
        .to_string();
    Ok(TelegramBotIdentity {
        id,
        username,
        first_name,
    })
}

async fn delete_webhook(client: &reqwest::Client, api_base: &str, token: &str) -> Result<()> {
    let _ = client
        .post(format!("{api_base}/bot{token}/deleteWebhook"))
        .json(&json!({ "drop_pending_updates": false }))
        .send()
        .await?;
    Ok(())
}

async fn fetch_updates(
    client: &reqwest::Client,
    api_base: &str,
    token: &str,
    offset: i64,
    timeout_secs: u32,
) -> Result<Vec<Value>> {
    let resp = client
        .post(format!("{api_base}/bot{token}/getUpdates"))
        .json(&json!({
            "offset": offset,
            "timeout": timeout_secs,
            "allowed_updates": ["message"]
        }))
        .send()
        .await
        .context("Telegram getUpdates 网络请求失败")?;
    let status = resp.status();
    let val: Value = resp
        .json()
        .await
        .unwrap_or_else(|_| json!({ "ok": false, "description": "invalid JSON" }));
    if !status.is_success() || val.get("ok").and_then(Value::as_bool) != Some(true) {
        let desc = val
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("getUpdates 失败");
        bail!("HTTP {}: {desc}", status.as_u16());
    }
    Ok(val
        .get("result")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

async fn send_chat_action(
    client: &reqwest::Client,
    api_base: &str,
    token: &str,
    chat_id: i64,
    action: &str,
) -> Result<()> {
    let _ = client
        .post(format!("{api_base}/bot{token}/sendChatAction"))
        .json(&json!({
            "chat_id": chat_id,
            "action": action
        }))
        .send()
        .await?;
    Ok(())
}

async fn send_text_message(
    client: &reqwest::Client,
    api_base: &str,
    token: &str,
    chat_id: i64,
    text: &str,
) -> Result<()> {
    let resp = client
        .post(format!("{api_base}/bot{token}/sendMessage"))
        .json(&json!({
            "chat_id": chat_id,
            "text": text
        }))
        .send()
        .await
        .context("发送 Telegram 消息失败")?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!(
            "Telegram sendMessage 返回 HTTP {}: {}",
            status.as_u16(),
            body.chars().take(200).collect::<String>()
        );
    }
    Ok(())
}

fn generate_pairing_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rng();
    (0..8)
        .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
        .collect()
}

fn matches_pairing_code(text: &str, expected: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case(expected) {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("/start") {
        let arg = rest.trim();
        if arg.eq_ignore_ascii_case(expected) {
            return true;
        }
    }
    false
}

fn redact_token(input: &str, token: &str) -> String {
    if token.is_empty() {
        return input.to_string();
    }
    input.replace(token, "[REDACTED]")
}

fn split_telegram_chunks(text: &str, max_chars: usize) -> Vec<String> {
    if text.chars().count() <= max_chars {
        return vec![text.to_string()];
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;
    for line in text.split_inclusive('\n') {
        let line_len = line.chars().count();
        if line_len > max_chars {
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
                current_len = 0;
            }
            let mut buf = String::new();
            let mut count = 0usize;
            for ch in line.chars() {
                buf.push(ch);
                count += 1;
                if count >= max_chars {
                    chunks.push(std::mem::take(&mut buf));
                    count = 0;
                }
            }
            if !buf.is_empty() {
                current = buf;
                current_len = count;
            }
        } else if current_len + line_len > max_chars {
            chunks.push(std::mem::take(&mut current));
            current.push_str(line);
            current_len = line_len;
        } else {
            current.push_str(line);
            current_len += line_len;
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn detect_image_magic(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("image/png", "png"));
    }
    if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Some(("image/gif", "gif"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_bot_token_and_redacts_secret() {
        assert!(validate_bot_token_format("123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11").is_ok());
        assert!(validate_bot_token_format("not-a-token").is_err());
        assert!(validate_bot_token_format("abc:1234567890123456789012345").is_err());
        let tok = "123456:SECRET_TOKEN_VALUE_123456789";
        let safe = redact_token(&format!("GET /bot{tok}/getMe failed"), tok);
        assert!(!safe.contains(tok));
        assert!(safe.contains("[REDACTED]"));
    }

    #[test]
    fn pairing_code_matches_start_deep_link_and_plain_code() {
        assert!(matches_pairing_code("/start ABCD2345", "ABCD2345"));
        assert!(matches_pairing_code("/start abcd2345", "ABCD2345"));
        assert!(matches_pairing_code("abcd2345", "ABCD2345"));
        assert!(!matches_pairing_code("/start WRONG", "ABCD2345"));
        assert!(!matches_pairing_code("/start", "ABCD2345"));
    }

    #[test]
    fn splits_long_replies_within_telegram_limit() {
        let long = "这是一行测试内容。\n".repeat(600);
        let chunks = split_telegram_chunks(&long, 4000);
        assert!(chunks.len() >= 2);
        assert!(chunks.iter().all(|c| c.chars().count() <= 4000));
        assert_eq!(chunks.concat(), long);
    }
}
