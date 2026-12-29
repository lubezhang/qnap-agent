pub mod builtin;
pub mod fs_steward;
pub mod media_hub;
pub mod nas_sys;
pub mod pt_sites;
pub mod transmission;

use crate::adapters::security::SandboxVault;
use crate::config::AppConfig;
use crate::contracts::{Authority, BotProfile, ToolSpec};
use crate::orchestrator::broker::ApprovalBroker;
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::memory_layers::MemoryLayers;
use crate::orchestrator::undo::UndoManager;
use crate::storage::Storage;
use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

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
            Arc::new(builtin::CreateBotTool),
            Arc::new(nas_sys::NasHealthTool),
            Arc::new(nas_sys::QpkgInspectTool),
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
            Arc::new(pt_sites::PtSitesExportToTransmissionTool),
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
