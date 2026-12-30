use anyhow::Result;
use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use qnap_agent::adapters::llm::{LlmGateway, LlmRequest, LlmStreamDelta, ProbeResult};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{
    ApprovalMode, MessageRecord, MessageRole, ProviderKind, ProviderRecord, QuickTagSource,
};
use qnap_agent::orchestrator::bot_ops::{CreateBotActor, CreateBotParams, create_bot_flow};
use qnap_agent::routes::build_router;
use qnap_agent::storage::{core_repo, messages_repo};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tower::ServiceExt;
use uuid::Uuid;

fn test_tempdir() -> tempfile::TempDir {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(&base).unwrap()
}

struct QuickTagMockLlm {
    response_json: Arc<Mutex<String>>,
    calls: Arc<Mutex<u32>>,
}

impl QuickTagMockLlm {
    fn new(resp: &str) -> Self {
        Self {
            response_json: Arc::new(Mutex::new(resp.to_string())),
            calls: Arc::new(Mutex::new(0)),
        }
    }
}

#[async_trait]
impl LlmGateway for QuickTagMockLlm {
    async fn stream_chat(&self, _req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        {
            let mut c = self.calls.lock().unwrap();
            *c += 1;
        }
        let body = self.response_json.lock().unwrap().clone();
        let _ = tx.send(LlmStreamDelta::Text(body)).await;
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
            models: vec!["mock-model".into()],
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

async fn setup_app(llm: Option<Arc<dyn LlmGateway>>) -> (tempfile::TempDir, qnap_agent::AppHandles, axum::Router, String) {
    let tmp = test_tempdir();
    let cfg = AppConfig::new(tmp.path().join("data"), "127.0.0.1".into(), 0).unwrap();
    let handles = compose_app(cfg, llm).unwrap();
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
    (tmp, handles, app, cookie)
}

fn insert_user_msg(
    handles: &qnap_agent::AppHandles,
    thread_id: &str,
    content: &str,
    metadata: Value,
) {
    let msg = MessageRecord {
        id: Uuid::now_v7().to_string(),
        thread_id: thread_id.into(),
        role: MessageRole::User,
        bot_id: None,
        content: content.into(),
        reasoning: None,
        metadata,
        pending_req_id: None,
        created_at: Utc::now(),
    };
    handles
        .state
        .storage
        .with_messages_write(|c| messages_repo::insert_message(c, &msg))
        .unwrap();
}

#[tokio::test]
async fn blank_bot_produces_no_tags_while_specialist_bot_produces_tailored_tags() {
    let (_tmp, handles, app, cookie) = setup_app(None).await;
    let valid_tools: Vec<String> = handles
        .state
        .tools
        .all_specs()
        .into_iter()
        .map(|s| s.name)
        .collect();

    // 1. Blank onboarding bot -> Rule 3: should produce NO quick tags
    let blank = create_bot_flow(
        &handles.state.storage,
        &handles.state.memory,
        &handles.state.undo,
        &handles.state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: "Maple".into(),
            emoji: Some("🍁".into()),
            color: Some("#EA584D".into()),
            role_summary: Some("你好，我是 Maple。你希望我帮你做什么？".into()),
            group_name: None,
            soul_md: None,
            provider_id: None,
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: Vec::new(),
            allowed_roots: Vec::new(),
            memory_grants: Vec::new(),
            pinned: false,
            join_room_ids: Vec::new(),
            onboarding: true,
        },
    )
    .unwrap();

    // Even after one-off greetings, blank bot stays empty
    insert_user_msg(&handles, &blank.main_thread.id, "你好", json!({}));
    insert_user_msg(&handles, &blank.main_thread.id, "谢谢", json!({}));

    let (st, _, blank_res) = json_request(
        &app,
        "POST",
        &format!("/api/bots/{}/quick-tags/refresh", blank.bot.id),
        Some(&cookie),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(blank_res["tags"].as_array().unwrap().len(), 0);

    // 2. Specialist PT + Transmission bot -> Rule 1: tailored tags derived from its tools
    let pt_bot = create_bot_flow(
        &handles.state.storage,
        &handles.state.memory,
        &handles.state.undo,
        &handles.state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: "PT下载管家".into(),
            emoji: Some("📥".into()),
            color: Some("#0EA5E9".into()),
            role_summary: Some("管理 PT 站点搜索与 Transmission 下载任务".into()),
            group_name: None,
            soul_md: Some("# PT下载管家\n专注 PT 搜片找种与下载进度管理。".into()),
            provider_id: None,
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: vec![
                "pt_sites_search".into(),
                "transmission_list".into(),
            ],
            allowed_roots: Vec::new(),
            memory_grants: Vec::new(),
            pinned: false,
            join_room_ids: Vec::new(),
            onboarding: false,
        },
    )
    .unwrap();

    let (st, _, pt_res) = json_request(
        &app,
        "POST",
        &format!("/api/bots/{}/quick-tags/refresh", pt_bot.bot.id),
        Some(&cookie),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pt_tags = pt_res["tags"].as_array().unwrap();
    assert!(pt_tags.len() >= 3);
    assert!(pt_tags.iter().any(|t| t["label"].as_str().unwrap().contains("搜片")));
    assert!(pt_tags.iter().any(|t| t["label"].as_str().unwrap().contains("下载进度")));

    // Bootstrap exposes non-empty bot quick tags and omits empty blank bot
    let (st, _, boot) = json_request(&app, "GET", "/api/bootstrap", Some(&cookie), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(boot["quick_tags"].get(&blank.bot.id).is_none());
    assert!(boot["quick_tags"][&pt_bot.bot.id].as_array().unwrap().len() >= 3);

    // Deleting a bot cascades removal of its quick tags record
    let (st, _, del_res) = json_request(
        &app,
        "DELETE",
        &format!("/api/bots/{}", pt_bot.bot.id),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_res["deleted"], true);
    let stored = handles
        .state
        .storage
        .with_core_read(|c| core_repo::get_bot_quick_tags(c, &pt_bot.bot.id))
        .unwrap();
    assert!(stored.is_none());
}

#[tokio::test]
async fn periodic_frequency_distillation_promotes_recurring_prompts_and_supports_llm_summary() {
    let llm_resp = r#"[
      {"label": "你好", "prompt": "你好", "source": "profile", "frequency": 0},
      {"label": "查下载速度", "prompt": "查看当前 Transmission 所有任务的下载速度与进度", "source": "frequency", "frequency": 4},
      {"label": "搜4K新片", "prompt": "搜索近期热门 4K HDR 电影种子", "source": "hybrid", "frequency": 2}
    ]"#;
    let mock = Arc::new(QuickTagMockLlm::new(llm_resp));
    let (_tmp, handles, app, cookie) = setup_app(Some(mock.clone())).await;

    // Seed recurring human prompts + routine-triggered messages (must be ignored)
    for _ in 0..4 {
        insert_user_msg(
            &handles,
            "thread-main-xiaozhi",
            "帮我看看当前 NAS 温度和硬盘状态",
            json!({}),
        );
    }
    for _ in 0..5 {
        insert_user_msg(
            &handles,
            "thread-main-xiaozhi",
            "定时巡检消息不应计入用户高频",
            json!({ "routine_id": "rt-1" }),
        );
    }

    // Without provider configured, local deterministic distillation ranks the recurring prompt first
    let local_rec = handles
        .state
        .quick_tags
        .refresh_bot_now("xiaozhi", true)
        .await
        .unwrap();
    assert!(!local_rec.tags.is_empty());
    assert_eq!(local_rec.tags[0].source, QuickTagSource::Frequency);
    assert_eq!(local_rec.tags[0].frequency, 4);
    assert!(local_rec.tags[0].prompt.contains("NAS 温度和硬盘状态"));
    assert!(
        local_rec
            .tags
            .iter()
            .all(|t| !t.prompt.contains("定时巡检消息"))
    );
    assert_eq!(*mock.calls.lock().unwrap(), 0);

    // Configure an enabled provider -> LLM semantic summary kicks in and filters low-value greeting
    let now = Utc::now();
    let prov = ProviderRecord {
        id: "prov-mock".into(),
        name: "Mock".into(),
        kind: ProviderKind::OpenaiCompat,
        base_url: "https://mock.local/v1".into(),
        default_model: "mock-model".into(),
        models: vec!["mock-model".into()],
        cred_alias: "provider_mock".into(),
        has_api_key: false,
        enabled: true,
        updated_at: now,
    };
    handles
        .state
        .storage
        .with_core_write(|c| core_repo::upsert_provider(c, &prov))
        .unwrap();

    // Mark dirty activity and run periodic sweep
    handles.state.quick_tags.mark_turn_activity("xiaozhi");
    handles.state.quick_tags.mark_turn_activity("xiaozhi");
    handles.state.quick_tags.mark_turn_activity("xiaozhi");
    let swept = handles.state.quick_tags.run_periodic_sweep(false).await;
    assert_eq!(swept, 1);
    assert_eq!(*mock.calls.lock().unwrap(), 1);

    // Verify stored result via bootstrap API
    let (st, _, boot) = json_request(&app, "GET", "/api/bootstrap", Some(&cookie), None).await;
    assert_eq!(st, StatusCode::OK);
    let tags = boot["quick_tags"]["xiaozhi"].as_array().unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[0]["label"], "查下载速度");
    assert_eq!(tags[0]["source"], "frequency");
    assert_eq!(tags[1]["label"], "搜4K新片");
    assert_eq!(tags[1]["source"], "hybrid");

    // Idle periodic sweep when no bot is dirty does zero work
    let idle_swept = handles.state.quick_tags.run_periodic_sweep(false).await;
    assert_eq!(idle_swept, 0);
    assert_eq!(*mock.calls.lock().unwrap(), 1);
}
