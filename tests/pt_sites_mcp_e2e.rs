use anyhow::Result;
use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Query;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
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
use std::sync::{Arc, Mutex};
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

const MOCK_COOKIE: &str = "c_secure_uid=4242; c_secure_pass=SECRETCOOKIEVALUE998877; c_secure_ssl=1";
const MOCK_PASSKEY_IN_TORRENT: &str = "TOPSECRETPASSKEY123456";

fn build_mock_torrent_bytes() -> Vec<u8> {
    let pieces = vec![0x5Au8; 20];
    let announce = format!("https://tracker.pthome.mock/announce?passkey={MOCK_PASSKEY_IN_TORRENT}");
    let mut info = Vec::new();
    info.extend_from_slice(
        b"d6:lengthi1048576e4:name26:Oppenheimer.2023.4K.MKV.ts12:piece lengthi1048576e6:pieces20:",
    );
    info.extend_from_slice(&pieces);
    info.push(b'e');

    let mut out = Vec::new();
    out.extend_from_slice(format!("d8:announce{}:{announce}4:info", announce.len()).as_bytes());
    out.extend_from_slice(&info);
    out.push(b'e');
    out
}

fn check_cookie(headers: &HeaderMap) -> bool {
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.contains("SECRETCOOKIEVALUE998877"))
}

