use anyhow::Result;
use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use qnap_agent::adapters::llm::{LlmGateway, LlmRequest, LlmStreamDelta, LlmUsage, ProbeResult};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{ProviderKind, ProviderRecord};
use qnap_agent::routes::build_router;
use qnap_agent::storage::core_repo;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use tower::ServiceExt;

fn test_tempdir() -> tempfile::TempDir {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(&base).unwrap()
}

struct UsageMockLlm {
    calls: Arc<AtomicU32>,
}

impl UsageMockLlm {
    fn new() -> Self {
        Self {
            calls: Arc::new(AtomicU32::new(0)),
        }
    }
}

#[async_trait]
impl LlmGateway for UsageMockLlm {
    async fn stream_chat(&self, _req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = tx
            .send(LlmStreamDelta::Text(format!("收到第 {idx} 次请求，已处理完毕。")))
            .await;
        // gpt-4o pricing: 2000 uncached * $2.5/M + 2000 cached * $1.25/M + 1000 out * $10/M
        // = $0.005 + $0.0025 + $0.01 = $0.0175 per call
        let _ = tx
            .send(LlmStreamDelta::Usage(LlmUsage {
                input_tokens: 4_000,
                output_tokens: 1_000,
                cached_input_tokens: 2_000,
                cache_creation_tokens: 0,
                total_tokens: 5_000,
                estimated: false,
            }))
            .await;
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
            latency_ms: 5,
            message: "ok".into(),
            models: vec!["gpt-4o".into()],
        }
    }
}

async fn raw_request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Vec<u8>) {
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
    let bytes = resp.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, set_cookie, bytes)
}

async fn json_request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let (status, cookie, bytes) = raw_request(app, method, uri, cookie, body).await;
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, cookie, val)
}

