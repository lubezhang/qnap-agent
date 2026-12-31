use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    OpenaiCompat,
    Anthropic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub default_model: String,
    pub models: Vec<String>,
    pub cred_alias: String,
    pub has_api_key: bool,
    pub enabled: bool,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertProviderInput {
    pub id: Option<String>,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub default_model: String,
    #[serde(default)]
    pub models: Vec<String>,
    /// Write-only; omitted or empty preserves existing vault key on update.
    pub api_key: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    Full,
    Ask,
}

impl ApprovalMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Ask => "ask",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "ask" => Self::Ask,
            _ => Self::Full,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryGrant {
    pub peer_bot_id: String,
    /// Allowed category tags (e.g. ["storage", "hardware"]). Empty means no access.
    pub categories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotGroup {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
}

fn default_memory_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotProfile {
    pub id: String,
    pub name: String,
    pub emoji: String,
    pub color: String,
    pub role_summary: String,
    #[serde(default)]
    pub group_name: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub thinking_level: Option<String>,
    pub approval_mode: ApprovalMode,
    pub allowed_tools: Vec<String>,
    pub allowed_roots: Vec<String>,
    pub memory_grants: Vec<MemoryGrant>,
    #[serde(default = "default_memory_enabled")]
    pub memory_enabled: bool,
    #[serde(default)]
    pub auto_upkeep_enabled: bool,
    #[serde(default)]
    pub room_capture_enabled: bool,
    pub pinned: bool,
    pub hidden: bool,
    pub builtin: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingMode {
    Lead,
    MentionOnly,
    Auto,
}

impl RoutingMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Lead => "lead",
            Self::MentionOnly => "mention_only",
            Self::Auto => "auto",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "mention_only" => Self::MentionOnly,
            "auto" => Self::Auto,
            _ => Self::Lead,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub group_name: Option<String>,
    pub lead_bot_id: String,
    pub routing_mode: RoutingMode,
    #[serde(default)]
    pub router_provider_id: Option<String>,
    #[serde(default)]
    pub router_model: Option<String>,
    pub member_bot_ids: Vec<String>,
    pub thread_id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadKind {
    Direct,
    Room,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub kind: ThreadKind,
    pub bot_id: Option<String>,
    pub room_id: Option<String>,
    pub title: String,
    pub is_main: bool,
    pub pinned: bool,
    pub archived: bool,
    pub provider_override: Option<String>,
    pub model_override: Option<String>,
    #[serde(default)]
    pub thinking_override: Option<String>,
    pub approval_override: Option<ApprovalMode>,
    #[serde(default)]
    pub context_reset_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    System,
    Activity,
    Approval,
    Question,
    Undo,
}

impl MessageRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
            Self::Activity => "activity",
            Self::Approval => "approval",
            Self::Question => "question",
            Self::Undo => "undo",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "user" => Self::User,
            "assistant" => Self::Assistant,
            "system" => Self::System,
            "activity" => Self::Activity,
            "approval" => Self::Approval,
            "question" => Self::Question,
            "undo" => Self::Undo,
            _ => Self::System,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageAttachment {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub size: u64,
    pub url: String,
}

impl ImageAttachment {
    /// Returns true only for raster image formats safe to pass to multimodal vision LLMs.
    pub fn is_vision_image(&self) -> bool {
        let lower = self.mime_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        matches!(
            lower.as_str(),
            "image/png" | "image/jpeg" | "image/jpg" | "image/webp" | "image/gif"
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageRecord {
    pub id: String,
    pub thread_id: String,
    pub role: MessageRole,
    pub bot_id: Option<String>,
    pub content: String,
    pub reasoning: Option<String>,
    pub metadata: Value,
    pub pending_req_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentStatus {
    Queued,
    Running,
    NeedsInput,
    Waiting,
    Completed,
    Failed,
    Cancelled,
}

impl AssignmentStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::NeedsInput => "needs_input",
            Self::Waiting => "waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "needs_input" => Self::NeedsInput,
            "waiting" => Self::Waiting,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TurnEvidence {
    pub outward: Vec<String>,
    pub tool_calls: usize,
    pub steps: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assignment {
    pub id: String,
    pub thread_id: String,
    pub bot_id: String,
    pub status: AssignmentStatus,
    pub prompt: String,
    pub question_json: Option<Value>,
    pub evidence: TurnEvidence,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolRisk {
    ReadOnly,
    ReversibleWrite,
    PhysicalDelete,
    /// Privileged host operations (e.g. non-read-only NAS shell commands) that ALWAYS
    /// require explicit owner approval regardless of `Full` / `Ask` mode.
    PrivilegedExec,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub risk: ToolRisk,
    pub parameters: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Authority {
    Owner,
    InfoOnly,
    PeerReport,
}

impl Authority {
    pub fn as_label(&self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::InfoOnly => "information only",
            Self::PeerReport => "peer report · information only",
        }
    }

    pub fn allows_mutation(&self) -> bool {
        matches!(self, Self::Owner)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    Approval,
    Question,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingRequest {
    pub req_id: String,
    pub thread_id: String,
    pub bot_id: String,
    pub assignment_id: String,
    pub kind: RequestKind,
    pub title: String,
    pub detail: String,
    pub tool_name: Option<String>,
    pub tool_args: Option<Value>,
    pub options: Vec<QuestionOption>,
    pub multi_select: bool,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestResponseInput {
    /// For approval: "allow" | "deny"; for question: "answer" | "cancel"
    pub decision: String,
    #[serde(default)]
    pub selected: Vec<String>,
    pub free_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UndoAction {
    MemoryEdit {
        bot_id: String,
        rel_path: String,
        before_text: String,
        after_hash: String,
        #[serde(default)]
        after_text: Option<String>,
        #[serde(default)]
        unblock_term: Option<String>,
    },
    BotPatch {
        bot_id: String,
        before_json: Value,
    },
    BotCreate {
        bot_id: String,
        bot_name: String,
    },
    FsMove {
        src: String,
        dst: String,
        inode: u64,
        size: u64,
    },
    RoutineCreate {
        routine_id: String,
        routine_name: String,
    },
    RoutineUpdate {
        routine_id: String,
        before_json: Value,
    },
    RoutineDelete {
        before_json: Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoEntry {
    pub id: String,
    pub thread_id: Option<String>,
    pub bot_id: String,
    pub summary: String,
    pub action: UndoAction,
    pub reverted: bool,
    pub reverted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub seq: i64,
    pub id: String,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub outcome: String,
    pub detail: String,
    pub prev_hash: String,
    pub hash: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeEvent {
    pub seq: u64,
    pub event_type: String,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub payload: Value,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemPressure {
    pub mem_total_mb: u64,
    pub mem_available_mb: u64,
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub low_memory: bool,
    pub threshold_mb: u64,
    pub sampled_at: DateTime<Utc>,
}

// --- App Center: Bot Templates, MCP Services & Composio ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotTemplate {
    pub id: String,
    pub name: String,
    pub emoji: String,
    pub color: String,
    pub category: String,
    pub tagline: String,
    pub role_summary: String,
    #[serde(default)]
    pub group_name: Option<String>,
    pub soul_md: String,
    pub approval_mode: ApprovalMode,
    pub recommended_tools: Vec<String>,
    pub recommended_apps: Vec<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinMcpService {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub icon: String,
    pub tools: Vec<ToolSpec>,
    pub enabled_bot_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub endpoint_url: String,
    pub transport: String,
    pub cred_alias: String,
    pub has_auth_token: bool,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub enabled: bool,
    #[serde(default)]
    pub allowed_bot_ids: Vec<String>,
    #[serde(default)]
    pub tools: Vec<McpToolInfo>,
    pub status: String,
    pub last_error: Option<String>,
    pub last_synced_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertMcpServerInput {
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub endpoint_url: String,
    /// Write-only; omitted or empty preserves existing token in vault on update.
    pub auth_token: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub allowed_bot_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposioConfigRecord {
    pub base_url: String,
    pub entity_id: String,
    pub last_synced_at: Option<DateTime<Utc>>,
}

impl Default for ComposioConfigRecord {
    fn default() -> Self {
        Self {
            base_url: "https://backend.composio.dev/api/v3".into(),
            entity_id: "qnap-owner".into(),
            last_synced_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposioConfigView {
    pub configured: bool,
    pub base_url: String,
    pub entity_id: String,
    pub last_synced_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposioAppRecord {
    pub toolkit_slug: String,
    pub display_name: String,
    pub category: String,
    pub description: String,
    pub icon: String,
    pub connected: bool,
    pub connected_account_id: Option<String>,
    pub account_label: Option<String>,
    pub status: String,
    #[serde(default)]
    pub allowed_bot_ids: Vec<String>,
    #[serde(default)]
    pub tools: Vec<McpToolInfo>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaHubConfigRecord {
    pub base_url: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub server_name: Option<String>,
    #[serde(default)]
    pub server_version: Option<String>,
    #[serde(default = "default_unconfigured")]
    pub status: String,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_checked_at: Option<DateTime<Utc>>,
}

fn default_unconfigured() -> String {
    "unconfigured".into()
}

impl Default for MediaHubConfigRecord {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8620".into(),
            username: None,
            server_name: None,
            server_version: None,
            status: "unconfigured".into(),
            last_error: None,
            last_checked_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaHubConfigView {
    pub configured: bool,
    pub base_url: String,
    pub username: Option<String>,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub status: String,
    pub last_error: Option<String>,
    pub last_checked_at: Option<DateTime<Utc>>,
}

fn default_transmission_rpc_path() -> String {
    "/transmission/rpc".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransmissionConfigRecord {
    #[serde(default)]
    pub configured: bool,
    pub base_url: String,
    #[serde(default = "default_transmission_rpc_path")]
    pub rpc_path: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub server_version: Option<String>,
    #[serde(default)]
    pub rpc_version: Option<i64>,
    #[serde(default)]
    pub download_dir: Option<String>,
    #[serde(default = "default_unconfigured")]
    pub status: String,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_checked_at: Option<DateTime<Utc>>,
}

impl Default for TransmissionConfigRecord {
    fn default() -> Self {
        Self {
            configured: false,
            base_url: "http://127.0.0.1:9091".into(),
            rpc_path: default_transmission_rpc_path(),
            username: None,
            server_version: None,
            rpc_version: None,
            download_dir: None,
            status: "unconfigured".into(),
            last_error: None,
            last_checked_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransmissionConfigView {
    pub configured: bool,
    pub base_url: String,
    pub rpc_path: String,
    pub username: Option<String>,
    pub has_password: bool,
    pub server_version: Option<String>,
    pub rpc_version: Option<i64>,
    pub download_dir: Option<String>,
    pub status: String,
    pub last_error: Option<String>,
    pub last_checked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PtSiteRules {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logged_in: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploaded: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloaded: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bonus: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_table: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PtProxyNodeRecord {
    pub id: String,
    pub name: String,
    pub scheme: String,
    pub server: String,
    pub port: u16,
    #[serde(default)]
    pub has_auth: bool,
    #[serde(default)]
    pub latency_ms: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_tested_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PtProxySubscriptionRecord {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub source_host: Option<String>,
    #[serde(default)]
    pub total_in_feed: usize,
    #[serde(default)]
    pub skipped_unsupported: usize,
    #[serde(default)]
    pub last_synced_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub nodes: Vec<PtProxyNodeRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PtSiteRecord {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub profile: String,
    pub origin: String,
    #[serde(default)]
    pub expected_account_id: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub proxy_node_id: Option<String>,
    #[serde(default)]
    pub rules: PtSiteRules,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub allow_export: bool,
    #[serde(default = "default_unconfigured")]
    pub status: String,
    #[serde(default)]
    pub last_account_id: Option<String>,
    #[serde(default)]
    pub last_username: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_checked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PtSitesConfigRecord {
    #[serde(default)]
    pub sites: Vec<PtSiteRecord>,
    #[serde(default)]
    pub subscription: PtProxySubscriptionRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PtSiteView {
    pub id: String,
    pub name: String,
    pub profile: String,
    pub origin: String,
    pub expected_account_id: Option<String>,
    pub user_agent: Option<String>,
    pub proxy_url: Option<String>,
    pub proxy_node_id: Option<String>,
    pub proxy_node_name: Option<String>,
    pub proxy_node_latency_ms: Option<u64>,
    pub rules: PtSiteRules,
    pub enabled: bool,
    pub allow_export: bool,
    pub has_cookie: bool,
    pub status: String,
    pub last_account_id: Option<String>,
    pub last_username: Option<String>,
    pub last_error: Option<String>,
    pub last_checked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PtSitesConfigView {
    pub configured: bool,
    pub site_count: usize,
    pub connected_count: usize,
    pub sites: Vec<PtSiteView>,
    pub subscription: PtProxySubscriptionRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppCenterOverview {
    pub templates: Vec<BotTemplate>,
    pub builtin_mcp_services: Vec<BuiltinMcpService>,
    pub mcp_servers: Vec<McpServerRecord>,
    pub media_hub_config: MediaHubConfigView,
    pub transmission_config: TransmissionConfigView,
    pub pt_sites_config: PtSitesConfigView,
    pub composio_config: ComposioConfigView,
    pub composio_apps: Vec<ComposioAppRecord>,
}

// --- Lightweight Agent Scheduled Tasks (OpenMausBot-style Routines) ---

pub const DEFAULT_ROUTINE_TIMEZONE: &str = "Asia/Shanghai";

fn default_routine_timezone() -> String {
    DEFAULT_ROUTINE_TIMEZONE.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RoutineSchedule {
    /// Run once at a specific future UTC instant (RFC3339).
    Once { at: DateTime<Utc> },
    /// Run daily or on selected weekdays (0=Sun..6=Sat; empty=every day) at wall-clock HH:MM.
    Daily {
        time: String,
        #[serde(default)]
        weekdays: Vec<u8>,
        #[serde(default = "default_routine_timezone")]
        timezone: String,
    },
    /// Run every N minutes (1..=1440), optionally constrained to weekdays and a local wall-clock window.
    Interval {
        every_minutes: u32,
        #[serde(default)]
        weekdays: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_start: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_end: Option<String>,
        #[serde(default = "default_routine_timezone")]
        timezone: String,
    },
    /// Standard 5-field Cron expression (`minute hour day month weekday`, supports `L` / `MON#2`) with explicit IANA timezone.
    Cron {
        expression: String,
        #[serde(default = "default_routine_timezone")]
        timezone: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RoutineOverlapPolicy {
    #[default]
    Skip,
}

impl RoutineOverlapPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Skip => "skip",
        }
    }

    pub fn from_str_lossy(_s: &str) -> Self {
        Self::Skip
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RoutineDeliveryMode {
    /// Execute and report inside the target Bot's main thread (or explicitly chosen room/thread).
    #[default]
    TargetThread,
    /// Execute inside an isolated dedicated thread (`thread-routine-<id>`) so main chat stays clean.
    DedicatedThread,
}

impl RoutineDeliveryMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TargetThread => "target_thread",
            Self::DedicatedThread => "dedicated_thread",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "dedicated_thread" => Self::DedicatedThread,
            _ => Self::TargetThread,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutineRecord {
    pub id: String,
    pub name: String,
    pub bot_id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub delivery_mode: RoutineDeliveryMode,
    pub schedule: RoutineSchedule,
    pub prompt: String,
    pub enabled: bool,
    #[serde(default)]
    pub overlap: RoutineOverlapPolicy,
    #[serde(default)]
    pub continuity: bool,
    #[serde(default)]
    pub next_run_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_run_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_status: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub run_count: u64,
    #[serde(default)]
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineRunStatus {
    Running,
    Completed,
    Failed,
    Skipped,
    Cancelled,
}

impl RoutineRunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "running" => Self::Running,
            "completed" => Self::Completed,
            "skipped" => Self::Skipped,
            "cancelled" => Self::Cancelled,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutineRunRecord {
    pub id: String,
    pub routine_id: String,
    pub routine_name: String,
    pub bot_id: String,
    pub thread_id: String,
    #[serde(default)]
    pub assignment_id: Option<String>,
    pub trigger: String,
    pub status: RoutineRunStatus,
    pub summary: String,
    #[serde(default)]
    pub error: Option<String>,
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickTagSource {
    Frequency,
    Profile,
    Hybrid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickTag {
    pub label: String,
    pub prompt: String,
    pub source: QuickTagSource,
    #[serde(default)]
    pub frequency: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotQuickTagsRecord {
    pub bot_id: String,
    pub tags: Vec<QuickTag>,
    pub profile_fingerprint: String,
    #[serde(default)]
    pub last_message_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub analyzed_message_count: u32,
    pub updated_at: DateTime<Utc>,
}

// --- Composio Dynamic Toolkit Directory ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposioToolkitCatalogItem {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub category: String,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub no_auth: bool,
    /// `managed_oauth` | `custom_token` | `custom_oauth` | `no_auth`
    pub auth_mode: String,
    #[serde(default)]
    pub auth_schemes: Vec<String>,
    #[serde(default)]
    pub managed_schemes: Vec<String>,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub connected_account_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposioToolkitSearchResult {
    pub items: Vec<ComposioToolkitCatalogItem>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

// --- Native Telegram Messaging Channel ---

fn default_telegram_bot_id() -> String {
    "xiaozhi".into()
}

fn default_telegram_status() -> String {
    "unconfigured".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramChannelConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub bot_id: Option<i64>,
    #[serde(default)]
    pub bot_username: Option<String>,
    #[serde(default)]
    pub bot_name: Option<String>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default = "default_telegram_bot_id")]
    pub default_bot_id: String,
    #[serde(default)]
    pub active_thread_id: Option<String>,
    #[serde(default)]
    pub linked_chat_id: Option<i64>,
    #[serde(default)]
    pub linked_user_id: Option<i64>,
    #[serde(default)]
    pub linked_username: Option<String>,
    #[serde(default)]
    pub linked_display_name: Option<String>,
    #[serde(default)]
    pub linked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub pairing_code: Option<String>,
    #[serde(default)]
    pub pairing_expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_update_id: i64,
    #[serde(default = "default_telegram_status")]
    pub status: String,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_message_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

impl Default for TelegramChannelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bot_id: None,
            bot_username: None,
            bot_name: None,
            proxy_url: None,
            default_bot_id: default_telegram_bot_id(),
            active_thread_id: None,
            linked_chat_id: None,
            linked_user_id: None,
            linked_username: None,
            linked_display_name: None,
            linked_at: None,
            pairing_code: None,
            pairing_expires_at: None,
            last_update_id: 0,
            status: default_telegram_status(),
            last_error: None,
            last_message_at: None,
            updated_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramChannelView {
    pub configured: bool,
    pub enabled: bool,
    pub status: String,
    pub bot_id: Option<i64>,
    pub bot_username: Option<String>,
    pub bot_name: Option<String>,
    pub proxy_url: Option<String>,
    pub default_bot_id: String,
    pub linked: bool,
    pub linked_chat_id: Option<i64>,
    pub linked_username: Option<String>,
    pub linked_display_name: Option<String>,
    pub linked_at: Option<DateTime<Utc>>,
    pub pairing_code: Option<String>,
    pub pairing_link: Option<String>,
    pub pairing_expires_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub last_message_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

// --- Token Usage Tracking & Spend-Guard Budget ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    Chat,
    Telegram,
    Routine,
    Delegation,
    QuickTags,
    AutoRouter,
    MemoryUpkeep,
}

impl UsageSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Telegram => "telegram",
            Self::Routine => "routine",
            Self::Delegation => "delegation",
            Self::QuickTags => "quick_tags",
            Self::AutoRouter => "auto_router",
            Self::MemoryUpkeep => "memory_upkeep",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "telegram" => Self::Telegram,
            "routine" => Self::Routine,
            "delegation" => Self::Delegation,
            "quick_tags" => Self::QuickTags,
            "auto_router" => Self::AutoRouter,
            "memory_upkeep" => Self::MemoryUpkeep,
            _ => Self::Chat,
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            Self::Chat => "Web 对话",
            Self::Telegram => "Telegram 手机",
            Self::Routine => "定时任务",
            Self::Delegation => "角色协作",
            Self::QuickTags => "快捷标签",
            Self::AutoRouter => "智能路由",
            Self::MemoryUpkeep => "后台记忆提炼",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmUsageEvent {
    pub id: String,
    pub source: UsageSource,
    pub bot_id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub assignment_id: Option<String>,
    #[serde(default)]
    pub routine_id: Option<String>,
    pub provider_id: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cached_input_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    #[serde(default)]
    pub estimated: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelPriceOverride {
    /// Case-insensitive exact model name or substring pattern (e.g. `deepseek-chat`, `gpt-4o`).
    pub model_pattern: String,
    /// USD per 1,000,000 input tokens.
    pub input_per_million: f64,
    /// USD per 1,000,000 output tokens.
    pub output_per_million: f64,
    /// Optional USD per 1,000,000 cached input tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_per_million: Option<f64>,
}

fn default_usd_to_cny_rate() -> f64 {
    7.25
}

fn default_warn_ratio() -> f64 {
    0.8
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageBudgetConfig {
    /// Master switch for spend-guard enforcement (usage tracking is always active).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Exchange rate used to display approximate CNY alongside USD.
    #[serde(default = "default_usd_to_cny_rate")]
    pub usd_to_cny_rate: f64,
    /// Daily total spend cap in USD across all sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_cost_limit_usd: Option<f64>,
    /// Monthly total spend cap in USD across all sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_cost_limit_usd: Option<f64>,
    /// Daily total token cap across all sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_token_limit: Option<u64>,
    /// Daily spend cap in USD specifically for automated scheduled routines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_daily_cost_limit_usd: Option<f64>,
    /// Daily LLM step/call cap specifically for automated scheduled routines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_daily_call_limit: Option<u32>,
    /// Maximum cumulative tokens allowed within a single agent turn (prevents runaway tool loops).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_turn_max_tokens: Option<u64>,
    /// Fraction in (0.1..=0.99) at which warning alerts trigger (default 0.8 = 80%).
    #[serde(default = "default_warn_ratio")]
    pub warn_ratio: f64,
    /// Skip non-essential background LLM calls (e.g. quick tags) once warning threshold is reached.
    #[serde(default = "default_true")]
    pub pause_background_on_warn: bool,
    /// Optional user-defined per-model pricing overrides (take precedence over built-in table).
    #[serde(default)]
    pub price_overrides: Vec<ModelPriceOverride>,
}

impl Default for UsageBudgetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            usd_to_cny_rate: default_usd_to_cny_rate(),
            daily_cost_limit_usd: None,
            monthly_cost_limit_usd: None,
            daily_token_limit: None,
            routine_daily_cost_limit_usd: None,
            routine_daily_call_limit: None,
            per_turn_max_tokens: None,
            warn_ratio: default_warn_ratio(),
            pause_background_on_warn: true,
            price_overrides: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageWindowStats {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_creation_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub calls: u64,
    pub estimated_calls: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageDailyPoint {
    pub date: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_input_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub calls: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageBotBreakdown {
    pub bot_id: String,
    pub bot_name: String,
    pub bot_emoji: String,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub calls: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageModelBreakdown {
    pub provider_id: String,
    pub provider_name: String,
    pub model: String,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_input_tokens: u64,
    pub cost_usd: f64,
    pub calls: u64,
    pub priced: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSourceBreakdown {
    pub source: UsageSource,
    pub label: String,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub calls: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetLimitItem {
    pub rule: String,
    pub label: String,
    pub current: f64,
    pub limit: f64,
    pub ratio: f64,
    pub unit: String,
    pub status: String, // "ok" | "warning" | "blocked"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageBudgetStatus {
    /// "ok" | "warning" | "blocked"
    pub level: String,
    pub enabled: bool,
    #[serde(default)]
    pub message: Option<String>,
    pub today_cost_usd: f64,
    pub today_tokens: u64,
    pub today_calls: u64,
    pub month_cost_usd: f64,
    pub month_tokens: u64,
    pub routine_today_cost_usd: f64,
    pub routine_today_calls: u64,
    pub usd_to_cny_rate: f64,
    #[serde(default)]
    pub limits: Vec<BudgetLimitItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSummary {
    pub days: u32,
    pub today: UsageWindowStats,
    pub this_month: UsageWindowStats,
    pub period: UsageWindowStats,
    pub routine_today: UsageWindowStats,
    pub daily_series: Vec<UsageDailyPoint>,
    pub by_bot: Vec<UsageBotBreakdown>,
    pub by_model: Vec<UsageModelBreakdown>,
    pub by_source: Vec<UsageSourceBreakdown>,
    pub recent_events: Vec<LlmUsageEvent>,
    pub budget: UsageBudgetConfig,
    pub status: UsageBudgetStatus,
}

// --- Thread Context Window Stats & Global Command Palette Search ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadContextStats {
    pub thread_id: String,
    pub model: String,
    pub used_tokens: u64,
    pub context_limit: u64,
    pub ratio: f64,
    pub active_messages: usize,
    pub total_messages: usize,
    #[serde(default)]
    pub context_reset_at: Option<DateTime<Utc>>,
    pub estimated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchMessageHit {
    pub thread_id: String,
    pub thread_title: String,
    pub msg_id: String,
    pub role: MessageRole,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub bot_name: Option<String>,
    #[serde(default)]
    pub bot_emoji: Option<String>,
    pub snippet: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSearchResult {
    pub query: String,
    pub messages: Vec<SearchMessageHit>,
}
