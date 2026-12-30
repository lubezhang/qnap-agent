use anyhow::Result;
use async_trait::async_trait;
use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_body_util::BodyExt;
use qnap_agent::adapters::llm::{LlmGateway, LlmRequest, LlmStreamDelta, ProbeResult};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{Authority, ProviderRecord};
use qnap_agent::routes::build_router;
use qnap_agent::storage::core_repo;
use qnap_agent::tools::ToolContext;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tower::ServiceExt;

struct DummyLlm;

#[async_trait]
impl LlmGateway for DummyLlm {
    async fn stream_chat(&self, _req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let _ = tx.send(LlmStreamDelta::Text("ok".into())).await;
        let _ = tx
            .send(LlmStreamDelta::Done {
                finish_reason: "stop".into(),
            })
            .await;
        Ok(())
    }

    async fn probe(&self, _provider: &ProviderRecord, _api_key: Option<&str>) -> ProbeResult {
        ProbeResult {
            ok: true,
            latency_ms: 1,
            message: "ok".into(),
            models: vec![],
        }
    }
}

const MOCK_TOKEN: &str = "qmh-secret-token-999";

fn require_mock_token(headers: &HeaderMap) -> Result<(), (StatusCode, Json<Value>)> {
    let tok = headers
        .get("x-emby-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if tok == MOCK_TOKEN {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "访问令牌无效或已过期" })),
        ))
    }
}

