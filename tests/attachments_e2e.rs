use anyhow::Result;
use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::Utc;
use http_body_util::BodyExt;
use qnap_agent::adapters::llm::{LlmGateway, LlmRequest, LlmStreamDelta, ProbeResult};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{ProviderKind, ProviderRecord};
use qnap_agent::routes::build_router;
use qnap_agent::storage::core_repo;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tower::ServiceExt;

fn test_tempdir() -> tempfile::TempDir {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(&base).unwrap()
}

struct CapturingLlm {
    requests: Arc<Mutex<Vec<LlmRequest>>>,
}

#[async_trait]
impl LlmGateway for CapturingLlm {
    async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        self.requests.lock().unwrap().push(req);
        let _ = tx.send(LlmStreamDelta::Text("已收到附件并完成分析。".into())).await;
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
            models: vec!["gpt-4o".into()],
        }
    }
}

async fn json_request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header("cookie", c);
    }
    let req = if let Some(b) = body {
        builder
            .header("content-type", "application/json")
            .body(Body::from(b.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let set_cookie = resp
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).to_string());
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, set_cookie, val)
}

async fn upload_raw(
    app: &axum::Router,
    uri: &str,
    cookie: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("cookie", cookie)
        .header("content-type", content_type)
        .body(Body::from(bytes))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let val = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, val)
}

#[tokio::test]
async fn chat_attachments_upload_security_and_llm_routing_e2e() {
    let tmp = test_tempdir();
    let cfg = AppConfig::new(tmp.path().to_path_buf(), "127.0.0.1".into(), 18695).unwrap();
    let captured = Arc::new(Mutex::new(Vec::<LlmRequest>::new()));
    let handles = compose_app(
        cfg,
        Some(Arc::new(CapturingLlm {
            requests: captured.clone(),
        })),
    )
    .unwrap();
    let app = build_router(handles.state.clone());

    let code = handles.pairing_code.clone().unwrap();
    let (st, cookie, _) = json_request(
        &app,
        "POST",
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": code, "password": "test-password-123" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = cookie.expect("session cookie");

    // Configure an active provider so submit_turn executes the LLM request
    let prov = ProviderRecord {
        id: "openai-main".into(),
        name: "MockProvider".into(),
        kind: ProviderKind::OpenaiCompat,
        base_url: "https://api.example.com/v1".into(),
        default_model: "gpt-4o".into(),
        models: vec!["gpt-4o".into()],
        cred_alias: "openai-main".into(),
        has_api_key: true,
        enabled: true,
        updated_at: Utc::now(),
    };
    handles
        .state
        .storage
        .with_core_write(|c| core_repo::upsert_provider(c, &prov))
        .unwrap();

    // 1. Upload PNG image via generic /api/uploads/file
    let png_bytes = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D,
    ];
    let (st, img_att) = upload_raw(
        &app,
        "/api/uploads/file?filename=screenshot.png",
        &cookie,
        "image/png",
        png_bytes,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "png upload failed: {img_att}");
    assert_eq!(img_att["mime_type"], "image/png");
    assert_eq!(img_att["filename"], "screenshot.png");

    // 2. Upload HTML file & verify XSS-hardened download headers
    let html_bytes = b"<html><body><h1>hap_compute</h1></body></html>".to_vec();
    let (st, html_att) = upload_raw(
        &app,
        "/api/uploads/file?filename=hap_compute.html",
        &cookie,
        "text/html",
        html_bytes,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "html upload failed: {html_att}");
    assert_eq!(html_att["mime_type"], "text/html");
    let html_url = html_att["url"].as_str().unwrap();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(html_url)
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    let cd = resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        cd.starts_with("attachment;"),
        "HTML uploads must force attachment disposition to prevent same-origin XSS, got: {cd}"
    );

    // 2b. SVGZ & spaced filenames: must force attachment AND RFC 5987 `%20` (never `+`)
    let (st, svgz_att) = upload_raw(
        &app,
        "/api/uploads/file?filename=vector%20icon.svgz",
        &cookie,
        "image/svg+xml",
        b"<svg xmlns='http://www.w3.org/2000/svg'></svg>".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let svgz_url = svgz_att["url"].as_str().unwrap();
    let svgz_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("{svgz_url}?name=vector%20icon.svgz"))
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(svgz_resp.status(), StatusCode::OK);
    let svgz_cd = svgz_resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        svgz_cd.starts_with("attachment;"),
        "SVGZ must never render inline, got: {svgz_cd}"
    );
    assert!(
        svgz_cd.contains("filename*=UTF-8''vector%20icon.svgz"),
        "RFC 5987 must encode spaces as %20, got: {svgz_cd}"
    );

    // 3. Upload binary Office & Archive attachments (.xls, .docx, .zip, .pdf)
    let (st, xls_att) = upload_raw(
        &app,
        "/api/uploads/file?filename=2020%E5%8C%97%E4%BA%AC%E7%A7%AF%E5%88%86%E8%90%BD%E6%88%B7.xls",
        &cookie,
        "application/octet-stream",
        b"dummy-xls-bytes".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(xls_att["mime_type"], "application/vnd.ms-excel");

    let (st, docx_att) = upload_raw(
        &app,
        "/api/uploads/file?filename=manual.docx",
        &cookie,
        "application/octet-stream",
        b"PK\x03\x04dummy-docx".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(
        docx_att["mime_type"],
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );

    // 4. Submit a turn carrying mixed image + HTML + binary files
    let (st, _, turn_res) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&cookie),
        Some(json!({
            "content": "请汇总这些附件",
            "attachments": [img_att, html_att, xls_att, docx_att]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "submit_turn failed: {turn_res}");

    // Wait briefly for the async bot task to call CapturingLlm
    for _ in 0..40 {
        if !captured.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let reqs = captured.lock().unwrap();
    assert!(!reqs.is_empty(), "expected LLM to be invoked for turn");
    let user_msg = reqs[0]
        .messages
        .iter()
        .rev()
        .find(|m| matches!(m.role, qnap_agent::adapters::llm::LlmRole::User))
        .expect("user message in LLM request");

    // Only the PNG image should enter multimodal `images`, never HTML/XLS/DOCX
    assert_eq!(user_msg.images.len(), 1);
    assert_eq!(user_msg.images[0].mime_type, "image/png");

    // Non-image files must be described in text context, with inline preview for small HTML
    assert!(user_msg.content.contains("hap_compute.html"));
    assert!(user_msg.content.contains("<h1>hap_compute</h1>"));
    assert!(user_msg.content.contains("manual.docx"));
    assert!(user_msg.content.contains("2020北京积分落户.xls"));
}
