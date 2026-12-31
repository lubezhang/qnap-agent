use crate::contracts::{
    ApprovalMode, MemoryGrant, ProviderRecord, RequestResponseInput, Room, RoutingMode, Thread,
    ThreadKind, UndoAction, UpsertProviderInput,
};
use crate::orchestrator::bot_ops::{self, BotCreateError, CreateBotActor, CreateBotParams};
use crate::orchestrator::bus::ReplayOutcome;
use crate::orchestrator::memory_layers::MemoryError;
use crate::orchestrator::runtime::SubmitError;
use crate::orchestrator::safety_floor::{validate_outbound_url, validate_whitelist_root};
use crate::routes::{AppState, SESSION_COOKIE_NAME, extract_token};
use crate::storage::{auth, core_repo, messages_repo};
use crate::tools::nas_sys;
use crate::updater::UpdateConfigInput;
use axum::Json;
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use futures_util::stream::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn build_session_cookie(token: &str) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static(""))
}

fn clear_session_cookie() -> HeaderValue {
    HeaderValue::from_static("qnap_agent_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0")
}

// --- Health & Auth ---

pub async fn health() -> impl IntoResponse {
    Json(json!({ "ok": true, "service": "qnap-agent", "version": crate::APP_VERSION }))
}

pub async fn auth_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let status = match state.storage.with_core_read(auth::get_auth_status) {
        Ok(s) => s,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let authenticated = if status.initialized {
        extract_token(&headers)
            .and_then(|t| state.storage.with_core_read(|c| auth::verify_session(c, &t)).ok())
            .unwrap_or(false)
    } else {
        false
    };
    Json(json!({
        "initialized": status.initialized,
        "authenticated": authenticated,
        "locked_until": status.locked_until,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct PairInput {
    pub pairing_code: String,
    pub password: String,
}

pub async fn auth_pair(State(state): State<AppState>, Json(body): Json<PairInput>) -> Response {
    if body.password.len() < 8 {
        return json_err(StatusCode::BAD_REQUEST, "密码长度至少需要 8 位");
    }
    // Offload 120k-iter PBKDF2 off tokio worker threads & outside SQLite write lock
    let pw_plain = body.password.clone();
    let pw_hash = match tokio::task::spawn_blocking(move || auth::hash_password(&pw_plain)).await {
        Ok(h) => h,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    match state
        .storage
        .with_core_write(|c| auth::complete_pairing_with_hash(c, &body.pairing_code, &pw_hash))
    {
        Ok(token) => {
            let _ = state.storage.with_core_write(|c| {
                core_repo::append_audit(c, "owner", "auth.pair", "admin", "ok", "initial pairing completed")?;
                Ok(())
            });
            let mut resp = Json(json!({ "ok": true, "token": token })).into_response();
            resp.headers_mut()
                .insert(header::SET_COOKIE, build_session_cookie(&token));
            resp
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct LoginInput {
    pub password: String,
    pub label: Option<String>,
}

pub async fn auth_login(State(state): State<AppState>, Json(body): Json<LoginInput>) -> Response {
    let label = body.label.as_deref().unwrap_or("web-session").to_string();

    // Step 1: fast read-only check under lock (returns stored hash or NotInitialized/Locked)
    let pre = state
        .storage
        .with_core_read(|c| Ok(auth::prepare_password_login(c)));
    let stored_hash = match pre {
        Ok(Ok(h)) => h,
        Ok(Err(auth::LoginError::NotInitialized)) => {
            return json_err(StatusCode::BAD_REQUEST, "系统尚未配对初始化");
        }
        Ok(Err(auth::LoginError::Locked { retry_after_secs })) => {
            let mut resp = (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "error": format!("连续密码错误次数过多，请在 {retry_after_secs} 秒后重试"),
                    "retry_after_secs": retry_after_secs,
                })),
            )
                .into_response();
            if let Ok(hv) = HeaderValue::from_str(&retry_after_secs.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, hv);
            }
            return resp;
        }
        Ok(Err(auth::LoginError::InvalidCredentials)) => {
            return json_err(StatusCode::UNAUTHORIZED, "管理员密码错误");
        }
        Ok(Err(auth::LoginError::Internal(e))) => {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, e);
        }
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    // Step 2: run 120k-iter PBKDF2 off tokio worker threads without holding SQLite lock
    let pw_plain = body.password.clone();
    let verified =
        match tokio::task::spawn_blocking(move || auth::verify_password(&pw_plain, &stored_hash))
            .await
        {
            Ok(v) => v,
            Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        };

    // Step 3: atomically record failure backoff or create session under write lock
    let res = state
        .storage
        .with_core_write(|c| Ok(auth::finalize_password_login(c, verified, &label)));

    match res {
        Ok(Ok(token)) => {
            let _ = state.storage.with_core_write(|c| {
                core_repo::append_audit(c, "owner", "auth.login", "admin", "ok", &label)?;
                Ok(())
            });
            let mut resp = Json(json!({ "ok": true, "token": token })).into_response();
            resp.headers_mut()
                .insert(header::SET_COOKIE, build_session_cookie(&token));
            resp
        }
        Ok(Err(auth::LoginError::NotInitialized)) => {
            json_err(StatusCode::BAD_REQUEST, "系统尚未配对初始化")
        }
        Ok(Err(auth::LoginError::InvalidCredentials)) => {
            json_err(StatusCode::UNAUTHORIZED, "管理员密码错误")
        }
        Ok(Err(auth::LoginError::Locked { retry_after_secs })) => {
            let mut resp = (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "error": format!("连续密码错误次数过多，请在 {retry_after_secs} 秒后重试"),
                    "retry_after_secs": retry_after_secs,
                })),
            )
                .into_response();
            if let Ok(hv) = HeaderValue::from_str(&retry_after_secs.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, hv);
            }
            resp
        }
        Ok(Err(auth::LoginError::Internal(e))) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn auth_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(tok) = extract_token(&headers) {
        let _ = state.storage.with_core_write(|c| auth::revoke_session(c, &tok));
    }
    let mut resp = Json(json!({ "ok": true })).into_response();
    resp.headers_mut()
        .insert(header::SET_COOKIE, clear_session_cookie());
    resp
}

// --- Bootstrap, SSE, Audit, NAS Overview ---

pub async fn bootstrap(State(state): State<AppState>) -> Response {
    let data = state.storage.with_core_read(|c| {
        let providers = core_repo::list_providers(c)?;
        let bots = core_repo::list_bots(c)?;
        let rooms = core_repo::list_rooms(c)?;
        let groups = core_repo::list_bot_groups(c)?;
        let threads = core_repo::list_threads(c)?;
        let assignments = core_repo::list_recent_assignments(c, 80)?;
        let routines = core_repo::list_routines(c)?;
        let routine_runs = core_repo::list_recent_routine_runs(c, 60)?;
        let quick_tags = crate::orchestrator::quick_tags::quick_tags_map(
            core_repo::list_all_bot_quick_tags(c)?,
        );
        let allowed_roots = core_repo::get_allowed_roots(c)?;
        let theme = core_repo::get_setting(c, "theme")?
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_else(|| "midnight".to_string());
        Ok(json!({
            "providers": providers,
            "bots": bots,
            "rooms": rooms,
            "groups": groups,
            "threads": threads,
            "assignments": assignments,
            "routines": routines,
            "routine_runs": routine_runs,
            "quick_tags": quick_tags,
            "server_timezone": crate::orchestrator::routines::detect_server_timezone(),
            "allowed_roots": allowed_roots,
            "theme": theme,
        }))
    });

    match data {
        Ok(mut val) => {
            if let Some(obj) = val.as_object_mut() {
                obj.insert("version".into(), json!(crate::APP_VERSION));
                obj.insert(
                    "pending_requests".into(),
                    serde_json::to_value(state.broker.list_pending()).unwrap_or(json!([])),
                );
                obj.insert(
                    "pressure".into(),
                    serde_json::to_value(state.pressure.current()).unwrap_or(Value::Null),
                );
                obj.insert(
                    "tools".into(),
                    serde_json::to_value(state.tools.all_specs()).unwrap_or(json!([])),
                );
                obj.insert(
                    "update_status".into(),
                    serde_json::to_value(state.updater.status()).unwrap_or(Value::Null),
                );
                if let Ok(tg_view) = state.telegram.status_view() {
                    obj.insert(
                        "telegram_channel".into(),
                        serde_json::to_value(tg_view).unwrap_or(Value::Null),
                    );
                }
                if let Ok(usage_status) = state.usage.get_budget_status() {
                    obj.insert(
                        "usage_status".into(),
                        serde_json::to_value(usage_status).unwrap_or(Value::Null),
                    );
                }
                obj.insert("latest_seq".into(), json!(state.bus.latest_seq()));
            }
            Json(val).into_response()
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct SseQuery {
    pub last_event_id: Option<u64>,
}

pub async fn sse_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SseQuery>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let cursor = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .or(q.last_event_id)
        .unwrap_or(0);

    let rx = state.bus.subscribe();
    let replay = if cursor > 0 {
        Some(state.bus.replay_since(cursor))
    } else {
        None
    };

    let stream = async_stream_events(replay, rx);
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(20))
            .text("keep-alive"),
    )
}

fn async_stream_events(
    replay: Option<ReplayOutcome>,
    rx: tokio::sync::broadcast::Receiver<crate::contracts::RuntimeEvent>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let mut initial_events: Vec<Event> = Vec::new();
    let mut init_max_seq: u64 = 0;
    match replay {
        Some(ReplayOutcome::Events(evs)) => {
            for ev in evs {
                init_max_seq = init_max_seq.max(ev.seq);
                if let Ok(data) = serde_json::to_string(&ev) {
                    initial_events.push(
                        Event::default()
                            .id(ev.seq.to_string())
                            .event(ev.event_type)
                            .data(data),
                    );
                }
            }
        }
        Some(ReplayOutcome::ResyncRequired {
            oldest_seq,
            latest_seq,
        }) => {
            init_max_seq = latest_seq;
            initial_events.push(
                Event::default().event("resync_required").data(
                    json!({
                        "reason": "cursor_expired",
                        "oldest_seq": oldest_seq,
                        "latest_seq": latest_seq,
                    })
                    .to_string(),
                ),
            );
        }
        None => {}
    }

    let init_stream = futures_util::stream::iter(initial_events.into_iter().map(Ok));
    let live_stream = futures_util::stream::unfold((rx, init_max_seq), |(mut rx, last_sent)| async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if ev.seq <= last_sent {
                        continue;
                    }
                    let next_sent = ev.seq;
                    let data = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".into());
                    let sse_ev = Event::default()
                        .id(ev.seq.to_string())
                        .event(ev.event_type)
                        .data(data);
                    return Some((Ok(sse_ev), (rx, next_sent)));
                }
                Err(RecvError::Lagged(skipped)) => {
                    let sse_ev = Event::default().event("resync_required").data(
                        json!({ "reason": "lagged", "skipped": skipped }).to_string(),
                    );
                    return Some((Ok(sse_ev), (rx, last_sent)));
                }
                Err(RecvError::Closed) => return None,
            }
        }
    });

    futures_util::StreamExt::chain(init_stream, live_stream)
}

#[derive(Deserialize)]
pub struct LimitQuery {
    pub limit: Option<usize>,
}