async fn spawn_mock_pt_site() -> String {
    let app = Router::new()
        .route(
            "/index.php",
            get(|headers: HeaderMap| async move {
                if !check_cookie(&headers) {
                    return (StatusCode::UNAUTHORIZED, Html("<html><body>登录已失效</body></html>"))
                        .into_response();
                }
                Html(
                    r#"<!doctype html><html><head><title>PTHome</title></head><body>
                    <div id="info_block">
                        欢迎回来 <a href="/userdetails.php?id=4242">pt_tester</a>
                        <a href="/logout.php">退出</a>
                    </div>
                    </body></html>"#,
                )
                .into_response()
            }),
        )
        .route(
            "/userdetails.php",
            get(|headers: HeaderMap| async move {
                if !check_cookie(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Html(
                    r#"<!doctype html><html><body>
                    <table>
                        <tr><td class="rowhead">等级</td><td class="rowfollow">Power User</td></tr>
                        <tr><td class="rowhead">上传量</td><td class="rowfollow">2.50 TiB</td></tr>
                        <tr><td class="rowhead">下载量</td><td class="rowfollow">500.00 GiB</td></tr>
                        <tr><td class="rowhead">分享率</td><td class="rowfollow">5.12</td></tr>
                        <tr><td class="rowhead">魔力值</td><td class="rowfollow"><a href="/mybonus.php">12345.6</a> (+12.5/h)</td></tr>
                        <tr><td class="rowhead">当前做种</td><td class="rowfollow">42</td></tr>
                    </table>
                    </body></html>"#,
                )
                .into_response()
            }),
        )
        .route(
            "/torrents.php",
            get(|headers: HeaderMap, Query(_q): Query<HashMap<String, String>>| async move {
                if !check_cookie(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Html(format!(
                    r#"<!doctype html><html><body>
                    <div id="info_block">
                        <a href="/userdetails.php?id=4242">pt_tester</a>
                        <a href="/logout.php">退出</a>
                    </div>
                    <table class="torrents">
                        <tr>
                            <th>类型</th>
                            <th>标题</th>
                            <th>发布时间</th>
                            <th>大小</th>
                            <th>做种</th>
                            <th>下载</th>
                        </tr>
                        <tr>
                            <td>电影</td>
                            <td>
                                <a href="/details.php?id=1001"><b>Oppenheimer 2023 1080p BluRay</b></a>
                                <span class="halfdown">50%</span>
                                <br>奥本海默 蓝光版 passkey=leaked123 SECRETCOOKIEVALUE998877
                            </td>
                            <td><span title="2026-12-20 20:00:00">2天前</span></td>
                            <td>15.00 GiB</td>
                            <td>120</td>
                            <td>5</td>
                        </tr>
                        <tr>
                            <td>电影</td>
                            <td>
                                <a href="/details.php?id=1002"><b>Oppenheimer 2023 2160p UHD REMUX</b></a>
                                <span class="twoupfree">2X Free</span>
                                <span class="tag">中字</span>
                                <br>奥本海默 4K 原盘无损音轨
                            </td>
                            <td><span title="2026-12-21 21:00:00">1天前</span></td>
                            <td>68.50 GiB</td>
                            <td>88</td>
                            <td>12</td>
                        </tr>
                    </table>
                    <a href="/torrents.php?search=Oppenheimer&amp;page=1">下一页</a>
                    </body></html>"#
                ))
                .into_response()
            }),
        )
        .route(
            "/details.php",
            get(|headers: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                if !check_cookie(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                let id = q.get("id").cloned().unwrap_or_default();
                if id != "1002" {
                    return Html("<html><body><h1></h1></body></html>").into_response();
                }
                Html(
                    r#"<!doctype html><html><body>
                    <h1>Oppenheimer 2023 2160p UHD REMUX</h1>
                    <div class="promotion">2X Free</div>
                    <div>大小: 68.50 GiB 做种: 88 下载: 12</div>
                    </body></html>"#,
                )
                .into_response()
            }),
        )
        .route(
            "/viewfilelist.php",
            get(|headers: HeaderMap| async move {
                if !check_cookie(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Html(
                    r#"<!doctype html><html><body>
                    <table>
                        <tr><td>文件名</td><td>大小</td></tr>
                        <tr><td>Oppenheimer.2023.2160p.mkv</td><td>68.40 GiB</td></tr>
                        <tr><td>Oppenheimer.2023.chs.ass</td><td>128.00 KiB</td></tr>
                    </table>
                    </body></html>"#,
                )
                .into_response()
            }),
        )
        .route(
            "/download.php",
            get(|headers: HeaderMap| async move {
                if !check_cookie(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                let bytes = build_mock_torrent_bytes();
                let mut resp = Response::new(Body::from(bytes));
                resp.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/x-bittorrent"),
                );
                resp
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

async fn spawn_mock_transmission(received_metainfo: Arc<Mutex<Option<String>>>) -> String {
    let app = Router::new().route(
        "/transmission/rpc",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let received_metainfo = received_metainfo.clone();
            async move {
                let sid = headers
                    .get("x-transmission-session-id")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if sid != "pt-e2e-sid" {
                    let mut resp = (StatusCode::CONFLICT, "409").into_response();
                    resp.headers_mut().insert(
                        "x-transmission-session-id",
                        HeaderValue::from_static("pt-e2e-sid"),
                    );
                    return resp;
                }
                let method = body["method"].as_str().unwrap_or("");
                match method {
                    "session-get" => Json(json!({
                        "result": "success",
                        "arguments": {
                            "version": "4.0.5",
                            "rpc-version": 17,
                            "download-dir": "/share/Download"
                        }
                    }))
                    .into_response(),
                    "session-stats" => Json(json!({
                        "result": "success",
                        "arguments": {
                            "torrentCount": 1,
                            "activeTorrentCount": 1,
                            "pausedTorrentCount": 0
                        }
                    }))
                    .into_response(),
                    "free-space" => Json(json!({
                        "result": "success",
                        "arguments": { "size-bytes": 100000000000i64 }
                    }))
                    .into_response(),
                    "torrent-add" => {
                        let meta = body["arguments"]["metainfo"]
                            .as_str()
                            .map(str::to_string);
                        *received_metainfo.lock().unwrap() = meta;
                        Json(json!({
                            "result": "success",
                            "arguments": {
                                "torrent-added": {
                                    "id": 77,
                                    "name": "Oppenheimer.2023.4K.MKV.ts",
                                    "hashString": "mockhash"
                                }
                            }
                        }))
                        .into_response()
                    }
                    _ => Json(json!({ "result": "unknown method" })).into_response(),
                }
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

async fn send_json(
    app: &Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    let req = if let Some(b) = body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&b).unwrap()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val)
}

#[tokio::test]
async fn pt_sites_mcp_full_flow() {
    let pt_origin = spawn_mock_pt_site().await;
    let received_metainfo = Arc::new(Mutex::new(None));
    let tr_origin = spawn_mock_transmission(received_metainfo.clone()).await;

    let base_tmp = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let tmp = tempfile::tempdir_in(&base_tmp).unwrap();
    let cfg = AppConfig::new(tmp.path().join("agent-data"), "127.0.0.1".into(), 0).unwrap();
    let handles = compose_app(cfg.clone(), Some(Arc::new(DummyLlm))).unwrap();
    let state = handles.state.clone();
    let app = build_router(state.clone());

    // Pair session
    let pairing_code = handles.pairing_code.clone();
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/pair")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({ "pairing_code": pairing_code, "password": "owner-password-123" })).unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let session_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // 1. Configure Transmission so we can test zero-passkey-leak push
    let (st, _) = send_json(
        &app,
        Method::PUT,
        "/api/app-center/transmission/config",
        Some(&session_cookie),
        Some(json!({ "base_url": tr_origin })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 2. Upsert PT site via App Center API
    let (st, val) = send_json(
        &app,
        Method::PUT,
        "/api/app-center/pt-sites/sites",
        Some(&session_cookie),
        Some(json!({
            "id": "pthome",
            "name": "PTHome 测试",
            "profile": "pthome",
            "origin": pt_origin,
            "cookie": MOCK_COOKIE,
            "expected_account_id": "4242",
            "allow_export": true,
            "enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "upsert response: {val}");
    assert!(val["probe_error"].is_null());
    let serialized = serde_json::to_string(&val).unwrap();
    assert!(
        !serialized.contains("SECRETCOOKIEVALUE998877"),
        "Cookie must never be returned in API response"
    );
    assert_eq!(val["overview"]["pt_sites_config"]["connected_count"], 1);
    assert_eq!(
        val["overview"]["pt_sites_config"]["sites"][0]["last_username"],
        "pt_tester"
    );

    // 3. Test site endpoint
    let (st, test_val) = send_json(
        &app,
        Method::POST,
        "/api/app-center/pt-sites/sites/pthome/test",
        Some(&session_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(test_val["probe_error"].is_null());

    // 4. Invoke all 7 built-in PT tools via ToolRegistry
    let bot = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, "xiaozhi"))
        .unwrap()
        .unwrap();
    let ctx = ToolContext {
        cfg,
        storage: state.storage.clone(),
        vault: state.vault.clone(),
        memory: state.memory.clone(),
        broker: state.broker.clone(),
        undo: state.undo.clone(),
        bus: state.bus.clone(),
        bot,
        thread_id: "t-pt".into(),
        assignment_id: "a-pt".into(),
        authority: Authority::Owner,
        delegation_chain: vec!["xiaozhi".into()],
        coordinator: None,
        routines: None,
    };

    // pt_sites_list
    let out = state
        .tools
        .get("pt_sites_list")
        .unwrap()
        .execute(&ctx, json!({}))
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["count"], 1);
    assert_eq!(v["sites"][0]["site_id"], "pthome");
    assert_eq!(v["sites"][0]["allow_torrent_info"], true);

    // pt_sites_describe
    let out = state
        .tools
        .get("pt_sites_describe")
        .unwrap()
        .execute(&ctx, json!({ "site_id": "pthome" }))
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert!(v["categories"]["cat"].as_array().unwrap().len() >= 10);

    // pt_sites_account
    let out = state
        .tools
        .get("pt_sites_account")
        .unwrap()
        .execute(&ctx, json!({ "site_id": "pthome" }))
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["account_id"], "4242");
    assert_eq!(v["username"], "pt_tester");
    assert_eq!(v["level"], "Power User");
    assert_eq!(v["ratio"], 5.12);
    assert_eq!(v["bonus"], 12345.6);
    assert_eq!(v["seeding_count"], 42);

    // pt_sites_search (with promotion sort + cookie/passkey redaction check)
    let out = state
        .tools
        .get("pt_sites_search")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "query": "Oppenheimer",
                "sort": [{ "field": "promotion", "direction": "asc" }]
            }),
        )
        .await
        .unwrap();
    assert!(
        !out.content.contains("SECRETCOOKIEVALUE998877"),
        "Cookie secret must be redacted from search output"
    );
    assert!(
        !out.content.contains("leaked123"),
        "Passkey must be redacted from search output"
    );
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["succeeded"], 1);
    let items = v["results"][0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    // Free item (1002) should be sorted first
    assert_eq!(items[0]["torrent_id"], "1002");
    assert_eq!(items[0]["promotion"], "2X FREE");
    assert_eq!(items[1]["torrent_id"], "1001");

    // pt_sites_detail with file_summary + default torrent_info (zero passkey leak!)
    let out = state
        .tools
        .get("pt_sites_detail")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "site_id": "pthome",
                "torrent_id": "1002",
                "include_file_summary": true
            }),
        )
        .await
        .unwrap();
    assert!(!out.content.contains(MOCK_PASSKEY_IN_TORRENT));
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["torrent_id"], "1002");
    assert_eq!(v["file_summary"]["file_count"], 2);
    assert!(
        v["torrent_info"]["torrent_ref"]
            .as_str()
            .is_some_and(|s| s.starts_with("pt-export://"))
    );
    assert_eq!(v["torrent_info"]["tracker_hosts"][0], "tracker.pthome.mock");

    // pt_sites_files
    let out = state
        .tools
        .get("pt_sites_files")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "site_id": "pthome",
                "torrent_id": "1002",
                "limit": 1
            }),
        )
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["total_count"], 2);
    assert_eq!(v["returned"], 1);
    assert_eq!(v["has_more"], true);
    assert_eq!(v["files"][0]["path"], "Oppenheimer.2023.2160p.mkv");

    // pt_sites_torrent_info (read-only metadata, zero passkey leak, never calls Transmission)
    let out = state
        .tools
        .get("pt_sites_torrent_info")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "site_id": "pthome",
                "torrent_id": "1002",
                "include_files": true
            }),
        )
        .await
        .unwrap();
    assert!(
        !out.content.contains(MOCK_PASSKEY_IN_TORRENT),
        "Torrent passkey must never leak to LLM tool output"
    );
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["name"], "Oppenheimer.2023.4K.MKV.ts");
    assert_eq!(v["info_hash"].as_str().unwrap().len(), 40);
    assert_eq!(v["tracker_hosts"][0], "tracker.pthome.mock");
    assert_eq!(v["files"][0]["path"], "Oppenheimer.2023.4K.MKV.ts");
    let torrent_ref = v["torrent_ref"].as_str().expect("should return torrent_ref");
    assert!(torrent_ref.starts_with("pt-export://"));
    // PT sites MCP must NOT touch Transmission
    assert!(received_metainfo.lock().unwrap().is_none());

    // Independent Transmission MCP tool consumes torrent_ref cleanly without passkey exposure
    let tr_out = state
        .tools
        .get("transmission_add")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "torrent_ref": torrent_ref,
                "paused": true
            }),
        )
        .await
        .unwrap();
    assert!(!tr_out.content.contains(MOCK_PASSKEY_IN_TORRENT));
    assert!(received_metainfo.lock().unwrap().is_some());

    // 5. Delete PT site and verify cleanup
    let (st, del_val) = send_json(
        &app,
        Method::DELETE,
        "/api/app-center/pt-sites/sites/pthome",
        Some(&session_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_val["pt_sites_config"]["site_count"], 0);
    assert!(!state.vault.has_secret("pt_site_cookie_pthome"));
}