async fn wait_for_assignments(app: &axum::Router, cookie: &str, expected_count: usize) {
    for _ in 0..120 {
        let (_, _, boot) = json_request(app, "GET", "/api/bootstrap", Some(cookie), None).await;
        if let Some(arr) = boot["assignments"].as_array() {
            let settled = arr.len() >= expected_count
                && !arr.iter().any(|a| {
                    matches!(
                        a["status"].as_str(),
                        Some("queued" | "running" | "waiting" | "needs_input")
                    )
                });
            if settled {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("turn did not settle within timeout (expected {expected_count} assignments)");
}

#[tokio::test]
async fn usage_tracking_spend_guard_and_csv_export_e2e() {
    let tmp = test_tempdir();
    let cfg = AppConfig::new(tmp.path().join("data"), "127.0.0.1".into(), 0).unwrap();
    let mock_llm = Arc::new(UsageMockLlm::new());
    let handles = compose_app(cfg, Some(Arc::clone(&mock_llm) as Arc<dyn LlmGateway>)).unwrap();
    let app = build_router(handles.state.clone());

    let code = handles.pairing_code.clone().unwrap();
    let (status, cookie, _) = json_request(
        &app,
        "POST",
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": code, "password": "strong-password-123" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("session cookie");

    // Seed cloud OpenAI provider (gpt-4o)
    let prov = ProviderRecord {
        id: "openai-main".into(),
        name: "OpenAI".into(),
        kind: ProviderKind::OpenaiCompat,
        base_url: "https://api.openai.com/v1".into(),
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

    // 1. Submit a normal chat turn and verify token + cost accounting
    let (st, _, _) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&cookie),
        Some(json!({ "content": "帮我检查一下今天的状态", "send_id": "send-usage-1" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    wait_for_assignments(&app, &cookie, 1).await;
    assert_eq!(mock_llm.calls.load(Ordering::SeqCst), 1);

    let (st, _, summary) =
        json_request(&app, "GET", "/api/usage/summary?days=7", Some(&cookie), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(summary["today"]["input_tokens"].as_u64(), Some(4_000));
    assert_eq!(summary["today"]["output_tokens"].as_u64(), Some(1_000));
    assert_eq!(summary["today"]["cached_input_tokens"].as_u64(), Some(2_000));
    assert_eq!(summary["today"]["total_tokens"].as_u64(), Some(5_000));
    assert_eq!(summary["today"]["calls"].as_u64(), Some(1));
    let cost = summary["today"]["cost_usd"].as_f64().unwrap();
    assert!((cost - 0.0175).abs() < 1e-6, "unexpected cost: {cost}");
    assert_eq!(summary["daily_series"].as_array().unwrap().len(), 7);
    assert_eq!(summary["by_bot"].as_array().unwrap().len(), 1);
    assert_eq!(summary["by_model"][0]["model"].as_str(), Some("gpt-4o"));
    assert_eq!(summary["by_source"][0]["source"].as_str(), Some("chat"));

    // Verify CSV export includes UTF-8 BOM + header + 1 recorded event
    let (st, _, csv_bytes) =
        raw_request(&app, "GET", "/api/usage/export.csv?days=7", Some(&cookie), None).await;
    assert_eq!(st, StatusCode::OK);
    let csv_str = String::from_utf8(csv_bytes).unwrap();
    assert!(csv_str.starts_with('\u{FEFF}'));
    assert!(csv_str.contains("gpt-4o"));
    assert_eq!(csv_str.lines().count(), 2);

    // 2. Configure tight daily cost limit ($0.01 < $0.0175 already spent) -> must block next turn
    let (st, _, budget_resp) = json_request(
        &app,
        "PUT",
        "/api/usage/budget",
        Some(&cookie),
        Some(json!({
            "enabled": true,
            "usd_to_cny_rate": 7.25,
            "daily_cost_limit_usd": 0.01,
            "warn_ratio": 0.8,
            "pause_background_on_warn": true,
            "price_overrides": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(budget_resp["status"]["level"].as_str(), Some("blocked"));

    // Bootstrap exposes blocked usage_status immediately
    let (_, _, boot) = json_request(&app, "GET", "/api/bootstrap", Some(&cookie), None).await;
    assert_eq!(boot["usage_status"]["level"].as_str(), Some("blocked"));

    // Attempt another chat turn -> must be blocked BEFORE calling LLM
    let (st, _, _) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&cookie),
        Some(json!({ "content": "再来一次对话应该被熔断", "send_id": "send-usage-2" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    wait_for_assignments(&app, &cookie, 2).await;
    // Upstream LLM MUST NOT have been invoked
    assert_eq!(mock_llm.calls.load(Ordering::SeqCst), 1);

    let (_, _, msgs_resp) = json_request(
        &app,
        "GET",
        "/api/threads/thread-main-xiaozhi/messages",
        Some(&cookie),
        None,
    )
    .await;
    let msgs = msgs_resp["messages"].as_array().unwrap();
    let has_block_notice = msgs
        .iter()
        .any(|m| m["content"].as_str().unwrap_or("").contains("防烧钱上限"));
    assert!(has_block_notice, "expected spend-guard block notice in thread messages");

    // 3. Raise daily cap to $1.00 -> calls resume normally
    let (st, _, raised) = json_request(
        &app,
        "PUT",
        "/api/usage/budget",
        Some(&cookie),
        Some(json!({
            "enabled": true,
            "usd_to_cny_rate": 7.25,
            "daily_cost_limit_usd": 1.0,
            "warn_ratio": 0.8,
            "pause_background_on_warn": true,
            "price_overrides": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(raised["status"]["level"].as_str(), Some("ok"));

    let (st, _, _) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&cookie),
        Some(json!({ "content": "放开限额后再试一次", "send_id": "send-usage-3" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    wait_for_assignments(&app, &cookie, 3).await;
    assert_eq!(mock_llm.calls.load(Ordering::SeqCst), 2);

    // 4. Clear usage history and verify reset
    let (st, _, cleared) =
        json_request(&app, "DELETE", "/api/usage/history", Some(&cookie), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cleared["deleted"].as_u64(), Some(2));

    let (_, _, after_clear) =
        json_request(&app, "GET", "/api/usage/summary?days=7", Some(&cookie), None).await;
    assert_eq!(after_clear["today"]["calls"].as_u64(), Some(0));
}