pub async fn list_audit(State(state): State<AppState>, Query(q): Query<LimitQuery>) -> Response {
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    match state.storage.with_core_read(|c| {
        let entries = core_repo::list_audit(c, limit)?;
        let chain_valid = core_repo::verify_audit_chain(c)?;
        Ok(json!({ "entries": entries, "chain_valid": chain_valid }))
    }) {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn list_assignments(State(state): State<AppState>, Query(q): Query<LimitQuery>) -> Response {
    let limit = q.limit.unwrap_or(80).clamp(1, 200);
    match state
        .storage
        .with_core_read(|c| core_repo::list_recent_assignments(c, limit))
    {
        Ok(entries) => Json(json!({ "assignments": entries })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn nas_overview() -> Response {
    match tokio::task::spawn_blocking(|| nas_sys::collect_nas_overview(None)).await {
        Ok(ov) => Json(ov).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

// --- Settings: Providers, Roots, Theme ---

pub async fn upsert_provider(
    State(state): State<AppState>,
    Json(input): Json<UpsertProviderInput>,
) -> Response {
    if input.name.trim().is_empty() || input.base_url.trim().is_empty() || input.default_model.trim().is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "服务商名称、Base URL 与默认模型均不能为空");
    }
    if let Err(e) = validate_outbound_url(&input.base_url) {
        return json_err(StatusCode::FORBIDDEN, e.to_string());
    }

    let id = input
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("prov-{}", &Uuid::now_v7().to_string()[..8]));
    let cred_alias = format!("provider/{id}");

    // Write-only API key storage in ChaCha20-Poly1305 vault.bin
    if let Some(ref key) = input.api_key
        && !key.trim().is_empty()
    {
        if let Err(e) = state.vault.set_secret(&cred_alias, key.trim()) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
    }

    let has_api_key = state.vault.has_secret(&cred_alias);
    let mut models = input.models;
    if !models.iter().any(|m| m == &input.default_model) {
        models.insert(0, input.default_model.clone());
    }

    let rec = ProviderRecord {
        id: id.clone(),
        name: input.name.trim().to_string(),
        kind: input.kind,
        base_url: input.base_url.trim().to_string(),
        default_model: input.default_model.trim().to_string(),
        models,
        cred_alias,
        has_api_key,
        enabled: input.enabled,
        updated_at: Utc::now(),
    };

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::upsert_provider(c, &rec)?;
        core_repo::append_audit(c, "owner", "settings.provider_upsert", &rec.id, "ok", &rec.name)?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    Json(rec).into_response()
}

pub async fn delete_provider(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let _ = state.vault.delete_secret(&format!("provider/{id}"));
    match state.storage.with_core_write(|c| core_repo::delete_provider(c, &id)) {
        Ok(deleted) => Json(json!({ "deleted": deleted })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct FetchProviderModelsInput {
    pub id: Option<String>,
    pub kind: crate::contracts::ProviderKind,
    pub base_url: String,
    pub api_key: Option<String>,
}

pub async fn fetch_provider_models(
    State(state): State<AppState>,
    Json(input): Json<FetchProviderModelsInput>,
) -> Response {
    let base_url = input.base_url.trim().to_string();
    if base_url.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "请先填写 Base URL");
    }
    if let Err(e) = validate_outbound_url(&base_url) {
        return json_err(StatusCode::FORBIDDEN, e.to_string());
    }

    let existing = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|id| {
            state
                .storage
                .with_core_read(|c| core_repo::get_provider(c, id))
                .ok()
                .flatten()
        });

    let key = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            existing.as_ref().and_then(|p| {
                state
                    .vault
                    .get_secret(&p.cred_alias)
                    .ok()
                    .flatten()
                    .map(|z| z.as_str().to_string())
            })
        });

    let temp_provider = ProviderRecord {
        id: existing
            .as_ref()
            .map(|p| p.id.clone())
            .unwrap_or_else(|| "probe-temp".into()),
        name: existing
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "probe".into()),
        kind: input.kind,
        base_url,
        default_model: existing
            .as_ref()
            .map(|p| p.default_model.clone())
            .unwrap_or_default(),
        models: Vec::new(),
        cred_alias: existing
            .as_ref()
            .map(|p| p.cred_alias.clone())
            .unwrap_or_default(),
        has_api_key: key.is_some(),
        enabled: true,
        updated_at: Utc::now(),
    };

    let result = state.llm.probe(&temp_provider, key.as_deref()).await;
    Json(result).into_response()
}

pub async fn probe_provider(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let provider = match state.storage.with_core_read(|c| core_repo::get_provider(c, &id)) {
        Ok(Some(p)) => p,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "未找到该模型服务商"),
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let key = state
        .vault
        .get_secret(&provider.cred_alias)
        .ok()
        .flatten()
        .map(|z| z.as_str().to_string());
    let mut result = state.llm.probe(&provider, key.as_deref()).await;
    if result.ok && !result.models.is_empty() {
        let mut merged: Vec<String> = Vec::new();
        if !provider.default_model.trim().is_empty() {
            merged.push(provider.default_model.trim().to_string());
        }
        let mut cleaned_models: Vec<String> = Vec::new();
        for raw in &result.models {
            let m = raw.trim();
            if m.is_empty() || m == "-" || m == "null" {
                continue;
            }
            if !cleaned_models.iter().any(|x| x == m) {
                cleaned_models.push(m.to_string());
            }
            if !merged.iter().any(|x| x == m) && merged.len() < 200 {
                merged.push(m.to_string());
            }
        }
        result.models = cleaned_models;
        // Only auto-populate models when provider doesn't yet have a curated multi-model list
        if provider.models.len() <= 1 && merged != provider.models {
            let mut updated = provider.clone();
            updated.models = merged;
            updated.updated_at = Utc::now();
            let _ = state
                .storage
                .with_core_write(|c| core_repo::upsert_provider(c, &updated));
        }
    }
    Json(result).into_response()
}

pub async fn get_roots(State(state): State<AppState>) -> Response {
    match state.storage.with_core_read(core_repo::get_allowed_roots) {
        Ok(roots) => Json(json!({ "roots": roots })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct PutRootsInput {
    pub roots: Vec<String>,
}

pub async fn put_roots(
    State(state): State<AppState>,
    Json(body): Json<PutRootsInput>,
) -> Response {
    let mut validated: Vec<String> = Vec::new();
    for raw in &body.roots {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        match validate_whitelist_root(&PathBuf::from(trimmed), &state.cfg.data_dir) {
            Ok(norm) => {
                let s = norm.display().to_string();
                if !validated.contains(&s) {
                    validated.push(s);
                }
            }
            Err(e) => return json_err(StatusCode::FORBIDDEN, e.to_string()),
        }
    }

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_allowed_roots(c, &validated)?;
        // Cascade revocation: prune any removed root from every bot's allowed_roots
        let all_bots = core_repo::list_bots(c)?;
        for mut bot in all_bots {
            let orig_len = bot.allowed_roots.len();
            bot.allowed_roots.retain(|r| validated.contains(r));
            if bot.allowed_roots.len() != orig_len {
                bot.updated_at = Utc::now();
                core_repo::upsert_bot(c, &bot)?;
            }
        }
        core_repo::append_audit(
            c,
            "owner",
            "settings.roots_update",
            "allowed_roots",
            "ok",
            &format!("count={}", validated.len()),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    Json(json!({ "roots": validated })).into_response()
}

#[derive(Deserialize)]
pub struct PutThemeInput {
    pub theme: String,
}

pub async fn put_theme(
    State(state): State<AppState>,
    Json(body): Json<PutThemeInput>,
) -> Response {
    let theme = match body.theme.as_str() {
        "daylight" => "daylight",
        _ => "midnight",
    };
    if let Err(e) = state
        .storage
        .with_core_write(|c| core_repo::set_setting(c, "theme", &json!(theme)))
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    Json(json!({ "theme": theme })).into_response()
}

// --- Bots ---

pub async fn list_bots(State(state): State<AppState>) -> Response {
    match state.storage.with_core_read(core_repo::list_bots) {
        Ok(bots) => Json(bots).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct CreateBotInput {
    pub name: String,
    pub emoji: Option<String>,
    pub color: Option<String>,
    pub role_summary: Option<String>,
    pub group_name: Option<String>,
    pub soul_md: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub approval_mode: Option<ApprovalMode>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub allowed_roots: Vec<String>,
    #[serde(default)]
    pub memory_grants: Vec<MemoryGrant>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub join_room_ids: Vec<String>,
    #[serde(default)]
    pub onboarding: bool,
}

pub async fn create_bot(
    State(state): State<AppState>,
    Json(input): Json<CreateBotInput>,
) -> Response {
    let valid_tools: Vec<String> = state
        .tools
        .all_specs()
        .into_iter()
        .map(|s| s.name)
        .collect();

    match bot_ops::create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: input.name,
            emoji: input.emoji,
            color: input.color,
            role_summary: input.role_summary,
            group_name: input.group_name,
            soul_md: input.soul_md,
            provider_id: input.provider_id,
            model: input.model,
            approval_mode: input.approval_mode,
            allowed_tools: input.allowed_tools,
            allowed_roots: input.allowed_roots,
            memory_grants: input.memory_grants,
            pinned: input.pinned,
            join_room_ids: input.join_room_ids,
            onboarding: input.onboarding,
        },
    ) {
        Ok(outcome) => (
            StatusCode::CREATED,
            Json(json!({
                "bot": outcome.bot,
                "main_thread": outcome.main_thread,
                "joined_rooms": outcome.joined_rooms,
                "undo_id": outcome.undo_id,
            })),
        )
            .into_response(),
        Err(BotCreateError::BadRequest(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(BotCreateError::Forbidden(msg)) => json_err(StatusCode::FORBIDDEN, msg),
        Err(BotCreateError::Internal(msg)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

#[derive(Deserialize)]
pub struct PatchBotInput {
    pub name: Option<String>,
    pub emoji: Option<String>,
    pub color: Option<String>,
    pub role_summary: Option<String>,
    /// Empty string clears group assignment; non-empty assigns to that group (creating it if needed).
    pub group_name: Option<String>,
    pub provider_id: Option<Option<String>>,
    pub model: Option<Option<String>>,
    pub thinking_level: Option<Option<String>>,
    pub approval_mode: Option<ApprovalMode>,
    pub allowed_tools: Option<Vec<String>>,
    pub allowed_roots: Option<Vec<String>>,
    pub memory_grants: Option<Vec<MemoryGrant>>,
    pub memory_enabled: Option<bool>,
    pub auto_upkeep_enabled: Option<bool>,
    pub room_capture_enabled: Option<bool>,
    pub pinned: Option<bool>,
    pub hidden: Option<bool>,
}

pub async fn patch_bot(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
    Json(patch): Json<PatchBotInput>,
) -> Response {
    let mut bot = match state.storage.with_core_read(|c| core_repo::get_bot(c, &bot_id)) {
        Ok(Some(b)) => b,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "未找到该角色"),
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let before_json = serde_json::to_value(&bot).unwrap_or(Value::Null);

    if let Some(ref roots) = patch.allowed_roots {
        let global_roots = state
            .storage
            .with_core_read(core_repo::get_allowed_roots)
            .unwrap_or_default();
        for r in roots {
            if !global_roots.contains(r) {
                return json_err(
                    StatusCode::FORBIDDEN,
                    format!("目录 `{r}` 未在全局白名单共享目录中授权"),
                );
            }
        }
        bot.allowed_roots = roots.clone();
    }

    if let Some(v) = patch.name {
        bot.name = v;
    }
    if let Some(v) = patch.emoji {
        bot.emoji = v;
    }
    if let Some(v) = patch.color {
        bot.color = v;
    }
    if let Some(v) = patch.role_summary {
        bot.role_summary = v;
    }
    if let Some(v) = patch.group_name {
        let trimmed = v.trim();
        bot.group_name = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
    }
    if let Some(v) = patch.provider_id {
        bot.provider_id = v;
    }
    if let Some(v) = patch.thinking_level {
        bot.thinking_level = normalize_thinking_level(v);
    }
    if let Some(v) = patch.model {
        bot.model = v;
    }
    if let Some(v) = patch.approval_mode {
        bot.approval_mode = v;
    }
    if let Some(v) = patch.allowed_tools {
        bot.allowed_tools = v;
    }
    if let Some(v) = patch.memory_grants {
        bot.memory_grants = v;
    }
    if let Some(v) = patch.memory_enabled {
        bot.memory_enabled = v;
    }
    if let Some(v) = patch.auto_upkeep_enabled {
        bot.auto_upkeep_enabled = v;
        if !v {
            // Room capture depends on auto_upkeep_enabled; turning off upkeep clears room capture too
            bot.room_capture_enabled = false;
        }
    }
    if let Some(v) = patch.room_capture_enabled {
        bot.room_capture_enabled = v && bot.auto_upkeep_enabled;
    }
    if let Some(v) = patch.pinned {
        bot.pinned = v;
    }
    if let Some(v) = patch.hidden {
        if v && !bot.hidden {
            if bot.id == "xiaozhi" {
                return json_err(StatusCode::BAD_REQUEST, "默认总协调角色不可归档隐藏");
            }
            let visible_count = state
                .storage
                .with_core_read(core_repo::list_bots)
                .map(|list| list.into_iter().filter(|b| !b.hidden).count())
                .unwrap_or(2);
            if visible_count <= 1 {
                return json_err(StatusCode::BAD_REQUEST, "至少需要保留 1 个可见角色");
            }
        }
        bot.hidden = v;
    }
    bot.updated_at = Utc::now();

    if let Err(e) = state.storage.with_core_write(|c| {
        if let Some(ref g) = bot.group_name {
            core_repo::ensure_bot_group_exists(c, g)?;
        }
        core_repo::upsert_bot(c, &bot)?;
        core_repo::append_audit(c, "owner", "bot.patch", &bot.id, "ok", &bot.name)?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    let _ = state.undo.record(
        None,
        &bot.id,
        &format!("修改角色配置：{}", bot.name),
        UndoAction::BotPatch {
            bot_id: bot.id.clone(),
            before_json,
        },
    );

    state.bus.emit(
        "bot.updated",
        None,
        Some(bot.id.clone()),
        serde_json::to_value(&bot).unwrap_or(Value::Null),
    );

    Json(bot).into_response()
}

pub async fn delete_bot(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
) -> Response {
    match state.storage.with_core_write(|c| {
        let deleted = core_repo::delete_bot(c, &bot_id)?;
        if deleted {
            core_repo::append_audit(c, "owner", "bot.delete", &bot_id, "ok", &bot_id)?;
        }
        Ok(deleted)
    }) {
        Ok(deleted) => {
            if deleted {
                state.memory.cleanup_bot_files(&bot_id);
                let _ = state.routines.reload_cache();
                state.bus.emit(
                    "bot.deleted",
                    None,
                    Some(bot_id.clone()),
                    json!({ "bot_id": bot_id }),
                );
            }
            Json(json!({ "deleted": deleted })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn duplicate_bot(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
) -> Response {
    let valid_tools: Vec<String> = state
        .tools
        .all_specs()
        .into_iter()
        .map(|s| s.name)
        .collect();
    match bot_ops::duplicate_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        &bot_id,
    ) {
        Ok(outcome) => (
            StatusCode::CREATED,
            Json(json!({
                "bot": outcome.bot,
                "main_thread": outcome.main_thread,
                "undo_id": outcome.undo_id,
            })),
        )
            .into_response(),
        Err(BotCreateError::BadRequest(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(BotCreateError::Forbidden(msg)) => json_err(StatusCode::FORBIDDEN, msg),
        Err(BotCreateError::Internal(msg)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

pub async fn refresh_bot_quick_tags(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
) -> Response {
    let allow_llm = !state.pressure.is_low_memory();
    match state.quick_tags.refresh_bot_now(&bot_id, allow_llm).await {
        Ok(rec) => Json(json!({
            "bot_id": rec.bot_id,
            "tags": rec.tags,
            "updated_at": rec.updated_at,
        }))
        .into_response(),
        Err(e) => {
            let msg = e.to_string();
            let status = if msg.contains("未找到") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            json_err(status, msg)
        }
    }
}

// --- Custom Groups (OpenMausBot-style folders) ---

pub async fn list_groups(State(state): State<AppState>) -> Response {
    match state.storage.with_core_read(core_repo::list_bot_groups) {
        Ok(groups) => Json(groups).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct CreateGroupInput {
    pub name: String,
    pub color: Option<String>,
}

pub async fn create_group(
    State(state): State<AppState>,
    Json(input): Json<CreateGroupInput>,
) -> Response {
    match state
        .storage
        .with_core_write(|c| core_repo::create_bot_group(c, &input.name, input.color))
    {
        Ok(groups) => {
            state
                .bus
                .emit("groups.updated", None, None, json!({ "groups": groups }));
            (StatusCode::CREATED, Json(json!({ "groups": groups }))).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct UpdateGroupInput {
    pub name: Option<String>,
    pub color: Option<Option<String>>,
}

pub async fn update_group(
    State(state): State<AppState>,
    AxumPath(group_name): AxumPath<String>,
    Json(input): Json<UpdateGroupInput>,
) -> Response {
    match state.storage.with_core_write(|c| {
        core_repo::update_bot_group(c, &group_name, input.name, input.color)
    }) {
        Ok(groups) => {
            state
                .bus
                .emit("groups.updated", None, None, json!({ "groups": groups }));
            Json(json!({ "groups": groups })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn delete_group(
    State(state): State<AppState>,
    AxumPath(group_name): AxumPath<String>,
) -> Response {
    match state
        .storage
        .with_core_write(|c| core_repo::delete_bot_group(c, &group_name))
    {
        Ok(groups) => {
            state
                .bus
                .emit("groups.updated", None, None, json!({ "groups": groups }));
            Json(json!({ "groups": groups })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct ReorderGroupsInput {
    pub order: Vec<String>,
}

pub async fn reorder_groups(
    State(state): State<AppState>,
    Json(input): Json<ReorderGroupsInput>,
) -> Response {
    match state
        .storage
        .with_core_write(|c| core_repo::reorder_bot_groups(c, &input.order))
    {
        Ok(groups) => {
            state
                .bus
                .emit("groups.updated", None, None, json!({ "groups": groups }));
            Json(json!({ "groups": groups })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

// --- Rooms ---

pub async fn list_rooms(State(state): State<AppState>) -> Response {
    match state.storage.with_core_read(core_repo::list_rooms) {
        Ok(rooms) => Json(rooms).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct CreateRoomInput {
    pub name: String,
    pub description: Option<String>,
    pub group_name: Option<String>,
    pub lead_bot_id: String,
    pub routing_mode: Option<RoutingMode>,
    pub router_provider_id: Option<String>,
    pub router_model: Option<String>,
    pub member_bot_ids: Vec<String>,
}

pub async fn create_room(
    State(state): State<AppState>,
    Json(input): Json<CreateRoomInput>,
) -> Response {
    if input.name.trim().is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "群聊名称不能为空");
    }
    if input.member_bot_ids.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "群聊室至少需要 1 名成员");
    }
    if !input.member_bot_ids.iter().any(|m| m == &input.lead_bot_id) {
        return json_err(StatusCode::BAD_REQUEST, "主管 Bot 必须在成员列表内");
    }

    let group_name = input
        .group_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let id = format!("room-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let thread_id = format!("thread-{id}");
    let now = Utc::now();
    let room = Room {
        id: id.clone(),
        name: input.name.trim().to_string(),
        description: input.description.unwrap_or_default(),
        group_name: group_name.clone(),
        lead_bot_id: input.lead_bot_id,
        routing_mode: input.routing_mode.unwrap_or(RoutingMode::Lead),
        router_provider_id: input
            .router_provider_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from),
        router_model: input
            .router_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from),
        member_bot_ids: input.member_bot_ids,
        thread_id: thread_id.clone(),
        created_at: now,
        updated_at: now,
    };
    let thread = Thread {
        id: thread_id,
        kind: ThreadKind::Room,
        bot_id: None,
        room_id: Some(id.clone()),
        title: format!("#{}", room.name),
        is_main: true,
        pinned: false,
        archived: false,
        provider_override: None,
        model_override: None,
        thinking_override: None,
        approval_override: None,
        context_reset_at: None,
        created_at: now,
        updated_at: now,
    };

    if let Err(e) = state.storage.with_core_write(|c| {
        if let Some(ref g) = group_name {
            core_repo::ensure_bot_group_exists(c, g)?;
        }
        core_repo::upsert_thread(c, &thread)?;
        core_repo::upsert_room(c, &room)?;
        Ok(())
    }) {
        return json_err(StatusCode::BAD_REQUEST, e.to_string());
    }

    (StatusCode::CREATED, Json(json!({ "room": room, "thread": thread }))).into_response()
}

#[derive(Deserialize)]
pub struct PatchRoomInput {
    pub name: Option<String>,
    pub description: Option<String>,
    pub group_name: Option<String>,
    pub lead_bot_id: Option<String>,
    pub routing_mode: Option<RoutingMode>,
    pub router_provider_id: Option<Option<String>>,
    pub router_model: Option<Option<String>>,
    pub member_bot_ids: Option<Vec<String>>,
}

pub async fn patch_room(
    State(state): State<AppState>,
    AxumPath(room_id): AxumPath<String>,
    Json(patch): Json<PatchRoomInput>,
) -> Response {
    let mut room = match state.storage.with_core_read(|c| core_repo::get_room(c, &room_id)) {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "未找到该群聊室"),
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    if let Some(v) = patch.name {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            return json_err(StatusCode::BAD_REQUEST, "群聊名称不能为空");
        }
        room.name = trimmed.to_string();
    }
    if let Some(v) = patch.description {
        room.description = v.trim().to_string();
    }
    if let Some(v) = patch.group_name {
        let trimmed = v.trim();
        room.group_name = if trimmed.is_empty() || room.id == "family-hub" {
            None
        } else {
            Some(trimmed.to_string())
        };
    }
    if let Some(v) = patch.lead_bot_id {
        room.lead_bot_id = v;
    }
    if let Some(v) = patch.routing_mode {
        room.routing_mode = v;
    }
    if let Some(v) = patch.router_provider_id {
        room.router_provider_id = v
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if let Some(v) = patch.router_model {
        room.router_model = v
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if let Some(v) = patch.member_bot_ids {
        room.member_bot_ids = v;
    }
    if !room.member_bot_ids.iter().any(|m| m == &room.lead_bot_id) {
        room.member_bot_ids.push(room.lead_bot_id.clone());
    }
    room.updated_at = Utc::now();

    if let Err(e) = state.storage.with_core_write(|c| {
        if let Some(ref g) = room.group_name {
            core_repo::ensure_bot_group_exists(c, g)?;
        }
        core_repo::upsert_room(c, &room)
    }) {
        return json_err(StatusCode::BAD_REQUEST, e.to_string());
    }
    Json(room).into_response()
}

pub async fn delete_room(
    State(state): State<AppState>,
    AxumPath(room_id): AxumPath<String>,
) -> Response {
    match state.storage.with_core_write(|c| core_repo::delete_room(c, &room_id)) {
        Ok(deleted) => Json(json!({ "deleted": deleted })).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

// --- Threads & Turns ---

#[derive(Deserialize)]
pub struct CreateThreadInput {
    pub title: Option<String>,
}

#[derive(Deserialize)]
pub struct ListBotThreadsQuery {
    pub page: Option<usize>,
    pub page_size: Option<usize>,
    pub q: Option<String>,
    pub include_archived: Option<bool>,
}

pub async fn list_bot_threads(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
    Query(q): Query<ListBotThreadsQuery>,
) -> Response {
    let exists = match state.storage.with_core_read(|c| core_repo::get_bot(c, &bot_id)) {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    if !exists {
        return json_err(StatusCode::NOT_FOUND, "未找到该机器人");
    }

    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(10).clamp(1, 100);
    let include_archived = q.include_archived.unwrap_or(false);

    match state.storage.with_core_read(|c| {
        core_repo::list_bot_threads_page(
            c,
            &bot_id,
            q.q.as_deref(),
            include_archived,
            page,
            page_size,
        )
    }) {
        Ok(res) => Json(json!({
            "threads": res.threads,
            "total": res.total,
            "page": res.page,
            "page_size": res.page_size,
            "total_pages": res.total_pages,
            "has_more": res.has_more,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn create_bot_thread(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
    Json(body): Json<CreateThreadInput>,
) -> Response {
    let bot = match state.storage.with_core_read(|c| core_repo::get_bot(c, &bot_id)) {
        Ok(Some(b)) => b,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "未找到该角色"),
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let now = Utc::now();
    let thread = Thread {
        id: format!("thread-{}", Uuid::now_v7()),
        kind: ThreadKind::Direct,
        bot_id: Some(bot.id),
        room_id: None,
        title: body
            .title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("与{}的新对话", bot.name)),
        is_main: false,
        pinned: false,
        archived: false,
        provider_override: None,
        model_override: None,
        thinking_override: None,
        approval_override: None,
        context_reset_at: None,
        created_at: now,
        updated_at: now,
    };

    if let Err(e) = state.storage.with_core_write(|c| core_repo::upsert_thread(c, &thread)) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    (StatusCode::CREATED, Json(thread)).into_response()
}

fn normalize_thinking_level(raw: Option<String>) -> Option<String> {
    let val = raw?;
    match val.trim().to_ascii_lowercase().as_str() {
        "off" | "low" | "medium" | "high" | "xhigh" => Some(val.trim().to_ascii_lowercase()),
        _ => None,
    }
}

#[derive(Deserialize)]
pub struct PatchThreadInput {
    pub title: Option<String>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
    pub provider_override: Option<Option<String>>,
    pub model_override: Option<Option<String>>,
    pub thinking_override: Option<Option<String>>,
    pub approval_override: Option<Option<ApprovalMode>>,
}

pub async fn patch_thread(
    State(state): State<AppState>,
    AxumPath(thread_id): AxumPath<String>,
    Json(patch): Json<PatchThreadInput>,
) -> Response {
    let mut thread = match state
        .storage
        .with_core_read(|c| core_repo::get_thread(c, &thread_id))
    {
        Ok(Some(t)) => t,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "未找到该会话线程"),
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    if let Some(v) = patch.title {
        thread.title = v;
    }
    if let Some(v) = patch.pinned {
        thread.pinned = v;
    }
    if let Some(v) = patch.archived {
        thread.archived = v;
    }
    if let Some(v) = patch.provider_override {
        thread.provider_override = v;
    }
    if let Some(v) = patch.model_override {
        thread.model_override = v;
    }
    if let Some(v) = patch.thinking_override {
        thread.thinking_override = normalize_thinking_level(v);
    }
    if let Some(v) = patch.approval_override {
        thread.approval_override = v;
    }
    thread.updated_at = Utc::now();

    if let Err(e) = state.storage.with_core_write(|c| core_repo::upsert_thread(c, &thread)) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    Json(thread).into_response()
}

pub async fn delete_thread(
    State(state): State<AppState>,
    AxumPath(thread_id): AxumPath<String>,
) -> Response {
    let existing = state
        .storage
        .with_core_read(|c| core_repo::get_thread(c, &thread_id))
        .ok()
        .flatten();
    match state
        .storage
        .with_core_write(|c| core_repo::delete_thread(c, &thread_id))
    {
        Ok(deleted) => {
            if deleted {
                state.broker.clear_session_grants(&thread_id);
                let _ = state
                    .storage
                    .with_messages_write(|c| messages_repo::delete_thread_messages(c, &thread_id));
                if let Some(ref th) = existing
                    && let Some(ref bid) = th.bot_id
                {
                    state.memory.cleanup_thread_note(bid, &thread_id);
                }
            }
            Json(json!({ "deleted": deleted })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct ListMessagesQuery {
    pub limit: Option<usize>,
    pub before: Option<String>,
    pub visible_only: Option<bool>,
}

pub async fn list_messages(
    State(state): State<AppState>,
    AxumPath(thread_id): AxumPath<String>,
    Query(q): Query<ListMessagesQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(20).clamp(1, 500);
    let visible_only = q.visible_only.unwrap_or(false);
    let before = q.before.clone();
    let st = state.clone();

    let result = tokio::task::spawn_blocking(move || {
        let context = if before.is_none() {
            st.storage
                .with_core_read(|c| core_repo::get_thread(c, &thread_id))
                .ok()
                .flatten()
                .map(|t| st.runtime.compute_thread_context_stats(&t))
        } else {
            None
        };
        let page = st.storage.with_messages_read(|c| {
            messages_repo::list_messages_page(c, &thread_id, before.as_deref(), limit, visible_only)
        })?;
        Ok::<_, anyhow::Error>((page, context))
    })
    .await;

    match result {
        Ok(Ok((page, context))) => Json(json!({
            "messages": page.messages,
            "context": context,
            "has_more": page.has_more,
            "next_cursor": page.next_cursor,
            "total_count": page.total_count,
            "remaining_count": page.remaining_count,
        }))
        .into_response(),
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn get_thread_context(
    State(state): State<AppState>,
    AxumPath(thread_id): AxumPath<String>,
) -> Response {
    let Ok(Some(thread)) = state
        .storage
        .with_core_read(|c| core_repo::get_thread(c, &thread_id))
    else {
        return json_err(StatusCode::NOT_FOUND, format!("未找到会话线程: {thread_id}"));
    };
    Json(state.runtime.compute_thread_context_stats(&thread)).into_response()
}

pub async fn reset_thread_context(
    State(state): State<AppState>,
    AxumPath(thread_id): AxumPath<String>,
) -> Response {
    match state.runtime.reset_thread_context(&thread_id) {
        Ok((thread, message, context)) => Json(json!({
            "thread": thread,
            "message": message,
            "context": context,
        }))
        .into_response(),
        Err(e) => {
            let msg = e.to_string();
            let status = if msg.contains("未找到") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::CONFLICT
            };
            json_err(status, msg)
        }
    }
}

pub async fn restore_thread_context(
    State(state): State<AppState>,
    AxumPath(thread_id): AxumPath<String>,
) -> Response {
    match state.runtime.restore_thread_context(&thread_id) {
        Ok((thread, context)) => Json(json!({
            "thread": thread,
            "context": context,
        }))
        .into_response(),
        Err(e) => {
            let msg = e.to_string();
            let status = if msg.contains("未找到") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::CONFLICT
            };
            json_err(status, msg)
        }
    }
}

#[derive(Deserialize)]
pub struct GlobalSearchQuery {
    pub q: Option<String>,
    pub limit: Option<usize>,
}

pub async fn global_search(
    State(state): State<AppState>,
    Query(params): Query<GlobalSearchQuery>,
) -> Response {
    let query = params.q.unwrap_or_default();
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Json(crate::contracts::GlobalSearchResult {
            query: String::new(),
            messages: Vec::new(),
        })
        .into_response();
    }
    let limit = params.limit.unwrap_or(20).clamp(1, 50);

    let hits = match state
        .storage
        .with_messages_read(|c| messages_repo::search_messages_global(c, trimmed, limit))
    {
        Ok(h) => h,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let (threads, bots) = match state.storage.with_core_read(|c| {
        Ok((core_repo::list_threads(c)?, core_repo::list_bots(c)?))
    }) {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let thread_map: std::collections::HashMap<String, crate::contracts::Thread> =
        threads.into_iter().map(|t| (t.id.clone(), t)).collect();
    let bot_map: std::collections::HashMap<String, crate::contracts::BotProfile> =
        bots.into_iter().map(|b| (b.id.clone(), b)).collect();

    let messages = hits
        .into_iter()
        .map(|h| {
            let t = thread_map.get(&h.thread_id);
            let effective_bot_id = h
                .bot_id
                .clone()
                .or_else(|| t.and_then(|tr| tr.bot_id.clone()));
            let b = effective_bot_id.as_deref().and_then(|id| bot_map.get(id));
            let thread_title = t
                .map(|tr| tr.title.clone())
                .unwrap_or_else(|| h.thread_id.clone());
            crate::contracts::SearchMessageHit {
                thread_id: h.thread_id,
                thread_title,
                msg_id: h.msg_id,
                role: h.role,
                bot_id: effective_bot_id,
                bot_name: b.map(|x| x.name.clone()),
                bot_emoji: b.map(|x| x.emoji.clone()),
                snippet: make_search_snippet(&h.content, trimmed, 110),
                created_at: h.created_at,
            }
        })
        .collect();

    Json(crate::contracts::GlobalSearchResult {
        query: trimmed.to_string(),
        messages,
    })
    .into_response()
}

fn make_search_snippet(content: &str, query: &str, max_chars: usize) -> String {
    let flat: String = content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let chars: Vec<char> = flat.chars().collect();
    if chars.len() <= max_chars {
        return flat;
    }
    let lower_flat = flat.to_lowercase();
    let lower_q = query.to_lowercase();
    let char_pos = lower_flat
        .find(&lower_q)
        .map(|byte_idx| flat[..byte_idx].chars().count())
        .unwrap_or(0);
    let start = char_pos.saturating_sub(max_chars / 3);
    let end = (start + max_chars).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

#[derive(Deserialize)]
pub struct SubmitTurnInput {
    #[serde(default)]
    pub content: String,
    #[serde(alias = "sendId")]
    pub send_id: Option<String>,
    #[serde(default)]
    pub attachments: Vec<crate::contracts::ImageAttachment>,
}

pub async fn submit_turn(
    State(state): State<AppState>,
    AxumPath(thread_id): AxumPath<String>,
    Json(body): Json<SubmitTurnInput>,
) -> Response {
    match state
        .runtime
        .submit_turn(
            &thread_id,
            &body.content,
            body.send_id.as_deref(),
            body.attachments,
        )
        .await
    {
        Ok(val) => Json(val).into_response(),
        Err(SubmitError::LowMemory(msg)) => json_err(StatusCode::SERVICE_UNAVAILABLE, msg),
        Err(SubmitError::NotFound(msg)) => json_err(StatusCode::NOT_FOUND, msg),
        Err(SubmitError::BadRequest(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(SubmitError::Internal(msg)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

#[derive(Default, Deserialize)]
pub struct UploadImageQuery {
    pub filename: Option<String>,
}

#[derive(Default, Deserialize)]
pub struct DownloadAttachmentQuery {
    pub download: Option<String>,
    pub name: Option<String>,
}

fn sanitize_upload_filename(raw: &str, fallback_ext: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let trimmed = base.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        format!("file.{fallback_ext}")
    } else {
        trimmed.chars().take(180).collect()
    }
}

fn extract_safe_ext(filename: Option<&str>) -> Option<String> {
    let name = filename?.rsplit(['/', '\\']).next()?;
    let dot = name.rfind('.')?;
    if dot == 0 || dot + 1 >= name.len() {
        return None;
    }
    let ext = &name[dot + 1..];
    if ext.len() <= 10 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        Some(ext.to_ascii_lowercase())
    } else {
        None
    }
}

fn detect_file_mime_and_ext(
    bytes: &[u8],
    filename_hint: Option<&str>,
    content_type_hint: Option<&str>,
) -> (String, String) {
    if let Some((img_mime, img_ext)) = detect_image_mime_and_ext(bytes, None) {
        return (img_mime.to_string(), img_ext.to_string());
    }

    let safe_ext = extract_safe_ext(filename_hint);
    let mime_from_ext = safe_ext.as_deref().map(|ext| match ext {
        "pdf" => "application/pdf".to_string(),
        "xls" => "application/vnd.ms-excel".to_string(),
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string(),
        "doc" => "application/msword".to_string(),
        "docx" => {
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document".to_string()
        }
        "ppt" => "application/vnd.ms-powerpoint".to_string(),
        "pptx" => {
            "application/vnd.openxmlformats-officedocument.presentationml.presentation".to_string()
        }
        "zip" => "application/zip".to_string(),
        "gz" | "tgz" => "application/gzip".to_string(),
        "tar" => "application/x-tar".to_string(),
        "7z" => "application/x-7z-compressed".to_string(),
        "rar" => "application/vnd.rar".to_string(),
        "html" | "htm" => "text/html".to_string(),
        "csv" => "text/csv".to_string(),
        "md" | "markdown" => "text/markdown".to_string(),
        "json" => "application/json".to_string(),
        "yaml" | "yml" => "application/yaml".to_string(),
        "toml" => "application/toml".to_string(),
        "xml" => "application/xml".to_string(),
        "txt" | "log" | "ini" | "conf" | "env" => "text/plain".to_string(),
        "svg" => "image/svg+xml".to_string(),
        _ => mime_guess::from_ext(ext)
            .first_raw()
            .unwrap_or("application/octet-stream")
            .to_string(),
    });

    let ct_clean = content_type_hint
        .map(|s| s.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "application/octet-stream");

    let mime = mime_from_ext
        .or(ct_clean)
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let ext = safe_ext.unwrap_or_else(|| {
        mime_guess::get_mime_extensions_str(&mime)
            .and_then(|exts| exts.first().copied())
            .filter(|e| e.len() <= 10 && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("bin")
            .to_ascii_lowercase()
    });
    (mime, ext)
}

fn detect_image_mime_and_ext(bytes: &[u8], content_type_hint: Option<&str>) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Some(("image/png", "png"));
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some(("image/gif", "gif"));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    if let Some(ct) = content_type_hint {
        let lower = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        match lower.as_str() {
            "image/png" => return Some(("image/png", "png")),
            "image/jpeg" | "image/jpg" => return Some(("image/jpeg", "jpg")),
            "image/webp" => return Some(("image/webp", "webp")),
            "image/gif" => return Some(("image/gif", "gif")),
            _ => {}
        }
    }
    None
}

pub async fn upload_image(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UploadImageQuery>,
    body: axum::body::Bytes,
) -> Response {
    const MAX_IMAGE_BYTES: usize = 15 * 1024 * 1024;
    if body.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "上传的图片为空");
    }
    if body.len() > MAX_IMAGE_BYTES {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "单张图片不能超过 15 MB");
    }

    let ct_hint = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let Some((mime_type, ext)) = detect_image_mime_and_ext(&body, ct_hint) else {
        return json_err(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "仅支持 PNG、JPEG、WebP 或 GIF 图片格式",
        );
    };

    let filename = q
        .filename
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            headers
                .get("x-file-name")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| format!("image.{ext}"));

    let id = format!("{}.{ext}", Uuid::now_v7().simple());
    let uploads_dir = state.cfg.uploads_dir();
    let dst = uploads_dir.join(&id);
    let data = body.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        std::fs::create_dir_all(&uploads_dir)?;
        std::fs::write(&dst, &data)?;
        set_upload_file_mode_0600(&dst);
        Ok(())
    })
    .await
    .map_err(std::io::Error::other)
    .and_then(|r| r)
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    let att = crate::contracts::ImageAttachment {
        id: id.clone(),
        filename,
        mime_type: mime_type.to_string(),
        size: body.len() as u64,
        url: format!("/api/uploads/{id}"),
    };
    (StatusCode::CREATED, Json(att)).into_response()
}

pub async fn upload_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UploadImageQuery>,
    body: axum::body::Bytes,
) -> Response {
    const MAX_FILE_BYTES: usize = 25 * 1024 * 1024;
    if body.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "上传的文件为空");
    }
    if body.len() > MAX_FILE_BYTES {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "单个附件不能超过 25 MB");
    }

    let raw_filename = q
        .filename
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            headers
                .get("x-file-name")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });
    let ct_hint = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let (mime_type, ext) = detect_file_mime_and_ext(&body, raw_filename.as_deref(), ct_hint);

    let filename = raw_filename
        .as_deref()
        .map(|s| sanitize_upload_filename(s, &ext))
        .unwrap_or_else(|| format!("file.{ext}"));

    let id = format!("{}.{ext}", Uuid::now_v7().simple());
    let uploads_dir = state.cfg.uploads_dir();
    let dst = uploads_dir.join(&id);
    let data = body.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        std::fs::create_dir_all(&uploads_dir)?;
        std::fs::write(&dst, &data)?;
        set_upload_file_mode_0600(&dst);
        Ok(())
    })
    .await
    .map_err(std::io::Error::other)
    .and_then(|r| r)
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    let att = crate::contracts::ImageAttachment {
        id: id.clone(),
        filename,
        mime_type,
        size: body.len() as u64,
        url: format!("/api/uploads/{id}"),
    };
    (StatusCode::CREATED, Json(att)).into_response()
}

fn set_upload_file_mode_0600(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// RFC 5987 percent-encoding for `filename*=UTF-8''...` (encodes space as `%20`, never `+`).
fn encode_rfc5987_value(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for &b in input.as_bytes() {
        let is_attr_char = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            );
        if is_attr_char {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub async fn get_uploaded_image(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<DownloadAttachmentQuery>,
) -> Response {
    if id.is_empty()
        || id.contains("..")
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return json_err(StatusCode::BAD_REQUEST, "无效的附件 ID");
    }
    let path = state.cfg.uploads_dir().join(&id);
    let Ok(file) = tokio::fs::File::open(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "未找到该附件");
    };
    let file_len = file.metadata().await.ok().map(|m| m.len());
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" | "csv" | "json" | "yaml" | "yml" | "toml" => {
            "text/plain; charset=utf-8"
        }
        _ => mime_guess::from_ext(&ext)
            .first_raw()
            .unwrap_or("application/octet-stream"),
    };

    // Strict allowlist for inline rendering (blocks SVG/SVGZ/HTML/XHTML/XHT/MHTML/JS same-origin XSS)
    let inline_allowed = matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "pdf" | "txt" | "log" | "md" | "csv" | "json" | "yaml" | "yml" | "toml"
    );
    let force_attachment = !inline_allowed
        || matches!(q.download.as_deref(), Some("1" | "true" | "yes"));

    let mut resp_headers = HeaderMap::new();
    if let Ok(v) = header::HeaderValue::from_str(mime) {
        resp_headers.insert(header::CONTENT_TYPE, v);
    }
    if let Some(len) = file_len
        && let Ok(v) = header::HeaderValue::from_str(&len.to_string())
    {
        resp_headers.insert(header::CONTENT_LENGTH, v);
    }
    resp_headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    resp_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    if force_attachment {
        let dl_name = q
            .name
            .as_deref()
            .map(|n| sanitize_upload_filename(n, &ext))
            .unwrap_or_else(|| id.clone());
        let ascii_fallback: String = dl_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let encoded_utf8 = encode_rfc5987_value(&dl_name);
        let cd = format!(
            "attachment; filename=\"{}\"; filename*=UTF-8''{}",
            ascii_fallback.replace('"', "_"),
            encoded_utf8
        );
        if let Ok(v) = header::HeaderValue::from_str(&cd) {
            resp_headers.insert(header::CONTENT_DISPOSITION, v);
        }
    }

    let stream = tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024);
    let body = axum::body::Body::from_stream(stream);
    (StatusCode::OK, resp_headers, body).into_response()
}

pub async fn interrupt_turn(
    State(state): State<AppState>,
    AxumPath(thread_id): AxumPath<String>,
) -> Response {
    let interrupted = state.runtime.interrupt_thread(&thread_id);
    Json(json!({ "interrupted": interrupted })).into_response()
}

// --- Memory & Journal ---

#[derive(Deserialize)]
pub struct MemoryFileQuery {
    pub path: Option<String>,
}

fn ensure_bot_exists_for_memory(state: &AppState, bot_id: &str) -> std::result::Result<(), Response> {
    if !crate::config::is_valid_bot_id(bot_id) {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!("非法的角色 ID `{bot_id}`"),
        ));
    }
    match state.storage.with_core_read(|c| core_repo::get_bot(c, bot_id)) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(json_err(
            StatusCode::NOT_FOUND,
            format!("未找到角色 `{bot_id}`"),
        )),
        Err(e) => Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

pub async fn get_bot_memory_file(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
    Query(q): Query<MemoryFileQuery>,
) -> Response {
    if let Err(resp) = ensure_bot_exists_for_memory(&state, &bot_id) {
        return resp;
    }
    let path = q.path.as_deref().unwrap_or("MEMORY.md");
    match state.memory.read_bot_file(&bot_id, path) {
        Ok(view) => Json(view).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct PutMemoryFileInput {
    pub content: String,
    #[serde(alias = "expectedHash")]
    pub expected_hash: Option<String>,
}

pub async fn put_bot_memory_file(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
    Query(q): Query<MemoryFileQuery>,
    Json(body): Json<PutMemoryFileInput>,
) -> Response {
    if let Err(resp) = ensure_bot_exists_for_memory(&state, &bot_id) {
        return resp;
    }
    let path = q.path.as_deref().unwrap_or("MEMORY.md");
    match state
        .memory
        .write_bot_file(&bot_id, path, &body.content, body.expected_hash.as_deref(), "manual_edit")
    {
        Ok(view) => {
            state.bus.emit(
                "memory.updated",
                None,
                Some(bot_id.clone()),
                json!({ "bot_id": bot_id, "path": path, "hash": view.hash }),
            );
            Json(view).into_response()
        }
        Err(MemoryError::Conflict {
            current_hash,
            current_text,
        }) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "记忆文件已被其他操作更新，请对比后决定是否覆盖",
                "currentHash": current_hash,
                "currentText": current_text,
            })),
        )
            .into_response(),
        Err(MemoryError::RevertConflict {
            reason,
            current_hash,
            current_text,
        }) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": reason,
                "currentHash": current_hash,
                "currentText": current_text,
            })),
        )
            .into_response(),
        Err(MemoryError::Rejected(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(MemoryError::Other(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn delete_bot_memory_file(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
    Query(q): Query<MemoryFileQuery>,
) -> Response {
    if let Err(resp) = ensure_bot_exists_for_memory(&state, &bot_id) {
        return resp;
    }
    let Some(path) = q.path.as_deref() else {
        return json_err(StatusCode::BAD_REQUEST, "请指定要删除的记忆文件路径");
    };
    match state.memory.delete_bot_file(&bot_id, path) {
        Ok(()) => {
            state.bus.emit(
                "memory.updated",
                None,
                Some(bot_id.clone()),
                json!({ "bot_id": bot_id, "deleted_path": path }),
            );
            Json(json!({ "deleted": true, "path": path })).into_response()
        }
        Err(MemoryError::Rejected(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(MemoryError::Conflict { .. } | MemoryError::RevertConflict { .. }) => {
            json_err(StatusCode::CONFLICT, "记忆文件并发冲突")
        }
        Err(MemoryError::Other(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn list_bot_memory_topics(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
) -> Response {
    if let Err(resp) = ensure_bot_exists_for_memory(&state, &bot_id) {
        return resp;
    }
    match state.memory.list_bot_topics(&bot_id) {
        Ok(topics) => Json(json!({ "topics": topics })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn tidy_bot_memory(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
) -> Response {
    if let Err(resp) = ensure_bot_exists_for_memory(&state, &bot_id) {
        return resp;
    }
    if state.pressure.is_low_memory() {
        return json_err(StatusCode::SERVICE_UNAVAILABLE, "低压保护期间暂停记忆整理");
    }
    match state.memory.tidy_bot_memory(&bot_id) {
        Ok(report) => {
            state.bus.emit(
                "memory.updated",
                None,
                Some(bot_id.clone()),
                json!({ "bot_id": bot_id, "tidy": report }),
            );
            Json(report).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn get_bot_memory_journal(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
    Query(q): Query<LimitQuery>,
) -> Response {
    if let Err(resp) = ensure_bot_exists_for_memory(&state, &bot_id) {
        return resp;
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    match state.memory.list_journal(&bot_id, limit) {
        Ok(entries) => Json(json!({ "entries": entries })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct RevertJournalInput {
    pub entry_id: String,
}

pub async fn revert_bot_memory_journal(
    State(state): State<AppState>,
    AxumPath(bot_id): AxumPath<String>,
    Json(body): Json<RevertJournalInput>,
) -> Response {
    if let Err(resp) = ensure_bot_exists_for_memory(&state, &bot_id) {
        return resp;
    }
    match state.memory.revert_journal(&bot_id, &body.entry_id) {
        Ok(view) => {
            state.bus.emit(
                "memory.updated",
                None,
                Some(bot_id.clone()),
                json!({ "bot_id": bot_id, "reverted": body.entry_id, "hash": view.hash }),
            );
            Json(view).into_response()
        }
        Err(MemoryError::RevertConflict {
            reason,
            current_hash,
            current_text,
        }) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": reason,
                "currentHash": current_hash,
                "currentText": current_text,
            })),
        )
            .into_response(),
        Err(MemoryError::Conflict {
            current_hash,
            current_text,
        }) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "记忆文件已被并发修改，请刷新后重试",
                "currentHash": current_hash,
                "currentText": current_text,
            })),
        )
            .into_response(),
        Err(MemoryError::Rejected(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(MemoryError::Other(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn get_shared_memory_journal(
    State(state): State<AppState>,
    Query(q): Query<LimitQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    match state.memory.list_journal("shared", limit) {
        Ok(entries) => Json(json!({ "entries": entries })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn revert_shared_memory_journal(
    State(state): State<AppState>,
    Json(body): Json<RevertJournalInput>,
) -> Response {
    match state.memory.revert_journal("shared", &body.entry_id) {
        Ok(view) => {
            state.bus.emit(
                "memory.updated",
                None,
                None,
                json!({ "bot_id": "shared", "reverted": body.entry_id, "path": view.path, "hash": view.hash }),
            );
            Json(view).into_response()
        }
        Err(MemoryError::RevertConflict {
            reason,
            current_hash,
            current_text,
        }) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": reason,
                "currentHash": current_hash,
                "currentText": current_text,
            })),
        )
            .into_response(),
        Err(MemoryError::Conflict {
            current_hash,
            current_text,
        }) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "共享记忆已被并发修改，请刷新后重试",
                "currentHash": current_hash,
                "currentText": current_text,
            })),
        )
            .into_response(),
        Err(MemoryError::Rejected(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(MemoryError::Other(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn get_memory_blocklist(State(state): State<AppState>) -> Response {
    let terms = state.memory.list_blocklist();
    Json(json!({ "terms": terms })).into_response()
}

#[derive(Deserialize)]
pub struct RemoveBlocklistInput {
    pub term: String,
}

pub async fn delete_memory_blocklist_term(
    State(state): State<AppState>,
    Json(body): Json<RemoveBlocklistInput>,
) -> Response {
    match state.memory.remove_from_blocklist(&body.term) {
        Ok(removed) => {
            state.bus.emit(
                "memory.updated",
                None,
                None,
                json!({ "bot_id": "shared", "blocklist_removed": body.term }),
            );
            Json(json!({ "removed": removed, "terms": state.memory.list_blocklist() })).into_response()
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn get_shared_memory(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    match state.memory.read_shared_file(&name) {
        Ok(view) => Json(view).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn put_shared_memory(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Json(body): Json<PutMemoryFileInput>,
) -> Response {
    match state
        .memory
        .write_shared_file(&name, &body.content, body.expected_hash.as_deref())
    {
        Ok(view) => {
            state.bus.emit(
                "memory.updated",
                None,
                None,
                json!({ "bot_id": "shared", "path": name, "hash": view.hash }),
            );
            Json(view).into_response()
        }
        Err(MemoryError::Conflict {
            current_hash,
            current_text,
        }) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "共享记忆已被并发修改",
                "currentHash": current_hash,
                "currentText": current_text,
            })),
        )
            .into_response(),
        Err(MemoryError::RevertConflict {
            reason,
            current_hash,
            current_text,
        }) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": reason,
                "currentHash": current_hash,
                "currentText": current_text,
            })),
        )
            .into_response(),
        Err(MemoryError::Rejected(msg)) => json_err(StatusCode::BAD_REQUEST, msg),
        Err(MemoryError::Other(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

// --- Requests & Undo ---

pub async fn respond_request(
    State(state): State<AppState>,
    AxumPath(req_id): AxumPath<String>,
    Json(input): Json<RequestResponseInput>,
) -> Response {
    match state.broker.respond(&req_id, input) {
        Ok(out) => Json(json!({
            "ok": true,
            "approved": out.approved,
            "decision": out.decision,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::CONFLICT, e.to_string()),
    }
}

pub async fn list_undo(State(state): State<AppState>, Query(q): Query<LimitQuery>) -> Response {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    match state.undo.list(limit) {
        Ok(entries) => Json(json!({ "entries": entries })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn revert_undo(
    State(state): State<AppState>,
    AxumPath(undo_id): AxumPath<String>,
) -> Response {
    match state.undo.revert(&undo_id, "owner") {
        Ok(entry) => Json(entry).into_response(),
        Err(e) => json_err(StatusCode::CONFLICT, e.to_string()),
    }
}

// --- GitHub Auto-Updater ---

pub async fn get_update_status(State(state): State<AppState>) -> Response {
    Json(state.updater.status()).into_response()
}

pub async fn put_update_config(
    State(state): State<AppState>,
    Json(input): Json<UpdateConfigInput>,
) -> Response {
    match state.updater.update_config(input) {
        Ok(status) => Json(status).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn check_update(State(state): State<AppState>) -> Response {
    match state.updater.check_now(true).await {
        Ok(status) => Json(status).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

#[derive(Default, Deserialize)]
pub struct InstallUpdateInput {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub background: bool,
}

pub async fn install_update(
    State(state): State<AppState>,
    body: Option<Json<InstallUpdateInput>>,
) -> Response {
    let input = body.map(|b| b.0).unwrap_or_default();
    let res = if input.background {
        state
            .updater
            .start_install_background(input.force, "owner")
            .await
    } else {
        state.updater.install_now(input.force, "owner").await
    };
    match res {
        Ok(status) => Json(status).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn cancel_update(State(state): State<AppState>) -> Response {
    Json(state.updater.cancel_active("owner")).into_response()
}

#[derive(Default, Deserialize)]
pub struct UploadUpdateQuery {
    pub filename: Option<String>,
    pub sha256: Option<String>,
}

pub async fn upload_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UploadUpdateQuery>,
    body: Body,
) -> Response {
    let filename = q
        .filename
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            headers
                .get("x-file-name")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "QnapAgent_manual.qpkg".to_string());

    let total_hint = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let stream = body.into_data_stream();
    match state
        .updater
        .install_from_upload(&filename, q.sha256.as_deref(), total_hint, stream, "owner")
        .await
    {
        Ok(status) => Json(status).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

// --- App Center: Bot Templates, MCP Servers & Composio ---

fn build_app_center_overview(state: &AppState) -> anyhow::Result<crate::contracts::AppCenterOverview> {
    let bots = state.storage.with_core_read(core_repo::list_bots)?;
    let mcp_servers = state.storage.with_core_read(core_repo::list_mcp_servers)?;
    let media_hub_cfg = state.storage.with_core_read(core_repo::get_media_hub_config)?;
    let transmission_cfg = state
        .storage
        .with_core_read(core_repo::get_transmission_config)?;
    let pt_sites_cfg = state.storage.with_core_read(core_repo::get_pt_sites_config)?;
    let comp_cfg = state.storage.with_core_read(core_repo::get_composio_config)?;
    let stored_apps = state.storage.with_core_read(core_repo::list_composio_apps)?;

    let all_specs = state.tools.all_specs();
    let templates = crate::integrations::templates::curated_bot_templates();
    let builtin_mcp_services =
        crate::integrations::templates::builtin_mcp_services(&all_specs, &bots);
    let composio_apps = crate::integrations::composio::merge_with_catalog(stored_apps);
    let configured = state
        .vault
        .has_secret(crate::integrations::composio::COMPOSIO_API_KEY_ALIAS);
    let media_hub_configured = state
        .vault
        .has_secret(crate::integrations::media_hub::MEDIA_HUB_TOKEN_ALIAS);
    let transmission_has_password = state
        .vault
        .has_secret(crate::integrations::transmission::TRANSMISSION_PASSWORD_ALIAS);
    let transmission_configured = transmission_cfg.configured;
    let sub_has_url = state
        .vault
        .has_secret(crate::integrations::pt_sites::PT_CLASH_SUB_URL_ALIAS);
    let mut pt_subscription = pt_sites_cfg.subscription;
    pt_subscription.configured = sub_has_url && pt_subscription.configured;
    let node_lookup: std::collections::HashMap<String, (String, Option<u64>)> = pt_subscription
        .nodes
        .iter()
        .map(|n| (n.id.clone(), (n.name.clone(), n.latency_ms)))
        .collect();

    let pt_site_views: Vec<crate::contracts::PtSiteView> = pt_sites_cfg
        .sites
        .into_iter()
        .map(|s| {
            let has_cookie = state
                .vault
                .has_secret(&crate::integrations::pt_sites::cookie_vault_alias(&s.id));
            let status = if !has_cookie {
                "unconfigured".into()
            } else {
                s.status
            };
            let (proxy_node_name, proxy_node_latency_ms) = s
                .proxy_node_id
                .as_ref()
                .and_then(|id| node_lookup.get(id))
                .map(|(name, ms)| (Some(name.clone()), *ms))
                .unwrap_or((None, None));
            crate::contracts::PtSiteView {
                id: s.id,
                name: s.name,
                profile: s.profile,
                origin: s.origin,
                expected_account_id: s.expected_account_id,
                user_agent: s.user_agent,
                proxy_url: s.proxy_url,
                proxy_node_id: s.proxy_node_id,
                proxy_node_name,
                proxy_node_latency_ms,
                rules: s.rules,
                enabled: s.enabled,
                allow_export: s.allow_export,
                has_cookie,
                status,
                last_account_id: s.last_account_id,
                last_username: s.last_username,
                last_error: if has_cookie { s.last_error } else { None },
                last_checked_at: s.last_checked_at,
            }
        })
        .collect();
    let pt_connected_count = pt_site_views
        .iter()
        .filter(|s| s.enabled && s.status == "connected")
        .count();
    let pt_sites_view = crate::contracts::PtSitesConfigView {
        configured: !pt_site_views.is_empty(),
        site_count: pt_site_views.len(),
        connected_count: pt_connected_count,
        sites: pt_site_views,
        subscription: pt_subscription,
    };

    Ok(crate::contracts::AppCenterOverview {
        templates,
        builtin_mcp_services,
        mcp_servers,
        media_hub_config: crate::contracts::MediaHubConfigView {
            configured: media_hub_configured,
            base_url: media_hub_cfg.base_url,
            username: media_hub_cfg.username,
            server_name: media_hub_cfg.server_name,
            server_version: media_hub_cfg.server_version,
            status: if media_hub_configured {
                media_hub_cfg.status
            } else {
                "unconfigured".into()
            },
            last_error: if media_hub_configured {
                media_hub_cfg.last_error
            } else {
                None
            },
            last_checked_at: media_hub_cfg.last_checked_at,
        },
        transmission_config: crate::contracts::TransmissionConfigView {
            configured: transmission_configured,
            base_url: transmission_cfg.base_url,
            rpc_path: transmission_cfg.rpc_path,
            username: transmission_cfg.username,
            has_password: transmission_has_password,
            server_version: transmission_cfg.server_version,
            rpc_version: transmission_cfg.rpc_version,
            download_dir: transmission_cfg.download_dir,
            status: if transmission_configured {
                transmission_cfg.status
            } else {
                "unconfigured".into()
            },
            last_error: if transmission_configured {
                transmission_cfg.last_error
            } else {
                None
            },
            last_checked_at: transmission_cfg.last_checked_at,
        },
        pt_sites_config: pt_sites_view,
        composio_config: crate::contracts::ComposioConfigView {
            configured,
            base_url: comp_cfg.base_url,
            entity_id: comp_cfg.entity_id,
            last_synced_at: comp_cfg.last_synced_at,
        },
        composio_apps,
    })
}

pub async fn get_app_center(State(state): State<AppState>) -> Response {
    match build_app_center_overview(&state) {
        Ok(overview) => Json(overview).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Default, Deserialize)]
pub struct InstallTemplateInput {
    pub name: Option<String>,
    pub group_name: Option<String>,
    #[serde(default)]
    pub join_room_ids: Vec<String>,
}

pub async fn install_bot_template(
    State(state): State<AppState>,
    AxumPath(template_id): AxumPath<String>,
    body: Option<Json<InstallTemplateInput>>,
) -> Response {
    let templates = crate::integrations::templates::curated_bot_templates();
    let Some(tpl) = templates.into_iter().find(|t| t.id == template_id) else {
        return json_err(StatusCode::NOT_FOUND, "未找到指定的 Bot 模板");
    };

    let input = body.map(|b| b.0).unwrap_or_default();
    let existing_bots = match state.storage.with_core_read(core_repo::list_bots) {
        Ok(list) => list,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let base_name = input
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&tpl.name)
        .to_string();

    let mut final_name = base_name.clone();
    if existing_bots
        .iter()
        .any(|b| !b.hidden && b.name.trim().eq_ignore_ascii_case(&final_name))
    {
        for idx in 2..=99 {
            let candidate = format!("{base_name} {idx}");
            if !existing_bots
                .iter()
                .any(|b| !b.hidden && b.name.trim().eq_ignore_ascii_case(&candidate))
            {
                final_name = candidate;
                break;
            }
        }
    }

    let valid_tools: Vec<String> = state
        .tools
        .all_specs()
        .into_iter()
        .map(|s| s.name)
        .collect();

    let allowed_roots = state
        .storage
        .with_core_read(core_repo::get_allowed_roots)
        .unwrap_or_default();

    let params = bot_ops::CreateBotParams {
        name: final_name,
        emoji: Some(tpl.emoji.clone()),
        color: Some(tpl.color.clone()),
        role_summary: Some(tpl.role_summary.clone()),
        group_name: input.group_name.or(tpl.group_name.clone()),
        soul_md: Some(tpl.soul_md.clone()),
        provider_id: None,
        model: None,
        approval_mode: Some(tpl.approval_mode),
        allowed_tools: tpl.recommended_tools.clone(),
        allowed_roots,
        memory_grants: Vec::new(),
        pinned: true,
        join_room_ids: input.join_room_ids,
        onboarding: false,
    };

    let outcome = match bot_ops::create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        bot_ops::CreateBotActor::Owner,
        params,
    ) {
        Ok(o) => o,
        Err(bot_ops::BotCreateError::BadRequest(msg)) => {
            return json_err(StatusCode::BAD_REQUEST, msg);
        }
        Err(bot_ops::BotCreateError::Forbidden(msg)) => {
            return json_err(StatusCode::FORBIDDEN, msg);
        }
        Err(bot_ops::BotCreateError::Internal(msg)) => {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, msg);
        }
    };

    // Auto-grant any already-connected recommended Composio apps to the newly installed Bot
    if !tpl.recommended_apps.is_empty() {
        let new_bot_id = outcome.bot.id.clone();
        let rec_apps = tpl.recommended_apps.clone();
        let _ = state.storage.with_core_write(|c| {
            for slug in &rec_apps {
                if let Some(mut app) = core_repo::get_composio_app(c, slug)?
                    && app.connected
                    && !app.allowed_bot_ids.iter().any(|id| id == &new_bot_id)
                {
                    app.allowed_bot_ids.push(new_bot_id.clone());
                    app.updated_at = Utc::now();
                    core_repo::upsert_composio_app(c, &app)?;
                }
            }
            Ok(())
        });
    }

    (
        StatusCode::CREATED,
        Json(json!({
            "bot": outcome.bot,
            "main_thread": outcome.main_thread,
            "joined_rooms": outcome.joined_rooms,
            "undo_id": outcome.undo_id,
            "template_id": tpl.id,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct BotAccessPatch {
    pub bot_ids: Vec<String>,
}

pub async fn patch_builtin_mcp_bots(
    State(state): State<AppState>,
    AxumPath(service_id): AxumPath<String>,
    Json(body): Json<BotAccessPatch>,
) -> Response {
    let Some(service_tools) =
        crate::integrations::templates::builtin_mcp_service_tool_names(&service_id)
    else {
        return json_err(StatusCode::NOT_FOUND, "未找到该内置 MCP 服务");
    };

    let target_bots: std::collections::HashSet<String> = body.bot_ids.into_iter().collect();
    let res = state.storage.with_core_write(|c| {
        let bots = core_repo::list_bots(c)?;
        for mut bot in bots {
            if bot.hidden {
                continue;
            }
            let should_enable = target_bots.contains(&bot.id);
            let mut changed = false;
            if should_enable {
                for &t in service_tools {
                    if !bot.allowed_tools.iter().any(|x| x == t) {
                        bot.allowed_tools.push(t.to_string());
                        changed = true;
                    }
                }
            } else {
                let before = bot.allowed_tools.len();
                bot.allowed_tools.retain(|x| !service_tools.contains(&x.as_str()));
                if bot.allowed_tools.len() != before {
                    changed = true;
                }
            }
            if changed {
                bot.updated_at = Utc::now();
                core_repo::upsert_bot(c, &bot)?;
            }
        }
        core_repo::append_audit(
            c,
            "owner",
            "app_center.builtin_mcp.bots",
            &service_id,
            "ok",
            &format!("enabled_bots={}", target_bots.len()),
        )?;
        Ok(())
    });

    if let Err(e) = res {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    if let Ok(all_bots) = state.storage.with_core_read(core_repo::list_bots) {
        for b in all_bots.into_iter().filter(|b| !b.hidden) {
            state.quick_tags.mark_profile_dirty(&b.id);
        }
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(overview).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn upsert_mcp_server(
    State(state): State<AppState>,
    Json(input): Json<crate::contracts::UpsertMcpServerInput>,
) -> Response {
    let name = input.name.trim().to_string();
    let endpoint_url = input.endpoint_url.trim().to_string();
    if name.is_empty() || endpoint_url.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "MCP 服务器名称与端点地址不能为空");
    }
    if !(endpoint_url.starts_with("http://") || endpoint_url.starts_with("https://")) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "MCP 端点地址必须以 http:// 或 https:// 开头",
        );
    }

    let id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("mcp-{}", Uuid::now_v7().simple()));
    let cred_alias = format!("mcp_token_{id}");

    let existing = state
        .storage
        .with_core_read(|c| core_repo::get_mcp_server(c, &id))
        .ok()
        .flatten();

    if let Some(tok) = input.auth_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = state.vault.set_secret(&cred_alias, tok) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
    }
    let has_auth_token = state.vault.has_secret(&cred_alias);
    let token_plain = if has_auth_token {
        state
            .vault
            .get_secret(&cred_alias)
            .ok()
            .flatten()
            .map(|z| z.to_string())
    } else {
        None
    };

    // Attempt live tool discovery right away (non-fatal: still saves config with error status if unreachable)
    let (tools, status, last_error, last_synced_at) =
        match crate::integrations::mcp_client::discover_tools(
            &endpoint_url,
            token_plain.as_deref(),
            &input.headers,
        )
        .await
        {
            Ok(list) => (list, "connected".to_string(), None, Some(Utc::now())),
            Err(e) => (
                existing.as_ref().map(|x| x.tools.clone()).unwrap_or_default(),
                "error".to_string(),
                Some(e.to_string()),
                existing.as_ref().and_then(|x| x.last_synced_at),
            ),
        };

    let now = Utc::now();
    let rec = crate::contracts::McpServerRecord {
        id: id.clone(),
        name,
        description: input.description.trim().to_string(),
        endpoint_url,
        transport: "streamable_http".into(),
        cred_alias,
        has_auth_token,
        headers: input.headers,
        enabled: input.enabled,
        allowed_bot_ids: input.allowed_bot_ids,
        tools,
        status,
        last_error,
        last_synced_at,
        created_at: existing.as_ref().map(|x| x.created_at).unwrap_or(now),
        updated_at: now,
    };

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::upsert_mcp_server(c, &rec)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.mcp.upsert",
            &rec.id,
            &rec.status,
            &format!("name={} tools={}", rec.name, rec.tools.len()),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    Json(rec).into_response()
}

pub async fn delete_mcp_server(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let existing = state
        .storage
        .with_core_read(|c| core_repo::get_mcp_server(c, &id))
        .ok()
        .flatten();
    if let Some(srv) = existing {
        let _ = state.vault.delete_secret(&srv.cred_alias);
    }
    match state.storage.with_core_write(|c| {
        let deleted = core_repo::delete_mcp_server(c, &id)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.mcp.delete",
            &id,
            if deleted { "ok" } else { "noop" },
            "deleted custom MCP server",
        )?;
        Ok(deleted)
    }) {
        Ok(deleted) => Json(json!({ "deleted": deleted })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn sync_mcp_server(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Some(mut srv) = state
        .storage
        .with_core_read(|c| core_repo::get_mcp_server(c, &id))
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "未找到该 MCP 服务器");
    };

    let token_plain = if srv.has_auth_token {
        state
            .vault
            .get_secret(&srv.cred_alias)
            .ok()
            .flatten()
            .map(|z| z.to_string())
    } else {
        None
    };

    match crate::integrations::mcp_client::discover_tools(
        &srv.endpoint_url,
        token_plain.as_deref(),
        &srv.headers,
    )
    .await
    {
        Ok(tools) => {
            srv.tools = tools;
            srv.status = "connected".into();
            srv.last_error = None;
            srv.last_synced_at = Some(Utc::now());
        }
        Err(e) => {
            srv.status = "error".into();
            srv.last_error = Some(e.to_string());
        }
    }
    srv.updated_at = Utc::now();

    if let Err(e) = state
        .storage
        .with_core_write(|c| core_repo::upsert_mcp_server(c, &srv))
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    Json(srv).into_response()
}

pub async fn patch_mcp_server_bots(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<BotAccessPatch>,
) -> Response {
    let Some(mut srv) = state
        .storage
        .with_core_read(|c| core_repo::get_mcp_server(c, &id))
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "未找到该 MCP 服务器");
    };
    let prev_bots = srv.allowed_bot_ids.clone();
    srv.allowed_bot_ids = body.bot_ids;
    srv.updated_at = Utc::now();
    if let Err(e) = state
        .storage
        .with_core_write(|c| core_repo::upsert_mcp_server(c, &srv))
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    for bid in prev_bots.iter().chain(srv.allowed_bot_ids.iter()) {
        state.quick_tags.mark_profile_dirty(bid);
    }
    Json(srv).into_response()
}

#[derive(Deserialize)]
pub struct PutMediaHubConfigInput {
    pub base_url: Option<String>,
    pub access_token: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    #[serde(default)]
    pub auto_grant_primary: Option<bool>,
}

pub async fn put_media_hub_config(
    State(state): State<AppState>,
    Json(input): Json<PutMediaHubConfigInput>,
) -> Response {
    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_media_hub_config)
        .unwrap_or_default();

    let raw_url = input
        .base_url
        .as_deref()
        .unwrap_or(&cfg.base_url);
    let base_url = match crate::integrations::media_hub::normalize_base_url(raw_url) {
        Ok(u) => u,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e.to_string()),
    };
    cfg.base_url = base_url.clone();

    let provided_token = input
        .access_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let provided_user = input
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let provided_pass = input
        .password
        .as_deref()
        .filter(|s| !s.is_empty());

    let effective_token = if let Some(tok) = provided_token {
        if let Err(e) = state
            .vault
            .set_secret(crate::integrations::media_hub::MEDIA_HUB_TOKEN_ALIAS, tok)
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
        tok.to_string()
    } else if let (Some(user), Some(pass)) = (provided_user, provided_pass) {
        match crate::integrations::media_hub::login_with_password(&base_url, user, pass).await {
            Ok(login) => {
                if let Err(e) = state.vault.set_secret(
                    crate::integrations::media_hub::MEDIA_HUB_TOKEN_ALIAS,
                    &login.token,
                ) {
                    return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
                }
                cfg.username = Some(login.username);
                login.token
            }
            Err(e) => {
                return json_err(StatusCode::BAD_GATEWAY, format!("登录 QnapMediaHub 失败：{e}"));
            }
        }
    } else if let Ok(Some(existing)) = state
        .vault
        .get_secret(crate::integrations::media_hub::MEDIA_HUB_TOKEN_ALIAS)
    {
        existing.to_string()
    } else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "请提供 QnapMediaHub 访问令牌（Token）或管理员用户名与密码",
        );
    };

    let probe_res =
        crate::integrations::media_hub::probe_connection(&base_url, &effective_token).await;
    let now = Utc::now();
    cfg.last_checked_at = Some(now);
    let probe_error = match probe_res {
        Ok(info) => {
            cfg.server_name = Some(info.server_name);
            cfg.server_version = Some(info.version);
            if info.username.is_some() {
                cfg.username = info.username;
            }
            cfg.status = "connected".into();
            cfg.last_error = None;
            None
        }
        Err(e) => {
            let msg = e.to_string();
            cfg.status = "error".into();
            cfg.last_error = Some(msg.clone());
            Some(msg)
        }
    };

    let auto_grant = input.auto_grant_primary.unwrap_or(true) && cfg.status == "connected";
    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_media_hub_config(c, &cfg)?;
        if auto_grant {
            let bots = core_repo::list_bots(c)?;
            let mh_tools = crate::tools::media_hub::MEDIA_HUB_TOOL_NAMES;
            let any_bot_enabled = bots.iter().any(|b| {
                !b.hidden && b.allowed_tools.iter().any(|t| mh_tools.contains(&t.as_str()))
            });
            if !any_bot_enabled
                && let Some(mut primary) = bots.into_iter().find(|b| b.id == "xiaozhi" && !b.hidden)
            {
                for &t in mh_tools {
                    if !primary.allowed_tools.iter().any(|x| x == t) {
                        primary.allowed_tools.push(t.to_string());
                    }
                }
                primary.updated_at = now;
                core_repo::upsert_bot(c, &primary)?;
            }
        }
        core_repo::append_audit(
            c,
            "owner",
            "app_center.media_hub.config",
            &cfg.base_url,
            &cfg.status,
            cfg.last_error.as_deref().unwrap_or("connected"),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(json!({
            "overview": overview,
            "probe_error": probe_error,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn test_media_hub(State(state): State<AppState>) -> Response {
    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_media_hub_config)
        .unwrap_or_default();
    let Some(token) = state
        .vault
        .get_secret(crate::integrations::media_hub::MEDIA_HUB_TOKEN_ALIAS)
        .ok()
        .flatten()
        .map(|z| z.to_string())
        .filter(|s| !s.trim().is_empty())
    else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "尚未配置 QnapMediaHub 连接凭据，请先点击「配置连接」",
        );
    };

    let now = Utc::now();
    cfg.last_checked_at = Some(now);
    let probe_error =
        match crate::integrations::media_hub::probe_connection(&cfg.base_url, &token).await {
            Ok(info) => {
                cfg.server_name = Some(info.server_name);
                cfg.server_version = Some(info.version);
                if info.username.is_some() {
                    cfg.username = info.username;
                }
                cfg.status = "connected".into();
                cfg.last_error = None;
                None
            }
            Err(e) => {
                let msg = e.to_string();
                cfg.status = "error".into();
                cfg.last_error = Some(msg.clone());
                Some(msg)
            }
        };

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_media_hub_config(c, &cfg)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.media_hub.test",
            &cfg.base_url,
            &cfg.status,
            cfg.last_error.as_deref().unwrap_or("ok"),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(json!({
            "overview": overview,
            "probe_error": probe_error,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn delete_media_hub_config(State(state): State<AppState>) -> Response {
    let _ = state
        .vault
        .delete_secret(crate::integrations::media_hub::MEDIA_HUB_TOKEN_ALIAS);
    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_media_hub_config)
        .unwrap_or_default();
    cfg.username = None;
    cfg.server_name = None;
    cfg.server_version = None;
    cfg.status = "unconfigured".into();
    cfg.last_error = None;
    cfg.last_checked_at = None;

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_media_hub_config(c, &cfg)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.media_hub.disconnect",
            &cfg.base_url,
            "ok",
            "disconnected QnapMediaHub MCP",
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(overview).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct PutTransmissionConfigInput {
    pub base_url: Option<String>,
    pub rpc_path: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub clear_password: Option<bool>,
    pub auto_grant_primary: Option<bool>,
}

pub async fn put_transmission_config(
    State(state): State<AppState>,
    Json(input): Json<PutTransmissionConfigInput>,
) -> Response {
    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_transmission_config)
        .unwrap_or_default();

    let raw_url = input.base_url.as_deref().unwrap_or(&cfg.base_url);
    let ep = match crate::integrations::transmission::normalize_endpoint(
        raw_url,
        input.rpc_path.as_deref(),
    ) {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e.to_string()),
    };
    cfg.base_url = ep.base_url.clone();
    cfg.rpc_path = ep.rpc_path.clone();

    if let Some(u) = input.username {
        let trimmed = u.trim().to_string();
        cfg.username = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
    }

    if input.clear_password.unwrap_or(false) {
        let _ = state
            .vault
            .delete_secret(crate::integrations::transmission::TRANSMISSION_PASSWORD_ALIAS);
    } else if let Some(pwd) = input.password.as_deref().filter(|s| !s.is_empty()) {
        if let Err(e) = state.vault.set_secret(
            crate::integrations::transmission::TRANSMISSION_PASSWORD_ALIAS,
            pwd,
        ) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
    }

    let effective_password = state
        .vault
        .get_secret(crate::integrations::transmission::TRANSMISSION_PASSWORD_ALIAS)
        .ok()
        .flatten()
        .map(|z| z.to_string())
        .filter(|s| !s.is_empty());

    let probe_res = crate::integrations::transmission::probe_connection(
        &cfg.base_url,
        &cfg.rpc_path,
        cfg.username.as_deref(),
        effective_password.as_deref(),
    )
    .await;

    let now = Utc::now();
    cfg.configured = true;
    cfg.last_checked_at = Some(now);
    let probe_error = match probe_res {
        Ok(info) => {
            cfg.server_version = Some(info.version);
            cfg.rpc_version = Some(info.rpc_version);
            cfg.download_dir = if info.download_dir.is_empty() {
                None
            } else {
                Some(info.download_dir)
            };
            cfg.status = "connected".into();
            cfg.last_error = None;
            None
        }
        Err(e) => {
            let msg = e.to_string();
            cfg.status = "error".into();
            cfg.last_error = Some(msg.clone());
            Some(msg)
        }
    };

    let auto_grant = input.auto_grant_primary.unwrap_or(true) && cfg.status == "connected";
    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_transmission_config(c, &cfg)?;
        if auto_grant {
            let bots = core_repo::list_bots(c)?;
            let tr_tools = crate::tools::transmission::TRANSMISSION_TOOL_NAMES;
            let any_bot_enabled = bots.iter().any(|b| {
                !b.hidden && b.allowed_tools.iter().any(|t| tr_tools.contains(&t.as_str()))
            });
            if !any_bot_enabled
                && let Some(mut primary) = bots.into_iter().find(|b| b.id == "xiaozhi" && !b.hidden)
            {
                for &t in tr_tools {
                    if !primary.allowed_tools.iter().any(|x| x == t) {
                        primary.allowed_tools.push(t.to_string());
                    }
                }
                primary.updated_at = now;
                core_repo::upsert_bot(c, &primary)?;
            }
        }
        core_repo::append_audit(
            c,
            "owner",
            "app_center.transmission.config",
            &cfg.base_url,
            &cfg.status,
            cfg.last_error.as_deref().unwrap_or("connected"),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(json!({
            "overview": overview,
            "probe_error": probe_error,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn test_transmission(State(state): State<AppState>) -> Response {
    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_transmission_config)
        .unwrap_or_default();
    if !cfg.configured {
        return json_err(
            StatusCode::BAD_REQUEST,
            "尚未配置 Transmission RPC 连接信息",
        );
    }
    let password = state
        .vault
        .get_secret(crate::integrations::transmission::TRANSMISSION_PASSWORD_ALIAS)
        .ok()
        .flatten()
        .map(|z| z.to_string())
        .filter(|s| !s.is_empty());

    let now = Utc::now();
    cfg.last_checked_at = Some(now);
    let probe_error = match crate::integrations::transmission::probe_connection(
        &cfg.base_url,
        &cfg.rpc_path,
        cfg.username.as_deref(),
        password.as_deref(),
    )
    .await
    {
        Ok(info) => {
            cfg.server_version = Some(info.version);
            cfg.rpc_version = Some(info.rpc_version);
            cfg.download_dir = if info.download_dir.is_empty() {
                None
            } else {
                Some(info.download_dir)
            };
            cfg.status = "connected".into();
            cfg.last_error = None;
            None
        }
        Err(e) => {
            let msg = e.to_string();
            cfg.status = "error".into();
            cfg.last_error = Some(msg.clone());
            Some(msg)
        }
    };

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_transmission_config(c, &cfg)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.transmission.test",
            &cfg.base_url,
            &cfg.status,
            cfg.last_error.as_deref().unwrap_or("ok"),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(json!({
            "overview": overview,
            "probe_error": probe_error,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn delete_transmission_config(State(state): State<AppState>) -> Response {
    let _ = state
        .vault
        .delete_secret(crate::integrations::transmission::TRANSMISSION_PASSWORD_ALIAS);
    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_transmission_config)
        .unwrap_or_default();
    cfg.configured = false;
    cfg.username = None;
    cfg.server_version = None;
    cfg.rpc_version = None;
    cfg.download_dir = None;
    cfg.status = "unconfigured".into();
    cfg.last_error = None;
    cfg.last_checked_at = None;

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_transmission_config(c, &cfg)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.transmission.disconnect",
            &cfg.base_url,
            "ok",
            "disconnected Transmission MCP",
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(overview).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub struct UpsertPtSiteInput {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub profile: String,
    pub origin: String,
    #[serde(default)]
    pub cookie: Option<String>,
    #[serde(default)]
    pub expected_account_id: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub proxy_node_id: Option<String>,
    #[serde(default)]
    pub rules: Option<crate::contracts::PtSiteRules>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub allow_export: Option<bool>,
    #[serde(default)]
    pub auto_grant_primary: Option<bool>,
}

pub async fn upsert_pt_site(
    State(state): State<AppState>,
    Json(input): Json<UpsertPtSiteInput>,
) -> Response {
    let site_id = match crate::integrations::pt_sites::validate_site_id(&input.id) {
        Ok(id) => id,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e.to_string()),
    };
    let profile_id = input.profile.trim().to_ascii_lowercase();
    let Some(profile_def) = crate::integrations::pt_sites::get_site_profile(&profile_id) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            format!(
                "不支持的 PT 站点类型: {}（支持: {}）",
                profile_id,
                crate::integrations::pt_sites::supported_profiles().join(", ")
            ),
        );
    };
    let origin = match crate::integrations::pt_sites::normalize_origin(&input.origin) {
        Ok(o) => o,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e.to_string()),
    };

    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_pt_sites_config)
        .unwrap_or_default();
    let existing = cfg.sites.iter().find(|s| s.id == site_id).cloned();

    let alias = crate::integrations::pt_sites::cookie_vault_alias(&site_id);
    let uses_token = crate::integrations::pt_sites::profile_uses_api_token(&profile_id);
    let effective_cookie = if let Some(raw_cookie) = input
        .cookie
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let validated = if uses_token {
            crate::integrations::pt_sites::validate_api_token(raw_cookie)
        } else {
            crate::integrations::pt_sites::validate_cookie_header(raw_cookie)
        };
        match validated {
            Ok(valid) => {
                if let Err(e) = state.vault.set_secret(&alias, &valid) {
                    return json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("加密保存 PT 凭据失败: {e}"),
                    );
                }
                valid
            }
            Err(e) => return json_err(StatusCode::BAD_REQUEST, e.to_string()),
        }
    } else {
        match state
            .vault
            .get_secret(&alias)
            .ok()
            .flatten()
            .map(|z| z.to_string())
            .filter(|s| !s.trim().is_empty())
        {
            Some(c) => c,
            None => {
                return json_err(
                    StatusCode::BAD_REQUEST,
                    if uses_token {
                        "首次添加 UNIT3D 站点必须提供有效的 API Token"
                    } else {
                        "首次添加 PT 站点必须提供有效的 Cookie"
                    },
                );
            }
        }
    };

    let expected_account_id = input
        .expected_account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref eid) = expected_account_id
        && (!eid.chars().all(|c| c.is_ascii_digit()) || eid.len() > 20)
    {
        return json_err(StatusCode::BAD_REQUEST, "预期账号 ID 必须为纯数字");
    }

    let proxy_node_id = input
        .proxy_node_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref nid) = proxy_node_id
        && !cfg.subscription.nodes.iter().any(|n| &n.id == nid)
    {
        return json_err(
            StatusCode::BAD_REQUEST,
            format!("所选 Clash 代理节点不存在: {nid}，请先同步订阅"),
        );
    }

    let proxy_url = if proxy_node_id.is_some() {
        None
    } else {
        let p = input
            .proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref url) = p
            && let Err(e) = crate::updater::validate_proxy_url(url)
        {
            return json_err(StatusCode::BAD_REQUEST, e.to_string());
        }
        p
    };

    let name = input
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| profile_def.name.to_string());

    let now = Utc::now();
    let mut record = crate::contracts::PtSiteRecord {
        id: site_id.clone(),
        name,
        profile: profile_id,
        origin,
        expected_account_id,
        user_agent: input
            .user_agent
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        proxy_url,
        proxy_node_id,
        rules: input
            .rules
            .or_else(|| existing.as_ref().map(|e| e.rules.clone()))
            .unwrap_or_default(),
        enabled: input
            .enabled
            .unwrap_or_else(|| existing.as_ref().map(|e| e.enabled).unwrap_or(true)),
        allow_export: input
            .allow_export
            .unwrap_or_else(|| existing.as_ref().map(|e| e.allow_export).unwrap_or(false)),
        status: "unconfigured".into(),
        last_account_id: existing.as_ref().and_then(|e| e.last_account_id.clone()),
        last_username: existing.as_ref().and_then(|e| e.last_username.clone()),
        last_error: None,
        last_checked_at: Some(now),
    };

    let resolved_record =
        crate::integrations::pt_sites::with_resolved_proxy(&record, state.vault.as_ref());
    let probe_error =
        match crate::integrations::pt_sites::fetch_account(&resolved_record, &effective_cookie)
            .await
        {
        Ok(acc) => {
            record.status = "connected".into();
            record.last_account_id = Some(acc.account_id);
            record.last_username = acc.username;
            record.last_error = None;
            None
        }
        Err(e) => {
            let msg = format!("{e:#}");
            record.status = "error".into();
            record.last_error = Some(msg.clone());
            Some(msg)
        }
    };

    if let Some(pos) = cfg.sites.iter().position(|s| s.id == site_id) {
        cfg.sites[pos] = record.clone();
    } else {
        if cfg.sites.len() >= 30 {
            return json_err(StatusCode::BAD_REQUEST, "最多支持配置 30 个 PT 站点");
        }
        cfg.sites.push(record.clone());
    }

    let auto_grant = input.auto_grant_primary.unwrap_or(true) && record.status == "connected";
    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_pt_sites_config(c, &cfg)?;
        if auto_grant {
            let bots = core_repo::list_bots(c)?;
            let pt_tools = crate::tools::pt_sites::PT_SITES_TOOL_NAMES;
            let any_bot_enabled = bots.iter().any(|b| {
                !b.hidden && b.allowed_tools.iter().any(|t| pt_tools.contains(&t.as_str()))
            });
            if !any_bot_enabled
                && let Some(mut primary) = bots.into_iter().find(|b| b.id == "xiaozhi" && !b.hidden)
            {
                for &t in pt_tools {
                    if !primary.allowed_tools.iter().any(|x| x == t) {
                        primary.allowed_tools.push(t.to_string());
                    }
                }
                primary.updated_at = now;
                core_repo::upsert_bot(c, &primary)?;
            }
        }
        core_repo::append_audit(
            c,
            "owner",
            "app_center.pt_sites.upsert",
            &record.id,
            &record.status,
            record.last_error.as_deref().unwrap_or("connected"),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(json!({
            "overview": overview,
            "probe_error": probe_error,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn test_pt_site(
    State(state): State<AppState>,
    axum::extract::Path(site_id): axum::extract::Path<String>,
) -> Response {
    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_pt_sites_config)
        .unwrap_or_default();
    let Some(pos) = cfg.sites.iter().position(|s| s.id == site_id) else {
        return json_err(StatusCode::NOT_FOUND, format!("未找到 PT 站点: {site_id}"));
    };
    let alias = crate::integrations::pt_sites::cookie_vault_alias(&site_id);
    let Some(cookie) = state
        .vault
        .get_secret(&alias)
        .ok()
        .flatten()
        .map(|z| z.to_string())
        .filter(|s| !s.trim().is_empty())
    else {
        return json_err(StatusCode::BAD_REQUEST, "该站点尚未保存有效 Cookie");
    };

    let now = Utc::now();
    cfg.sites[pos].last_checked_at = Some(now);
    let resolved_site =
        crate::integrations::pt_sites::with_resolved_proxy(&cfg.sites[pos], state.vault.as_ref());
    let probe_error =
        match crate::integrations::pt_sites::fetch_account(&resolved_site, &cookie).await {
            Ok(acc) => {
                cfg.sites[pos].status = "connected".into();
                cfg.sites[pos].last_account_id = Some(acc.account_id);
                cfg.sites[pos].last_username = acc.username;
                cfg.sites[pos].last_error = None;
                None
            }
            Err(e) => {
                let msg = format!("{e:#}");
                cfg.sites[pos].status = "error".into();
                cfg.sites[pos].last_error = Some(msg.clone());
                Some(msg)
            }
        };

    let status_snap = cfg.sites[pos].status.clone();
    let err_snap = cfg.sites[pos].last_error.clone();
    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_pt_sites_config(c, &cfg)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.pt_sites.test",
            &site_id,
            &status_snap,
            err_snap.as_deref().unwrap_or("ok"),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(json!({
            "overview": overview,
            "probe_error": probe_error,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn delete_pt_site(
    State(state): State<AppState>,
    axum::extract::Path(site_id): axum::extract::Path<String>,
) -> Response {
    let alias = crate::integrations::pt_sites::cookie_vault_alias(&site_id);
    let _ = state.vault.delete_secret(&alias);

    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_pt_sites_config)
        .unwrap_or_default();
    let before = cfg.sites.len();
    cfg.sites.retain(|s| s.id != site_id);
    if cfg.sites.len() == before {
        return json_err(StatusCode::NOT_FOUND, format!("未找到 PT 站点: {site_id}"));
    }

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_pt_sites_config(c, &cfg)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.pt_sites.delete",
            &site_id,
            "ok",
            "deleted PT site",
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(overview).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub struct PutPtSubscriptionInput {
    pub subscription_url: String,
    #[serde(default)]
    pub test_latency: Option<bool>,
    #[serde(default)]
    pub test_url: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct TestPtSubscriptionInput {
    #[serde(default)]
    pub test_url: Option<String>,
}

async fn sync_subscription_inner(
    state: &AppState,
    sub_url: &str,
    run_latency_test: bool,
    test_url: Option<&str>,
) -> std::result::Result<(crate::contracts::AppCenterOverview, Option<String>), (StatusCode, String)>
{
    let (clean_url, host) = crate::integrations::pt_sites::validate_subscription_url(sub_url)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;

    state
        .vault
        .set_secret(
            crate::integrations::pt_sites::PT_CLASH_SUB_URL_ALIAS,
            &clean_url,
        )
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("加密保存 Clash 订阅链接失败: {e}"),
            )
        })?;

    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_pt_sites_config)
        .unwrap_or_default();
    let now = Utc::now();

    let sync_error = match crate::integrations::pt_sites::fetch_clash_subscription(&clean_url).await {
        Ok(mut parsed) => {
            if run_latency_test && !parsed.nodes.is_empty() {
                crate::integrations::pt_sites::test_proxy_nodes_latency(
                    &mut parsed.nodes,
                    &parsed.node_secrets,
                    test_url,
                )
                .await;
            }
            if let Err(e) = crate::integrations::pt_sites::save_proxy_node_secrets(
                state.vault.as_ref(),
                &parsed.node_secrets,
            ) {
                return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
            }
            cfg.subscription = crate::contracts::PtProxySubscriptionRecord {
                configured: true,
                source_host: Some(parsed.source_host),
                total_in_feed: parsed.total_in_feed,
                skipped_unsupported: parsed.skipped_unsupported,
                last_synced_at: Some(now),
                last_error: None,
                nodes: parsed.nodes,
            };
            None
        }
        Err(e) => {
            let msg = format!("{e:#}");
            cfg.subscription.configured = true;
            cfg.subscription.source_host = Some(host);
            cfg.subscription.last_synced_at = Some(now);
            cfg.subscription.last_error = Some(msg.clone());
            Some(msg)
        }
    };

    let node_count = cfg.subscription.nodes.len();
    let err_snap = cfg.subscription.last_error.clone();
    state
        .storage
        .with_core_write(|c| {
            core_repo::set_pt_sites_config(c, &cfg)?;
            core_repo::append_audit(
                c,
                "owner",
                "app_center.pt_sites.subscription_sync",
                cfg.subscription.source_host.as_deref().unwrap_or("clash"),
                if err_snap.is_none() { "ok" } else { "error" },
                err_snap
                    .as_deref()
                    .unwrap_or(&format!("synced {node_count} usable nodes")),
            )?;
            Ok(())
        })
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let overview = build_app_center_overview(state)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok((overview, sync_error))
}

pub async fn put_pt_subscription(
    State(state): State<AppState>,
    Json(input): Json<PutPtSubscriptionInput>,
) -> Response {
    let run_test = input.test_latency.unwrap_or(true);
    match sync_subscription_inner(&state, &input.subscription_url, run_test, input.test_url.as_deref()).await {
        Ok((overview, sync_error)) => Json(json!({
            "overview": overview,
            "sync_error": sync_error,
        }))
        .into_response(),
        Err((code, msg)) => json_err(code, msg),
    }
}

pub async fn sync_pt_subscription(
    State(state): State<AppState>,
    body: axum::body::Bytes,
) -> Response {
    let Some(sub_url) = state
        .vault
        .get_secret(crate::integrations::pt_sites::PT_CLASH_SUB_URL_ALIAS)
        .ok()
        .flatten()
        .map(|z| z.to_string())
        .filter(|s| !s.trim().is_empty())
    else {
        return json_err(StatusCode::BAD_REQUEST, "尚未保存 Clash 订阅链接");
    };
    let parsed_body = if body.is_empty() {
        None
    } else {
        serde_json::from_slice::<TestPtSubscriptionInput>(&body).ok()
    };
    let test_url = parsed_body.as_ref().and_then(|b| b.test_url.as_deref());
    match sync_subscription_inner(&state, &sub_url, true, test_url).await {
        Ok((overview, sync_error)) => Json(json!({
            "overview": overview,
            "sync_error": sync_error,
        }))
        .into_response(),
        Err((code, msg)) => json_err(code, msg),
    }
}

pub async fn test_pt_subscription(
    State(state): State<AppState>,
    body: axum::body::Bytes,
) -> Response {
    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_pt_sites_config)
        .unwrap_or_default();
    if cfg.subscription.nodes.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "当前没有可测速的订阅代理节点，请先同步订阅");
    }
    let secrets = crate::integrations::pt_sites::load_proxy_node_secrets(state.vault.as_ref());
    let parsed_body = if body.is_empty() {
        None
    } else {
        serde_json::from_slice::<TestPtSubscriptionInput>(&body).ok()
    };
    let test_url = parsed_body.as_ref().and_then(|b| b.test_url.as_deref());
    crate::integrations::pt_sites::test_proxy_nodes_latency(
        &mut cfg.subscription.nodes,
        &secrets,
        test_url,
    )
    .await;

    let reachable = cfg
        .subscription
        .nodes
        .iter()
        .filter(|n| n.latency_ms.is_some())
        .count();
    let total = cfg.subscription.nodes.len();
    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_pt_sites_config(c, &cfg)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.pt_sites.subscription_test",
            cfg.subscription.source_host.as_deref().unwrap_or("clash"),
            "ok",
            &format!("tested {reachable}/{total} reachable"),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(json!({
            "overview": overview,
            "reachable": reachable,
            "total": total,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn delete_pt_subscription(State(state): State<AppState>) -> Response {
    let _ = state
        .vault
        .delete_secret(crate::integrations::pt_sites::PT_CLASH_SUB_URL_ALIAS);
    let _ = state
        .vault
        .delete_secret(crate::integrations::pt_sites::PT_PROXY_NODE_SECRETS_ALIAS);

    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_pt_sites_config)
        .unwrap_or_default();
    cfg.subscription = crate::contracts::PtProxySubscriptionRecord::default();
    for s in &mut cfg.sites {
        s.proxy_node_id = None;
    }

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_pt_sites_config(c, &cfg)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.pt_sites.subscription_delete",
            "clash",
            "ok",
            "deleted Clash subscription and cleared node bindings",
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(overview).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct PutComposioConfigInput {
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub entity_id: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
}

pub async fn put_composio_config(
    State(state): State<AppState>,
    Json(input): Json<PutComposioConfigInput>,
) -> Response {
    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_composio_config)
        .unwrap_or_default();

    if let Some(url) = input.base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        cfg.base_url = url.to_string();
    }
    if let Some(eid) = input.entity_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        cfg.entity_id = eid.to_string();
    }

    if input.clear_api_key {
        let _ = state
            .vault
            .delete_secret(crate::integrations::composio::COMPOSIO_API_KEY_ALIAS);
    } else if let Some(key) = input.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = state
            .vault
            .set_secret(crate::integrations::composio::COMPOSIO_API_KEY_ALIAS, key)
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
    }

    let mut sync_error: Option<String> = None;
    if let Ok(Some(key)) = state
        .vault
        .get_secret(crate::integrations::composio::COMPOSIO_API_KEY_ALIAS)
    {
        let existing = state
            .storage
            .with_core_read(core_repo::list_composio_apps)
            .unwrap_or_default();
        match crate::integrations::composio::sync_accounts(&cfg.base_url, key.as_str(), &existing)
            .await
        {
            Ok(synced) => {
                cfg.last_synced_at = Some(Utc::now());
                let _ = state.storage.with_core_write(|c| {
                    for app in &synced {
                        core_repo::upsert_composio_app(c, app)?;
                    }
                    Ok(())
                });
            }
            Err(e) => {
                sync_error = Some(e.to_string());
            }
        }
    }

    if let Err(e) = state.storage.with_core_write(|c| {
        core_repo::set_composio_config(c, &cfg)?;
        core_repo::append_audit(
            c,
            "owner",
            "app_center.composio.config",
            "composio",
            if sync_error.is_none() { "ok" } else { "warn" },
            &format!("base_url={} entity_id={}", cfg.base_url, cfg.entity_id),
        )?;
        Ok(())
    }) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(json!({
            "overview": overview,
            "sync_error": sync_error,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn sync_composio(State(state): State<AppState>) -> Response {
    let Some(key) = state
        .vault
        .get_secret(crate::integrations::composio::COMPOSIO_API_KEY_ALIAS)
        .ok()
        .flatten()
    else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "请先配置 Composio API Key 后再同步",
        );
    };

    let mut cfg = state
        .storage
        .with_core_read(core_repo::get_composio_config)
        .unwrap_or_default();
    let existing = state
        .storage
        .with_core_read(core_repo::list_composio_apps)
        .unwrap_or_default();

    match crate::integrations::composio::sync_accounts(&cfg.base_url, key.as_str(), &existing).await
    {
        Ok(synced) => {
            cfg.last_synced_at = Some(Utc::now());
            if let Err(e) = state.storage.with_core_write(|c| {
                for app in &synced {
                    core_repo::upsert_composio_app(c, app)?;
                }
                core_repo::set_composio_config(c, &cfg)?;
                Ok(())
            }) {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
            }
            match build_app_center_overview(&state) {
                Ok(overview) => Json(overview).into_response(),
                Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            }
        }
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

#[derive(Default, Deserialize)]
pub struct ConnectComposioInput {
    pub callback_url: Option<String>,
}

pub async fn connect_composio_app(
    State(state): State<AppState>,
    AxumPath(toolkit_slug): AxumPath<String>,
    body: Option<Json<ConnectComposioInput>>,
) -> Response {
    let Some(key) = state
        .vault
        .get_secret(crate::integrations::composio::COMPOSIO_API_KEY_ALIAS)
        .ok()
        .flatten()
    else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "尚未配置 Composio API Key，请先在应用中心顶部配置密钥",
        );
    };
    let cfg = state
        .storage
        .with_core_read(core_repo::get_composio_config)
        .unwrap_or_default();
    let cb = body.and_then(|b| b.0.callback_url);

    match crate::integrations::composio::initiate_connection(
        &cfg.base_url,
        key.as_str(),
        &cfg.entity_id,
        &toolkit_slug,
        cb.as_deref(),
    )
    .await
    {
        Ok((redirect_url, connected_account_id)) => Json(json!({
            "toolkit_slug": toolkit_slug.to_ascii_lowercase(),
            "redirect_url": redirect_url,
            "connected_account_id": connected_account_id,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn disconnect_composio_app(
    State(state): State<AppState>,
    AxumPath(toolkit_slug): AxumPath<String>,
) -> Response {
    let slug = toolkit_slug.trim().to_ascii_lowercase();
    let existing = state
        .storage
        .with_core_read(|c| core_repo::get_composio_app(c, &slug))
        .ok()
        .flatten();

    if let Some(ref app) = existing
        && let Some(ref acc_id) = app.connected_account_id
        && let Ok(Some(key)) = state
            .vault
            .get_secret(crate::integrations::composio::COMPOSIO_API_KEY_ALIAS)
    {
        let cfg = state
            .storage
            .with_core_read(core_repo::get_composio_config)
            .unwrap_or_default();
        if let Err(e) =
            crate::integrations::composio::disconnect_account(&cfg.base_url, key.as_str(), acc_id)
                .await
        {
            return json_err(StatusCode::BAD_GATEWAY, e.to_string());
        }
    }

    if let Some(mut app) = existing {
        app.connected = false;
        app.connected_account_id = None;
        app.status = "disconnected".into();
        app.tools.clear();
        app.updated_at = Utc::now();
        let _ = state.storage.with_core_write(|c| {
            core_repo::upsert_composio_app(c, &app)?;
            core_repo::append_audit(
                c,
                "owner",
                "app_center.composio.disconnect",
                &slug,
                "ok",
                "disconnected composio app",
            )?;
            Ok(())
        });
    }

    match build_app_center_overview(&state) {
        Ok(overview) => Json(overview).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn patch_composio_app_bots(
    State(state): State<AppState>,
    AxumPath(toolkit_slug): AxumPath<String>,
    Json(body): Json<BotAccessPatch>,
) -> Response {
    let slug = toolkit_slug.trim().to_ascii_lowercase();
    let existing = state
        .storage
        .with_core_read(|c| core_repo::get_composio_app(c, &slug))
        .ok()
        .flatten();

    let mut app = if let Some(a) = existing {
        a
    } else if let Some(cat) = crate::integrations::composio::curated_catalog()
        .iter()
        .find(|c| c.slug == slug)
    {
        crate::contracts::ComposioAppRecord {
            toolkit_slug: slug.clone(),
            display_name: cat.display_name.into(),
            category: cat.category.into(),
            description: cat.description.into(),
            icon: cat.icon.into(),
            connected: false,
            connected_account_id: None,
            account_label: None,
            status: "disconnected".into(),
            allowed_bot_ids: Vec::new(),
            tools: Vec::new(),
            updated_at: Utc::now(),
        }
    } else {
        return json_err(StatusCode::NOT_FOUND, "未找到该 Composio 应用");
    };

    let prev_bots = app.allowed_bot_ids.clone();
    app.allowed_bot_ids = body.bot_ids;
    app.updated_at = Utc::now();

    if let Err(e) = state
        .storage
        .with_core_write(|c| core_repo::upsert_composio_app(c, &app))
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    for bid in prev_bots.iter().chain(app.allowed_bot_ids.iter()) {
        state.quick_tags.mark_profile_dirty(bid);
    }

    Json(app).into_response()
}

// --- Lightweight Agent Scheduled Tasks (Routines) ---

pub async fn list_routines(State(state): State<AppState>) -> Response {
    let routines = match state.routines.list_routines() {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let runs = state.routines.list_recent_runs(60).unwrap_or_default();
    Json(json!({
        "routines": routines,
        "runs": runs,
        "server_timezone": crate::orchestrator::routines::detect_server_timezone(),
    }))
    .into_response()
}

pub async fn create_routine(
    State(state): State<AppState>,
    Json(body): Json<crate::orchestrator::routines::CreateRoutineInput>,
) -> Response {
    match state
        .routines
        .create_routine(crate::orchestrator::routines::RoutineActor::Owner, body)
    {
        Ok(outcome) => (StatusCode::CREATED, Json(outcome)).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct PreviewRoutineScheduleInput {
    pub schedule: crate::contracts::RoutineSchedule,
    #[serde(default)]
    pub count: Option<usize>,
}

pub async fn preview_routine_schedule(
    State(state): State<AppState>,
    Json(body): Json<PreviewRoutineScheduleInput>,
) -> Response {
    let count = body.count.unwrap_or(3).clamp(1, 10);
    match state.routines.preview_schedule(body.schedule, count) {
        Ok(preview) => Json(preview).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn patch_routine(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<crate::orchestrator::routines::PatchRoutineInput>,
) -> Response {
    match state
        .routines
        .update_routine(crate::orchestrator::routines::RoutineActor::Owner, &id, body)
    {
        Ok(outcome) => Json(outcome).into_response(),
        Err(e) => {
            let msg = e.to_string();
            let status = if msg.contains("未找到定时任务") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            json_err(status, msg)
        }
    }
}

pub async fn delete_routine(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match state
        .routines
        .delete_routine(crate::orchestrator::routines::RoutineActor::Owner, &id)
    {
        Ok(outcome) => Json(json!({
            "deleted": true,
            "id": outcome.routine.id,
            "undo_id": outcome.undo_id,
        }))
        .into_response(),
        Err(e) => {
            let msg = e.to_string();
            let status = if msg.contains("未找到定时任务") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            json_err(status, msg)
        }
    }
}

pub async fn run_routine_now(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match state.routines.run_now(&id, "owner") {
        Ok(run) => (StatusCode::ACCEPTED, Json(json!({ "run": run }))).into_response(),
        Err(e) => {
            let msg = e.to_string();
            let status = if msg.contains("未找到定时任务") {
                StatusCode::NOT_FOUND
            } else if msg.contains("低压保护") {
                StatusCode::SERVICE_UNAVAILABLE
            } else if msg.contains("正在执行中") {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            json_err(status, msg)
        }
    }
}

pub async fn list_routine_runs(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<LimitQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    match state.routines.list_runs(&id, limit) {
        Ok(runs) => Json(json!({ "runs": runs })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

// --- Composio Dynamic Toolkit Directory Search ---

#[derive(Deserialize)]
pub struct ComposioToolkitsQuery {
    pub search: Option<String>,
    pub category: Option<String>,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

pub async fn search_composio_toolkits(
    State(state): State<AppState>,
    Query(q): Query<ComposioToolkitsQuery>,
) -> Response {
    let Some(key) = state
        .vault
        .get_secret(crate::integrations::composio::COMPOSIO_API_KEY_ALIAS)
        .ok()
        .flatten()
    else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "尚未配置 Composio API Key，请先配置密钥后搜索官方应用目录",
        );
    };
    let cfg = state
        .storage
        .with_core_read(core_repo::get_composio_config)
        .unwrap_or_default();
    let existing = state
        .storage
        .with_core_read(core_repo::list_composio_apps)
        .unwrap_or_default();
    let limit = q.limit.unwrap_or(30).clamp(1, 100);

    match crate::integrations::composio::search_toolkits(
        &cfg.base_url,
        key.as_str(),
        q.search.as_deref(),
        q.category.as_deref(),
        limit,
        q.cursor.as_deref(),
        &existing,
    )
    .await
    {
        Ok(result) => Json(result).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

// --- Native Telegram Messaging Channel ---

pub async fn get_telegram_channel(State(state): State<AppState>) -> Response {
    match state.telegram.status_view() {
        Ok(view) => Json(view).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct ConfigureTelegramInput {
    pub bot_token: String,
    pub proxy_url: Option<String>,
    pub default_bot_id: Option<String>,
}

pub async fn configure_telegram_channel(
    State(state): State<AppState>,
    Json(input): Json<ConfigureTelegramInput>,
) -> Response {
    match state
        .telegram
        .configure_token(
            &input.bot_token,
            input.proxy_url.as_deref(),
            input.default_bot_id.as_deref(),
        )
        .await
    {
        Ok(view) => Json(view).into_response(),
        Err(e) => {
            let msg = e.to_string();
            let status = if msg.contains("格式无效") || msg.contains("代理") || msg.contains("不存在") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::BAD_GATEWAY
            };
            json_err(status, msg)
        }
    }
}

pub async fn regenerate_telegram_code(State(state): State<AppState>) -> Response {
    match state.telegram.regenerate_pairing_code() {
        Ok(view) => Json(view).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct PatchTelegramInput {
    pub enabled: Option<bool>,
    pub default_bot_id: Option<String>,
    pub proxy_url: Option<Option<String>>,
}

pub async fn patch_telegram_channel(
    State(state): State<AppState>,
    Json(input): Json<PatchTelegramInput>,
) -> Response {
    match state.telegram.update_settings(
        crate::integrations::telegram_bot::TelegramUpdateSettings {
            enabled: input.enabled,
            default_bot_id: input.default_bot_id,
            proxy_url: input.proxy_url,
        },
    ) {
        Ok(view) => Json(view).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn test_telegram_channel(State(state): State<AppState>) -> Response {
    match state.telegram.send_test_message().await {
        Ok(view) => Json(view).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn delete_telegram_channel(State(state): State<AppState>) -> Response {
    match state.telegram.disconnect() {
        Ok(view) => Json(view).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

// --- Token Usage Statistics & Spend-Guard Budget ---

#[derive(Deserialize)]
pub struct UsageDaysQuery {
    pub days: Option<u32>,
}

pub async fn get_usage_summary(
    State(state): State<AppState>,
    Query(q): Query<UsageDaysQuery>,
) -> Response {
    let days = q.days.unwrap_or(30).clamp(1, 90);
    match state.usage.get_summary(days) {
        Ok(summary) => Json(summary).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn get_usage_budget(State(state): State<AppState>) -> Response {
    match (state.usage.get_budget_config(), state.usage.get_budget_status()) {
        (Ok(budget), Ok(status)) => Json(json!({
            "budget": budget,
            "status": status,
        }))
        .into_response(),
        (Err(e), _) | (_, Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn put_usage_budget(
    State(state): State<AppState>,
    Json(input): Json<crate::contracts::UsageBudgetConfig>,
) -> Response {
    match state.usage.update_budget_config(input, "owner") {
        Ok((budget, status)) => Json(json!({
            "budget": budget,
            "status": status,
        }))
        .into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn export_usage_csv(
    State(state): State<AppState>,
    Query(q): Query<UsageDaysQuery>,
) -> Response {
    let days = q.days.unwrap_or(30).clamp(1, 90);
    match state.usage.export_csv(days) {
        Ok(csv) => {
            let filename = format!("qnap-agent-usage-{days}d.csv");
            let mut resp = axum::response::Response::new(axum::body::Body::from(csv));
            let headers = resp.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                header::HeaderValue::from_static("text/csv; charset=utf-8"),
            );
            if let Ok(val) = header::HeaderValue::from_str(&format!(
                "attachment; filename=\"{filename}\""
            )) {
                headers.insert(header::CONTENT_DISPOSITION, val);
            }
            resp
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn clear_usage_history(State(state): State<AppState>) -> Response {
    match state.usage.clear_history("owner") {
        Ok(deleted) => Json(json!({ "ok": true, "deleted": deleted })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

// --- Portable `.md` Team Package Export / Preview / Import ---

pub async fn export_team_package(
    State(state): State<AppState>,
    Json(req): Json<crate::orchestrator::team_pkg::TeamExportRequest>,
) -> Response {
    match crate::orchestrator::team_pkg::export_team_package(
        &state.storage,
        &state.memory,
        state.vault.as_ref(),
        &state.tools,
        &req,
    ) {
        Ok(res) => Json(res).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct TeamImportPreviewInput {
    pub markdown: String,
}

pub async fn preview_team_import(
    State(state): State<AppState>,
    Json(input): Json<TeamImportPreviewInput>,
) -> Response {
    match crate::orchestrator::team_pkg::preview_team_import(
        &state.storage,
        state.vault.as_ref(),
        &state.tools,
        &input.markdown,
    ) {
        Ok(preview) => Json(preview).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn apply_team_import(
    State(state): State<AppState>,
    Json(req): Json<crate::orchestrator::team_pkg::TeamImportApplyRequest>,
) -> Response {
    match crate::orchestrator::team_pkg::apply_team_import(
        &state.storage,
        &state.memory,
        state.vault.as_ref(),
        &state.tools,
        &req,
    ) {
        Ok(result) => {
            state.bus.emit(
                "team.imported",
                None,
                None,
                json!({
                    "created_bots": result.created_bots.len(),
                    "created_rooms": result.created_rooms.len(),
                    "created_routines": result.created_routines.len(),
                }),
            );
            (StatusCode::CREATED, Json(result)).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}
