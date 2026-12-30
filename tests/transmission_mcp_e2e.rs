#![recursion_limit = "256"]

use anyhow::Result;
use async_trait::async_trait;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use http_body_util::BodyExt;
use qnap_agent::adapters::llm::{LlmGateway, LlmRequest, LlmStreamDelta, ProbeResult};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{Authority, ProviderRecord, ToolRisk};
use qnap_agent::routes::build_router;
use qnap_agent::storage::core_repo;
use qnap_agent::tools::ToolContext;
use serde_json::{Value, json};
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

const MOCK_USER: &str = "ptadmin";
const MOCK_PASS: &str = "secret-pt-pass-999";
const MOCK_SESSION_ID: &str = "tr-session-abc123";

async fn spawn_mock_transmission() -> String {
    let expected_auth = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{MOCK_USER}:{MOCK_PASS}"))
    );

    let app = Router::new().route(
        "/transmission/rpc",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let expected_auth = expected_auth.clone();
            async move {
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth != expected_auth {
                    return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
                }

                let sid = headers
                    .get("x-transmission-session-id")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if sid != MOCK_SESSION_ID {
                    let mut resp =
                        (StatusCode::CONFLICT, "409 Conflict: Invalid Session ID").into_response();
                    resp.headers_mut().insert(
                        "x-transmission-session-id",
                        HeaderValue::from_static(MOCK_SESSION_ID),
                    );
                    return resp;
                }

                let method = body.get("method").and_then(Value::as_str).unwrap_or("");
                let args = body.get("arguments").cloned().unwrap_or_else(|| json!({}));

                let resp_args = match method {
                    "session-get" => json!({
                        "version": "4.0.6 (38c164933e)",
                        "rpc-version": 17,
                        "download-dir": "/share/CACHEDEV5_DATA/PT/Downloads",
                        "incomplete-dir-enabled": true,
                        "incomplete-dir": "/share/CACHEDEV5_DATA/PT/Incomplete",
                        "rename-partial-files": true,
                        "start-added-torrents": true,
                        "speed-limit-down-enabled": false,
                        "speed-limit-down": 50000,
                        "speed-limit-up-enabled": true,
                        "speed-limit-up": 8000,
                        "alt-speed-enabled": false,
                        "alt-speed-down": 5000,
                        "alt-speed-up": 2000,
                        "alt-speed-time-enabled": false,
                        "alt-speed-time-begin": 540,
                        "alt-speed-time-end": 1020,
                        "alt-speed-time-day": 127,
                        "peer-port": 51413,
                        "peer-port-random-on-start": false,
                        "port-forwarding-enabled": true,
                        "encryption": "preferred",
                        "peer-limit-global": 200,
                        "peer-limit-per-torrent": 50,
                        "dht-enabled": false,
                        "pex-enabled": false,
                        "lpd-enabled": false,
                        "utp-enabled": true,
                        "download-queue-enabled": true,
                        "download-queue-size": 5,
                        "seed-queue-enabled": false,
                        "seed-queue-size": 10,
                        "queue-stalled-enabled": true,
                        "queue-stalled-minutes": 30,
                        "seedRatioLimited": false,
                        "seedRatioLimit": 2.0,
                        "idle-seeding-limit-enabled": false,
                        "idle-seeding-limit": 30,
                        "blocklist-enabled": false,
                        "blocklist-size": 0,
                        "blocklist-url": ""
                    }),
                    "session-stats" => json!({
                        "torrentCount": 2,
                        "activeTorrentCount": 1,
                        "pausedTorrentCount": 1,
                        "downloadSpeed": 10485760,
                        "uploadSpeed": 2097152,
                        "current-stats": {
                            "downloadedBytes": 5368709120_i64,
                            "uploadedBytes": 21474836480_i64,
                            "filesAdded": 2,
                            "secondsActive": 7200
                        },
                        "cumulative-stats": {
                            "downloadedBytes": 107374182400_i64,
                            "uploadedBytes": 536870912000_i64,
                            "filesAdded": 120,
                            "secondsActive": 360000
                        }
                    }),
                    "free-space" => json!({
                        "path": args.get("path").and_then(Value::as_str).unwrap_or("/share/CACHEDEV5_DATA/PT"),
                        "size-bytes": 4398046511104_i64
                    }),
                    "port-test" => json!({ "port-is-open": true }),
                    "blocklist-update" => json!({ "blocklist-size": 42000 }),
                    "session-set" => json!({}),
                    "torrent-get" => json!({
                        "torrents": [
                            {
                                "id": 101,
                                "hashString": "aaaabbbbccccddddeeeeffff0000111122223333",
                                "name": "Interstellar.2014.2160p.UHD.BluRay.REMUX",
                                "status": 6,
                                "percentDone": 1.0,
                                "totalSize": 68719476736_i64,
                                "sizeWhenDone": 68719476736_i64,
                                "leftUntilDone": 0,
                                "downloadedEver": 68719476736_i64,
                                "uploadedEver": 274877906944_i64,
                                "uploadRatio": 4.0,
                                "rateDownload": 0,
                                "rateUpload": 2097152,
                                "eta": -1,
                                "downloadDir": "/share/CACHEDEV5_DATA/PT/Movies",
                                "isPrivate": true,
                                "labels": ["PT", "4K"],
                                "addedDate": 1700000200,
                                "doneDate": 1700003600,
                                "activityDate": 1700010000,
                                "secondsSeeding": 86400,
                                "queuePosition": 0,
                                "bandwidthPriority": 1,
                                "downloadLimited": false,
                                "downloadLimit": 0,
                                "uploadLimited": false,
                                "uploadLimit": 0,
                                "honorsSessionLimits": true,
                                "seedRatioMode": 0,
                                "seedRatioLimit": 2.0,
                                "seedIdleMode": 0,
                                "seedIdleLimit": 30,
                                "peer-limit": 50,
                                "peersConnected": 4,
                                "peersSendingToUs": 0,
                                "peersGettingFromUs": 2,
                                "error": 0,
                                "errorString": "",
                                "files": [
                                    {"name": "Interstellar.2014/Interstellar.mkv", "length": 68710000000_i64, "bytesCompleted": 68710000000_i64},
                                    {"name": "Interstellar.2014/Extras.mkv", "length": 9476736_i64, "bytesCompleted": 0}
                                ],
                                "fileStats": [
                                    {"wanted": true, "priority": 1},
                                    {"wanted": false, "priority": -1}
                                ],
                                "trackerStats": [
                                    {
                                        "id": 0,
                                        "tier": 0,
                                        "host": "https://kp.m-team.cc:443",
                                        "announce": "https://kp.m-team.cc/announce.php?passkey=TOP_SECRET_PASSKEY_DO_NOT_LEAK",
                                        "seederCount": 88,
                                        "leecherCount": 3,
                                        "lastAnnounceSucceeded": true,
                                        "lastAnnounceResult": "Success"
                                    }
                                ],
                                "peers": [
                                    {
                                        "address": "1.2.3.4",
                                        "clientName": "qBittorrent 4.6.7",
                                        "progress": 0.42,
                                        "rateToClient": 0,
                                        "rateToPeer": 1048576,
                                        "isEncrypted": true
                                    }
                                ]
                            }
                        ]
                    }),
                    "torrent-add" => json!({
                        "torrent-added": {
                            "id": 102,
                            "name": "Dune.Part.Two.2024.2160p",
                            "hashString": "1111222233334444555566667777888899990000"
                        }
                    }),
                    "torrent-start"
                    | "torrent-start-now"
                    | "torrent-stop"
                    | "torrent-verify"
                    | "torrent-reannounce"
                    | "queue-move-top"
                    | "torrent-remove"
                    | "torrent-set"
                    | "torrent-set-location" => json!({}),
                    "torrent-rename-path" => json!({
                        "id": 101,
                        "path": args.get("path").and_then(Value::as_str).unwrap_or("old"),
                        "name": args.get("name").and_then(Value::as_str).unwrap_or("new")
                    }),
                    other => {
                        return (
                            StatusCode::OK,
                            Json(json!({ "result": format!("unknown method {other}") })),
                        )
                            .into_response();
                    }
                };

                (
                    StatusCode::OK,
                    Json(json!({
                        "result": "success",
                        "arguments": resp_args
                    })),
                )
                    .into_response()
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

async fn http_call(
    app: &Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, HeaderMap) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    let req = if let Some(b) = body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp: Response = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
    (status, json, headers)
}

#[tokio::test]
async fn transmission_mcp_end_to_end() {
    let mock_url = spawn_mock_transmission().await;
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let cfg = AppConfig::new(tmp.path().join("agent-data"), "127.0.0.1".into(), 0).unwrap();
    let handles = compose_app(cfg.clone(), Some(Arc::new(DummyLlm))).unwrap();
    let state = handles.state.clone();
    let app = build_router(state.clone());

    // 1. Pair to obtain owner session cookie
    let (st, _, hdrs) = http_call(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": handles.pairing_code, "password": "owner-password-123" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = hdrs
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // 2. Save Transmission RPC config (triggers 409 handshake + Basic Auth + probe)
    let (st, body, _) = http_call(
        &app,
        Method::PUT,
        "/api/app-center/transmission/config",
        Some(&cookie),
        Some(json!({
            "base_url": mock_url,
            "rpc_path": "/transmission/rpc",
            "username": MOCK_USER,
            "password": MOCK_PASS
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(body["probe_error"].is_null());
    let tr_view = &body["overview"]["transmission_config"];
    assert_eq!(tr_view["configured"], true);
    assert_eq!(tr_view["status"], "connected");
    assert_eq!(tr_view["has_password"], true);
    assert_eq!(tr_view["rpc_version"], 17);
    assert_eq!(tr_view["download_dir"], "/share/CACHEDEV5_DATA/PT/Downloads");

    // Ensure password is never leaked in overview JSON
    let body_str = body.to_string();
    assert!(!body_str.contains(MOCK_PASS));

    // Ensure primary bot `xiaozhi` was auto-granted all Transmission tools
    let primary_bot = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, "xiaozhi"))
        .unwrap()
        .unwrap();
    assert!(primary_bot
        .allowed_tools
        .iter()
        .any(|t| t == "transmission_overview"));

    // 3. Test connection endpoint
    let (st, test_body, _) = http_call(
        &app,
        Method::POST,
        "/api/app-center/transmission/test",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(test_body["probe_error"].is_null());

    // 4. Execute all 10 Transmission MCP tools
    let ctx = ToolContext {
        cfg: cfg.clone(),
        storage: state.storage.clone(),
        vault: state.vault.clone(),
        memory: state.memory.clone(),
        broker: state.broker.clone(),
        undo: state.undo.clone(),
        bus: state.bus.clone(),
        bot: primary_bot,
        thread_id: "t-tr".into(),
        assignment_id: "a-tr".into(),
        authority: Authority::Owner,
        delegation_chain: vec!["xiaozhi".into()],
        coordinator: None,
        routines: None,
    };

    // (1) transmission_overview
    let out = state
        .tools
        .get("transmission_overview")
        .unwrap()
        .execute(&ctx, json!({}))
        .await
        .unwrap();
    let ov: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(ov["counts"]["total"], 2);
    assert_eq!(ov["server"]["free_space_gb"], 4096.0);

    // (2) transmission_list (with tracker filter & passkey scrub check)
    let out = state
        .tools
        .get("transmission_list")
        .unwrap()
        .execute(&ctx, json!({ "status": "seeding", "tracker": "m-team" }))
        .await
        .unwrap();
    assert!(!out.content.contains("TOP_SECRET_PASSKEY_DO_NOT_LEAK"));
    let list: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(list["matched"], 1);
    assert_eq!(list["torrents"][0]["tracker"], "kp.m-team.cc");

    // (3) transmission_detail (files + trackers + peers, passkey scrubbed)
    let out = state
        .tools
        .get("transmission_detail")
        .unwrap()
        .execute(&ctx, json!({ "id": 101, "include_peers": true }))
        .await
        .unwrap();
    assert!(!out.content.contains("TOP_SECRET_PASSKEY_DO_NOT_LEAK"));
    let detail: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(detail["files"]["total"], 2);
    assert_eq!(detail["files"]["unwanted_count"], 1);
    assert_eq!(detail["trackers"][0]["host"], "kp.m-team.cc");
    assert_eq!(detail["peers"][0]["client"], "qBittorrent 4.6.7");

    // (4) transmission_add
    let out = state
        .tools
        .get("transmission_add")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "magnet_or_url": "magnet:?xt=urn:btih:1111222233334444555566667777888899990000",
                "labels": ["PT", "Movie"],
                "paused": false
            }),
        )
        .await
        .unwrap();
    let added: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(added["status"], "added");
    assert_eq!(added["id"], 102);

    // (5) transmission_action (reannounce + queue_top)
    let out = state
        .tools
        .get("transmission_action")
        .unwrap()
        .execute(&ctx, json!({ "action": "reannounce", "ids": [101] }))
        .await
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&out.content).unwrap()["ok"], true);

    // (6) transmission_update (labels + upload limit + tracker replace)
    let out = state
        .tools
        .get("transmission_update")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "ids": [101],
                "upload_limited": true,
                "upload_limit_kb": 4096,
                "labels": ["PT", "Keep"]
            }),
        )
        .await
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&out.content).unwrap()["ok"], true);

    // (7) transmission_files (set_files, move_location, rename_path)
    let files_tool = state.tools.get("transmission_files").unwrap();
    let out = files_tool
        .execute(
            &ctx,
            json!({ "action": "set_files", "id": 101, "files_unwanted": [1], "priority_high": [0] }),
        )
        .await
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&out.content).unwrap()["ok"], true);

    let out = files_tool
        .execute(
            &ctx,
            json!({ "action": "move_location", "id": 101, "location": "/share/CACHEDEV5_DATA/Media/Movies", "move_data": true }),
        )
        .await
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&out.content).unwrap()["ok"], true);

    let out = files_tool
        .execute(
            &ctx,
            json!({ "action": "rename_path", "id": 101, "path": "Interstellar.2014", "new_name": "Interstellar (2014)" }),
        )
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&out.content).unwrap()["name"],
        "Interstellar (2014)"
    );

    // (8) transmission_session_get (with port_test and check_path)
    let out = state
        .tools
        .get("transmission_session_get")
        .unwrap()
        .execute(
            &ctx,
            json!({ "port_test": true, "check_path": "/share/CACHEDEV5_DATA/PT" }),
        )
        .await
        .unwrap();
    let sess: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(sess["network_and_pt"]["port_is_open"], true);
    assert_eq!(sess["network_and_pt"]["dht_enabled"], false);
    assert_eq!(sess["checked_path_space"]["free_gb"], 4096.0);

    // (9) transmission_session_set (with blocklist update)
    let out = state
        .tools
        .get("transmission_session_set")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "alt_speed_enabled": true,
                "dht_enabled": false,
                "pex_enabled": false,
                "update_blocklist": true
            }),
        )
        .await
        .unwrap();
    let sset: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(sset["ok"], true);
    assert_eq!(sset["blocklist_size"], 42000);

    // (10) transmission_remove (must be PhysicalDelete risk tier!)
    let remove_tool = state.tools.get("transmission_remove").unwrap();
    assert_eq!(remove_tool.spec().risk, ToolRisk::PhysicalDelete);
    let out = remove_tool
        .execute(&ctx, json!({ "ids": [102], "delete_local_data": false }))
        .await
        .unwrap();
    let rem: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(rem["removed_count"], 1);
    assert_eq!(rem["delete_local_data"], false);

    // 5. Disconnect clears secret and resets status
    let (st, disc, _) = http_call(
        &app,
        Method::DELETE,
        "/api/app-center/transmission/config",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(disc["transmission_config"]["configured"], false);
    assert_eq!(disc["transmission_config"]["has_password"], false);
    assert_eq!(disc["transmission_config"]["status"], "unconfigured");
}
