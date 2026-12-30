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
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tower::ServiceExt;

fn test_tempdir() -> tempfile::TempDir {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(&base).unwrap()
}

struct RecordingMockLlm {
    recorded_prompts: Arc<Mutex<Vec<Vec<String>>>>,
    hold_next_step: Arc<Mutex<bool>>,
    step_started: Arc<Notify>,
    release_step: Arc<Notify>,
}

impl RecordingMockLlm {
    fn new() -> Self {
        Self {
            recorded_prompts: Arc::new(Mutex::new(Vec::new())),
            hold_next_step: Arc::new(Mutex::new(false)),
            step_started: Arc::new(Notify::new()),
            release_step: Arc::new(Notify::new()),
        }
    }
}

#[async_trait]
impl LlmGateway for RecordingMockLlm {
    async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let msgs: Vec<String> = req.messages.iter().map(|m| m.content.clone()).collect();
        self.recorded_prompts.lock().unwrap().push(msgs.clone());

        let should_hold = {
            let mut g = self.hold_next_step.lock().unwrap();
            let v = *g;
            *g = false;
            v
        };

        if should_hold {
            let _ = tx.send(LlmStreamDelta::Text("初稿分析：先列出全部十项。".into())).await;
            self.step_started.notify_one();
            self.release_step.notified().await;
        } else if msgs.iter().any(|m| m.contains("[主人插话补充]")) {
            let _ = tx
                .send(LlmStreamDelta::Text("收到你的插话纠偏，已按要求精简为前三项。".into()))
                .await;
        } else {
            let _ = tx
                .send(LlmStreamDelta::Text("已完成 NAS 硬盘巡检与温度核查。".into()))
                .await;
        }

        let _ = tx
            .send(LlmStreamDelta::Usage(LlmUsage {
                input_tokens: 1_200,
                output_tokens: 300,
                cached_input_tokens: 0,
                cache_creation_tokens: 0,
                total_tokens: 1_500,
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
            latency_ms: 4,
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

async fn wait_for_assignments(app: &axum::Router, cookie: &str, expected_count: usize) {
    for _ in 0..160 {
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
async fn global_fts_search_start_fresh_context_and_mid_turn_steer_e2e() {
    let tmp = test_tempdir();
    let cfg = AppConfig::new(tmp.path().join("data"), "127.0.0.1".into(), 0).unwrap();
    let mock_llm = Arc::new(RecordingMockLlm::new());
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

    // 1. Send initial message with distinctive Chinese token for FTS5 + Start Fresh verification
    let (st, _, _) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&cookie),
        Some(json!({
            "content": "请帮我检查老旧暗号 ALPHA-OLD-999 的硬盘巡检日志",
            "send_id": "ctx-turn-1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    wait_for_assignments(&app, &cookie, 1).await;

    // 2. Global FTS5 search (`⌘K`) finds Chinese message accurately
    let (st, _, search_res) = json_request(
        &app,
        "GET",
        "/api/search?q=%E7%A1%AC%E7%9B%98%E5%B7%A1%E6%A3%80",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let hits = search_res["messages"].as_array().unwrap();
    assert!(!hits.is_empty(), "expected FTS5 search hit for 硬盘巡检");
    assert_eq!(hits[0]["thread_id"].as_str(), Some("thread-main-xiaozhi"));

    // 3. Context stats report active messages & observed tokens
    let (st, _, ctx_before) = json_request(
        &app,
        "GET",
        "/api/threads/thread-main-xiaozhi/context",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ctx_before["active_messages"].as_u64(), Some(2));
    assert_eq!(ctx_before["used_tokens"].as_u64(), Some(1_500));
    assert_eq!(ctx_before["context_limit"].as_u64(), Some(128_000));

    // 4. Start Fresh (`POST /context/reset`) keeps screen history but clears model window
    let (st, _, reset_resp) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/context/reset",
        Some(&cookie),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reset_resp["context"]["active_messages"].as_u64(), Some(0));
    assert_eq!(reset_resp["context"]["used_tokens"].as_u64(), Some(0));
    assert_eq!(
        reset_resp["message"]["metadata"]["context_boundary"].as_bool(),
        Some(true)
    );

    // Ensure on-screen messages still contain old messages + boundary divider
    let (_, _, list_after_reset) = json_request(
        &app,
        "GET",
        "/api/threads/thread-main-xiaozhi/messages",
        Some(&cookie),
        None,
    )
    .await;
    let screen_msgs = list_after_reset["messages"].as_array().unwrap();
    assert!(
        screen_msgs
            .iter()
            .any(|m| m["content"].as_str().unwrap_or("").contains("ALPHA-OLD-999")),
        "Start Fresh must keep old messages visible on screen"
    );

    // Send a new turn after Start Fresh -> LLM must NOT receive ALPHA-OLD-999
    let (st, _, _) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&cookie),
        Some(json!({ "content": "新话题 BETA-FRESH-100", "send_id": "ctx-turn-2" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    wait_for_assignments(&app, &cookie, 2).await;

    {
        let recorded = mock_llm.recorded_prompts.lock().unwrap();
        let last_call = recorded.last().expect("second LLM call recorded");
        assert!(
            !last_call.iter().any(|m| m.contains("ALPHA-OLD-999")),
            "old pre-reset message leaked into model context: {last_call:?}"
        );
        assert!(
            last_call.iter().any(|m| m.contains("BETA-FRESH-100")),
            "new post-reset message missing from model context: {last_call:?}"
        );
    }

    // 5. Restore context brings old messages back into active count
    let (st, _, restored) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/context/restore",
        Some(&cookie),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        restored["context"]["active_messages"].as_u64().unwrap() >= 4,
        "expected restored context to include all prior conversation messages"
    );

    // 6. Mid-turn Steer (even on pure-text step without tool calls!) must NOT be dropped
    *mock_llm.hold_next_step.lock().unwrap() = true;
    let (st, _, _) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&cookie),
        Some(json!({ "content": "请列出全部十项配置", "send_id": "ctx-turn-3" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Wait until step 1 is actively streaming inside Mock LLM
    tokio::time::timeout(Duration::from_secs(5), mock_llm.step_started.notified())
        .await
        .expect("step 1 should start streaming");

    // Send a mid-turn Steer message while the bot is running
    let (st, _, steer_resp) = json_request(
        &app,
        "POST",
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&cookie),
        Some(json!({ "content": "改成只列前三项", "send_id": "ctx-turn-3-steer" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(steer_resp["mode"].as_str(), Some("steered"));

    // Release step 1 and wait for the turn to finish step 2 honoring the steer
    mock_llm.release_step.notify_one();
    wait_for_assignments(&app, &cookie, 3).await;

    let recorded = mock_llm.recorded_prompts.lock().unwrap();
    let final_call = recorded.last().expect("steer follow-up step recorded");
    assert!(
        final_call
            .iter()
            .any(|m| m.contains("[主人插话补充]") && m.contains("改成只列前三项")),
        "mid-turn steer was dropped instead of feeding into follow-up step: {final_call:?}"
    );
}