async fn spawn_mock_unit3d_site() -> String {
    let app = Router::new()
        .route(
            "/api/user",
            get(|headers: HeaderMap| async move {
                let ok = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v == "Bearer UNIT3D_SECRET_TOKEN_9999");
                if !ok {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "username": "dp_tester",
                    "group": "Uploader",
                    "uploaded": "1.5 TiB",
                    "downloaded": "250 GiB",
                    "ratio": "6.14",
                    "seedbonus": 8888.5,
                    "seeding": 19
                }))
                .into_response()
            }),
        )
        .route(
            "/api/torrents/filter",
            get(|headers: HeaderMap| async move {
                let ok = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v == "Bearer UNIT3D_SECRET_TOKEN_9999");
                if !ok {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "data": [{
                        "id": 9001,
                        "attributes": {
                            "name": "Dune.Part.Two.2024.2160p.UHD.BluRay UNIT3D_SECRET_TOKEN_9999",
                            "size": 75161927680u64,
                            "seeders": 64,
                            "leechers": 4,
                            "created_at": "2026-12-20T10:00:00Z",
                            "category": "Movies",
                            "type": "Full Disc",
                            "resolution": "2160p",
                            "freeleech": "100%",
                            "double_upload": true
                        }
                    }],
                    "meta": { "current_page": 1, "last_page": 1 }
                }))
                .into_response()
            }),
        )
        .route(
            "/api/torrents/9001",
            get(|headers: HeaderMap| async move {
                let ok = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v == "Bearer UNIT3D_SECRET_TOKEN_9999");
                if !ok {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(json!({
                    "data": {
                        "id": 9001,
                        "attributes": {
                            "name": "Dune.Part.Two.2024.2160p.UHD.BluRay",
                            "size": 75161927680u64,
                            "seeders": 64,
                            "leechers": 4,
                            "freeleech": "100%",
                            "download_link": "/torrents/download/9001.secretkey",
                            "files": [
                                { "name": "BDMV/STREAM/00001.m2ts", "size": 75000000000u64 }
                            ]
                        }
                    }
                }))
                .into_response()
            }),
        )
        .route(
            "/torrents/download/9001.secretkey",
            get(|| async move {
                let bytes = build_mock_torrent_bytes();
                let mut resp = Response::new(Body::from(bytes));
                resp.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/x-bittorrent"),
                );
                resp
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

async fn spawn_mock_tbdev_site() -> String {
    let app = Router::new()
        .route(
            "/index.php",
            get(|headers: HeaderMap| async move {
                if !check_cookie(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Html(
                    r#"<!doctype html><html><body>
                    <nav>
                        <a href="/userdetails.php?id=777">retro_user</a>
                        <a href="/logout.php" data-post="/logout.php">Logout</a>
                    </nav>
                    </body></html>"#,
                )
                .into_response()
            }),
        )
        .route(
            "/userdetails.php",
            get(|headers: HeaderMap| async move {
                if !check_cookie(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Html(
                    r#"<!doctype html><html><body>
                    <table>
                        <tr><td>Class</td><td>Toon Fan</td></tr>
                        <tr><td>Uploaded</td><td>500.00 GiB</td></tr>
                        <tr><td>Downloaded</td><td>100.00 GiB</td></tr>
                        <tr><td>Ratio</td><td>5.00</td></tr>
                    </table>
                    </body></html>"#,
                )
                .into_response()
            }),
        )
        .route(
            "/browse.php",
            get(|headers: HeaderMap| async move {
                if !check_cookie(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Html(
                    r#"<!doctype html><html><body>
                    <nav>
                        <a href="/userdetails.php?id=777">retro_user</a>
                        <a href="/logout.php" data-post="/logout.php">Logout</a>
                    </nav>
                    <table class="browse">
                        <tr><th>Name</th><th>Size</th><th><img alt="Seeders" src="/s.png"></th><th><img title="Leechers" src="/l.png"></th></tr>
                        <tr>
                            <td><a href="/details.php?id=555"><b>Tom and Jerry Complete 1080p</b></a> <img alt="Freeleech" src="/fl.png"></td>
                            <td>42.00 GiB</td>
                            <td>31</td>
                            <td>2</td>
                        </tr>
                    </table>
                    </body></html>"#,
                )
                .into_response()
            }),
        )
        .route(
            "/details.php",
            get(|headers: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                if !check_cookie(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                if q.get("filelist").map(String::as_str) == Some("1") {
                    return Html(
                        r#"<!doctype html><html><body>
                        <table>
                            <tr><th>Path</th><th>Size</th></tr>
                            <tr><td>Tom.and.Jerry.E01.mkv</td><td>1.20 GiB</td></tr>
                        </table>
                        </body></html>"#,
                    )
                    .into_response();
                }
                Html("<html><body><h1>Tom and Jerry Complete 1080p</h1><div>Size: 42.00 GiB Seeders: 31 Leechers: 2</div></body></html>")
                    .into_response()
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn pt_sites_unit3d_and_tbdev_profiles_e2e() {
    let unit3d_origin = spawn_mock_unit3d_site().await;
    let tbdev_origin = spawn_mock_tbdev_site().await;
    let received_metainfo = Arc::new(Mutex::new(None));
    let tr_origin = spawn_mock_transmission(received_metainfo.clone()).await;

    let base_tmp = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let tmp = tempfile::tempdir_in(&base_tmp).unwrap();
    let cfg = AppConfig::new(tmp.path().join("agent-data"), "127.0.0.1".into(), 0).unwrap();
    let handles = compose_app(cfg.clone(), Some(Arc::new(DummyLlm))).unwrap();
    let state = handles.state.clone();
    let app = build_router(state.clone());

    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/pair")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "pairing_code": handles.pairing_code,
                "password": "owner-password-123"
            }))
            .unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let session_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // Configure Transmission
    let (st, _) = send_json(
        &app,
        Method::PUT,
        "/api/app-center/transmission/config",
        Some(&session_cookie),
        Some(json!({ "base_url": tr_origin })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Add UNIT3D site (DarkPeers style)
    let (st, val) = send_json(
        &app,
        Method::PUT,
        "/api/app-center/pt-sites/sites",
        Some(&session_cookie),
        Some(json!({
            "id": "darkpeers",
            "name": "DarkPeers",
            "profile": "unit3d",
            "origin": unit3d_origin,
            "cookie": "Bearer UNIT3D_SECRET_TOKEN_9999",
            "allow_export": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "unit3d upsert: {val}");
    assert!(val["probe_error"].is_null());
    assert_eq!(
        val["overview"]["pt_sites_config"]["sites"][0]["last_username"],
        "dp_tester"
    );

    // Add TBDev site (RetroToon style)
    let (st, val) = send_json(
        &app,
        Method::PUT,
        "/api/app-center/pt-sites/sites",
        Some(&session_cookie),
        Some(json!({
            "id": "retrotoon",
            "name": "RetroToon",
            "profile": "tbdev",
            "origin": tbdev_origin,
            "cookie": MOCK_COOKIE,
            "allow_export": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "tbdev upsert: {val}");
    assert!(val["probe_error"].is_null());

    let bot = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, "xiaozhi"))
        .unwrap()
        .unwrap();
    let ctx = ToolContext {
        cfg,
        storage: state.storage.clone(),
        vault: state.vault.clone(),
        memory: state.memory.clone(),
        broker: state.broker.clone(),
        undo: state.undo.clone(),
        bus: state.bus.clone(),
        bot,
        thread_id: "t-pt2".into(),
        assignment_id: "a-pt2".into(),
        authority: Authority::Owner,
        delegation_chain: vec!["xiaozhi".into()],
        coordinator: None,
        routines: None,
    };

    // Parallel search across UNIT3D + TBDev
    let out = state
        .tools
        .get("pt_sites_search")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "site_ids": ["darkpeers", "retrotoon"],
                "query": "Dune"
            }),
        )
        .await
        .unwrap();
    assert!(!out.content.contains("UNIT3D_SECRET_TOKEN_9999"));
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["succeeded"], 2);
    assert_eq!(v["results"][0]["items"][0]["torrent_id"], "9001");
    assert_eq!(v["results"][0]["items"][0]["promotion"], "2X FREE");
    assert_eq!(v["results"][1]["items"][0]["torrent_id"], "555");
    assert_eq!(v["results"][1]["items"][0]["seeders"], 31);
    assert_eq!(v["results"][1]["items"][0]["promotion"], "FREE");

    // TBDev file list via /details.php?id=555&filelist=1
    let out = state
        .tools
        .get("pt_sites_files")
        .unwrap()
        .execute(&ctx, json!({ "site_id": "retrotoon", "torrent_id": "555" }))
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["files"][0]["path"], "Tom.and.Jerry.E01.mkv");

    // UNIT3D TMDB search mode
    let out = state
        .tools
        .get("pt_sites_search")
        .unwrap()
        .execute(
            &ctx,
            json!({
                "site_ids": ["darkpeers"],
                "query": "693134",
                "query_kind": "tmdb"
            }),
        )
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["succeeded"], 1);

    // UNIT3D files & push to Transmission
    let out = state
        .tools
        .get("pt_sites_files")
        .unwrap()
        .execute(&ctx, json!({ "site_id": "darkpeers", "torrent_id": "9001" }))
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["files"][0]["path"], "BDMV/STREAM/00001.m2ts");

    let out = state
        .tools
        .get("pt_sites_torrent_info")
        .unwrap()
        .execute(&ctx, json!({ "site_id": "darkpeers", "torrent_id": "9001" }))
        .await
        .unwrap();
    assert!(!out.content.contains(MOCK_PASSKEY_IN_TORRENT));
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["name"], "Oppenheimer.2023.4K.MKV.ts");
    assert_eq!(v["tracker_hosts"][0], "tracker.pthome.mock");
    assert!(received_metainfo.lock().unwrap().is_none());
}

async fn spawn_mock_clash_sub_and_proxy() -> (String, String, u16) {
    // 1. Minimal HTTP proxy that serves 204 for any GET request (used for latency probe)
    let proxy_app = Router::new().fallback(get(|| async { StatusCode::NO_CONTENT }));
    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_port = proxy_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(proxy_listener, proxy_app).await.unwrap();
    });

    // 2. Mock Clash YAML subscription server
    let yaml_body = format!(
        r#"proxies:
  - name: "香港测试节点"
    type: http
    server: 127.0.0.1
    port: {proxy_port}
    tls: false
    username: proxy_user
    password: SUPER_SECRET_PROXY_PASS
  - name: "日本HTTPS节点"
    type: http
    server: example.invalid
    port: 443
    tls: true
    username: jp_user
    password: SUPER_SECRET_JP_PASS
  - name: "不支持的VLESS"
    type: vless
    server: 1.2.3.4
    port: 443
  - name: "不支持的SOCKS5TLS"
    type: socks5
    server: 1.2.3.4
    port: 443
    tls: true
"#
    );
    let sub_app = Router::new().route(
        "/sub",
        get(move || {
            let body = yaml_body.clone();
            async move { body }
        }),
    );
    let sub_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sub_addr = sub_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(sub_listener, sub_app).await.unwrap();
    });

    (
        format!("http://{sub_addr}/sub?token=SUB_SECRET_TOKEN_XYZ"),
        format!("http://127.0.0.1:{proxy_port}/generate_204"),
        proxy_port,
    )
}

