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
    MessageRecord, MessageRole, ProviderRecord, RoutineDeliveryMode, RoutineOverlapPolicy,
    RoutineRecord, RoutineSchedule,
};
use qnap_agent::routes::build_router;
use qnap_agent::storage::{core_repo, messages_repo};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use tower::ServiceExt;
use uuid::Uuid;

fn test_tempdir() -> tempfile::TempDir {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(&base).unwrap()
}

/// Smart scripted LLM that responds cleanly to Auto Room Router prompts, Background Upkeep prompts,
/// and normal assistant turns.
struct SmartCollabLlm {
    specialist_bot_id: String,
}

#[async_trait]
impl LlmGateway for SmartCollabLlm {
    async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let reply = if req.system_stable.contains("你是群聊智能路由器") {
            json!({
                "bot_id": self.specialist_bot_id,
                "confidence": 0.94,
                "reason": "硬盘温度与系统健康专长匹配"
            })
            .to_string()
        } else if req.system_stable.contains("你是轻量后台记忆提炼器") {
            json!({
                "facts": [
                    {
                        "fact": "主人偏好夜间 02:00 才运行硬盘巡检",
                        "target": "memory",
                        "category": "nas",
                        "source": "owner",
                        "quote": "夜间 02:00 才运行硬盘巡检"
                    },
                    {
                        "fact": "同伴胡编的幻觉记忆不应落盘",
                        "target": "memory",
                        "category": "nas",
                        "source": "owner",
                        "quote": "这段话主人根本没说过"
                    }
                ]
            })
            .to_string()
        } else {
            "收到，已完成硬盘温度检查（36°C 正常）。".into()
        };

        let _ = tx.send(LlmStreamDelta::Text(reply)).await;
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
            models: vec!["gpt-4o-mini".into()],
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

#[tokio::test]
async fn smart_collab_auto_router_upkeep_and_portable_team_package_e2e() {
    let tmp = test_tempdir();
    let cfg = AppConfig::new(tmp.path().to_path_buf(), "127.0.0.1".into(), 0).unwrap();

    // First compose with a placeholder, then re-compose with specialist ID? Easier: create bot with deterministic flow
    // Or inspect specialist ID via shared slot. Let's use a fixed specialist bot created via REST API and read its ID.
    let specialist_holder = Arc::new(std::sync::Mutex::new(String::new()));

    struct DynamicCollabLlm {
        specialist_id: Arc<std::sync::Mutex<String>>,
    }

    #[async_trait]
    impl LlmGateway for DynamicCollabLlm {
        async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
            let sid = self.specialist_id.lock().unwrap().clone();
            let inner = SmartCollabLlm {
                specialist_bot_id: sid,
            };
            inner.stream_chat(req, tx).await
        }

        async fn probe(&self, provider: &ProviderRecord, api_key: Option<&str>) -> ProbeResult {
            let inner = SmartCollabLlm {
                specialist_bot_id: String::new(),
            };
            inner.probe(provider, api_key).await
        }
    }

    let llm: Arc<dyn LlmGateway> = Arc::new(DynamicCollabLlm {
        specialist_id: Arc::clone(&specialist_holder),
    });
    let handles = compose_app(cfg, Some(llm)).unwrap();
    let state = handles.state.clone();
    let pairing_code = handles.pairing_code.clone();
    let app = build_router(state.clone());

