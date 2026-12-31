pub mod handlers;

use crate::adapters::llm::LlmGateway;
use crate::adapters::security::SandboxVault;
use crate::config::AppConfig;
use crate::integrations::telegram_bot::TelegramBridgeService;
use crate::orchestrator::broker::ApprovalBroker;
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::memory_layers::MemoryLayers;
use crate::orchestrator::pressure::PressureMonitor;
use crate::orchestrator::quick_tags::QuickTagManager;
use crate::orchestrator::routines::RoutineManager;
use crate::orchestrator::runtime::RuntimeEngine;
use crate::orchestrator::undo::UndoManager;
use crate::orchestrator::usage::UsageTracker;
use crate::storage::{Storage, auth};
use crate::tools::ToolRegistry;
use crate::updater::UpdaterService;
use crate::web;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use serde_json::json;
use std::sync::Arc;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;

pub const SESSION_COOKIE_NAME: &str = "qnap_agent_session";

#[derive(Clone)]
pub struct AppState {
    pub cfg: AppConfig,
    pub storage: Arc<Storage>,
    pub vault: Arc<dyn SandboxVault>,
    pub llm: Arc<dyn LlmGateway>,
    pub memory: Arc<MemoryLayers>,
    pub tools: Arc<ToolRegistry>,
    pub broker: Arc<ApprovalBroker>,
    pub undo: Arc<UndoManager>,
    pub bus: Arc<EventBus>,
    pub pressure: Arc<PressureMonitor>,
    pub usage: Arc<UsageTracker>,
    pub updater: Arc<UpdaterService>,
    pub runtime: Arc<RuntimeEngine>,
    pub routines: Arc<RoutineManager>,
    pub quick_tags: Arc<QuickTagManager>,
    pub telegram: Arc<TelegramBridgeService>,
}