#[tokio::test]
async fn pt_sites_clash_subscription_sync_test_and_binding() {
    let (sub_url, test_url, _proxy_port) = spawn_mock_clash_sub_and_proxy().await;
    let pt_origin = spawn_mock_pt_site().await;

    let base_tmp = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let tmp = tempfile::tempdir_in(&base_tmp).unwrap();
    let cfg = AppConfig::new(tmp.path().join("agent-data"), "127.0.0.1".into(), 0).unwrap();
    let handles = compose_app(cfg.clone(), Some(Arc::new(DummyLlm))).unwrap();
    let state = handles.state.clone();
    let app = build_router(state.clone());

    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/pair")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "pairing_code": handles.pairing_code,
                "password": "owner-password-123"
            }))
            .unwrap(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let session_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // 1. Save & sync Clash subscription with latency test
    let (st, val) = send_json(
        &app,
        Method::PUT,
        "/api/app-center/pt-sites/subscription",
        Some(&session_cookie),
        Some(json!({
            "subscription_url": sub_url,
            "test_latency": true,
            "test_url": test_url
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "sub sync: {val}");
    assert!(val["sync_error"].is_null());
    let serialized = serde_json::to_string(&val).unwrap();
    assert!(!serialized.contains("SUB_SECRET_TOKEN_XYZ"));
    assert!(!serialized.contains("SUPER_SECRET_PROXY_PASS"));
    assert!(!serialized.contains("SUPER_SECRET_JP_PASS"));

    let sub = &val["overview"]["pt_sites_config"]["subscription"];
    assert_eq!(sub["configured"], true);
    assert_eq!(sub["total_in_feed"], 4);
    assert_eq!(sub["skipped_unsupported"], 2);
    let nodes = sub["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2);
    // Reachable local HTTP proxy node must be sorted first with non-null latency_ms
    assert_eq!(nodes[0]["name"], "香港测试节点");
    assert!(nodes[0]["latency_ms"].as_u64().is_some());
    assert!(nodes[1]["latency_ms"].is_null());

    let hk_node_id = nodes[0]["id"].as_str().unwrap().to_string();

    // 2. Re-test latency endpoint
    let (st, test_val) = send_json(
        &app,
        Method::POST,
        "/api/app-center/pt-sites/subscription/test",
        Some(&session_cookie),
        Some(json!({ "test_url": test_url })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(test_val["reachable"], 1);
    assert_eq!(test_val["total"], 2);

    // 3. Bind site to selected subscription node
    let (st, site_val) = send_json(
        &app,
        Method::PUT,
        "/api/app-center/pt-sites/sites",
        Some(&session_cookie),
        Some(json!({
            "id": "pthome",
            "profile": "pthome",
            "origin": pt_origin,
            "cookie": MOCK_COOKIE,
            "proxy_node_id": hk_node_id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "bind node: {site_val}");
    let site_view = &site_val["overview"]["pt_sites_config"]["sites"][0];
    assert_eq!(site_view["proxy_node_id"], hk_node_id);
    assert_eq!(site_view["proxy_node_name"], "香港测试节点");
    assert!(site_view["proxy_node_latency_ms"].as_u64().is_some());

    // 3b. Verify empty body with Content-Type: application/json does not trigger HTTP 400
    let empty_sync_req = Request::builder()
        .method(Method::POST)
        .uri("/api/app-center/pt-sites/subscription/sync")
        .header(header::COOKIE, &session_cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .unwrap();
    let empty_sync_resp = app.clone().oneshot(empty_sync_req).await.unwrap();
    assert_eq!(empty_sync_resp.status(), StatusCode::OK);

    // 4. Delete subscription and verify vault secrets & bindings cleaned up
    let (st, del_val) = send_json(
        &app,
        Method::DELETE,
        "/api/app-center/pt-sites/subscription",
        Some(&session_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_val["pt_sites_config"]["subscription"]["configured"], false);
    assert!(del_val["pt_sites_config"]["sites"][0]["proxy_node_id"].is_null());
    assert!(!state.vault.has_secret("pt_clash_subscription_url"));
    assert!(!state.vault.has_secret("pt_proxy_node_secrets"));
}
