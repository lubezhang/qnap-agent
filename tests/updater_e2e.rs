use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::routing::get;
use http_body_util::BodyExt;
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::routes::build_router;
use qnap_agent::storage::core_repo;
use qnap_agent::updater::{ApplyScriptParams, render_apply_script};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

async fn req_json(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    let req = if let Some(val) = body {
        b.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(val.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    (status, val)
}

async fn start_mock_github(
    qpkg_bytes: Vec<u8>,
    checksum_body: String,
    expected_token: Option<String>,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");

    let qpkg = Arc::new(qpkg_bytes);
    let sums = Arc::new(checksum_body);
    let base_clone = base.clone();
    let tok_arc = Arc::new(expected_token);

    let mock_router = Router::new()
        .route(
            "/repos/lubezhang/qnap-agent/releases/latest",
            get({
                let base_url = base_clone.clone();
                let qpkg_len = qpkg.len() as u64;
                let tok_check = Arc::clone(&tok_arc);
                move |headers: HeaderMap| {
                    let base_url = base_url.clone();
                    let tok_check = Arc::clone(&tok_check);
                    async move {
                        if let Some(exp) = tok_check.as_ref() {
                            let auth = headers
                                .get(header::AUTHORIZATION)
                                .and_then(|v| v.to_str().ok())
                                .unwrap_or("");
                            if auth != format!("Bearer {exp}") {
                                return (StatusCode::UNAUTHORIZED, axum::Json(json!({ "message": "bad token" })));
                            }
                        }
                        (
                            StatusCode::OK,
                            axum::Json(json!({
                                "tag_name": "v9.9.9",
                                "name": "QnapAgent v9.9.9",
                                "body": "### 更新内容\n- 新增 GitHub 自动更新闭环",
                                "html_url": "https://github.com/lubezhang/qnap-agent/releases/tag/v9.9.9",
                                "published_at": "2026-12-28T10:00:00Z",
                                "draft": false,
                                "prerelease": false,
                                "assets": [
                                    {
                                        "name": "QnapAgent_9.9.9_arm_64.qpkg",
                                        "browser_download_url": format!("{base_url}/download/QnapAgent_9.9.9_arm_64.qpkg"),
                                        "size": qpkg_len
                                    },
                                    {
                                        "name": "SHA256SUMS.txt",
                                        "browser_download_url": format!("{base_url}/download/SHA256SUMS.txt"),
                                        "size": 128
                                    }
                                ]
                            })),
                        )
                    }
                }
            }),
        )
        .route(
            "/download/QnapAgent_9.9.9_arm_64.qpkg",
            get({
                let qpkg = Arc::clone(&qpkg);
                move || {
                    let bytes = (*qpkg).clone();
                    async move { (StatusCode::OK, bytes) }
                }
            }),
        )
        .route(
            "/download/SHA256SUMS.txt",
            get({
                let sums = Arc::clone(&sums);
                move || {
                    let body = (*sums).clone();
                    async move { (StatusCode::OK, body) }
                }
            }),
        );

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    (base, handle)
}

#[tokio::test]
async fn github_updater_end_to_end_check_download_verify_and_audit() {
    let base_tmp = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let dir = tempfile::tempdir_in(&base_tmp).unwrap();
    let cfg = AppConfig::new(dir.path().join("data"), "127.0.0.1".into(), 0).unwrap();

    let handles = compose_app(cfg.clone(), None).unwrap();
    let pair_code = handles.pairing_code.clone().unwrap();
    let app = build_router(handles.state.clone());

    // Unauthenticated access rejected
    let (st, _) = req_json(&app, Method::GET, "/api/update/status", None, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Pair admin
    let (st, body) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pair_code, "password": "AdminPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let token = body["token"].as_str().unwrap().to_string();

    // Build synthetic QPKG with valid QNAPQPKG footer and real SHA-256
    let mut fake_qpkg = vec![b'A'; 4096];
    fake_qpkg.extend_from_slice(b"QNAPQPKG  9.9.9\0\0\0\0");
    let digest = hex::encode(Sha256::digest(&fake_qpkg));
    let sums_txt = format!("{digest}  QnapAgent_9.9.9_arm_64.qpkg\n");
    let gh_secret = "ghp_superSecretTestToken1234567890";

    let (mock_base, mock_srv) = start_mock_github(fake_qpkg, sums_txt, Some(gh_secret.into())).await;

    // Configure updater with mock API base & encrypted GitHub token
    let (st, cfg_res) = req_json(
        &app,
        Method::PUT,
        "/api/update/config",
        Some(&token),
        Some(json!({
            "enabled": true,
            "auto_install": false,
            "repo": "lubezhang/qnap-agent",
            "check_interval_minutes": 30,
            "api_base_url": mock_base,
            "github_token": gh_secret,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "put_update_config failed: {cfg_res}");
    assert_eq!(cfg_res["config"]["has_github_token"], true);
    assert!(!cfg_res.to_string().contains(gh_secret), "token must never be echoed back");

    // Check update
    let (st, chk) = req_json(&app, Method::POST, "/api/update/check", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK, "check_update failed: {chk}");
    assert_eq!(chk["update_available"], true);
    assert_eq!(chk["latest"]["version"], "9.9.9");
    assert_eq!(chk["latest"]["asset_name"], "QnapAgent_9.9.9_arm_64.qpkg");

    // Download & verify (non-QTS host ends cleanly in `downloaded` stage)
    let (st, inst) = req_json(
        &app,
        Method::POST,
        "/api/update/install",
        Some(&token),
        Some(json!({ "force": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "install_update failed: {inst}");
    assert_eq!(inst["stage"], "downloaded");
    let saved_path = PathBuf::from(inst["downloaded_path"].as_str().unwrap());
    assert!(saved_path.exists());
    assert!(saved_path.starts_with(cfg.updates_dir()));

    // Verify audit hash chain integrity
    let chain_ok = handles
        .state
        .storage
        .with_core_read(core_repo::verify_audit_chain)
        .unwrap();
    assert!(chain_ok);

    mock_srv.abort();
}

#[tokio::test]
async fn updater_rejects_tampered_sha256_and_missing_magic() {
    let base_tmp = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let dir = tempfile::tempdir_in(&base_tmp).unwrap();
    let cfg = AppConfig::new(dir.path().join("data"), "127.0.0.1".into(), 0).unwrap();

    let handles = compose_app(cfg.clone(), None).unwrap();
    let pair_code = handles.pairing_code.clone().unwrap();
    let app = build_router(handles.state.clone());

    let (_, body) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pair_code, "password": "AdminPassword123!" })),
    )
    .await;
    let token = body["token"].as_str().unwrap().to_string();

    // Case 1: valid QNAPQPKG footer, wrong SHA-256
    let mut fake_qpkg = vec![b'B'; 512];
    fake_qpkg.extend_from_slice(b"QNAPQPKG  9.9.9");
    let wrong_sums = format!("{}  QnapAgent_9.9.9_arm_64.qpkg\n", "0".repeat(64));
    let (mock_base, mock_srv) = start_mock_github(fake_qpkg, wrong_sums, None).await;

    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/update/config",
        Some(&token),
        Some(json!({ "api_base_url": mock_base })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, err) = req_json(&app, Method::POST, "/api/update/install", Some(&token), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(err["error"].as_str().unwrap().contains("SHA-256"));
    assert!(!cfg.updates_dir().join("QnapAgent_9.9.9_arm_64.qpkg").exists());
    mock_srv.abort();

    // Case 2: HTML error page masquerading as .qpkg (missing QNAPQPKG footer)
    let html_fake = b"<html><body>502 Bad Gateway from mirror</body></html>".repeat(4);
    let html_digest = hex::encode(Sha256::digest(&html_fake));
    let html_sums = format!("{html_digest}  QnapAgent_9.9.9_arm_64.qpkg\n");
    let (mock_base2, mock_srv2) = start_mock_github(html_fake, html_sums, None).await;

    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/update/config",
        Some(&token),
        Some(json!({ "api_base_url": mock_base2 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = req_json(&app, Method::POST, "/api/update/check", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, err2) = req_json(&app, Method::POST, "/api/update/install", Some(&token), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(err2["error"].as_str().unwrap().contains("QNAPQPKG"));
    mock_srv2.abort();
}

#[cfg(unix)]
#[test]
fn apply_script_rolls_back_previous_binary_on_installer_failure() {
    use std::os::unix::fs::PermissionsExt;

    let base_tmp = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let dir = tempfile::tempdir_in(&base_tmp).unwrap();
    let root = dir.path().join("qpkg_root");
    let data = root.join("data");
    let updates = data.join("updates");
    let logs = data.join("logs");
    std::fs::create_dir_all(&updates).unwrap();
    std::fs::create_dir_all(&logs).unwrap();

    // Seed original binary and mock QnapAgent.sh
    let bin_path = root.join("qnap-agent");
    std::fs::write(&bin_path, b"OLD_BINARY_CONTENT").unwrap();
    std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755)).unwrap();

    let svc_path = root.join("QnapAgent.sh");
    let marker = data.join("service-actions.log");
    std::fs::write(
        &svc_path,
        format!("#!/bin/sh\necho \"$1\" >> '{}'\nexit 0\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&svc_path, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Create a failing QPKG installer that corrupts the binary before failing
    let bad_qpkg = updates.join("QnapAgent_9.9.9_arm_64.qpkg");
    std::fs::write(
        &bad_qpkg,
        format!("#!/bin/sh\necho CORRUPTED > '{}'\nexit 42\n", bin_path.display()),
    )
    .unwrap();

    let result_file = updates.join("last-result.json");
    let script = render_apply_script(&ApplyScriptParams {
        qpkg_root: root.clone(),
        data_dir: data.clone(),
        updates_dir: updates.clone(),
        qpkg_file: bad_qpkg,
        log_file: logs.join("updater.log"),
        result_file: result_file.clone(),
        from_version: "0.1.0".into(),
        to_version: "9.9.9".into(),
        port: 8630,
    });
    let helper = updates.join("apply-update.sh");
    std::fs::write(&helper, script).unwrap();

    let out = std::process::Command::new("/bin/sh")
        .arg(&helper)
        .output()
        .expect("run apply-update.sh");
    assert!(!out.status.success(), "failing installer should exit non-zero after rollback");

    // Previous binary MUST be restored verbatim
    let restored = std::fs::read(&bin_path).unwrap();
    assert_eq!(restored, b"OLD_BINARY_CONTENT");

    // Service must have been started again on rollback
    let actions = std::fs::read_to_string(&marker).unwrap();
    assert!(actions.contains("start"), "expected service restart on rollback, got: {actions}");

    // Result JSON must record rolled_back status
    let res_json: Value = serde_json::from_str(&std::fs::read_to_string(&result_file).unwrap()).unwrap();
    assert_eq!(res_json["status"], "rolled_back");
    assert_eq!(res_json["from_version"], "0.1.0");
    assert_eq!(res_json["to_version"], "9.9.9");
}

#[cfg(unix)]
#[test]
fn apply_script_treats_qdk_exit_10_as_success_and_rolls_back_on_abort_marker() {
    use std::os::unix::fs::PermissionsExt;

    let base_tmp = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let dir = tempfile::tempdir_in(&base_tmp).unwrap();
    let root = dir.path().join("qpkg_root");
    let data = root.join("data");
    let updates = data.join("updates");
    let logs = data.join("logs");
    std::fs::create_dir_all(&updates).unwrap();
    std::fs::create_dir_all(&logs).unwrap();

    // Start a tiny local HTTP health server so health_ok() passes cleanly
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv_thread = std::thread::spawn(move || {
        use std::io::{Read, Write};
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let mut buf = [0u8; 256];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}");
            break;
        }
    });

    let bin_path = root.join("qnap-agent");
    std::fs::write(&bin_path, b"OLD_BIN_V1").unwrap();
    std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755)).unwrap();

    let svc_path = root.join("QnapAgent.sh");
    std::fs::write(&svc_path, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&svc_path, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Case 1: QDK2 standard success exit code 10
    let ok_qpkg = updates.join("QnapAgent_0.2.0_arm_64.qpkg");
    std::fs::write(
        &ok_qpkg,
        format!("#!/bin/sh\nprintf 'NEW_BIN_V2' > '{}'\nexit 10\n", bin_path.display()),
    )
    .unwrap();

    let result_file = updates.join("last-result.json");
    let script = render_apply_script(&ApplyScriptParams {
        qpkg_root: root.clone(),
        data_dir: data.clone(),
        updates_dir: updates.clone(),
        qpkg_file: ok_qpkg.clone(),
        log_file: logs.join("updater.log"),
        result_file: result_file.clone(),
        from_version: "0.1.8".into(),
        to_version: "0.1.9".into(),
        port,
    });
    let helper = updates.join("apply-update.sh");
    std::fs::write(&helper, script).unwrap();

    let out = std::process::Command::new("/bin/sh")
        .arg(&helper)
        .output()
        .expect("run apply-update.sh for exit 10");
    assert!(
        out.status.success(),
        "expected QDK exit 10 to succeed, stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read(&bin_path).unwrap(), b"NEW_BIN_V2");
    assert!(!ok_qpkg.exists(), "installed qpkg cache should be cleaned up");
    let res_json: Value = serde_json::from_str(&std::fs::read_to_string(&result_file).unwrap()).unwrap();
    assert_eq!(res_json["status"], "succeeded");
    let _ = srv_thread.join();

    // Case 2: QDK2 prints "Installation Abort." yet still exits 10 -> MUST roll back
    let abort_qpkg = updates.join("QnapAgent_0.2.1_arm_64.qpkg");
    std::fs::write(
        &abort_qpkg,
        format!(
            "#!/bin/sh\nprintf 'BROKEN_V3' > '{}'\necho 'Installation Abort.'\nexit 10\n",
            bin_path.display()
        ),
    )
    .unwrap();
    let script2 = render_apply_script(&ApplyScriptParams {
        qpkg_root: root.clone(),
        data_dir: data.clone(),
        updates_dir: updates.clone(),
        qpkg_file: abort_qpkg,
        log_file: logs.join("updater.log"),
        result_file: result_file.clone(),
        from_version: "0.1.9".into(),
        to_version: "0.2.1".into(),
        port,
    });
    std::fs::write(&helper, script2).unwrap();
    let out2 = std::process::Command::new("/bin/sh")
        .arg(&helper)
        .output()
        .expect("run apply-update.sh for abort marker");
    assert!(!out2.status.success());
    assert_eq!(std::fs::read(&bin_path).unwrap(), b"NEW_BIN_V2");
    let res_json2: Value = serde_json::from_str(&std::fs::read_to_string(&result_file).unwrap()).unwrap();
    assert_eq!(res_json2["status"], "rolled_back");
}

async fn upload_bytes(
    app: &Router,
    uri: &str,
    token: &str,
    payload: Vec<u8>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, payload.len().to_string())
        .body(Body::from(payload))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let val = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    (status, val)
}

#[tokio::test]
async fn manual_qpkg_upload_verifies_magic_sha256_and_saves_package() {
    let base_tmp = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let tmp = tempfile::tempdir_in(&base_tmp).unwrap();
    let cfg = AppConfig::new(tmp.path().join("data"), "127.0.0.1".into(), 8630).unwrap();
    let handles = compose_app(cfg.clone(), None).unwrap();
    let state = handles.state.clone();
    let app = build_router(state.clone());

    let pairing_code = handles.pairing_code.expect("pairing code");
    let (st, pair_res) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pairing_code, "password": "UploadAdminPass123" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let token = pair_res["token"].as_str().unwrap().to_string();

    // 1. Reject non-.qpkg filename
    let (st, _) = upload_bytes(
        &app,
        "/api/update/upload?filename=not-a-package.tar.gz",
        &token,
        b"random bytes".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 2. Reject payload missing QNAPQPKG footer magic
    let (st, bad_magic) = upload_bytes(
        &app,
        "/api/update/upload?filename=QnapAgent_0.1.99_arm_64.qpkg",
        &token,
        vec![b'X'; 2048],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        bad_magic["error"]
            .as_str()
            .unwrap_or("")
            .contains("QNAPQPKG")
            || bad_magic["error"].is_string()
    );
    assert!(
        !cfg.updates_dir()
            .join("manual-QnapAgent_0.1.99_arm_64.qpkg.part")
            .exists(),
        "failed upload must clean up .part file"
    );

    // Build a valid fake QPKG payload with QDK2 magic footer
    let mut valid_qpkg = vec![b'Q'; 4096];
    valid_qpkg.extend_from_slice(b"QNAPQPKG_END");
    let valid_sha = hex::encode(Sha256::digest(&valid_qpkg));

    // 3. Reject mismatched expected SHA-256
    let wrong_sha = "0".repeat(64);
    let (st, sha_err) = upload_bytes(
        &app,
        &format!("/api/update/upload?filename=QnapAgent_0.1.99_arm_64.qpkg&sha256={wrong_sha}"),
        &token,
        valid_qpkg.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(sha_err["error"].as_str().unwrap_or("").contains("SHA-256"));

    // 4. Succeed with valid QPKG, browser-style spaces/parens in filename, and matching SHA-256
    let (st, ok_res) = upload_bytes(
        &app,
        &format!(
            "/api/update/upload?filename=QnapAgent_0.1.99_arm_64%20(1).qpkg&sha256={valid_sha}"
        ),
        &token,
        valid_qpkg,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "upload failed: {ok_res}");
    assert_eq!(ok_res["stage"], "downloaded");
    let saved_path = PathBuf::from(ok_res["downloaded_path"].as_str().unwrap());
    assert!(saved_path.exists(), "verified manual qpkg must be saved");

    let audits = state
        .storage
        .with_core_read(|c| core_repo::list_audit(c, 20))
        .unwrap();
    assert!(
        audits
            .iter()
            .any(|a| a.action == "updater.download" && a.target == "0.1.99" && a.outcome == "ok"),
        "manual upload must record audit entry"
    );
}

#[tokio::test]
async fn updater_aborts_stalled_download_and_supports_background_cancel() {
    use std::time::Duration;

    let base_tmp = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let dir = tempfile::tempdir_in(&base_tmp).unwrap();
    let cfg = AppConfig::new(dir.path().join("data"), "127.0.0.1".into(), 0).unwrap();

    let handles = compose_app(cfg.clone(), None).unwrap();
    let pair_code = handles.pairing_code.clone().unwrap();
    let state = handles.state.clone();
    // Tighten timeouts so stall / response-timeout checks finish swiftly in CI
    state
        .updater
        .set_timeouts(Duration::from_millis(350), Duration::from_millis(350));
    let app = build_router(state.clone());

    let (_, body) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pair_code, "password": "AdminPassword123!" })),
    )
    .await;
    let token = body["token"].as_str().unwrap().to_string();

    // Mock server with two failure modes: hanging headers and mid-stream stall
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
    let mode_for_dl = Arc::clone(&mode);
    let base_for_rel = base.clone();

    let mock_router = Router::new()
        .route(
            "/repos/lubezhang/qnap-agent/releases/latest",
            get(move || {
                let base_url = base_for_rel.clone();
                async move {
                    (
                        StatusCode::OK,
                        axum::Json(json!({
                            "tag_name": "v9.9.8",
                            "name": "QnapAgent v9.9.8",
                            "body": "Stall test release",
                            "html_url": "https://github.com/lubezhang/qnap-agent/releases/tag/v9.9.8",
                            "published_at": "2026-12-29T00:00:00Z",
                            "draft": false,
                            "prerelease": false,
                            "assets": [
                                {
                                    "name": "QnapAgent_9.9.8_arm_64.qpkg",
                                    "browser_download_url": format!("{base_url}/download/QnapAgent_9.9.8_arm_64.qpkg"),
                                    "size": 5970000
                                }
                            ]
                        })),
                    )
                }
            }),
        )
        .route(
            "/download/QnapAgent_9.9.8_arm_64.qpkg",
            get(move || {
                let m = mode_for_dl.load(std::sync::atomic::Ordering::SeqCst);
                async move {
                    if m == 0 {
                        // Hang before sending HTTP response headers
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        Body::empty()
                    } else {
                        // Send initial bytes then stall indefinitely
                        let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(2);
                        tokio::spawn(async move {
                            let _ = tx.send(Ok(axum::body::Bytes::from_static(b"PARTIAL_DATA_1234"))).await;
                            tokio::time::sleep(Duration::from_secs(30)).await;
                        });
                        Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx))
                    }
                }
            }),
        );

    let mock_srv = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });

    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/update/config",
        Some(&token),
        Some(json!({ "api_base_url": base })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = req_json(&app, Method::POST, "/api/update/check", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);

    // 1. Hanging response headers must fail fast instead of hanging forever at 0%
    let (st, err1) = req_json(&app, Method::POST, "/api/update/install", Some(&token), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        err1["error"].as_str().unwrap_or("").contains("超时"),
        "expected timeout error, got: {err1}"
    );
    let (_, status_after_1) = req_json(&app, Method::GET, "/api/update/status", Some(&token), None).await;
    assert_eq!(status_after_1["stage"], "failed");

    // 2. Mid-stream stall must abort on stall timeout and clean up .part file
    mode.store(1, std::sync::atomic::Ordering::SeqCst);
    let (st, err2) = req_json(&app, Method::POST, "/api/update/install", Some(&token), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        err2["error"].as_str().unwrap_or("").contains("停滞"),
        "expected stall error, got: {err2}"
    );
    assert!(
        !cfg.updates_dir()
            .join("QnapAgent_9.9.8_arm_64.qpkg.part")
            .exists(),
        "stalled download must delete .part file"
    );

    // 3. Background install returns immediately and POST /api/update/cancel resets cleanly to idle
    state
        .updater
        .set_timeouts(Duration::from_secs(10), Duration::from_secs(10));
    mode.store(0, std::sync::atomic::Ordering::SeqCst);
    let (st, bg) = req_json(
        &app,
        Method::POST,
        "/api/update/install",
        Some(&token),
        Some(json!({ "force": false, "background": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "background install failed: {bg}");
    assert_eq!(bg["stage"], "downloading");

    tokio::time::sleep(Duration::from_millis(80)).await;
    let (st, cancelled) = req_json(&app, Method::POST, "/api/update/cancel", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cancelled["stage"], "idle");
    assert_eq!(cancelled["download_bytes"], 0);

    tokio::time::sleep(Duration::from_millis(100)).await;
    let (_, final_status) = req_json(&app, Method::GET, "/api/update/status", Some(&token), None).await;
    assert_eq!(
        final_status["stage"], "idle",
        "cancelled background task must not overwrite idle with failed"
    );

    mock_srv.abort();
}

#[cfg(unix)]
#[test]
fn resolve_version_script_bumps_minor_on_feat_and_patch_on_fix() {
    use std::process::Command;

    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".github/scripts/resolve-version.sh");
    assert!(script.exists(), "resolve-version.sh must exist");

    // Syntax check under POSIX sh
    let syn = Command::new("sh").arg("-n").arg(&script).output().unwrap();
    assert!(
        syn.status.success(),
        "sh -n resolve-version.sh failed: {}",
        String::from_utf8_lossy(&syn.stderr)
    );

    let base_tmp = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let repo_dir = tempfile::tempdir_in(&base_tmp).unwrap();

    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(repo_dir.path())
            .args(args)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    let resolve = |envs: &[(&str, &str)]| -> (bool, String) {
        let mut cmd = Command::new("sh");
        cmd.arg(&script)
            .current_dir(repo_dir.path())
            .env_remove("INPUT_VERSION")
            .env_remove("INPUT_BUMP")
            .env_remove("GITHUB_REF_TYPE")
            .env_remove("GITHUB_REF_NAME");
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("run resolve-version.sh");
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        (out.status.success(), if out.status.success() { stdout } else { stderr })
    };

    run_git(&["init"]);
    std::fs::write(
        repo_dir.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    run_git(&["add", "Cargo.toml"]);
    run_git(&["commit", "-m", "chore: initial commit"]);

    // 1. No tags yet -> falls back to Cargo.toml version
    assert_eq!(resolve(&[]), (true, "0.1.0".into()));

    // Seed multi-digit tags (verify numeric sorting: v0.1.14 > v0.1.9)
    run_git(&["tag", "v0.1.9"]);
    std::fs::write(repo_dir.path().join("a.txt"), "1").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-m", "fix: earlier fix"]);
    run_git(&["tag", "v0.1.14"]);

    // 2. Re-running on exact tagged HEAD stays on 0.1.14
    assert_eq!(resolve(&[]), (true, "0.1.14".into()));

    // 3. Bug fix (`fix:`) bumps 3rd segment (patch): 0.1.14 -> 0.1.15
    std::fs::write(repo_dir.path().join("a.txt"), "2").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-m", "fix(updater): avoid download stall"]);
    assert_eq!(resolve(&[]), (true, "0.1.15".into()));
    run_git(&["tag", "v0.1.15"]);

    // 4. New feature (`feat:`) bumps 2nd segment (minor) & resets patch to 0: 0.1.15 -> 0.2.0
    std::fs::write(repo_dir.path().join("a.txt"), "3").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-m", "feat(bots): add custom groups"]);
    assert_eq!(resolve(&[]), (true, "0.2.0".into()));
    run_git(&["tag", "v0.2.0"]);

    // 5. Mixed commits (fix + feat since last tag) picks highest level (minor): 0.2.0 -> 0.3.0
    std::fs::write(repo_dir.path().join("a.txt"), "4").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-m", "fix(ui): align sidebar badge"]);
    std::fs::write(repo_dir.path().join("a.txt"), "5").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-m", "feat(chat): support @everyone dispatch"]);
    assert_eq!(resolve(&[]), (true, "0.3.0".into()));
    run_git(&["tag", "v0.3.0"]);

    // 6. Follow-up bug fix after minor release bumps patch: 0.3.0 -> 0.3.1
    std::fs::write(repo_dir.path().join("a.txt"), "6").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-m", "fix: correct avatar gradient attr"]);
    assert_eq!(resolve(&[]), (true, "0.3.1".into()));
    run_git(&["tag", "v0.3.1"]);

    // 7. Breaking change (`feat!:`) bumps major: 0.3.1 -> 1.0.0
    std::fs::write(repo_dir.path().join("a.txt"), "7").unwrap();
    run_git(&["add", "a.txt"]);
    run_git(&["commit", "-m", "feat(api)!: drop legacy v1 schema"]);
    assert_eq!(resolve(&[]), (true, "1.0.0".into()));
    run_git(&["tag", "v1.0.0"]);

    // 8. Manual bump & explicit override precedence
    assert_eq!(resolve(&[("INPUT_BUMP", "minor")]), (true, "1.1.0".into()));
    assert_eq!(resolve(&[("INPUT_BUMP", "patch")]), (true, "1.0.1".into()));
    assert_eq!(resolve(&[("INPUT_VERSION", "v2.4.0")]), (true, "2.4.0".into()));
    assert_eq!(
        resolve(&[("GITHUB_REF_TYPE", "tag"), ("GITHUB_REF_NAME", "v3.1.2")]),
        (true, "3.1.2".into())
    );

    // 9. Reject malformed or >10-char version strings
    assert!(!resolve(&[("INPUT_VERSION", "1.2")]).0);
    assert!(!resolve(&[("INPUT_VERSION", "1234.5678.90")]).0);
}

#[tokio::test]
async fn updater_retries_once_on_transient_download_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let base_tmp = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let dir = tempfile::tempdir_in(&base_tmp).unwrap();
    let cfg = AppConfig::new(dir.path().join("data"), "127.0.0.1".into(), 0).unwrap();

    let handles = compose_app(cfg.clone(), None).unwrap();
    let pair_code = handles.pairing_code.clone().unwrap();
    let state = handles.state.clone();
    state
        .updater
        .set_timeouts(Duration::from_secs(2), Duration::from_secs(2));
    let app = build_router(state.clone());

    let (_, body) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pair_code, "password": "AdminPassword123!" })),
    )
    .await;
    let token = body["token"].as_str().unwrap().to_string();

    let mut fake_qpkg = vec![b'R'; 2048];
    fake_qpkg.extend_from_slice(b"QNAPQPKG  9.9.7\0\0\0\0");
    let digest = hex::encode(Sha256::digest(&fake_qpkg));
    let sums_txt = format!("{digest}  QnapAgent_9.9.7_arm_64.qpkg\n");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let attempts = Arc::new(AtomicUsize::new(0));

    let qpkg_arc = Arc::new(fake_qpkg);
    let sums_arc = Arc::new(sums_txt);
    let attempts_dl = Arc::clone(&attempts);
    let base_rel = base.clone();
    let qpkg_len = qpkg_arc.len() as u64;

    let mock_router = Router::new()
        .route(
            "/repos/lubezhang/qnap-agent/releases/latest",
            get(move || {
                let base_url = base_rel.clone();
                async move {
                    (
                        StatusCode::OK,
                        axum::Json(json!({
                            "tag_name": "v9.9.7",
                            "name": "QnapAgent v9.9.7",
                            "body": "Transient retry test",
                            "html_url": "https://github.com/lubezhang/qnap-agent/releases/tag/v9.9.7",
                            "published_at": "2026-12-29T01:00:00Z",
                            "draft": false,
                            "prerelease": false,
                            "assets": [
                                {
                                    "name": "QnapAgent_9.9.7_arm_64.qpkg",
                                    "browser_download_url": format!("{base_url}/download/QnapAgent_9.9.7_arm_64.qpkg"),
                                    "size": qpkg_len
                                },
                                {
                                    "name": "SHA256SUMS.txt",
                                    "browser_download_url": format!("{base_url}/download/SHA256SUMS.txt"),
                                    "size": 128
                                }
                            ]
                        })),
                    )
                }
            }),
        )
        .route(
            "/download/QnapAgent_9.9.7_arm_64.qpkg",
            get(move || {
                let n = attempts_dl.fetch_add(1, Ordering::SeqCst);
                let bytes = (*qpkg_arc).clone();
                async move {
                    if n == 0 {
                        (StatusCode::BAD_GATEWAY, Vec::new())
                    } else {
                        (StatusCode::OK, bytes)
                    }
                }
            }),
        )
        .route(
            "/download/SHA256SUMS.txt",
            get(move || {
                let body = (*sums_arc).clone();
                async move { (StatusCode::OK, body) }
            }),
        );

    let mock_srv = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });

    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/update/config",
        Some(&token),
        Some(json!({ "api_base_url": base })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = req_json(&app, Method::POST, "/api/update/check", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);

    let (st, inst) = req_json(&app, Method::POST, "/api/update/install", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK, "expected retry to succeed, got: {inst}");
    assert_eq!(inst["stage"], "downloaded");
    assert_eq!(attempts.load(Ordering::SeqCst), 2, "must retry exactly once");

    mock_srv.abort();
}
