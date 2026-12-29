use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    pub approval_mode: ApprovalMode,
    pub allowed_tools: Vec<String>,
    pub allowed_roots: Vec<String>,
    pub memory_grants: Vec<MemoryGrant>,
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
    pub approval_override: Option<ApprovalMode>,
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
