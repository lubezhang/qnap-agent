//! GitHub Releases auto-updater for QNAP native `.qpkg` deployment.
//!
//! Design invariants:
//! - Strictly uses `reqwest` with `rustls + ring` (zero OpenSSL).
//! - Stores all downloads, backups, and helper scripts under `${DATA_DIR}/updates/` (zero `/tmp` writes).
//! - Protects NAS HDD sleep: routine background checks keep state in memory and only write SQLite
//!   on config changes, install/rollback events, or newly discovered releases.
//! - Verifies both `SHA256SUMS.txt` digest (when published in the release) and the `QNAPQPKG`
//!   package footer magic before executing an upgrade.
//! - On QTS hosts, launches a detached BusyBox POSIX `sh` helper that backs up the running binary,
//!   installs the `.qpkg` natively (updating `/etc/config/qpkg.conf`), verifies health, and
//!   automatically rolls back if the new binary fails to start.

use crate::adapters::security::SandboxVault;
use crate::config::AppConfig;
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::pressure::PressureMonitor;
use crate::orchestrator::safety_floor::validate_outbound_url;
use crate::storage::{Storage, core_repo};
use crate::tools::nas_sys;
use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Notify, watch};

pub const UPDATER_SETTINGS_KEY: &str = "updater_config";
pub const UPDATER_TOKEN_ALIAS: &str = "updater/github_token";
pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";
pub const MAX_QPKG_BYTES: u64 = 80 * 1024 * 1024; // 80 MB upper safety cap
const MAX_RELEASE_BODY_CHARS: usize = 12_000;
const DEFAULT_RESPONSE_TIMEOUT_MS: u64 = 90_000; // 90s waiting for HTTP headers (incl. GitHub 302 -> CDN redirects)
const DEFAULT_STALL_TIMEOUT_MS: u64 = 60_000; // 60s with zero incoming bytes -> stall abort
const DOWNLOAD_TOTAL_TIMEOUT_SECS: u64 = 600; // 10 min overall cap for slow-but-steady links
const TRANSIENT_RETRY_DELAY_MS: u64 = 1_500;
const CANCELLED_MARKER: &str = "__QNAP_AGENT_UPDATE_CANCELLED__";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim().trim_start_matches(['v', 'V']);
        if trimmed.is_empty() {
            bail!("版本号为空");
        }
        // Drop build metadata (+...)
        let no_build = trimmed.split('+').next().unwrap_or(trimmed);
        let (core, pre_str) = match no_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (no_build, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.len() != 3 {
            bail!("版本号必须是标准三段式 x.y.z，收到: {raw}");
        }
        let major = parts[0]
            .parse::<u64>()
            .with_context(|| format!("无效主版本号: {raw}"))?;
        let minor = parts[1]
            .parse::<u64>()
            .with_context(|| format!("无效次版本号: {raw}"))?;
        let patch = parts[2]
            .parse::<u64>()
            .with_context(|| format!("无效修订号: {raw}"))?;
        let pre = match pre_str {
            Some(p) if !p.is_empty() => p.split('.').map(String::from).collect(),
            _ => Vec::new(),
        };
        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn normalized(&self) -> String {
        if self.pre.is_empty() {
            format!("{}.{}.{}", self.major, self.minor, self.patch)
        } else {
            format!(
                "{}.{}.{}-{}",
                self.major,
                self.minor,
                self.patch,
                self.pre.join(".")
            )
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater, // stable > prerelease
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                        let ord = match (a.parse::<u64>(), b.parse::<u64>()) {
                            (Ok(na), Ok(nb)) => na.cmp(&nb),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => a.cmp(b),
                        };
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdaterConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub auto_install: bool,
    #[serde(default = "default_repo")]
    pub repo: String,
    #[serde(default = "default_interval_minutes")]
    pub check_interval_minutes: u32,
    #[serde(default)]
    pub include_prerelease: bool,
    #[serde(default)]
    pub mirror_prefix: Option<String>,
    #[serde(default)]
    pub http_proxy: Option<String>,
    #[serde(default = "default_api_base")]
    pub api_base_url: String,
}

fn default_true() -> bool {
    true
}

fn default_repo() -> String {
    crate::APP_GITHUB_REPO.to_string()
}

fn default_interval_minutes() -> u32 {
    360
}

fn default_api_base() -> String {
    DEFAULT_GITHUB_API_BASE.to_string()
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_install: false,
            repo: default_repo(),
            check_interval_minutes: default_interval_minutes(),
            include_prerelease: false,
            mirror_prefix: None,
            http_proxy: None,
            api_base_url: default_api_base(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdaterConfigView {
    pub enabled: bool,
    pub auto_install: bool,
    pub repo: String,
    pub check_interval_minutes: u32,
    pub check_interval_hours: u32,
    pub include_prerelease: bool,
    pub mirror_prefix: Option<String>,
    pub http_proxy: Option<String>,
    pub api_base_url: String,
    pub has_github_token: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateConfigInput {
    pub enabled: Option<bool>,
    pub auto_install: Option<bool>,
    pub repo: Option<String>,
    pub check_interval_minutes: Option<u32>,
    pub check_interval_hours: Option<u32>,
    pub include_prerelease: Option<bool>,
    /// Empty string clears mirror_prefix; omitted preserves existing value.
    pub mirror_prefix: Option<String>,
    /// Empty string clears http_proxy; omitted preserves existing value.
    pub http_proxy: Option<String>,
    /// Optional override for GitHub API base URL (empty resets to default).
    pub api_base_url: Option<String>,
    /// Write-only GitHub PAT; omitted or empty preserves existing token unless `clear_github_token = true`.
    pub github_token: Option<String>,
    #[serde(default)]
    pub clear_github_token: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStage {
    Idle,
    Checking,
    Downloading,
    Verifying,
    Installing,
    Restarting,
    Downloaded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub name: String,
    pub body: String,
    pub html_url: String,
    pub published_at: Option<String>,
    pub prerelease: bool,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    pub checksum_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastInstallOutcome {
    pub status: String, // "succeeded" | "rolled_back" | "failed"
    pub from_version: String,
    pub to_version: String,
    pub finished_at: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateStatus {
    pub current_version: String,
    pub stage: UpdateStage,
    pub update_available: bool,
    pub latest: Option<ReleaseInfo>,
    pub download_bytes: u64,
    pub total_bytes: u64,
    pub progress_pct: u8,
    #[serde(default)]
    pub download_speed_bps: u64,
    #[serde(default)]
    pub stage_detail: Option<String>,
    #[serde(default)]
    pub stage_started_at: Option<DateTime<Utc>>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub next_check_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    pub can_self_install: bool,
    pub qpkg_root: Option<String>,
    pub downloaded_path: Option<String>,
    pub last_install: Option<LastInstallOutcome>,
    pub config: UpdaterConfigView,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    html_url: String,
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

struct ActiveCancel {
    job_id: u64,
    tx: watch::Sender<bool>,
}

pub struct UpdaterService {
    cfg: AppConfig,
    storage: Arc<Storage>,
    vault: Arc<dyn SandboxVault>,
    bus: Arc<EventBus>,
    pressure: Arc<PressureMonitor>,
    current_version: String,
    qpkg_root: Option<PathBuf>,
    state: RwLock<UpdateStatus>,
    op_lock: tokio::sync::Mutex<()>,
    wakeup: Notify,
    last_auto_failed_version: Mutex<Option<String>>,
    next_job_id: AtomicU64,
    active_cancel: Mutex<Option<ActiveCancel>>,
    response_timeout_ms: AtomicU64,
    stall_timeout_ms: AtomicU64,
}

impl UpdaterService {
    pub fn new(
        cfg: AppConfig,
        storage: Arc<Storage>,
        vault: Arc<dyn SandboxVault>,
        bus: Arc<EventBus>,
        pressure: Arc<PressureMonitor>,
    ) -> Arc<Self> {
        let qpkg_root = detect_qpkg_root(None);
        Self::new_with_overrides(
            cfg,
            storage,
            vault,
            bus,
            pressure,
            crate::APP_VERSION.to_string(),
            qpkg_root,
        )
    }

    pub fn new_with_overrides(
        cfg: AppConfig,
        storage: Arc<Storage>,
        vault: Arc<dyn SandboxVault>,
        bus: Arc<EventBus>,
        pressure: Arc<PressureMonitor>,
        current_version: String,
        qpkg_root: Option<PathBuf>,
    ) -> Arc<Self> {
        let updater_cfg = load_updater_config(&storage);
        let config_view = to_config_view(&updater_cfg, vault.as_ref());
        let last_install = read_last_install_outcome(&cfg.updates_dir());

        let initial = UpdateStatus {
            current_version: current_version.clone(),
            stage: UpdateStage::Idle,
            update_available: false,
            latest: None,
            download_bytes: 0,
            total_bytes: 0,
            progress_pct: 0,
            download_speed_bps: 0,
            stage_detail: None,
            stage_started_at: None,
            last_checked_at: None,
            next_check_at: if updater_cfg.enabled {
                Some(Utc::now() + ChronoDuration::seconds(30))
            } else {
                None
            },
            error: None,
            can_self_install: qpkg_root.is_some(),
            qpkg_root: qpkg_root.as_ref().map(|p| p.to_string_lossy().to_string()),
            downloaded_path: None,
            last_install,
            config: config_view,
        };

        Arc::new(Self {
            cfg,
            storage,
            vault,
            bus,
            pressure,
            current_version,
            qpkg_root,
            state: RwLock::new(initial),
            op_lock: tokio::sync::Mutex::new(()),
            wakeup: Notify::new(),
            last_auto_failed_version: Mutex::new(None),
            next_job_id: AtomicU64::new(1),
            active_cancel: Mutex::new(None),
            response_timeout_ms: AtomicU64::new(DEFAULT_RESPONSE_TIMEOUT_MS),
            stall_timeout_ms: AtomicU64::new(DEFAULT_STALL_TIMEOUT_MS),
        })
    }

    /// Overrides response/stall timeouts (primarily for deterministic E2E tests).
    pub fn set_timeouts(&self, response_timeout: Duration, stall_timeout: Duration) {
        self.response_timeout_ms.store(
            response_timeout.as_millis().max(100) as u64,
            AtomicOrdering::Relaxed,
        );
        self.stall_timeout_ms.store(
            stall_timeout.as_millis().max(100) as u64,
            AtomicOrdering::Relaxed,
        );
    }

    fn response_timeout(&self) -> Duration {
        Duration::from_millis(self.response_timeout_ms.load(AtomicOrdering::Relaxed))
    }

    fn stall_timeout(&self) -> Duration {
        Duration::from_millis(self.stall_timeout_ms.load(AtomicOrdering::Relaxed))
    }

    /// Cancels any active online download / verification job and restores updater to Idle.
    /// Does NOT interrupt an already-started QPKG installation or service restart.
    pub fn cancel_active(&self, actor: &str) -> UpdateStatus {
        let had_active = {
            let mut slot = self
                .active_cancel
                .lock()
                .expect("updater cancel lock poisoned");
            if let Some(active) = slot.take() {
                let _ = active.tx.send(true);
                true
            } else {
                false
            }
        };

        let snapshot = {
            let mut st = self.state.write().expect("updater state lock poisoned");
            let cancellable = matches!(
                st.stage,
                UpdateStage::Checking | UpdateStage::Downloading | UpdateStage::Verifying
            );
            if cancellable {
                st.stage = UpdateStage::Idle;
                st.download_bytes = 0;
                st.total_bytes = 0;
                st.progress_pct = 0;
                st.download_speed_bps = 0;
                st.stage_detail = None;
                st.stage_started_at = None;
                st.error = None;
            }
            st.config.has_github_token = self.vault.has_secret(UPDATER_TOKEN_ALIAS);
            st.clone()
        };

        if had_active {
            let _ = self.storage.with_core_write(|c| {
                core_repo::append_audit(
                    c,
                    actor,
                    "updater.cancel",
                    "download",
                    "ok",
                    "cancelled active update operation",
                )?;
                Ok(())
            });
        }
        self.emit_status(&snapshot);
        snapshot
    }

    fn register_cancel(&self) -> (u64, watch::Receiver<bool>) {
        let job_id = self.next_job_id.fetch_add(1, AtomicOrdering::SeqCst);
        let (tx, rx) = watch::channel(false);
        let mut slot = self
            .active_cancel
            .lock()
            .expect("updater cancel lock poisoned");
        if let Some(prev) = slot.replace(ActiveCancel { job_id, tx }) {
            let _ = prev.tx.send(true);
        }
        (job_id, rx)
    }

    fn clear_cancel(&self, job_id: u64) {
        let mut slot = self
            .active_cancel
            .lock()
            .expect("updater cancel lock poisoned");
        if slot.as_ref().map(|a| a.job_id) == Some(job_id) {
            *slot = None;
        }
    }

    fn is_job_active(&self, job_id: u64) -> bool {
        let slot = self
            .active_cancel
            .lock()
            .expect("updater cancel lock poisoned");
        slot.as_ref().map(|a| a.job_id) == Some(job_id)
    }

    pub fn status(&self) -> UpdateStatus {
        let mut st = self.state.read().expect("updater state lock poisoned").clone();
        st.config.has_github_token = self.vault.has_secret(UPDATER_TOKEN_ALIAS);
        st
    }

    /// Updates and persists updater configuration (`settings` + optional encrypted GitHub token).
    pub fn update_config(&self, input: UpdateConfigInput) -> Result<UpdateStatus> {
        let mut current = load_updater_config(&self.storage);

        if let Some(enabled) = input.enabled {
            current.enabled = enabled;
        }
        if let Some(auto_install) = input.auto_install {
            current.auto_install = auto_install;
        }
        if let Some(repo) = input.repo {
            let trimmed = repo.trim().to_string();
            validate_repo_slug(&trimmed)?;
            current.repo = trimmed;
        }
        if let Some(minutes) = input.check_interval_minutes {
            current.check_interval_minutes = minutes.clamp(1, 10080);
        } else if let Some(hours) = input.check_interval_hours {
            current.check_interval_minutes = hours.saturating_mul(60).clamp(1, 10080);
        }
        if let Some(pre) = input.include_prerelease {
            current.include_prerelease = pre;
        }
        if let Some(mirror) = input.mirror_prefix {
            let trimmed = mirror.trim();
            if trimmed.is_empty() {
                current.mirror_prefix = None;
            } else {
                validate_outbound_url(trimmed)?;
                let normalized = if trimmed.ends_with('/') {
                    trimmed.to_string()
                } else {
                    format!("{trimmed}/")
                };
                current.mirror_prefix = Some(normalized);
            }
        }
        if let Some(proxy) = input.http_proxy {
            let trimmed = proxy.trim();
            if trimmed.is_empty() {
                current.http_proxy = None;
            } else {
                validate_proxy_url(trimmed)?;
                current.http_proxy = Some(trimmed.to_string());
            }
        }
        if let Some(api_base) = input.api_base_url {
            let trimmed = api_base.trim().trim_end_matches('/');
            if trimmed.is_empty() {
                current.api_base_url = default_api_base();
            } else {
                validate_outbound_url(trimmed)?;
                current.api_base_url = trimmed.to_string();
            }
        }

        if input.clear_github_token {
            self.vault.delete_secret(UPDATER_TOKEN_ALIAS)?;
        } else if let Some(tok) = input.github_token {
            let trimmed = tok.trim();
            if !trimmed.is_empty() {
                self.vault.set_secret(UPDATER_TOKEN_ALIAS, trimmed)?;
            }
        }

        self.storage.with_core_write(|c| {
            core_repo::set_setting(c, UPDATER_SETTINGS_KEY, &serde_json::to_value(&current)?)?;
            core_repo::append_audit(
                c,
                "owner",
                "updater.config",
                &current.repo,
                "ok",
                &format!(
                    "enabled={} auto_install={} interval={}m prerelease={}",
                    current.enabled,
                    current.auto_install,
                    current.check_interval_minutes,
                    current.include_prerelease
                ),
            )?;
            Ok(())
        })?;

        let view = to_config_view(&current, self.vault.as_ref());
        let snapshot = {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.config = view;
            st.next_check_at = if current.enabled {
                Some(Utc::now() + ChronoDuration::minutes(current.check_interval_minutes as i64))
            } else {
                None
            };
            st.clone()
        };
        self.emit_status(&snapshot);
        self.wakeup.notify_one();
        Ok(snapshot)
    }

    /// Queries GitHub Releases API to check whether a newer QPKG release exists.
    pub async fn check_now(&self, manual: bool) -> Result<UpdateStatus> {
        let _guard = self.op_lock.lock().await;
        self.check_locked(manual).await
    }

    async fn check_locked(&self, manual: bool) -> Result<UpdateStatus> {
        let cfg = load_updater_config(&self.storage);
        validate_repo_slug(&cfg.repo)?;

        {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.stage = UpdateStage::Checking;
            st.error = None;
            st.download_speed_bps = 0;
            st.stage_detail = Some("正在连接更新服务器检查新版本...".to_string());
            st.stage_started_at = Some(Utc::now());
            st.config = to_config_view(&cfg, self.vault.as_ref());
            let snap = st.clone();
            drop(st);
            self.emit_status(&snap);
        }

        let client = build_http_client(
            cfg.http_proxy.as_deref(),
            Duration::from_secs(30),
            Duration::from_secs(20),
            Duration::from_secs(25),
        )?;
        let token = self.vault.get_secret(UPDATER_TOKEN_ALIAS)?;
        let result = fetch_latest_release(&client, &cfg, token.as_deref().map(|s| s.as_str())).await;

        let now = Utc::now();
        let next_check = if cfg.enabled {
            Some(now + ChronoDuration::minutes(cfg.check_interval_minutes as i64))
        } else {
            None
        };

        match result {
            Ok(latest_opt) => {
                let prev_ver = self
                    .state
                    .read()
                    .expect("updater state lock poisoned")
                    .latest
                    .as_ref()
                    .map(|r| r.version.clone());

                let available = latest_opt
                    .as_ref()
                    .map(|rel| is_newer_version(&self.current_version, &rel.version))
                    .unwrap_or(false);

                let snapshot = {
                    let mut st = self.state.write().expect("updater state lock poisoned");
                    st.stage = UpdateStage::Idle;
                    st.stage_detail = None;
                    st.stage_started_at = None;
                    st.last_checked_at = Some(now);
                    st.next_check_at = next_check;
                    st.error = None;
                    st.update_available = available;
                    st.latest = latest_opt.clone();
                    st.config = to_config_view(&cfg, self.vault.as_ref());
                    st.clone()
                };

                // Preserve NAS HDD sleep: only write audit_log on manual checks or when a brand-new release appears
                let newly_found = available
                    && latest_opt
                        .as_ref()
                        .map(|r| prev_ver.as_deref() != Some(r.version.as_str()))
                        .unwrap_or(false);
                if manual || newly_found {
                    let detail = match &latest_opt {
                        Some(rel) => format!(
                            "current={} latest={} available={}",
                            self.current_version, rel.version, available
                        ),
                        None => format!("current={} no_matching_release", self.current_version),
                    };
                    let actor = if manual { "owner" } else { "updater" };
                    let _ = self.storage.with_core_write(|c| {
                        core_repo::append_audit(c, actor, "updater.check", &cfg.repo, "ok", &detail)?;
                        Ok(())
                    });
                }

                self.emit_status(&snapshot);
                Ok(snapshot)
            }
            Err(err) => {
                let msg = self.sanitize_user_error(&err);
                let snapshot = {
                    let mut st = self.state.write().expect("updater state lock poisoned");
                    st.stage = UpdateStage::Failed;
                    st.stage_detail = None;
                    st.stage_started_at = None;
                    st.last_checked_at = Some(now);
                    st.next_check_at = next_check;
                    st.error = Some(msg.clone());
                    st.config = to_config_view(&cfg, self.vault.as_ref());
                    st.clone()
                };
                if manual {
                    let _ = self.storage.with_core_write(|c| {
                        core_repo::append_audit(c, "owner", "updater.check", &cfg.repo, "error", &msg)?;
                        Ok(())
                    });
                }
                self.emit_status(&snapshot);
                Err(anyhow!(msg))
            }
        }
    }

    /// Starts downloading, verifying, and installing the latest release in a detached background
    /// task decoupled from the HTTP request lifecycle, returning immediately with the live status.
    pub async fn start_install_background(
        self: &Arc<Self>,
        force: bool,
        actor: &str,
    ) -> Result<UpdateStatus> {
        {
            let st = self.state.read().expect("updater state lock poisoned");
            if matches!(
                st.stage,
                UpdateStage::Downloading
                    | UpdateStage::Verifying
                    | UpdateStage::Installing
                    | UpdateStage::Restarting
            ) {
                return Ok(st.clone());
            }
            if let Some(ref rel) = st.latest
                && !force
                && !st.update_available
            {
                bail!(
                    "当前版本 v{} 已是最新（远端最新版 v{}）",
                    self.current_version,
                    rel.version
                );
            }
        }

        let (job_id, cancel_rx) = self.register_cancel();
        let initial_snapshot = {
            let mut st = self.state.write().expect("updater state lock poisoned");
            let total = st.latest.as_ref().map(|r| r.asset_size).unwrap_or(0);
            st.stage = if st.latest.is_some() {
                UpdateStage::Downloading
            } else {
                UpdateStage::Checking
            };
            st.error = None;
            st.download_bytes = 0;
            st.total_bytes = total;
            st.progress_pct = 0;
            st.download_speed_bps = 0;
            st.downloaded_path = None;
            st.stage_started_at = Some(Utc::now());
            st.stage_detail = Some(if st.latest.is_some() {
                "正在连接下载服务器...".to_string()
            } else {
                "正在检查最新版本信息...".to_string()
            });
            st.config.has_github_token = self.vault.has_secret(UPDATER_TOKEN_ALIAS);
            st.clone()
        };
        self.emit_status(&initial_snapshot);

        let svc = Arc::clone(self);
        let actor_owned = actor.to_string();
        tokio::spawn(async move {
            let _ = svc
                .run_install_job(job_id, cancel_rx, force, &actor_owned)
                .await;
        });

        Ok(initial_snapshot)
    }

    /// Downloads, verifies (SHA-256 + QNAPQPKG footer), and installs the latest release.
    /// Runs inside an independent spawned task so client disconnects never leave the updater
    /// stuck in `Downloading` forever.
    pub async fn install_now(
        self: &Arc<Self>,
        force: bool,
        actor: &str,
    ) -> Result<UpdateStatus> {
        let (job_id, cancel_rx) = self.register_cancel();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let svc = Arc::clone(self);
        let actor_owned = actor.to_string();
        tokio::spawn(async move {
            let res = svc
                .run_install_job(job_id, cancel_rx, force, &actor_owned)
                .await;
            let _ = tx.send(res);
        });
        rx.await.unwrap_or_else(|_| Err(anyhow!("更新任务意外中断")))
    }

    async fn run_install_job(
        self: &Arc<Self>,
        job_id: u64,
        mut cancel_rx: watch::Receiver<bool>,
        force: bool,
        actor: &str,
    ) -> Result<UpdateStatus> {
        struct JobGuard {
            svc: Arc<UpdaterService>,
            job_id: u64,
            part_path: Option<PathBuf>,
            finished: bool,
        }
        impl Drop for JobGuard {
            fn drop(&mut self) {
                if let Some(ref p) = self.part_path
                    && !self.finished
                {
                    let _ = std::fs::remove_file(p);
                }
                let was_active = self.svc.is_job_active(self.job_id);
                self.svc.clear_cancel(self.job_id);
                if !self.finished && was_active {
                    let snapshot = {
                        let mut st = self
                            .svc
                            .state
                            .write()
                            .expect("updater state lock poisoned");
                        if matches!(
                            st.stage,
                            UpdateStage::Checking
                                | UpdateStage::Downloading
                                | UpdateStage::Verifying
                                | UpdateStage::Installing
                        ) {
                            st.stage = UpdateStage::Failed;
                            st.download_speed_bps = 0;
                            st.stage_detail = None;
                            st.stage_started_at = None;
                            st.error = Some("更新任务意外中断，请重试".to_string());
                        }
                        st.clone()
                    };
                    self.svc.emit_status(&snapshot);
                }
            }
        }

        let mut guard = JobGuard {
            svc: Arc::clone(self),
            job_id,
            part_path: None,
            finished: false,
        };

        let _op_guard = self.op_lock.lock().await;
        if *cancel_rx.borrow() {
            guard.finished = true;
            bail!("已取消更新下载");
        }

        // Refresh release metadata if never checked yet
        let need_check = self
            .state
            .read()
            .expect("updater state lock poisoned")
            .latest
            .is_none();
        if need_check {
            if let Err(e) = self.check_locked(actor == "owner").await {
                guard.finished = true;
                return Err(e);
            }
        }

        if *cancel_rx.borrow() {
            guard.finished = true;
            bail!("已取消更新下载");
        }

        let (release, available) = {
            let st = self.state.read().expect("updater state lock poisoned");
            (st.latest.clone(), st.update_available)
        };

        let Some(release) = release else {
            let err = anyhow!("未找到可安装的版本安装包（*.qpkg）");
            guard.finished = true;
            return Err(self.fail_install(actor, "unknown", err));
        };
        if !force && !available {
            let err = anyhow!(
                "当前版本 v{} 已是最新（远端最新版 v{}）",
                self.current_version,
                release.version
            );
            guard.finished = true;
            {
                let mut st = self.state.write().expect("updater state lock poisoned");
                st.stage = UpdateStage::Idle;
                st.stage_detail = None;
                st.stage_started_at = None;
                st.download_speed_bps = 0;
                let snap = st.clone();
                drop(st);
                self.emit_status(&snap);
            }
            return Err(err);
        }

        let cfg = load_updater_config(&self.storage);
        let token = self.vault.get_secret(UPDATER_TOKEN_ALIAS)?;
        let token_ref = token.as_deref().map(|s| s.as_str());

        let updates_dir = self.cfg.updates_dir();
        std::fs::create_dir_all(&updates_dir)
            .with_context(|| format!("create updates dir {}", updates_dir.display()))?;

        let safe_asset = sanitize_asset_filename(&release.asset_name)?;
        let part_path = updates_dir.join(format!("{safe_asset}.part"));
        let final_path = updates_dir.join(&safe_asset);
        let _ = std::fs::remove_file(&part_path);
        guard.part_path = Some(part_path.clone());

        // Stage: Downloading
        {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.stage = UpdateStage::Downloading;
            st.error = None;
            st.download_bytes = 0;
            st.total_bytes = release.asset_size;
            st.progress_pct = 0;
            st.download_speed_bps = 0;
            st.downloaded_path = None;
            st.stage_started_at = Some(Utc::now());
            st.stage_detail = Some(if cfg.mirror_prefix.is_some() {
                "正在通过加速镜像连接下载服务器...".to_string()
            } else {
                "正在连接下载服务器...".to_string()
            });
            let snap = st.clone();
            drop(st);
            self.emit_status(&snap);
        }

        let resp_timeout = self.response_timeout();
        let stall_timeout = self.stall_timeout();
        let download_io_timeout = resp_timeout
            .max(stall_timeout)
            .saturating_add(Duration::from_secs(5));
        let download_client = build_http_client(
            cfg.http_proxy.as_deref(),
            Duration::from_secs(DOWNLOAD_TOTAL_TIMEOUT_SECS),
            resp_timeout.saturating_add(Duration::from_secs(5)),
            download_io_timeout,
        )?;
        let download_url = apply_mirror_prefix(&release.asset_url, cfg.mirror_prefix.as_deref());

        let computed_sha = match self
            .stream_download_with_sha256(
                &download_client,
                &download_url,
                &release.asset_url,
                token_ref,
                &part_path,
                release.asset_size,
                &mut cancel_rx,
            )
            .await
        {
            Ok(sha) => sha,
            Err(e) => {
                let _ = std::fs::remove_file(&part_path);
                guard.finished = true;
                if is_cancelled_err(&e) || *cancel_rx.borrow() {
                    self.reset_cancelled_if_still_active(job_id);
                    bail!("已取消更新下载");
                }
                return Err(self.fail_install(actor, &release.version, e));
            }
        };

        // Stage: Verifying (SHA256SUMS.txt + QNAPQPKG footer)
        {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.stage = UpdateStage::Verifying;
            st.progress_pct = 100;
            st.download_speed_bps = 0;
            st.stage_started_at = Some(Utc::now());
            st.stage_detail = Some("正在校验 QNAPQPKG 签名与 SHA-256...".to_string());
            let snap = st.clone();
            drop(st);
            self.emit_status(&snap);
        }

        if let Err(e) = verify_qpkg_footer(&part_path) {
            let _ = std::fs::remove_file(&part_path);
            guard.finished = true;
            return Err(self.fail_install(actor, &release.version, e));
        }

        let Some(checksum_url) = &release.checksum_url else {
            let _ = std::fs::remove_file(&part_path);
            guard.finished = true;
            return Err(self.fail_install(
                actor,
                &release.version,
                anyhow!("该 GitHub Release 缺少 SHA256SUMS.txt 校验文件，已拒绝安装以保障安装包完整性"),
            ));
        };
        {
            let checksum_timeout = self.response_timeout().min(Duration::from_secs(45));
            let checksum_client = build_http_client(
                cfg.http_proxy.as_deref(),
                checksum_timeout.saturating_add(Duration::from_secs(5)),
                checksum_timeout.saturating_add(Duration::from_secs(5)),
                checksum_timeout.saturating_add(Duration::from_secs(5)),
            )?;
            let expected = match fetch_expected_sha256(
                &checksum_client,
                checksum_url,
                cfg.mirror_prefix.as_deref(),
                token_ref,
                &release.asset_name,
                checksum_timeout,
                &mut cancel_rx,
            )
            .await
            {
                Ok(exp) => exp,
                Err(e) => {
                    let _ = std::fs::remove_file(&part_path);
                    guard.finished = true;
                    if is_cancelled_err(&e) || *cancel_rx.borrow() {
                        self.reset_cancelled_if_still_active(job_id);
                        bail!("已取消更新下载");
                    }
                    return Err(self.fail_install(actor, &release.version, e));
                }
            };
            if !computed_sha.eq_ignore_ascii_case(&expected) {
                let _ = std::fs::remove_file(&part_path);
                guard.finished = true;
                return Err(self.fail_install(
                    actor,
                    &release.version,
                    anyhow!(
                        "SHA-256 校验不匹配（期望 {expected}，实际 {computed_sha}），已丢弃安装包"
                    ),
                ));
            }
        }

        if *cancel_rx.borrow() {
            let _ = std::fs::remove_file(&part_path);
            guard.finished = true;
            self.reset_cancelled_if_still_active(job_id);
            bail!("已取消更新下载");
        }

        let res = self.finalize_and_install_verified_qpkg(
            actor,
            &release.version,
            &computed_sha,
            &part_path,
            &final_path,
        );
        guard.finished = true;
        res
    }

    fn reset_cancelled_if_still_active(&self, job_id: u64) {
        if !self.is_job_active(job_id) {
            return;
        }
        let snapshot = {
            let mut st = self.state.write().expect("updater state lock poisoned");
            if matches!(
                st.stage,
                UpdateStage::Checking | UpdateStage::Downloading | UpdateStage::Verifying
            ) {
                st.stage = UpdateStage::Idle;
                st.download_bytes = 0;
                st.total_bytes = 0;
                st.progress_pct = 0;
                st.download_speed_bps = 0;
                st.stage_detail = None;
                st.stage_started_at = None;
                st.error = None;
            }
            st.clone()
        };
        self.emit_status(&snapshot);
    }

    /// Streams a manually uploaded `.qpkg` package to disk (zero full-file RAM buffering),
    /// verifies QDK2 `QNAPQPKG` magic and optional expected SHA-256, then executes the same
    /// atomic QTS in-place upgrade + rollback pipeline as online updates.
    pub async fn install_from_upload<S, B, E>(
        &self,
        raw_filename: &str,
        expected_sha256: Option<&str>,
        total_hint: u64,
        mut stream: S,
        actor: &str,
    ) -> Result<UpdateStatus>
    where
        S: futures_util::Stream<Item = std::result::Result<B, E>> + Unpin,
        B: AsRef<[u8]>,
        E: std::fmt::Display,
    {
        let _guard = self.op_lock.lock().await;
        self.audit_last_install_if_new();

        let safe_asset = normalize_manual_qpkg_filename(raw_filename)?;
        let target_version = extract_version_from_filename(&safe_asset)
            .unwrap_or_else(|| "manual".to_string());

        let expected_sha = expected_sha256
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        if let Some(ref exp) = expected_sha
            && (exp.len() != 64 || !exp.chars().all(|c| c.is_ascii_hexdigit()))
        {
            bail!("SHA-256 校验值格式无效，应为 64 位十六进制字符");
        }

        if total_hint > MAX_QPKG_BYTES {
            bail!(
                "上传文件过大（上限 {} MB）",
                MAX_QPKG_BYTES / (1024 * 1024)
            );
        }

        let updates_dir = self.cfg.updates_dir();
        std::fs::create_dir_all(&updates_dir)
            .with_context(|| format!("create updates dir {}", updates_dir.display()))?;

        let part_path = updates_dir.join(format!("manual-{safe_asset}.part"));
        let final_path = updates_dir.join(format!("manual-{safe_asset}"));
        let _ = std::fs::remove_file(&part_path);

        // Stage: Downloading (receiving upload stream)
        {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.stage = UpdateStage::Downloading;
            st.error = None;
            st.download_bytes = 0;
            st.total_bytes = total_hint;
            st.progress_pct = 0;
            st.download_speed_bps = 0;
            st.stage_started_at = Some(Utc::now());
            st.stage_detail = Some("正在接收上传的 .qpkg 安装包...".to_string());
            st.downloaded_path = None;
            let snap = st.clone();
            drop(st);
            self.emit_status(&snap);
        }

        struct UploadGuard<'a> {
            svc: &'a UpdaterService,
            part_path: PathBuf,
            completed: bool,
        }
        impl Drop for UploadGuard<'_> {
            fn drop(&mut self) {
                if !self.completed {
                    let _ = std::fs::remove_file(&self.part_path);
                    let snap = {
                        let mut st = self.svc.state.write().expect("updater state lock poisoned");
                        if matches!(st.stage, UpdateStage::Downloading | UpdateStage::Verifying) {
                            st.stage = UpdateStage::Failed;
                            st.download_speed_bps = 0;
                            st.stage_detail = None;
                            st.stage_started_at = None;
                            st.error = Some("安装包上传连接中断，请重新上传".to_string());
                        }
                        st.clone()
                    };
                    self.svc.emit_status(&snap);
                }
            }
        }
        let mut upload_guard = UploadGuard {
            svc: self,
            part_path: part_path.clone(),
            completed: false,
        };

        let mut file = match tokio::fs::File::create(&part_path).await {
            Ok(f) => f,
            Err(e) => {
                return Err(self.fail_install(
                    actor,
                    &target_version,
                    anyhow!("创建临时安装包文件失败: {e}"),
                ));
            }
        };

        let mut hasher = Sha256::new();
        let mut received: u64 = 0;
        let mut last_emit = std::time::Instant::now();

        while let Some(chunk_res) = stream.next().await {
            let chunk = match chunk_res {
                Ok(c) => c,
                Err(e) => {
                    drop(file);
                    let _ = std::fs::remove_file(&part_path);
                    return Err(self.fail_install(
                        actor,
                        &target_version,
                        anyhow!("读取上传数据流失败: {e}"),
                    ));
                }
            };
            let bytes = chunk.as_ref();
            if bytes.is_empty() {
                continue;
            }
            received = received.saturating_add(bytes.len() as u64);
            if received > MAX_QPKG_BYTES {
                drop(file);
                let _ = std::fs::remove_file(&part_path);
                return Err(self.fail_install(
                    actor,
                    &target_version,
                    anyhow!(
                        "上传文件超出大小上限（{} MB）",
                        MAX_QPKG_BYTES / (1024 * 1024)
                    ),
                ));
            }
            hasher.update(bytes);
            if let Err(e) = file.write_all(bytes).await {
                drop(file);
                let _ = std::fs::remove_file(&part_path);
                return Err(self.fail_install(
                    actor,
                    &target_version,
                    anyhow!("写入安装包失败: {e}"),
                ));
            }
            if last_emit.elapsed() >= Duration::from_millis(250) {
                last_emit = std::time::Instant::now();
                let pct = if total_hint > 0 {
                    ((received.saturating_mul(100)) / total_hint).min(100) as u8
                } else {
                    0
                };
                let mut st = self.state.write().expect("updater state lock poisoned");
                st.download_bytes = received;
                st.total_bytes = total_hint.max(received);
                st.progress_pct = pct;
                let snap = st.clone();
                drop(st);
                self.emit_status(&snap);
            }
        }

        if let Err(e) = file.flush().await {
            drop(file);
            let _ = std::fs::remove_file(&part_path);
            return Err(self.fail_install(
                actor,
                &target_version,
                anyhow!("刷盘临时安装包失败: {e}"),
            ));
        }
        drop(file);

        if received == 0 {
            let _ = std::fs::remove_file(&part_path);
            return Err(self.fail_install(
                actor,
                &target_version,
                anyhow!("上传的安装包内容为空"),
            ));
        }

        let computed_sha = hex::encode(hasher.finalize());

        // Stage: Verifying (QDK2 magic + optional SHA-256)
        {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.stage = UpdateStage::Verifying;
            st.download_bytes = received;
            st.total_bytes = received;
            st.progress_pct = 100;
            let snap = st.clone();
            drop(st);
            self.emit_status(&snap);
        }

        if let Err(e) = verify_qpkg_footer(&part_path) {
            let _ = std::fs::remove_file(&part_path);
            return Err(self.fail_install(actor, &target_version, e));
        }

        if let Some(exp) = expected_sha
            && !computed_sha.eq_ignore_ascii_case(&exp)
        {
            let _ = std::fs::remove_file(&part_path);
            return Err(self.fail_install(
                actor,
                &target_version,
                anyhow!(
                    "SHA-256 校验不匹配（期望 {exp}，实际 {computed_sha}），已丢弃安装包"
                ),
            ));
        }

        let res = self.finalize_and_install_verified_qpkg(
            actor,
            &target_version,
            &computed_sha,
            &part_path,
            &final_path,
        );
        upload_guard.completed = true;
        res
    }

    fn finalize_and_install_verified_qpkg(
        &self,
        actor: &str,
        target_version: &str,
        computed_sha: &str,
        part_path: &Path,
        final_path: &Path,
    ) -> Result<UpdateStatus> {
        let updates_dir = self.cfg.updates_dir();

        if let Err(e) = std::fs::rename(part_path, final_path).context("finalize verified qpkg") {
            let _ = std::fs::remove_file(part_path);
            return Err(self.fail_install(actor, target_version, e));
        }

        // If not running inside a QTS QPKG root, stop after verification
        let Some(qpkg_root) = &self.qpkg_root else {
            let path_str = final_path.to_string_lossy().to_string();
            let snapshot = {
                let mut st = self.state.write().expect("updater state lock poisoned");
                st.stage = UpdateStage::Downloaded;
                st.download_speed_bps = 0;
                st.stage_detail = None;
                st.stage_started_at = None;
                st.downloaded_path = Some(path_str.clone());
                st.error = None;
                st.clone()
            };
            let _ = self.storage.with_core_write(|c| {
                core_repo::append_audit(
                    c,
                    actor,
                    "updater.download",
                    target_version,
                    "ok",
                    &format!("verified sha256={} path={}", &computed_sha[..12], path_str),
                )?;
                Ok(())
            });
            self.emit_status(&snapshot);
            return Ok(snapshot);
        };

        // Stage: Installing on QTS host
        {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.stage = UpdateStage::Installing;
            st.download_speed_bps = 0;
            st.stage_started_at = Some(Utc::now());
            st.stage_detail = Some("正在启动 QPKG 原地升级脚本...".to_string());
            st.downloaded_path = Some(final_path.to_string_lossy().to_string());
            let snap = st.clone();
            drop(st);
            self.emit_status(&snap);
        }

        let helper_path = updates_dir.join("apply-update.sh");
        let log_path = self.cfg.logs_dir().join("updater.log");
        let result_path = updates_dir.join("last-result.json");
        let script = render_apply_script(&ApplyScriptParams {
            qpkg_root: qpkg_root.clone(),
            data_dir: self.cfg.data_dir.clone(),
            updates_dir,
            qpkg_file: final_path.to_path_buf(),
            log_file: log_path.clone(),
            result_file: result_path,
            from_version: self.current_version.clone(),
            to_version: target_version.to_string(),
            port: self.cfg.port,
        });

        if let Err(e) = write_executable_script(&helper_path, &script) {
            return Err(self.fail_install(actor, target_version, e));
        }

        let _ = self.storage.with_core_write(|c| {
            core_repo::append_audit(
                c,
                actor,
                "updater.install",
                target_version,
                "started",
                &format!(
                    "from={} to={} sha256={}",
                    self.current_version,
                    target_version,
                    &computed_sha[..12]
                ),
            )?;
            Ok(())
        });
        // Flush pending WAL cleanly before QPKG upgrade stops this process
        let _ = self.storage.checkpoint_if_dirty();

        if let Err(e) = spawn_detached_helper(&helper_path, &log_path) {
            return Err(self.fail_install(actor, target_version, e));
        }

        let snapshot = {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.stage = UpdateStage::Restarting;
            st.download_speed_bps = 0;
            st.stage_started_at = Some(Utc::now());
            st.stage_detail = Some("正在重启服务并验证健康状态...".to_string());
            st.error = None;
            st.clone()
        };
        self.emit_status(&snapshot);
        Ok(snapshot)
    }

    /// Spawns background worker for periodic checks and idle-window auto-installation.
    pub fn spawn_worker(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let svc = Arc::clone(self);
        tokio::spawn(async move {
            // Audit any post-upgrade result file produced by the previous upgrade helper
            svc.audit_last_install_if_new();

            // Initial startup delay (30s) so boot & pairing stay instantaneous
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                _ = svc.wakeup.notified() => {}
            }

            loop {
                let cfg = load_updater_config(&svc.storage);
                if !cfg.enabled {
                    svc.wakeup.notified().await;
                    continue;
                }

                match svc.check_now(false).await {
                    Ok(st) => {
                        if cfg.auto_install && st.update_available && st.can_self_install {
                            svc.maybe_auto_install(&st).await;
                        }
                    }
                    Err(e) => {
                        tracing::debug!(error = %e, "scheduled GitHub update check failed");
                    }
                }

                let wait_minutes = load_updater_config(&svc.storage)
                    .check_interval_minutes
                    .clamp(1, 10080);
                let sleep_dur = Duration::from_secs(wait_minutes as u64 * 60);
                tokio::select! {
                    _ = tokio::time::sleep(sleep_dur) => {}
                    _ = svc.wakeup.notified() => {}
                }
            }
        })
    }

    async fn maybe_auto_install(self: &Arc<Self>, st: &UpdateStatus) {
        let Some(latest) = &st.latest else { return };
        if self.pressure.is_low_memory() {
            tracing::info!(
                target_version = %latest.version,
                "skipping auto-install while NAS is under low-memory protection"
            );
            return;
        }
        {
            let failed = self
                .last_auto_failed_version
                .lock()
                .expect("auto fail lock poisoned");
            if failed.as_deref() == Some(latest.version.as_str()) {
                return;
            }
        }
        let has_active_work = self
            .storage
            .with_core_read(core_repo::list_unfinished_assignments)
            .map(|list| !list.is_empty())
            .unwrap_or(true);
        if has_active_work {
            tracing::info!(
                target_version = %latest.version,
                "deferring auto-install until active bot turns finish"
            );
            return;
        }

        tracing::info!(
            from = %self.current_version,
            to = %latest.version,
            "starting idle-window automatic QPKG update"
        );
        if let Err(e) = self.install_now(false, "auto-updater").await {
            tracing::warn!(error = %e, version = %latest.version, "auto-install failed");
            *self
                .last_auto_failed_version
                .lock()
                .expect("auto fail lock poisoned") = Some(latest.version.clone());
        }
    }

    fn audit_last_install_if_new(&self) {
        let Some(outcome) = read_last_install_outcome(&self.cfg.updates_dir()) else {
            return;
        };
        let marker_key = "updater_last_audited_at";
        let already = self
            .storage
            .with_core_read(|c| core_repo::get_setting(c, marker_key))
            .ok()
            .flatten()
            .and_then(|v| v.as_str().map(String::from));
        if already.as_deref() == Some(outcome.finished_at.as_str()) {
            return;
        }
        let _ = self.storage.with_core_write(|c| {
            core_repo::append_audit(
                c,
                "updater",
                "updater.result",
                &outcome.to_version,
                &outcome.status,
                &format!(
                    "from={} to={} msg={}",
                    outcome.from_version, outcome.to_version, outcome.message
                ),
            )?;
            core_repo::set_setting(c, marker_key, &json!(outcome.finished_at))?;
            Ok(())
        });
    }

    async fn stream_download_with_sha256(
        &self,
        client: &reqwest::Client,
        primary_url: &str,
        fallback_url: &str,
        token: Option<&str>,
        dest_part: &Path,
        hint_size: u64,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<String> {
        let resp_timeout = self.response_timeout();
        let stall_timeout = self.stall_timeout();

        let mut resp = self
            .send_download_with_retry(client, primary_url, token, resp_timeout, cancel_rx)
            .await;
        if let Err(ref primary_err) = resp
            && primary_url != fallback_url
            && !is_cancelled_err(primary_err)
        {
            tracing::warn!(
                error = %primary_err,
                "mirror download failed, falling back to direct release URL"
            );
            self.update_stage_detail("加速镜像连接失败或超时，正在切换源站直连...");
            resp = self
                .send_download_with_retry(client, fallback_url, token, resp_timeout, cancel_rx)
                .await;
        }
        let resp = resp?;
        let total = resp.content_length().unwrap_or(hint_size);
        if total > MAX_QPKG_BYTES {
            bail!(
                "安装包体积超过安全上限（{} > {} bytes）",
                total,
                MAX_QPKG_BYTES
            );
        }

        {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.total_bytes = total.max(hint_size);
            st.stage_detail = Some("已连接服务器，正在接收安装包数据...".to_string());
            let snap = st.clone();
            drop(st);
            self.emit_status(&snap);
        }

        let mut file = tokio::fs::File::create(dest_part)
            .await
            .with_context(|| format!("create {}", dest_part.display()))?;
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut last_pct: u8 = 0;
        let mut last_emit = Instant::now();
        let mut last_emit_bytes: u64 = 0;
        let mut stream = resp.bytes_stream();

        loop {
            let next_item = tokio::select! {
                biased;
                _ = wait_cancelled(cancel_rx) => {
                    bail!("{CANCELLED_MARKER}");
                }
                timed = tokio::time::timeout(stall_timeout, stream.next()) => {
                    match timed {
                        Ok(item) => item,
                        Err(_) => {
                            bail!(
                                "下载已停滞超过 {} 秒（已接收 {} / {}），已自动中止；请重试、配置下载镜像/代理或改用下方手工上传安装包",
                                stall_timeout.as_secs().max(1),
                                format_bytes_human(downloaded),
                                format_bytes_human(total.max(downloaded))
                            );
                        }
                    }
                }
            };

            let Some(chunk_res) = next_item else {
                break;
            };
            let chunk = match chunk_res {
                Ok(c) => c,
                Err(e) if e.is_timeout() => {
                    bail!(
                        "下载已停滞超过 {} 秒（已接收 {} / {}），已自动中止；请重试、配置下载镜像/代理或改用下方手工上传安装包",
                        stall_timeout.as_secs().max(1),
                        format_bytes_human(downloaded),
                        format_bytes_human(total.max(downloaded))
                    );
                }
                Err(e) => return Err(anyhow!(e)).context("读取安装包数据流失败"),
            };
            if chunk.is_empty() {
                continue;
            }
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_QPKG_BYTES {
                bail!(
                    "下载数据流超过安全上限（{} MB）",
                    MAX_QPKG_BYTES / (1024 * 1024)
                );
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .context("写入安装包临时文件失败")?;

            let pct = if total > 0 {
                ((downloaded.saturating_mul(100)) / total).min(100) as u8
            } else {
                0
            };
            let elapsed = last_emit.elapsed();
            if pct >= last_pct.saturating_add(2) || elapsed >= Duration::from_millis(400) {
                let dt = elapsed.as_secs_f64().max(0.05);
                let speed = ((downloaded.saturating_sub(last_emit_bytes)) as f64 / dt) as u64;
                last_pct = pct;
                last_emit = Instant::now();
                last_emit_bytes = downloaded;
                let snap = {
                    let mut st = self.state.write().expect("updater state lock poisoned");
                    st.download_bytes = downloaded;
                    st.total_bytes = total.max(downloaded);
                    st.progress_pct = pct;
                    st.download_speed_bps = speed;
                    st.stage_detail = Some("正在下载安装包...".to_string());
                    st.clone()
                };
                self.emit_status(&snap);
            }
        }

        if downloaded == 0 {
            bail!("下载返回空内容（0 B），请检查网络连接或镜像/代理配置");
        }

        file.flush().await.context("flush downloaded qpkg")?;
        drop(file);

        {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.download_bytes = downloaded;
            st.total_bytes = total.max(downloaded);
            st.progress_pct = 100;
            st.download_speed_bps = 0;
            let snap = st.clone();
            drop(st);
            self.emit_status(&snap);
        }

        Ok(hex::encode(hasher.finalize()))
    }

    async fn send_download_with_retry(
        &self,
        client: &reqwest::Client,
        url: &str,
        token: Option<&str>,
        response_timeout: Duration,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<reqwest::Response> {
        match send_download_request_cancellable(client, url, token, response_timeout, cancel_rx)
            .await
        {
            Ok(resp) => Ok(resp),
            Err(first_err) => {
                if is_cancelled_err(&first_err) || !is_transient_connect_err(&first_err) {
                    return Err(first_err);
                }
                tracing::warn!(
                    error = %first_err,
                    "transient download connection failure, retrying once"
                );
                self.update_stage_detail("下载连接中断，正在自动重试...");
                let retry_delay = Duration::from_millis(TRANSIENT_RETRY_DELAY_MS)
                    .min(response_timeout / 2);
                tokio::select! {
                    biased;
                    _ = wait_cancelled(cancel_rx) => {
                        bail!("{CANCELLED_MARKER}");
                    }
                    _ = tokio::time::sleep(retry_delay) => {}
                }
                send_download_request_cancellable(client, url, token, response_timeout, cancel_rx)
                    .await
            }
        }
    }

    fn update_stage_detail(&self, detail: &str) {
        let snap = {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.stage_detail = Some(detail.to_string());
            st.clone()
        };
        self.emit_status(&snap);
    }

    fn sanitize_user_error(&self, err: &anyhow::Error) -> String {
        let raw = format!("{err:#}");
        let redacted = self.vault.redact_text(&raw);
        scrub_github_urls(&redacted)
    }

    fn fail_install(&self, actor: &str, version: &str, err: anyhow::Error) -> anyhow::Error {
        let msg = self.sanitize_user_error(&err);
        let snapshot = {
            let mut st = self.state.write().expect("updater state lock poisoned");
            st.stage = UpdateStage::Failed;
            st.download_speed_bps = 0;
            st.stage_detail = None;
            st.stage_started_at = None;
            st.error = Some(msg.clone());
            st.clone()
        };
        let _ = self.storage.with_core_write(|c| {
            core_repo::append_audit(c, actor, "updater.install", version, "error", &msg)?;
            Ok(())
        });
        self.emit_status(&snapshot);
        anyhow!(msg)
    }

    fn emit_status(&self, status: &UpdateStatus) {
        if let Ok(payload) = serde_json::to_value(status) {
            self.bus.emit("update.status", None, None, payload);
        }
    }
}

// --- Helpers & Pure Logic (Unit-testable) ---

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(candidate)) {
        (Ok(cur), Ok(cand)) => cand > cur,
        _ => false,
    }
}

pub fn validate_repo_slug(repo: &str) -> Result<()> {
    let Some((owner, name)) = repo.split_once('/') else {
        bail!("更新源格式必须为 owner/repo");
    };
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        bail!("更新源格式无效: {repo}");
    }
    let valid_part = |s: &str| {
        !s.starts_with('.')
            && !s.contains("..")
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !valid_part(owner) || !valid_part(name) {
        bail!("更新源名称包含非法字符: {repo}");
    }
    Ok(())
}

pub fn validate_proxy_url(raw: &str) -> Result<()> {
    let parsed = url::Url::parse(raw).map_err(|e| anyhow!("非法代理地址: {e}"))?;
    match parsed.scheme() {
        "http" | "https" | "socks5" | "socks5h" => {}
        other => bail!("代理协议仅支持 http/https/socks5/socks5h，收到: {other}"),
    }
    let Some(host) = parsed.host_str() else {
        bail!("代理地址缺少主机名");
    };
    let lower = host.to_ascii_lowercase();
    if lower == "metadata.google.internal" || lower == "169.254.169.254" {
        bail!("403: SSRF 拦截云元数据地址: {host}");
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) if v4.is_link_local() || v4.is_unspecified() => {
                bail!("403: SSRF 拦截非法代理地址: {v4}");
            }
            IpAddr::V6(v6) if v6.is_unspecified() => {
                bail!("403: SSRF 拦截未指定 IPv6 地址: {v6}");
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn apply_mirror_prefix(url: &str, mirror_prefix: Option<&str>) -> String {
    match mirror_prefix.map(str::trim).filter(|s| !s.is_empty()) {
        Some(prefix) => {
            if prefix.ends_with('/') {
                format!("{prefix}{url}")
            } else {
                format!("{prefix}/{url}")
            }
        }
        None => url.to_string(),
    }
}

pub fn sanitize_asset_filename(name: &str) -> Result<String> {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if base.is_empty()
        || base.contains("..")
        || !base
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        bail!("非法发布资产文件名: {name}");
    }
    Ok(base.to_string())
}

fn normalize_manual_qpkg_filename(raw: &str) -> Result<String> {
    let base = Path::new(raw.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("QnapAgent_manual.qpkg");
    if !base.to_ascii_lowercase().ends_with(".qpkg") {
        bail!("仅支持上传 .qpkg 安装包文件");
    }
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.replace("..", "_");
    sanitize_asset_filename(&cleaned)
}

fn extract_version_from_filename(filename: &str) -> Option<String> {
    let re = regex::Regex::new(r"(\d+\.\d+\.\d+)").ok()?;
    re.captures(filename)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

pub fn parse_sha256sums(content: &str, asset_name: &str) -> Option<String> {
    let target_base = Path::new(asset_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(asset_name);

    let mut single_hash: Option<String> = None;
    let mut valid_lines = 0usize;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        valid_lines += 1;
        let rest = parts.next().map(|s| s.trim_start_matches('*'));
        if let Some(fname) = rest {
            let fname_base = Path::new(fname)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(fname);
            if fname_base == target_base {
                return Some(hash.to_ascii_lowercase());
            }
        }
        single_hash = Some(hash.to_ascii_lowercase());
    }

    // Support standalone `.sha256` file containing only the hash
    if valid_lines == 1 && !content.contains(char::is_whitespace) {
        return single_hash;
    }
    None
}

pub fn verify_qpkg_footer(path: &Path) -> Result<()> {
    let meta = std::fs::metadata(path).context("stat downloaded qpkg")?;
    if meta.len() < 64 {
        bail!("下载文件过小（{} bytes），不是合法的 QPKG 安装包", meta.len());
    }
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).context("open downloaded qpkg")?;
    let tail_len = meta.len().min(128);
    f.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut buf = vec![0u8; tail_len as usize];
    f.read_exact(&mut buf)?;
    if !buf.windows(8).any(|w| w == b"QNAPQPKG") {
        bail!("安装包缺少 QNAPQPKG 尾标魔数，可能下载不完整或被代理页面劫持");
    }
    Ok(())
}

pub fn detect_qpkg_root(qpkg_conf_override: Option<&Path>) -> Option<PathBuf> {
    let conf_path = qpkg_conf_override.unwrap_or_else(|| Path::new("/etc/config/qpkg.conf"));
    if let Ok(raw) = std::fs::read_to_string(conf_path) {
        for entry in nas_sys::parse_qpkg_conf(&raw) {
            if entry.name.eq_ignore_ascii_case("QnapAgent")
                && let Some(install_path) = entry.install_path
            {
                let p = PathBuf::from(install_path);
                if p.join("QnapAgent.sh").exists() {
                    return Some(p);
                }
            }
        }
    }
    if let Ok(env_root) = std::env::var("QNAP_AGENT_QPKG_ROOT") {
        let p = PathBuf::from(env_root);
        if p.join("QnapAgent.sh").exists() && conf_path.exists() {
            return Some(p);
        }
    }
    None
}

fn load_updater_config(storage: &Storage) -> UpdaterConfig {
    storage
        .with_core_read(|c| core_repo::get_setting(c, UPDATER_SETTINGS_KEY))
        .ok()
        .flatten()
        .and_then(|v| {
            let legacy_hours = v
                .get("check_interval_hours")
                .and_then(|h| h.as_u64())
                .map(|h| (h as u32).saturating_mul(60));
            let has_minutes = v.get("check_interval_minutes").is_some();
            serde_json::from_value::<UpdaterConfig>(v).ok().map(|mut cfg| {
                if !has_minutes && let Some(mins) = legacy_hours {
                    cfg.check_interval_minutes = mins.clamp(1, 10080);
                }
                cfg.check_interval_minutes = cfg.check_interval_minutes.clamp(1, 10080);
                cfg
            })
        })
        .unwrap_or_default()
}

fn to_config_view(cfg: &UpdaterConfig, vault: &dyn SandboxVault) -> UpdaterConfigView {
    let mins = cfg.check_interval_minutes.clamp(1, 10080);
    UpdaterConfigView {
        enabled: cfg.enabled,
        auto_install: cfg.auto_install,
        repo: cfg.repo.clone(),
        check_interval_minutes: mins,
        check_interval_hours: mins.div_ceil(60).max(1),
        include_prerelease: cfg.include_prerelease,
        mirror_prefix: cfg.mirror_prefix.clone(),
        http_proxy: cfg.http_proxy.clone(),
        api_base_url: cfg.api_base_url.clone(),
        has_github_token: vault.has_secret(UPDATER_TOKEN_ALIAS),
    }
}

fn read_last_install_outcome(updates_dir: &Path) -> Option<LastInstallOutcome> {
    let raw = std::fs::read_to_string(updates_dir.join("last-result.json")).ok()?;
    serde_json::from_str::<LastInstallOutcome>(&raw).ok()
}

fn build_http_client(
    http_proxy: Option<&str>,
    total_timeout: Duration,
    connect_timeout: Duration,
    read_timeout: Duration,
) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .user_agent(format!("QnapAgent/{}", crate::APP_VERSION))
        .connect_timeout(connect_timeout)
        .read_timeout(read_timeout)
        .tcp_keepalive(Duration::from_secs(15))
        .pool_idle_timeout(Duration::from_secs(30))
        .timeout(total_timeout);
    if let Some(proxy_str) = http_proxy.map(str::trim).filter(|s| !s.is_empty()) {
        let proxy = reqwest::Proxy::all(proxy_str)
            .with_context(|| format!("配置代理失败: {proxy_str}"))?;
        builder = builder.proxy(proxy);
    }
    builder.build().context("build updater HTTP client")
}

fn is_transient_connect_err(err: &anyhow::Error) -> bool {
    if is_cancelled_err(err) {
        return false;
    }
    let msg = format!("{err:#}");
    // Do not retry after a full response-header timeout (already waited response_timeout)
    if msg.contains("连接下载服务器超时") || msg.contains("下载返回 HTTP 4") {
        return false;
    }
    msg.contains("安装包下载连接失败") || msg.contains("下载返回 HTTP 5")
}

fn is_cancelled_err(err: &anyhow::Error) -> bool {
    err.to_string().contains(CANCELLED_MARKER)
}

async fn wait_cancelled(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

fn format_bytes_human(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn scrub_github_urls(text: &str) -> String {
    static URL_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = URL_RE.get_or_init(|| {
        regex::Regex::new(r"https?://(?:[^\s/]+\.)?(?:github\.com|githubusercontent\.com)[^\s)\]]*")
            .expect("valid url regex")
    });
    re.replace_all(text, "<更新服务器>").to_string()
}

async fn fetch_latest_release(
    client: &reqwest::Client,
    cfg: &UpdaterConfig,
    token: Option<&str>,
) -> Result<Option<ReleaseInfo>> {
    let base = cfg.api_base_url.trim_end_matches('/');
    let url = if cfg.include_prerelease {
        format!("{base}/repos/{}/releases?per_page=10", cfg.repo)
    } else {
        format!("{base}/repos/{}/releases/latest", cfg.repo)
    };

    let mut req = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(tok) = token.filter(|s| !s.is_empty()) {
        req = req.bearer_auth(tok);
    }

    let resp = req.send().await.context("连接更新服务失败")?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        let brief: String = err_body.chars().take(240).collect();
        bail!("更新服务返回 HTTP {}: {}", status.as_u16(), brief);
    }

    if cfg.include_prerelease {
        let list: Vec<GhRelease> = resp.json().await.context("解析版本发布列表失败")?;
        let mut best: Option<(SemVer, ReleaseInfo)> = None;
        for rel in list {
            if rel.draft {
                continue;
            }
            if let Some((ver, info)) = convert_release(rel) {
                let replace = best
                    .as_ref()
                    .map(|(cur_ver, _)| ver > *cur_ver)
                    .unwrap_or(true);
                if replace {
                    best = Some((ver, info));
                }
            }
        }
        Ok(best.map(|(_, info)| info))
    } else {
        let rel: GhRelease = resp.json().await.context("解析最新版本信息失败")?;
        if rel.draft || rel.prerelease {
            return Ok(None);
        }
        Ok(convert_release(rel).map(|(_, info)| info))
    }
}

fn convert_release(rel: GhRelease) -> Option<(SemVer, ReleaseInfo)> {
    let ver = SemVer::parse(&rel.tag_name).ok()?;
    let qpkgs: Vec<&GhAsset> = rel
        .assets
        .iter()
        .filter(|a| a.name.to_ascii_lowercase().ends_with(".qpkg"))
        .collect();
    if qpkgs.is_empty() {
        return None;
    }

    // Prefer ARM64 QPKG asset explicitly; fallback when only one .qpkg is published
    let chosen = qpkgs
        .iter()
        .copied()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            low.contains("arm_64") || low.contains("arm64") || low.contains("aarch64")
        })
        .or_else(|| if qpkgs.len() == 1 { Some(qpkgs[0]) } else { None })?;

    let checksum_url = rel
        .assets
        .iter()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            low == "sha256sums.txt"
                || low == format!("{}.sha256", chosen.name.to_ascii_lowercase())
                || low.ends_with("sha256sums.txt")
        })
        .map(|a| a.browser_download_url.clone());

    let body: String = rel
        .body
        .unwrap_or_default()
        .chars()
        .take(MAX_RELEASE_BODY_CHARS)
        .collect();

    let info = ReleaseInfo {
        version: ver.normalized(),
        tag_name: rel.tag_name.clone(),
        name: rel.name.filter(|s| !s.trim().is_empty()).unwrap_or(rel.tag_name),
        body,
        html_url: rel.html_url,
        published_at: rel.published_at,
        prerelease: rel.prerelease,
        asset_name: chosen.name.clone(),
        asset_url: chosen.browser_download_url.clone(),
        asset_size: chosen.size,
        checksum_url,
    };
    Some((ver, info))
}

async fn send_download_request_cancellable(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    response_timeout: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<reqwest::Response> {
    let mut req = client.get(url);
    if let Some(tok) = token.filter(|s| !s.is_empty()) {
        // Only send GitHub token to direct github.com / api.github.com hosts (never leak to 3rd-party mirrors)
        if let Ok(parsed) = url::Url::parse(url)
            && let Some(host) = parsed.host_str()
            && (host.eq_ignore_ascii_case("github.com")
                || host.eq_ignore_ascii_case("api.github.com")
                || host.eq_ignore_ascii_case("objects.githubusercontent.com")
                || host.eq_ignore_ascii_case("release-assets.githubusercontent.com"))
        {
            req = req.bearer_auth(tok);
        }
    }
    let started = Instant::now();
    let resp = tokio::select! {
        biased;
        _ = wait_cancelled(cancel_rx) => {
            bail!("{CANCELLED_MARKER}");
        }
        timed = tokio::time::timeout(response_timeout, req.send()) => {
            match timed {
                Ok(Ok(r)) => r,
                Ok(Err(e)) if e.is_timeout() => {
                    let waited = started.elapsed().as_secs().max(1);
                    let phase = if e.is_connect() {
                        "建立连接超时"
                    } else {
                        "等待响应超时"
                    };
                    bail!(
                        "连接下载服务器超时（{phase}，已等待 {waited} 秒）。可能是当前网络访问受限，建议配置下载镜像/代理或使用下方手工上传安装包"
                    );
                }
                Ok(Err(e)) => {
                    return Err(anyhow!(e)).context("安装包下载连接失败，请检查网络或配置下载镜像/代理");
                }
                Err(_) => {
                    bail!(
                        "连接下载服务器超时（{} 秒内未收到响应）。可能是当前网络访问受限，建议配置下载镜像/代理或使用下方手工上传安装包",
                        response_timeout.as_secs().max(1)
                    );
                }
            }
        }
    };
    if !resp.status().is_success() {
        bail!("下载返回 HTTP {}", resp.status().as_u16());
    }
    Ok(resp)
}

async fn fetch_expected_sha256(
    client: &reqwest::Client,
    checksum_url: &str,
    mirror_prefix: Option<&str>,
    token: Option<&str>,
    asset_name: &str,
    timeout: Duration,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<String> {
    // Prefer direct official checksum URL to prevent mirror tampering; fall back to mirror if unreachable
    let direct_timeout = if mirror_prefix.is_some() {
        timeout.min(Duration::from_secs(20))
    } else {
        timeout
    };
    let resp = match send_download_request_cancellable(
        client,
        checksum_url,
        token,
        direct_timeout,
        cancel_rx,
    )
    .await
    {
        Ok(r) => r,
        Err(direct_err) => {
            if is_cancelled_err(&direct_err) {
                return Err(direct_err);
            }
            let mirrored = apply_mirror_prefix(checksum_url, mirror_prefix);
            if mirrored != checksum_url {
                send_download_request_cancellable(client, &mirrored, None, timeout, cancel_rx)
                    .await
                    .map_err(|_| direct_err)?
            } else {
                return Err(direct_err);
            }
        }
    };
    let text = tokio::select! {
        biased;
        _ = wait_cancelled(cancel_rx) => {
            bail!("{CANCELLED_MARKER}");
        }
        timed = tokio::time::timeout(timeout, resp.text()) => {
            match timed {
                Ok(Ok(t)) => t,
                Ok(Err(e)) => return Err(anyhow!(e)).context("读取 SHA256SUMS.txt 失败"),
                Err(_) => bail!("读取 SHA256SUMS.txt 校验文件超时"),
            }
        }
    };
    parse_sha256sums(&text, asset_name)
        .ok_or_else(|| anyhow!("SHA256SUMS.txt 中未找到 {asset_name} 的校验值"))
}

pub struct ApplyScriptParams {
    pub qpkg_root: PathBuf,
    pub data_dir: PathBuf,
    pub updates_dir: PathBuf,
    pub qpkg_file: PathBuf,
    pub log_file: PathBuf,
    pub result_file: PathBuf,
    pub from_version: String,
    pub to_version: String,
    pub port: u16,
}

fn sh_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn json_escape(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// Renders a strictly BusyBox POSIX `sh` upgrade helper script with binary backup & auto-rollback.
pub fn render_apply_script(p: &ApplyScriptParams) -> String {
    let qpkg_root = sh_quote(&p.qpkg_root.to_string_lossy());
    let data_dir = sh_quote(&p.data_dir.to_string_lossy());
    let updates_dir = sh_quote(&p.updates_dir.to_string_lossy());
    let qpkg_file = sh_quote(&p.qpkg_file.to_string_lossy());
    let log_file = sh_quote(&p.log_file.to_string_lossy());
    let result_file = sh_quote(&p.result_file.to_string_lossy());
    let from_ver_json = sh_quote(&json_escape(&p.from_version));
    let to_ver_json = sh_quote(&json_escape(&p.to_version));
    let port = p.port;

    format!(
        r#"#!/bin/sh
# QnapAgent detached QPKG self-update helper (BusyBox POSIX sh)
set -u

export PATH="/sbin:/usr/sbin:/bin:/usr/bin:/usr/local/sbin:/usr/local/bin:${{PATH:-}}"

QPKG_ROOT={qpkg_root}
DATA_DIR={data_dir}
UPDATES_DIR={updates_dir}
QPKG_FILE={qpkg_file}
LOG_FILE={log_file}
RESULT_FILE={result_file}
BACKUP_DIR="${{UPDATES_DIR}}/backup"
SERVICE_SH="${{QPKG_ROOT}}/QnapAgent.sh"
BIN_FILE="${{QPKG_ROOT}}/qnap-agent"
FROM_VER_JSON={from_ver_json}
TO_VER_JSON={to_ver_json}
PORT={port}

export HOME="$DATA_DIR"
export TMPDIR="${{DATA_DIR}}/tmp"
mkdir -p "$TMPDIR" "$BACKUP_DIR"

log() {{
    printf '[%s] %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo now)" "$1" >> "$LOG_FILE"
}}

write_result() {{
    STATUS="$1"
    MSG="$2"
    TS="$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo '')"
    SAFE_MSG="$(printf '%s' "$MSG" | tr '\r\n"' '   ')"
    TMP_RES="${{RESULT_FILE}}.tmp"
    printf '{{"status":"%s","from_version":%s,"to_version":%s,"finished_at":"%s","message":"%s"}}\n' \
        "$STATUS" "$FROM_VER_JSON" "$TO_VER_JSON" "$TS" "$SAFE_MSG" > "$TMP_RES"
    mv -f "$TMP_RES" "$RESULT_FILE"
}}

health_ok() {{
    if [ -x "$SERVICE_SH" ] && ! "$SERVICE_SH" status >/dev/null 2>&1; then
        return 1
    fi
    if command -v curl >/dev/null 2>&1; then
        curl -fsS --max-time 2 "http://127.0.0.1:${{PORT}}/health" >/dev/null 2>&1
        return $?
    elif command -v wget >/dev/null 2>&1; then
        wget -q -T 2 -O /dev/null "http://127.0.0.1:${{PORT}}/health" >/dev/null 2>&1
        return $?
    fi
    return 0
}}

rollback() {{
    REASON="$1"
    log "Rolling back QnapAgent due to: $REASON"
    if [ -x "$SERVICE_SH" ]; then
        "$SERVICE_SH" stop >> "$LOG_FILE" 2>&1 || true
    fi
    if [ -f "${{BACKUP_DIR}}/qnap-agent.prev" ]; then
        cp -f "${{BACKUP_DIR}}/qnap-agent.prev" "$BIN_FILE"
        chmod 755 "$BIN_FILE" 2>/dev/null || true
    fi
    if [ -f "${{BACKUP_DIR}}/QnapAgent.sh.prev" ]; then
        cp -f "${{BACKUP_DIR}}/QnapAgent.sh.prev" "$SERVICE_SH"
        chmod 755 "$SERVICE_SH" 2>/dev/null || true
    fi
    if [ -x "$SERVICE_SH" ]; then
        "$SERVICE_SH" start >> "$LOG_FILE" 2>&1 || true
    fi
    write_result "rolled_back" "$REASON"
    exit 1
}}

log "Starting QnapAgent QPKG update using $QPKG_FILE"
# Give the HTTP server a moment to flush the API response to the browser
sleep 1

if [ ! -f "$QPKG_FILE" ]; then
    write_result "failed" "QPKG file missing before install"
    exit 1
fi

if [ -f "$BIN_FILE" ]; then
    cp -f "$BIN_FILE" "${{BACKUP_DIR}}/qnap-agent.prev"
fi
if [ -f "$SERVICE_SH" ]; then
    cp -f "$SERVICE_SH" "${{BACKUP_DIR}}/QnapAgent.sh.prev"
fi

cd "$UPDATES_DIR" || rollback "Failed to enter updates directory"

INST_OUT="${{UPDATES_DIR}}/installer.out"
: > "$INST_OUT"
sh "$QPKG_FILE" > "$INST_OUT" 2>&1
RC=$?
cat "$INST_OUT" >> "$LOG_FILE"
log "QPKG installer exited with status $RC"

# QNAP QDK2 self-extracting .qpkg installers exit with 10 on success (0 = success keep pkg, 10 = success remove pkg).
if [ "$RC" -ne 0 ] && [ "$RC" -ne 10 ]; then
    TAIL_ERR="$(tail -n 3 "$INST_OUT" 2>/dev/null | tr '\r\n' '  ')"
    rollback "QPKG installer exited with status $RC: $TAIL_ERR"
fi

if grep -q "Installation Abort\." "$INST_OUT" 2>/dev/null; then
    TAIL_ERR="$(tail -n 3 "$INST_OUT" 2>/dev/null | tr '\r\n' '  ')"
    rollback "QPKG installer reported Installation Abort: $TAIL_ERR"
fi

# Ensure service is running after QPKG installation
sleep 2
if [ -x "$SERVICE_SH" ] && ! "$SERVICE_SH" status >/dev/null 2>&1; then
    log "Service not running after QPKG install; starting via QnapAgent.sh"
    "$SERVICE_SH" start >> "$LOG_FILE" 2>&1 || true
fi

TRIES=0
HEALTHY=0
while [ "$TRIES" -lt 20 ]; do
    if health_ok; then
        HEALTHY=1
        break
    fi
    sleep 1
    TRIES=$((TRIES + 1))
done

if [ "$HEALTHY" -ne 1 ]; then
    rollback "New version failed health check on port $PORT within 20s"
fi

rm -f "$QPKG_FILE" 2>/dev/null || true
log "QnapAgent QPKG update verified healthy"
write_result "succeeded" "Updated successfully and passed health check"
exit 0
"#
    )
}

fn write_executable_script(path: &Path, content: &str) -> Result<()> {
    std::fs::write(path, content).with_context(|| format!("write {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("chmod 700 {}", path.display()))?;
    }
    Ok(())
}

fn spawn_detached_helper(helper_path: &Path, log_path: &Path) -> Result<()> {
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .with_context(|| format!("open updater log {}", log_path.display()))?;
    let log_err = log_file
        .try_clone()
        .context("clone updater log handle")?;

    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.arg(helper_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Put helper into its own process group so QnapAgent.sh stop (SIGTERM to app PID) never touches it
        cmd.process_group(0);
    }

    cmd.spawn()
        .with_context(|| format!("spawn detached update helper {}", helper_path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_and_prefix() {
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.2.0", "v0.10.0"));
        assert!(is_newer_version("0.2.0-rc.1", "0.2.0"));
        assert!(is_newer_version("0.2.0-rc.1", "0.2.0-rc.2"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
        assert!(!is_newer_version("0.2.0", "0.2.0-rc.1"));
        assert!(!is_newer_version("0.2.0", "invalid"));
    }

    #[test]
    fn parses_sha256sums_formats() {
        let digest = "a".repeat(64);
        let text = format!(
            "{digest}  QnapAgent_0.2.0_arm_64.qpkg\n{}  other.bin\n",
            "b".repeat(64)
        );
        assert_eq!(
            parse_sha256sums(&text, "QnapAgent_0.2.0_arm_64.qpkg").as_deref(),
            Some(digest.as_str())
        );

        let with_star_and_path = format!("{digest} *./dist-qpkg/QnapAgent_0.2.0_arm_64.qpkg\n");
        assert_eq!(
            parse_sha256sums(&with_star_and_path, "QnapAgent_0.2.0_arm_64.qpkg").as_deref(),
            Some(digest.as_str())
        );
        assert_eq!(parse_sha256sums(&text, "missing.qpkg"), None);
    }

    #[test]
    fn repo_and_proxy_validation() {
        assert!(validate_repo_slug("lubezhang/qnap-agent").is_ok());
        assert!(validate_repo_slug("bad/repo/extra").is_err());
        assert!(validate_repo_slug("../evil").is_err());
        assert!(validate_repo_slug("onlyowner").is_err());

        assert!(validate_proxy_url("http://192.168.1.2:7890").is_ok());
        assert!(validate_proxy_url("socks5://192.168.1.2:1080").is_ok());
        assert!(validate_proxy_url("ftp://192.168.1.2:21").is_err());
        assert!(validate_proxy_url("http://169.254.169.254/latest").is_err());
    }

    #[test]
    fn mirror_prefix_rewrite() {
        assert_eq!(
            apply_mirror_prefix("https://github.com/a/b/releases/download/v0.2.0/x.qpkg", Some("https://gh-proxy.com")),
            "https://gh-proxy.com/https://github.com/a/b/releases/download/v0.2.0/x.qpkg"
        );
        assert_eq!(
            apply_mirror_prefix("https://github.com/a/b/x.qpkg", None),
            "https://github.com/a/b/x.qpkg"
        );
    }

    #[test]
    fn rendered_apply_script_passes_posix_sh_syntax_check() {
        let dir = tempfile::tempdir().unwrap();
        let script = render_apply_script(&ApplyScriptParams {
            qpkg_root: PathBuf::from("/share/CACHEDEV1_DATA/.qpkg/QnapAgent"),
            data_dir: PathBuf::from("/share/CACHEDEV1_DATA/.qpkg/QnapAgent/data"),
            updates_dir: PathBuf::from("/share/CACHEDEV1_DATA/.qpkg/QnapAgent/data/updates"),
            qpkg_file: PathBuf::from("/share/CACHEDEV1_DATA/.qpkg/QnapAgent/data/updates/QnapAgent_0.2.0_arm_64.qpkg"),
            log_file: PathBuf::from("/share/CACHEDEV1_DATA/.qpkg/QnapAgent/data/logs/updater.log"),
            result_file: PathBuf::from("/share/CACHEDEV1_DATA/.qpkg/QnapAgent/data/updates/last-result.json"),
            from_version: "0.1.0".into(),
            to_version: "0.2.0".into(),
            port: 8630,
        });
        let p = dir.path().join("apply-update.sh");
        std::fs::write(&p, &script).unwrap();
        let out = std::process::Command::new("sh")
            .arg("-n")
            .arg(&p)
            .output()
            .expect("run sh -n");
        assert!(
            out.status.success(),
            "sh -n failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn verifies_qpkg_footer_magic() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.qpkg");
        std::fs::write(&bad, vec![0u8; 128]).unwrap();
        assert!(verify_qpkg_footer(&bad).is_err());

        let good = dir.path().join("good.qpkg");
        let mut bytes = vec![b'X'; 100];
        bytes.extend_from_slice(b"QNAPQPKG  0.2.0");
        std::fs::write(&good, bytes).unwrap();
        assert!(verify_qpkg_footer(&good).is_ok());
    }
}
