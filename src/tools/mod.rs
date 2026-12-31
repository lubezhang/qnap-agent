pub mod builtin;
pub mod fs_steward;
pub mod media_hub;
pub mod nas_shell;
pub mod nas_sys;
pub mod pt_sites;
pub mod transmission;

use crate::adapters::security::SandboxVault;
use crate::config::AppConfig;
use crate::contracts::{ApprovalMode, Authority, BotProfile, ToolRisk, ToolSpec};
use crate::orchestrator::broker::ApprovalBroker;
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::memory_layers::MemoryLayers;
use crate::orchestrator::undo::UndoManager;
use crate::storage::Storage;
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

fn default_caller_approval_mode() -> ApprovalMode {
    ApprovalMode::Full
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoordinateRequest {
    pub thread_id: String,
    pub caller_bot_id: String,
    pub caller_bot_name: String,
    pub caller_authority: Authority,
    #[serde(default = "default_caller_approval_mode")]
    pub caller_approval_mode: ApprovalMode,
    pub delegation_chain: Vec<String>,
    pub target_refs: Vec<String>,
    pub message: String,
    pub reason: Option<String>,
    pub done_when: Option<String>,
    pub wait_for_reply: bool,
    pub consult: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoordinateBotOutcome {
    pub bot_id: String,
    pub bot_name: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoordinateResult {
    pub mode: String,
    pub consult: bool,
    pub results: Vec<CoordinateBotOutcome>,
}

#[async_trait]
pub trait BotCoordinator: Send + Sync {
    async fn coordinate(&self, req: CoordinateRequest) -> Result<CoordinateResult>;
}

#[derive(Debug, Clone)]
pub struct RoutineToolResult {
    pub content: String,
    pub undo_id: Option<String>,
    pub outward_tag: Option<String>,
}

#[async_trait]
pub trait RoutineService: Send + Sync {
    async fn handle_tool_action(
        &self,
        caller_bot_id: &str,
        thread_id: &str,
        allow_mutation: bool,
        args: Value,
    ) -> Result<RoutineToolResult>;
}

pub struct ToolContext {
    pub cfg: AppConfig,
    pub storage: Arc<Storage>,
    pub vault: Arc<dyn SandboxVault>,
    pub memory: Arc<MemoryLayers>,
    pub broker: Arc<ApprovalBroker>,
    pub undo: Arc<UndoManager>,
    pub bus: Arc<EventBus>,
    pub bot: BotProfile,
    pub thread_id: String,
    pub assignment_id: String,
    pub authority: Authority,
    pub delegation_chain: Vec<String>,
    pub coordinator: Option<Arc<dyn BotCoordinator>>,
    pub routines: Option<Arc<dyn RoutineService>>,
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub content: String,
    pub outward_tag: Option<String>,
    pub undo_id: Option<String>,
}

impl ToolOutput {
    pub fn plain(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            outward_tag: None,
            undo_id: None,
        }
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    fn effective_risk(&self, _args: &Value) -> ToolRisk {
        self.spec().risk
    }
    /// Optional non-bypassable preflight validation executed BEFORE ApprovalBroker prompts.
    /// Hard-blocked requests (e.g. forbidden paths or destructive shell patterns) fail immediately
    /// without opening a misleading approval card.
    fn preflight_check(&self, _ctx: &ToolContext, _args: &Value) -> Result<()> {
        Ok(())
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput>;
}

pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn with_stage1_tools() -> Arc<Self> {
        let mut tools: HashMap<String, Arc<dyn Tool>> = HashMap::new();
        let all: Vec<Arc<dyn Tool>> = vec![
            Arc::new(builtin::MemoryUpdateTool),
            Arc::new(builtin::SessionSearchTool),
            Arc::new(builtin::AskUserTool),
            Arc::new(builtin::ListBotsTool),
            Arc::new(builtin::CoordinateBotsTool),
            Arc::new(builtin::CreateBotTool),
            Arc::new(builtin::ManageRoutinesTool),
            Arc::new(nas_sys::NasHealthTool),
            Arc::new(nas_sys::QpkgInspectTool),
            Arc::new(nas_shell::NasShellTool),
            Arc::new(fs_steward::FsListSearchTool),
            Arc::new(fs_steward::FsReadPreviewTool),
            Arc::new(fs_steward::FsOrganizeMoveTool),
            Arc::new(fs_steward::FsDedupScanTool),
            Arc::new(fs_steward::FsDeleteTool),
            Arc::new(media_hub::MediaHubOverviewTool),
            Arc::new(media_hub::MediaHubLibrariesTool),
            Arc::new(media_hub::MediaHubSearchTool),
            Arc::new(media_hub::MediaHubDetailTool),
            Arc::new(media_hub::MediaHubScanTool),
            Arc::new(media_hub::MediaHubAuditTool),
            Arc::new(media_hub::MediaHubMetadataSearchTool),
            Arc::new(media_hub::MediaHubRematchTool),
            Arc::new(media_hub::MediaHubSubtitlesTool),
            Arc::new(transmission::TransmissionOverviewTool),
            Arc::new(transmission::TransmissionListTool),
            Arc::new(transmission::TransmissionDetailTool),
            Arc::new(transmission::TransmissionAddTool),
            Arc::new(transmission::TransmissionActionTool),
            Arc::new(transmission::TransmissionRemoveTool),
            Arc::new(transmission::TransmissionUpdateTool),
            Arc::new(transmission::TransmissionFilesTool),
            Arc::new(transmission::TransmissionSessionGetTool),
            Arc::new(transmission::TransmissionSessionSetTool),
            Arc::new(pt_sites::PtSitesListTool),
            Arc::new(pt_sites::PtSitesDescribeTool),
            Arc::new(pt_sites::PtSitesAccountTool),
            Arc::new(pt_sites::PtSitesSearchTool),
            Arc::new(pt_sites::PtSitesDetailTool),
            Arc::new(pt_sites::PtSitesFilesTool),
            Arc::new(pt_sites::PtSitesTorrentInfoTool),
        ];
        for t in all {
            tools.insert(t.spec().name.clone(), t);
        }
        Arc::new(Self { tools })
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    pub fn specs_for_bot(&self, bot: &BotProfile) -> Vec<ToolSpec> {
        let mut out = Vec::new();
        for name in &bot.allowed_tools {
            if let Some(t) = self.tools.get(name) {
                out.push(t.spec());
            }
        }
        out
    }

    pub fn all_specs(&self) -> Vec<ToolSpec> {
        let mut list: Vec<ToolSpec> = self.tools.values().map(|t| t.spec()).collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    pub fn known_tool_names() -> Vec<String> {
        Self::with_stage1_tools()
            .all_specs()
            .into_iter()
            .map(|s| s.name)
            .collect()
    }
}