    // 1. Pair admin
    let (st, cookie_opt, _) = json_request(
        &app,
        "POST",
        "/api/auth/pair",
        None,
        Some(json!({
            "pairing_code": pairing_code.unwrap(),
            "password": "TestPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = cookie_opt.unwrap();

    // 2. Configure provider with API key stored in vault
    let (st, _, _) = json_request(
        &app,
        "PUT",
        "/api/settings/providers",
        Some(&cookie),
        Some(json!({
            "id": "prov-main",
            "name": "TestProvider",
            "kind": "openai_compat",
            "base_url": "http://127.0.0.1:11434/v1",
            "default_model": "gpt-4o-mini",
            "models": ["gpt-4o-mini"],
            "api_key": "sk-secret-provider-key-9876543210",
            "enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 3. Create specialist NAS ops bot
    let (st, _, bot_resp) = json_request(
        &app,
        "POST",
        "/api/bots",
        Some(&cookie),
        Some(json!({
            "name": "小维",
            "emoji": "🛠️",
            "color": "#38BDF8",
            "role_summary": "NAS 硬件监控与硬盘 SMART 温度巡检专员",
            "allowed_tools": ["nas_health", "qpkg_inspect", "memory_update"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let specialist_id = bot_resp["bot"]["id"].as_str().unwrap().to_string();
    *specialist_holder.lock().unwrap() = specialist_id.clone();

    // 4. Test per-bot memory upkeep switches (default false, opt-in toggle & dependency cascade)
    assert_eq!(bot_resp["bot"]["auto_upkeep_enabled"], json!(false));
    assert_eq!(bot_resp["bot"]["room_capture_enabled"], json!(false));

    let (st, _, patched_bot) = json_request(
        &app,
        "PATCH",
        &format!("/api/bots/{specialist_id}"),
        Some(&cookie),
        Some(json!({
            "auto_upkeep_enabled": true,
            "room_capture_enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched_bot["auto_upkeep_enabled"], json!(true));
    assert_eq!(patched_bot["room_capture_enabled"], json!(true));

    // Turning off auto_upkeep_enabled must cascade off room_capture_enabled
    let (st, _, patched_off) = json_request(
        &app,
        "PATCH",
        &format!("/api/bots/{specialist_id}"),
        Some(&cookie),
        Some(json!({ "auto_upkeep_enabled": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched_off["auto_upkeep_enabled"], json!(false));
    assert_eq!(patched_off["room_capture_enabled"], json!(false));

    // Re-enable for the auto-routed room test below
    let (st, _, _) = json_request(
        &app,
        "PATCH",
        &format!("/api/bots/{specialist_id}"),
        Some(&cookie),
        Some(json!({
            "auto_upkeep_enabled": true,
            "room_capture_enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 5. Create an Auto-routed Room with xiaozhi (lead) + specialist
    let (st, _, room_resp) = json_request(
        &app,
        "POST",
        "/api/rooms",
        Some(&cookie),
        Some(json!({
            "name": "家庭中枢",
            "description": "智能自动路由群",
            "lead_bot_id": "xiaozhi",
            "routing_mode": "auto",
            "router_provider_id": "prov-main",
            "router_model": "gpt-4o-mini",
            "member_bot_ids": ["xiaozhi", specialist_id]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let room_id = room_resp["room"]["id"].as_str().unwrap().to_string();
    let room_thread_id = room_resp["thread"]["id"].as_str().unwrap().to_string();
    assert_eq!(room_resp["room"]["routing_mode"], json!("auto"));
    assert_eq!(room_resp["room"]["router_model"], json!("gpt-4o-mini"));

    // 6. Send an unmentioned room message -> Auto Room Router must pick specialist_id!
    let (st, _, turn_resp) = json_request(
        &app,
        "POST",
        &format!("/api/threads/{room_thread_id}/turns"),
        Some(&cookie),
        Some(json!({
            "send_id": Uuid::new_v4().to_string(),
            "content": "帮我查一下硬盘温度，顺便记住以后夜间 02:00 才运行硬盘巡检"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(turn_resp["mode"], json!("started"));
    assert_eq!(turn_resp["target_bots"], json!([specialist_id]));
    assert_eq!(turn_resp["routing"]["used_auto"], json!(true));
    assert_eq!(turn_resp["routing"]["bot_id"], json!(specialist_id));

    // Wait briefly for the async turn + background memory upkeep task to finish
    let mut found_assistant_routing = false;
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let (st, _, msgs_val) = json_request(
            &app,
            "GET",
            &format!("/api/threads/{room_thread_id}/messages?limit=20"),
            Some(&cookie),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        if let Some(arr) = msgs_val["messages"].as_array() {
            if let Some(asst) = arr.iter().find(|m| m["role"] == "assistant") {
                assert_eq!(asst["bot_id"], json!(specialist_id));
                assert_eq!(asst["metadata"]["routing"]["used_auto"], json!(true));
                found_assistant_routing = true;
                break;
            }
        }
    }
    assert!(found_assistant_routing, "auto-routed assistant reply should persist routing metadata");

    // Verify background room capture wrote ONLY the quote-verified owner fact and blocked hallucination
    let mut captured_verified = false;
    for _ in 0..40 {
        let mem = state.memory.read_bot_file(&specialist_id, "MEMORY.md").unwrap();
        if mem.content.contains("02:00") {
            assert!(!mem.content.contains("幻觉记忆"));
            captured_verified = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(captured_verified, "background room capture should write quote-verified owner fact");

    // 7. Portable `.md` team export / preview / import E2E
    // Add an enabled routine + private chat/memory to prove export strips private data & import pauses routines
    let now = Utc::now();
    let rtn = RoutineRecord {
        id: "rtn-e2e-check".into(),
        name: "每日巡检".into(),
        bot_id: specialist_id.clone(),
        thread_id: None,
        delivery_mode: RoutineDeliveryMode::TargetThread,
        schedule: RoutineSchedule::Daily {
            time: "02:00".into(),
            weekdays: vec![],
            timezone: "Asia/Shanghai".into(),
        },
        prompt: "检查硬盘温度".into(),
        enabled: true,
        overlap: RoutineOverlapPolicy::Skip,
        continuity: false,
        next_run_at: Some(now),
        last_run_at: None,
        last_status: None,
        last_error: None,
        run_count: 0,
        created_by: "owner".into(),
        created_at: now,
        updated_at: now,
    };
    state
        .storage
        .with_core_write(|c| core_repo::upsert_routine(c, &rtn))
        .unwrap();
    state
        .storage
        .with_messages_write(|c| {
            messages_repo::insert_message(
                c,
                &MessageRecord {
                    id: Uuid::now_v7().to_string(),
                    thread_id: format!("thread-main-{specialist_id}"),
                    role: MessageRole::User,
                    bot_id: None,
                    content: "SENSITIVE_PRIVATE_CHAT_SHOULD_NOT_EXPORT".into(),
                    reasoning: None,
                    metadata: json!({}),
                    pending_req_id: None,
                    created_at: now,
                },
            )
        })
        .unwrap();

    let (st, _, exp_val) = json_request(
        &app,
        "POST",
        "/api/teams/export",
        Some(&cookie),
        Some(json!({
            "bot_ids": ["xiaozhi", specialist_id],
            "room_ids": [room_id],
            "include_routines": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let md = exp_val["markdown"].as_str().unwrap();
    assert!(!md.contains("sk-secret-provider-key-9876543210"));
    assert!(!md.contains("SENSITIVE_PRIVATE_CHAT_SHOULD_NOT_EXPORT"));
    assert!(!md.contains("夜间 02:00 才运行硬盘巡检")); // MEMORY.md must NOT be exported
    assert_eq!(exp_val["summary"]["bot_count"], json!(2));
    assert_eq!(exp_val["summary"]["room_count"], json!(1));
    assert_eq!(exp_val["summary"]["routine_count"], json!(1));

    // Preview import
    let tampered = md.replace("\"enabled\": false", "\"enabled\": true");
    let (st, _, prev_val) = json_request(
        &app,
        "POST",
        "/api/teams/import/preview",
        Some(&cookie),
        Some(json!({ "markdown": tampered })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prev_val["bots"].as_array().unwrap().len(), 2);
    assert_eq!(prev_val["security"]["routines_forced_paused"], json!(true));
    assert_eq!(prev_val["routines"][0]["forced_paused"], json!(true));

    // Apply import
    let (st, _, imp_val) = json_request(
        &app,
        "POST",
        "/api/teams/import",
        Some(&cookie),
        Some(json!({
            "markdown": tampered,
            "import_rooms": true,
            "import_routines": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(imp_val["created_bots"].as_array().unwrap().len(), 2);
    assert_eq!(imp_val["created_rooms"].as_array().unwrap().len(), 1);
    assert_eq!(imp_val["created_routines"].as_array().unwrap().len(), 1);
    assert_eq!(imp_val["created_routines"][0]["enabled"], json!(false));
}