pub fn build_router(state: AppState) -> Router {
    // Public auth & health routes
    let public_api = Router::new()
        .route("/health", get(handlers::health))
        .route("/api/auth/status", get(handlers::auth_status))
        .route("/api/auth/pair", post(handlers::auth_pair))
        .route("/api/auth/login", post(handlers::auth_login))
        .route("/api/auth/logout", post(handlers::auth_logout));

    // Protected REST routes (gzip compression enabled)
    let protected_rest = Router::new()
        .route("/api/bootstrap", get(handlers::bootstrap))
        .route("/api/audit", get(handlers::list_audit))
        .route("/api/nas/overview", get(handlers::nas_overview))
        // Settings
        .route("/api/settings/providers", put(handlers::upsert_provider))
        .route("/api/settings/providers/models", post(handlers::fetch_provider_models))
        .route("/api/settings/providers/{id}", delete(handlers::delete_provider))
        .route("/api/settings/providers/{id}/probe", post(handlers::probe_provider))
        .route("/api/settings/roots", get(handlers::get_roots).put(handlers::put_roots))
        .route("/api/settings/theme", put(handlers::put_theme))
        // Bots
        .route("/api/bots", get(handlers::list_bots).post(handlers::create_bot))
        .route("/api/bots/{bot_id}", patch(handlers::patch_bot).delete(handlers::delete_bot))
        .route("/api/bots/{bot_id}/duplicate", post(handlers::duplicate_bot))
        .route(
            "/api/bots/{bot_id}/threads",
            get(handlers::list_bot_threads).post(handlers::create_bot_thread),
        )
        .route(
            "/api/bots/{bot_id}/quick-tags/refresh",
            post(handlers::refresh_bot_quick_tags),
        )
        // Custom Groups (OpenMausBot-style folders)
        .route("/api/groups", get(handlers::list_groups).post(handlers::create_group))
        .route("/api/groups/order", put(handlers::reorder_groups))
        .route("/api/groups/{name}", patch(handlers::update_group).delete(handlers::delete_group))
        // Rooms
        .route("/api/rooms", get(handlers::list_rooms).post(handlers::create_room))
        .route("/api/rooms/{room_id}", patch(handlers::patch_room).delete(handlers::delete_room))
        // Portable Team Package Export / Import
        .route("/api/teams/export", post(handlers::export_team_package))
        .route("/api/teams/import/preview", post(handlers::preview_team_import))
        .route("/api/teams/import", post(handlers::apply_team_import))
        // Threads & Turns
        .route("/api/threads/{thread_id}", patch(handlers::patch_thread).delete(handlers::delete_thread))
        .route("/api/threads/{thread_id}/messages", get(handlers::list_messages))
        .route("/api/threads/{thread_id}/context", get(handlers::get_thread_context))
        .route(
            "/api/threads/{thread_id}/context/reset",
            post(handlers::reset_thread_context),
        )
        .route(
            "/api/threads/{thread_id}/context/restore",
            post(handlers::restore_thread_context),
        )
        .route("/api/search", get(handlers::global_search))
        .route("/api/threads/{thread_id}/turns", post(handlers::submit_turn))
        .route("/api/threads/{thread_id}/interrupt", post(handlers::interrupt_turn))
        // Chat Attachments: images & general files (stored strictly under ${DATA_DIR}/uploads/)
        .route(
            "/api/uploads/image",
            post(handlers::upload_image).layer(DefaultBodyLimit::max(15 * 1024 * 1024)),
        )
        .route(
            "/api/uploads/file",
            post(handlers::upload_file).layer(DefaultBodyLimit::max(25 * 1024 * 1024)),
        )
        .route("/api/uploads/{id}", get(handlers::get_uploaded_image))
        // Memory & Journal
        .route(
            "/api/bots/{bot_id}/memory/file",
            get(handlers::get_bot_memory_file)
                .put(handlers::put_bot_memory_file)
                .delete(handlers::delete_bot_memory_file),
        )
        .route("/api/bots/{bot_id}/memory/topics", get(handlers::list_bot_memory_topics))
        .route("/api/bots/{bot_id}/memory/tidy", post(handlers::tidy_bot_memory))
        .route("/api/bots/{bot_id}/memory/journal", get(handlers::get_bot_memory_journal))
        .route("/api/bots/{bot_id}/memory/journal/revert", post(handlers::revert_bot_memory_journal))
        .route("/api/shared-memory/journal", get(handlers::get_shared_memory_journal))
        .route(
            "/api/shared-memory/journal/revert",
            post(handlers::revert_shared_memory_journal),
        )
        .route(
            "/api/shared-memory/blocklist",
            get(handlers::get_memory_blocklist).delete(handlers::delete_memory_blocklist_term),
        )
        .route(
            "/api/shared-memory/{name}",
            get(handlers::get_shared_memory).put(handlers::put_shared_memory),
        )
        // Approval / Question Requests, Assignments Inbox & Undo
        .route("/api/assignments", get(handlers::list_assignments))
        .route("/api/requests/{req_id}/respond", post(handlers::respond_request))
        .route("/api/undo", get(handlers::list_undo))
        .route("/api/undo/{undo_id}/revert", post(handlers::revert_undo))
        // Lightweight Agent Scheduled Tasks (OpenMausBot-style Routines)
        .route(
            "/api/routines",
            get(handlers::list_routines).post(handlers::create_routine),
        )
        .route(
            "/api/routines/preview",
            post(handlers::preview_routine_schedule),
        )
        .route(
            "/api/routines/{id}",
            patch(handlers::patch_routine).delete(handlers::delete_routine),
        )
        .route(
            "/api/routines/{id}/run-now",
            post(handlers::run_routine_now),
        )
        .route("/api/routines/{id}/runs", get(handlers::list_routine_runs))
        // App Center (Bot Templates, Built-in & Custom MCP Servers, Composio)
        .route("/api/app-center", get(handlers::get_app_center))
        .route(
            "/api/app-center/templates/{template_id}/install",
            post(handlers::install_bot_template),
        )
        .route(
            "/api/app-center/builtin-mcp/{service_id}/bots",
            patch(handlers::patch_builtin_mcp_bots),
        )
        .route("/api/app-center/mcp", put(handlers::upsert_mcp_server))
        .route("/api/app-center/mcp/{id}", delete(handlers::delete_mcp_server))
        .route("/api/app-center/mcp/{id}/sync", post(handlers::sync_mcp_server))
        .route("/api/app-center/mcp/{id}/bots", patch(handlers::patch_mcp_server_bots))
        .route(
            "/api/app-center/media-hub/config",
            put(handlers::put_media_hub_config).delete(handlers::delete_media_hub_config),
        )
        .route("/api/app-center/media-hub/test", post(handlers::test_media_hub))
        .route(
            "/api/app-center/transmission/config",
            put(handlers::put_transmission_config).delete(handlers::delete_transmission_config),
        )
        .route(
            "/api/app-center/transmission/test",
            post(handlers::test_transmission),
        )
        .route(
            "/api/app-center/pt-sites/sites",
            put(handlers::upsert_pt_site),
        )
        .route(
            "/api/app-center/pt-sites/sites/{site_id}",
            delete(handlers::delete_pt_site),
        )
        .route(
            "/api/app-center/pt-sites/sites/{site_id}/test",
            post(handlers::test_pt_site),
        )
        .route(
            "/api/app-center/pt-sites/subscription",
            put(handlers::put_pt_subscription).delete(handlers::delete_pt_subscription),
        )
        .route(
            "/api/app-center/pt-sites/subscription/sync",
            post(handlers::sync_pt_subscription),
        )
        .route(
            "/api/app-center/pt-sites/subscription/test",
            post(handlers::test_pt_subscription),
        )
        .route(
            "/api/app-center/composio/config",
            put(handlers::put_composio_config),
        )
        .route(
            "/api/app-center/composio/sync",
            post(handlers::sync_composio),
        )
        .route(
            "/api/app-center/composio/toolkits",
            get(handlers::search_composio_toolkits),
        )
        .route(
            "/api/app-center/composio/connect/{toolkit_slug}",
            post(handlers::connect_composio_app),
        )
        .route(
            "/api/app-center/composio/accounts/{toolkit_slug}",
            delete(handlers::disconnect_composio_app),
        )
        .route(
            "/api/app-center/composio/apps/{toolkit_slug}/bots",
            patch(handlers::patch_composio_app_bots),
        )
        // Native Messaging Channels (Telegram Bot)
        .route(
            "/api/messaging/telegram",
            get(handlers::get_telegram_channel)
                .patch(handlers::patch_telegram_channel)
                .delete(handlers::delete_telegram_channel),
        )
        .route(
            "/api/messaging/telegram/configure",
            post(handlers::configure_telegram_channel),
        )
        .route(
            "/api/messaging/telegram/regenerate-code",
            post(handlers::regenerate_telegram_code),
        )
        .route(
            "/api/messaging/telegram/test",
            post(handlers::test_telegram_channel),
        )
        // Token Usage Statistics & Spend-Guard Budget
        .route("/api/usage/summary", get(handlers::get_usage_summary))
        .route(
            "/api/usage/budget",
            get(handlers::get_usage_budget).put(handlers::put_usage_budget),
        )
        .route("/api/usage/export.csv", get(handlers::export_usage_csv))
        .route("/api/usage/history", delete(handlers::clear_usage_history))
        // Auto-Updater & Manual QPKG Upload
        .route("/api/update/status", get(handlers::get_update_status))
        .route("/api/update/config", put(handlers::put_update_config))
        .route("/api/update/check", post(handlers::check_update))
        .route("/api/update/install", post(handlers::install_update))
        .route("/api/update/cancel", post(handlers::cancel_update))
        .route(
            "/api/update/upload",
            post(handlers::upload_update)
                .layer(DefaultBodyLimit::max(crate::updater::MAX_QPKG_BYTES as usize)),
        )
        .layer(middleware::from_fn_with_state(state.clone(), require_auth));

    // SSE route MUST be excluded from gzip compression (dev-guide rule 1 & 4)
    let sse_route = Router::new()
        .route("/api/events", get(handlers::sse_events))
        .layer(middleware::from_fn_with_state(state.clone(), require_auth));

    let compressed = Router::new()
        .merge(public_api)
        .merge(protected_rest)
        .fallback(web::serve_static)
        .layer(CompressionLayer::new());

    Router::new()
        .merge(sse_route)
        .merge(compressed)
        .layer(CorsLayer::permissive())
        .with_state(state)
}

pub fn extract_token(headers: &HeaderMap) -> Option<String> {
    if let Some(auth_hdr) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok())
        && let Some(bearer) = auth_hdr.strip_prefix("Bearer ")
    {
        let t = bearer.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for pair in cookie_hdr.split(';') {
            if let Some((k, v)) = pair.trim().split_once('=')
                && k.trim() == SESSION_COOKIE_NAME
            {
                let t = v.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

async fn require_auth(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let status = match state.storage.with_core_read(auth::get_auth_status) {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };

    if !status.initialized {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({
                "error": "系统尚未完成首次配对初始化",
                "code": "not_initialized"
            })),
        )
            .into_response();
    }

    let Some(token) = extract_token(req.headers()) else {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({
                "error": "未登录或会话已失效",
                "code": "unauthorized"
            })),
        )
            .into_response();
    };

    match state
        .storage
        .with_core_read(|c| auth::verify_session(c, &token))
    {
        Ok(true) => next.run(req).await,
        _ => (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({
                "error": "登录凭据无效或已过期",
                "code": "unauthorized"
            })),
        )
            .into_response(),
    }
}
