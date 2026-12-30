/// Unified build version: injected by GitHub Actions via `QNAP_AGENT_BUILD_VERSION`,
/// falling back to `Cargo.toml`'s `version` during local builds.
pub const APP_VERSION: &str = env!("APP_VERSION");
/// Default GitHub `owner/repo` slug used by the built-in auto-updater.
pub const APP_GITHUB_REPO: &str = env!("APP_GITHUB_REPO");

pub mod adapters;
pub mod config;
pub mod contracts;
pub mod integrations;
pub mod orchestrator;
pub mod routes;
pub mod storage;
pub mod tools;
pub mod updater;
pub mod web;

use crate::adapters::llm::{HttpLlmGateway, LlmGateway};
use crate::adapters::memory::ZeroClawMemoryEngine;
use crate::adapters::security::{SandboxVault, VaultSandbox};
use crate::config::AppConfig;
use crate::integrations::telegram_bot::TelegramBridgeService;
use crate::orchestrator::broker::ApprovalBroker;
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::memory_layers::MemoryLayers;
use crate::orchestrator::pressure::PressureMonitor;
use crate::orchestrator::quick_tags::QuickTagManager;
use crate::orchestrator::routines::{RoutineManager, WeakRoutineService};
use crate::orchestrator::runtime::RuntimeEngine;
use crate::orchestrator::undo::UndoManager;
use crate::orchestrator::usage::UsageTracker;
use crate::routes::AppState;
use crate::storage::{Storage, auth};
use crate::tools::ToolRegistry;
use crate::updater::UpdaterService;
use anyhow::Result;
use std::sync::Arc;

pub struct AppHandles {
    pub state: AppState,
    pub pairing_code: Option<String>,
}

/// Composes the full application dependency graph with a pluggable `LlmGateway`
/// (production uses `HttpLlmGateway`; integration tests can inject a mock gateway).
pub fn compose_app(cfg: AppConfig, llm_override: Option<Arc<dyn LlmGateway>>) -> Result<AppHandles> {
    cfg.ensure_layout()?;

    let storage = Storage::open(&cfg)?;
    let pairing_code = storage.with_core_write(auth::ensure_pairing_code)?;

    let vault_concrete = Arc::new(VaultSandbox::open(&cfg)?);
    let vault: Arc<dyn SandboxVault> = vault_concrete;
    let llm: Arc<dyn LlmGateway> = match llm_override {
        Some(custom) => custom,
        None => Arc::new(HttpLlmGateway::new()?),
    };

    let mem_engine = Arc::new(ZeroClawMemoryEngine::new(cfg.clone()));
    let memory = MemoryLayers::new(
        cfg.clone(),
        Arc::clone(&storage),
        Arc::clone(&vault),
        mem_engine,
    )?;

    let bus = EventBus::new(&cfg, Arc::clone(&vault));
    let broker = ApprovalBroker::new(Arc::clone(&storage), Arc::clone(&bus));
    let undo = UndoManager::new(
        Arc::clone(&storage),
        Arc::clone(&bus),
        Arc::clone(&memory),
    );
    let tools = ToolRegistry::with_stage1_tools();
    let pressure = PressureMonitor::new();
    let usage = UsageTracker::new(Arc::clone(&storage), Arc::clone(&bus));
    let updater = UpdaterService::new(
        cfg.clone(),
        Arc::clone(&storage),
        Arc::clone(&vault),
        Arc::clone(&bus),
        Arc::clone(&pressure),
    );
    let runtime = RuntimeEngine::new(
        cfg.clone(),
        Arc::clone(&storage),
        Arc::clone(&vault),
        Arc::clone(&llm),
        Arc::clone(&memory),
        Arc::clone(&tools),
        Arc::clone(&broker),
        Arc::clone(&undo),
        Arc::clone(&bus),
        Arc::clone(&pressure),
        Arc::clone(&usage),
    );

    let reconciled = runtime.reconcile_on_startup()?;
    if reconciled > 0 {
        tracing::info!(reconciled, "startup assignment reconciliation completed");
    }

    let routines = RoutineManager::new(
        Arc::clone(&storage),
        Arc::clone(&undo),
        Arc::clone(&bus),
        Arc::clone(&pressure),
        Arc::clone(&runtime),
    );
    runtime.attach_routines(Arc::new(WeakRoutineService(Arc::downgrade(&routines))));
    let routines_reconciled = routines.reconcile_on_startup()?;
    if routines_reconciled > 0 {
        tracing::info!(
            reconciled = routines_reconciled,
            "startup routine reconciliation completed"
        );
    }

    let quick_tags = QuickTagManager::new(
        Arc::clone(&storage),
        Arc::clone(&vault),
        Arc::clone(&llm),
        Arc::clone(&memory),
        Arc::clone(&bus),
        Arc::clone(&pressure),
        Arc::clone(&usage),
    );
    let quick_tags_initialized = quick_tags.reconcile_on_startup()?;
    if quick_tags_initialized > 0 {
        tracing::info!(
            initialized = quick_tags_initialized,
            "startup quick tags initialization completed"
        );
    }

    let telegram = TelegramBridgeService::new(
        cfg.clone(),
        Arc::clone(&storage),
        Arc::clone(&vault),
        Arc::clone(&bus),
        Arc::clone(&runtime),
    );

    Ok(AppHandles {
        state: AppState {
            cfg,
            storage,
            vault,
            llm,
            memory,
            tools,
            broker,
            undo,
            bus,
            pressure,
            usage,
            updater,
            runtime,
            routines,
            quick_tags,
            telegram,
        },
        pairing_code,
    })
}