async fn spawn_mock_media_hub() -> String {
    let app = Router::new()
        .route(
            "/api/admin/login",
            post(|Json(body): Json<Value>| async move {
                let u = body.get("username").and_then(Value::as_str).unwrap_or("");
                let p = body.get("password").and_then(Value::as_str).unwrap_or("");
                if u == "admin" && p == "pass123" {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "token": MOCK_TOKEN,
                            "user": { "id": "u1", "username": "admin", "is_admin": true }
                        })),
                    )
                } else {
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "用户名或密码错误" })),
                    )
                }
            }),
        )
        .route(
            "/api/admin/status",
            get(|headers: HeaderMap| async move {
                if let Err(e) = require_mock_token(&headers) {
                    return e;
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "version": "1.2.3",
                        "server_name": "客厅 NAS 影音中心",
                        "user": { "id": "u1", "username": "admin", "is_admin": true },
                        "stats": { "movies": 42, "series": 8, "episodes": 120 }
                    })),
                )
            }),
        )
        .route(
            "/api/admin/dashboard",
            get(|headers: HeaderMap| async move {
                if let Err(e) = require_mock_token(&headers) {
                    return e;
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "server_name": "客厅 NAS 影音中心",
                        "version": "1.2.3",
                        "stats": { "movies": 42, "series": 8, "episodes": 120 },
                        "active_sessions": []
                    })),
                )
            }),
        )
        .route(
            "/api/admin/libraries",
            get(|headers: HeaderMap| async move {
                if let Err(e) = require_mock_token(&headers) {
                    return e;
                }
                (
                    StatusCode::OK,
                    Json(json!([
                        { "id": "lib-movies", "name": "电影", "media_type": "movie", "paths": ["/share/Media/Movies"] }
                    ])),
                )
            }),
        )
        .route(
            "/api/admin/media",
            get(
                |headers: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                    if let Err(e) = require_mock_token(&headers) {
                        return e;
                    }
                    let keyword = q.get("q").cloned().unwrap_or_default();
                    (
                        StatusCode::OK,
                        Json(json!({
                            "total": 1,
                            "items": [{
                                "id": "item-1",
                                "library_id": "lib-movies",
                                "item_type": "Movie",
                                "title": format!("星际穿越 {keyword}").trim().to_string(),
                                "year": 2014,
                                "tmdb_id": "157336"
                            }]
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/admin/media/{id}",
            get(|headers: HeaderMap, Path(id): Path<String>| async move {
                if let Err(e) = require_mock_token(&headers) {
                    return e;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "id": id, "title": "星际穿越", "year": 2014 })),
                )
            }),
        )
        .route(
            "/api/admin/libraries/{id}/scan-path",
            post(
                |headers: HeaderMap, Path(id): Path<String>, Json(body): Json<Value>| async move {
                    if let Err(e) = require_mock_token(&headers) {
                        return e;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "job_id": "scan-1",
                            "library_id": id,
                            "path": body.get("path")
                        })),
                    )
                },
            ),
        )
        .route(
            "/api/admin/audit",
            get(|headers: HeaderMap| async move {
                if let Err(e) = require_mock_token(&headers) {
                    return e;
                }
                (StatusCode::OK, Json(json!({ "total": 0, "items": [] })))
            }),
        )
        .route(
            "/api/admin/metadata/search",
            get(|headers: HeaderMap| async move {
                if let Err(e) = require_mock_token(&headers) {
                    return e;
                }
                (
                    StatusCode::OK,
                    Json(json!([{ "tmdb_id": "157336", "title": "Interstellar", "year": 2014 }])),
                )
            }),
        )
        .route(
            "/api/admin/media/{id}/rematch",
            post(
                |headers: HeaderMap, Path(id): Path<String>, Json(body): Json<Value>| async move {
                    if let Err(e) = require_mock_token(&headers) {
                        return e;
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "id": id, "tmdb_id": body.get("tmdb_id"), "title": "星际穿越" })),
                    )
                },
            ),
        )
        .route(
            "/api/admin/media/{id}/subtitles/summary",
            get(|headers: HeaderMap, Path(id): Path<String>| async move {
                if let Err(e) = require_mock_token(&headers) {
                    return e;
                }
                (
                    StatusCode::OK,
                    Json(json!({ "item_id": id, "total": 1, "missing_zh": 1 })),
                )
            }),
        )
        .route(
            "/api/admin/media/{id}/subtitles/batch-download",
            post(|headers: HeaderMap, Path(id): Path<String>| async move {
                if let Err(e) = require_mock_token(&headers) {
                    return e;
                }
                (
                    StatusCode::ACCEPTED,
                    Json(json!({ "ok": true, "job_id": format!("sub-{id}") })),
                )
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

async fn send_json(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    let req = if let Some(b) = body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, val)
}

#[tokio::test]
async fn media_hub_mcp_connect_tools_and_disconnect() {
    let mock_url = spawn_mock_media_hub().await;
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let cfg = AppConfig::new(tmp.path().join("agent-data"), "127.0.0.1".into(), 0).unwrap();
    let handles = compose_app(cfg.clone(), Some(Arc::new(DummyLlm))).unwrap();
    let state = handles.state.clone();
    let pairing_code = handles.pairing_code.expect("initial pairing code must exist");
    let app = build_router(state.clone());

    // Pair & authenticate owner
    let (st, pair_res) = send_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pairing_code, "password": "OwnerPassword123" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let owner_token = pair_res["token"].as_str().unwrap().to_string();

    // 1. Initial App Center lists builtin-qnap-media-hub with 9 tools & unconfigured status
    let (st, overview) = send_json(
        &app,
        Method::GET,
        "/api/app-center",
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(overview["media_hub_config"]["configured"], false);
    assert_eq!(overview["media_hub_config"]["status"], "unconfigured");
    let mh_service = overview["builtin_mcp_services"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "builtin-qnap-media-hub")
        .expect("builtin-qnap-media-hub should be present");
    assert_eq!(mh_service["tools"].as_array().unwrap().len(), 9);

    // 2. Connect via username + password -> exchanges token, probes server, auto-grants primary bot
    let (st, saved) = send_json(
        &app,
        Method::PUT,
        "/api/app-center/media-hub/config",
        Some(&owner_token),
        Some(json!({
            "base_url": mock_url,
            "username": "admin",
            "password": "pass123"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(saved["probe_error"].is_null());
    assert_eq!(saved["overview"]["media_hub_config"]["configured"], true);
    assert_eq!(saved["overview"]["media_hub_config"]["status"], "connected");
    assert_eq!(
        saved["overview"]["media_hub_config"]["server_name"],
        "客厅 NAS 影音中心"
    );
    assert_eq!(saved["overview"]["media_hub_config"]["server_version"], "1.2.3");
    // Ensure token & password never leak in response
    let raw_saved = saved.to_string();
    assert!(!raw_saved.contains(MOCK_TOKEN));
    assert!(!raw_saved.contains("pass123"));

    // Verify auto-granted to xiaozhi
    let xiaozhi = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, "xiaozhi"))
        .unwrap()
        .unwrap();
    assert!(xiaozhi.allowed_tools.iter().any(|t| t == "media_hub_overview"));
    assert!(xiaozhi.allowed_tools.iter().any(|t| t == "media_hub_scan"));

    // 3. Test re-probe endpoint
    let (st, tested) = send_json(
        &app,
        Method::POST,
        "/api/app-center/media-hub/test",
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(tested["probe_error"].is_null());

    // 4. Execute all 9 QnapMediaHub tools through ToolRegistry
    let ctx = ToolContext {
        cfg: state.cfg.clone(),
        storage: state.storage.clone(),
        vault: state.vault.clone(),
        memory: state.memory.clone(),
        broker: state.broker.clone(),
        undo: state.undo.clone(),
        bus: state.bus.clone(),
        bot: xiaozhi,
        thread_id: "thread-main-xiaozhi".into(),
        assignment_id: "assign-1".into(),
        authority: Authority::Owner,
        delegation_chain: vec!["xiaozhi".into()],
        coordinator: None,
        routines: None,
    };

    let out = state
        .tools
        .get("media_hub_overview")
        .unwrap()
        .execute(&ctx, json!({ "days": 7 }))
        .await
        .unwrap();
    assert!(out.content.contains("客厅 NAS 影音中心"));

    let out = state
        .tools
        .get("media_hub_libraries")
        .unwrap()
        .execute(&ctx, json!({}))
        .await
        .unwrap();
    assert!(out.content.contains("lib-movies"));

    let out = state
        .tools
        .get("media_hub_search")
        .unwrap()
        .execute(&ctx, json!({ "q": "2014", "limit": 10 }))
        .await
        .unwrap();
    assert!(out.content.contains("星际穿越"));

    let out = state
        .tools
        .get("media_hub_detail")
        .unwrap()
        .execute(&ctx, json!({ "media_id": "item-1" }))
        .await
        .unwrap();
    assert!(out.content.contains("item-1"));

    let out = state
        .tools
        .get("media_hub_scan")
        .unwrap()
        .execute(
            &ctx,
            json!({ "library_id": "lib-movies", "sub_path": "/share/Media/Movies/New" }),
        )
        .await
        .unwrap();
    assert!(out.content.contains("scan-1"));
    assert_eq!(
        out.outward_tag.as_deref(),
        Some("media_hub:scan_path:lib-movies")
    );

    let out = state
        .tools
        .get("media_hub_audit")
        .unwrap()
        .execute(&ctx, json!({ "tab": "unmatched" }))
        .await
        .unwrap();
    let audit_val: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(audit_val["total"], 0);

    let out = state
        .tools
        .get("media_hub_metadata_search")
        .unwrap()
        .execute(&ctx, json!({ "q": "Interstellar", "year": 2014 }))
        .await
        .unwrap();
    assert!(out.content.contains("157336"));

    let out = state
        .tools
        .get("media_hub_rematch")
        .unwrap()
        .execute(&ctx, json!({ "media_id": "item-1", "tmdb_id": "157336" }))
        .await
        .unwrap();
    assert!(out.content.contains("157336"));

    let out = state
        .tools
        .get("media_hub_subtitles")
        .unwrap()
        .execute(&ctx, json!({ "media_id": "item-1", "action": "summary" }))
        .await
        .unwrap();
    assert!(out.content.contains("missing_zh"));

    let out = state
        .tools
        .get("media_hub_subtitles")
        .unwrap()
        .execute(
            &ctx,
            json!({ "media_id": "item-1", "action": "batch_download" }),
        )
        .await
        .unwrap();
    assert!(out.content.contains("sub-item-1"));

    // 5. Disconnect removes secret from vault and blocks subsequent tool calls with clear guidance
    let (st, disc) = send_json(
        &app,
        Method::DELETE,
        "/api/app-center/media-hub/config",
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(disc["media_hub_config"]["configured"], false);
    assert_eq!(disc["media_hub_config"]["status"], "unconfigured");

    let err = state
        .tools
        .get("media_hub_overview")
        .unwrap()
        .execute(&ctx, json!({}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("尚未连接 QnapMediaHub"));
}
