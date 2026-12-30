use anyhow::Result;
use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{Duration, Utc};
use http_body_util::BodyExt;
use qnap_agent::adapters::llm::{
    LlmGateway, LlmRequest, LlmRole, LlmStreamDelta, LlmToolCall, ProbeResult,
};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{
    ApprovalMode, Authority, ProviderKind, ProviderRecord, RoutineRunStatus, TurnEvidence,
};
use qnap_agent::orchestrator::bot_ops::{CreateBotActor, CreateBotParams, create_bot_flow};
use qnap_agent::orchestrator::routines::{CreateRoutineInput, RoutineActor};
use qnap_agent::routes::build_router;
use qnap_agent::storage::{core_repo, messages_repo};
use qnap_agent::tools::{ToolContext, ToolRegistry};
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

struct RoutineMockLlm {
    seen_prompts: Arc<Mutex<Vec<String>>>,
    run_counter: Arc<Mutex<u64>>,
}

impl RoutineMockLlm {
    fn new() -> Self {
        Self {
            seen_prompts: Arc::new(Mutex::new(Vec::new())),
            run_counter: Arc::new(Mutex::new(0)),
        }
    }
}

#[async_trait]
impl LlmGateway for RoutineMockLlm {
    async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let last_user = req
            .messages
            .iter()
            .rev()
            .find(|m| matches!(m.role, LlmRole::User))
            .map(|m| m.content.clone())
            .unwrap_or_default();
        self.seen_prompts.lock().unwrap().push(last_user.clone());

        let n = {
            let mut c = self.run_counter.lock().unwrap();
            *c += 1;
            *c
        };

        let reply = if last_user.contains("<previous-run") {
            format!("第 {n} 次巡检完成：已对比上次运行摘要，一切正常。")
        } else {
            format!("第 {n} 次巡检完成：存储卷占用 42%，内存健康。")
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
            latency_ms: 5,
            message: "ok".into(),
            models: vec!["mock-model".into()],
        }
    }
}

async fn json_request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(t) = token {
        builder = builder.header("authorization", format!("Bearer {t}"));
    }
    let req_body = match body {
        Some(v) => Body::from(v.to_string()),
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(req_body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val)
}

#[tokio::test]
async fn routines_rest_crud_preview_run_continuity_and_undo_work_end_to_end() {
    let dir = test_tempdir();
    let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 0).unwrap();
    let mock_llm = Arc::new(RoutineMockLlm::new());
    let handles = compose_app(cfg, Some(Arc::clone(&mock_llm) as Arc<dyn LlmGateway>)).unwrap();
    let state = handles.state;
    let pairing_code = handles.pairing_code.unwrap();

    // Seed an enabled provider so routine execution runs end-to-end
    state.vault.set_secret("provider/mock", "sk-mock-1234").unwrap();
    state
        .storage
        .with_core_write(|c| {
            core_repo::upsert_provider(
                c,
                &ProviderRecord {
                    id: "p-mock".into(),
                    name: "Mock".into(),
                    kind: ProviderKind::OpenaiCompat,
                    base_url: "http://127.0.0.1:9".into(),
                    default_model: "mock-model".into(),
                    models: vec!["mock-model".into()],
                    cred_alias: "provider/mock".into(),
                    has_api_key: true,
                    enabled: true,
                    updated_at: Utc::now(),
                },
            )
        })
        .unwrap();

    let app = build_router(state.clone());

    // Pair & get session token
    let (status, pair_res) = json_request(
        &app,
        "POST",
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pairing_code, "password": "TestPassword123!" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = pair_res["token"].as_str().unwrap().to_string();

    // 1. Preview valid cron & reject invalid macro
    let (st_ok, preview) = json_request(
        &app,
        "POST",
        "/api/routines/preview",
        Some(&token),
        Some(json!({
            "schedule": { "type": "cron", "expression": "0 9 L * *", "timezone": "Asia/Shanghai" },
            "count": 3
        })),
    )
    .await;
    assert_eq!(st_ok, StatusCode::OK);
    assert_eq!(preview["next_runs"].as_array().unwrap().len(), 3);

    let (st_bad, _) = json_request(
        &app,
        "POST",
        "/api/routines/preview",
        Some(&token),
        Some(json!({
            "schedule": { "type": "cron", "expression": "@daily", "timezone": "Asia/Shanghai" }
        })),
    )
    .await;
    assert_eq!(st_bad, StatusCode::BAD_REQUEST);

    // 2. Create routine with dedicated thread & continuity enabled
    let (st_create, created) = json_request(
        &app,
        "POST",
        "/api/routines",
        Some(&token),
        Some(json!({
            "name": "每日 NAS 巡检",
            "bot_id": "xiaozhi",
            "delivery_mode": "dedicated_thread",
            "schedule": { "type": "daily", "time": "09:00", "weekdays": [], "timezone": "Asia/Shanghai" },
            "prompt": "请巡检 NAS 磁盘与内存健康状态",
            "continuity": true
        })),
    )
    .await;
    assert_eq!(st_create, StatusCode::CREATED);
    let routine_id = created["routine"]["id"].as_str().unwrap().to_string();
    assert!(created["routine"]["next_run_at"].is_string());
    assert_eq!(created["next_runs"].as_array().unwrap().len(), 3);

    // 3. Trigger run-now twice and verify continuity `<previous-run>` block on second run
    let (st_run1, run1_val) = json_request(
        &app,
        "POST",
        &format!("/api/routines/{routine_id}/run-now"),
        Some(&token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st_run1, StatusCode::ACCEPTED);
    let exec_thread_id = run1_val["run"]["thread_id"].as_str().unwrap().to_string();
    assert_eq!(exec_thread_id, format!("thread-routine-{routine_id}"));

    // Wait for first run completion
    for _ in 0..40 {
        let runs = state.routines.list_runs(&routine_id, 10).unwrap();
        if runs.first().is_some_and(|r| r.status == RoutineRunStatus::Completed) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let runs_after_1 = state.routines.list_runs(&routine_id, 10).unwrap();
    assert_eq!(runs_after_1.len(), 1);
    assert_eq!(runs_after_1[0].status, RoutineRunStatus::Completed);
    assert!(runs_after_1[0].summary.contains("第 1 次巡检完成"));

    // Second manual run should receive `<previous-run` excerpt
    let (st_run2, _) = json_request(
        &app,
        "POST",
        &format!("/api/routines/{routine_id}/run-now"),
        Some(&token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st_run2, StatusCode::ACCEPTED);

    for _ in 0..40 {
        let runs = state.routines.list_runs(&routine_id, 10).unwrap();
        if runs.len() >= 2 && runs[0].status == RoutineRunStatus::Completed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let runs_after_2 = state.routines.list_runs(&routine_id, 10).unwrap();
    assert_eq!(runs_after_2.len(), 2);
    assert!(runs_after_2[0].summary.contains("已对比上次运行摘要"));
    let prompts = mock_llm.seen_prompts.lock().unwrap();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].contains("<previous-run"));

    // Verify dedicated thread actually recorded activity + assistant messages
    let msgs = state
        .storage
        .with_messages_read(|c| messages_repo::list_messages(c, &exec_thread_id, 20))
        .unwrap();
    assert!(msgs.len() >= 4);

    // 4. Pause & delete routine, then revert delete via UndoLedger
    let (st_pause, paused) = json_request(
        &app,
        "PATCH",
        &format!("/api/routines/{routine_id}"),
        Some(&token),
        Some(json!({ "enabled": false })),
    )
    .await;
    assert_eq!(st_pause, StatusCode::OK);
    assert_eq!(paused["routine"]["enabled"], false);
    assert!(paused["routine"]["next_run_at"].is_null());

    let (st_del, del_val) = json_request(
        &app,
        "DELETE",
        &format!("/api/routines/{routine_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st_del, StatusCode::OK);
    let del_undo_id = del_val["undo_id"].as_str().unwrap();
    assert!(state.routines.get_routine(&routine_id).unwrap().is_none());

    // Undo deletion restores the routine
    let (st_undo, _) = json_request(
        &app,
        "POST",
        &format!("/api/undo/{del_undo_id}/revert"),
        Some(&token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st_undo, StatusCode::OK);
    assert!(state.routines.get_routine(&routine_id).unwrap().is_some());
}

#[tokio::test]
async fn scheduler_fires_once_routine_automatically_and_disables_it() {
    let dir = test_tempdir();
    let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 0).unwrap();
    let mock_llm = Arc::new(RoutineMockLlm::new());
    let handles = compose_app(cfg, Some(Arc::clone(&mock_llm) as Arc<dyn LlmGateway>)).unwrap();
    let state = handles.state;

    state.vault.set_secret("provider/mock", "sk-mock-1234").unwrap();
    state
        .storage
        .with_core_write(|c| {
            core_repo::upsert_provider(
                c,
                &ProviderRecord {
                    id: "p-mock".into(),
                    name: "Mock".into(),
                    kind: ProviderKind::OpenaiCompat,
                    base_url: "http://127.0.0.1:9".into(),
                    default_model: "mock-model".into(),
                    models: vec!["mock-model".into()],
                    cred_alias: "provider/mock".into(),
                    has_api_key: true,
                    enabled: true,
                    updated_at: Utc::now(),
                },
            )
        })
        .unwrap();

    let worker = state.routines.spawn_worker();

    // Create a `once` routine scheduled 1 second in the future
    let outcome = state
        .routines
        .create_routine(
            RoutineActor::Owner,
            CreateRoutineInput {
                name: "一秒后一次性提醒".into(),
                bot_id: "xiaozhi".into(),
                thread_id: None,
                delivery_mode: None,
                schedule: qnap_agent::contracts::RoutineSchedule::Once {
                    at: Utc::now() + Duration::seconds(1),
                },
                prompt: "提醒我检查下载完成情况".into(),
                enabled: Some(true),
                continuity: Some(false),
            },
        )
        .unwrap();
    let rid = outcome.routine.id;

    // Wait up to 4 seconds for the scheduler worker to fire & finish
    let mut completed = false;
    for _ in 0..80 {
        let runs = state.routines.list_runs(&rid, 5).unwrap();
        if runs.first().is_some_and(|r| r.status == RoutineRunStatus::Completed) {
            completed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    worker.abort();

    assert!(completed, "once routine should auto-fire and complete");
    let latest = state.routines.get_routine(&rid).unwrap().unwrap();
    assert!(!latest.enabled, "once routine must disable itself after firing");
    assert!(latest.next_run_at.is_none());
    assert_eq!(latest.run_count, 1);
}

#[tokio::test]
async fn manage_routines_tool_enforces_authority_and_cascades_on_bot_delete() {
    let dir = test_tempdir();
    let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 0).unwrap();
    let mock_llm = Arc::new(RoutineMockLlm::new());
    let handles = compose_app(cfg.clone(), Some(Arc::clone(&mock_llm) as Arc<dyn LlmGateway>)).unwrap();
    let state = handles.state;

    // Create a custom bot and confirm it receives `manage_routines` by default
    let created = create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &ToolRegistry::known_tool_names(),
        CreateBotActor::Owner,
        CreateBotParams {
            name: "巡检专员".into(),
            emoji: Some("🛡️".into()),
            color: Some("#14B8A6".into()),
            role_summary: Some("负责定时巡检".into()),
            group_name: None,
            soul_md: None,
            provider_id: None,
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: vec![],
            allowed_roots: vec![],
            memory_grants: vec![],
            pinned: true,
            join_room_ids: vec![],
            onboarding: false,
        },
    )
    .unwrap();
    let bot = created.bot;
    assert!(bot.allowed_tools.iter().any(|t| t == "manage_routines"));

    // 1. InfoOnly context MUST be blocked from creating a routine via manage_routines tool
    let routine_svc = Arc::new(qnap_agent::orchestrator::routines::WeakRoutineService(
        Arc::downgrade(&state.routines),
    ));
    let info_ctx = ToolContext {
        cfg: cfg.clone(),
        storage: Arc::clone(&state.storage),
        vault: Arc::clone(&state.vault),
        memory: Arc::clone(&state.memory),
        broker: Arc::clone(&state.broker),
        undo: Arc::clone(&state.undo),
        bus: Arc::clone(&state.bus),
        bot: bot.clone(),
        thread_id: created.main_thread.id.clone(),
        assignment_id: "a-info".into(),
        authority: Authority::InfoOnly,
        delegation_chain: vec![bot.id.clone()],
        coordinator: None,
        routines: Some(routine_svc.clone()),
    };
    let blocked = state
        .runtime
        .execute_tool_guarded(
            &info_ctx,
            ApprovalMode::Full,
            &LlmToolCall {
                id: "c1".into(),
                name: "manage_routines".into(),
                arguments: json!({
                    "action": "create",
                    "name": "非法注入任务",
                    "prompt": "做坏事",
                    "schedule": { "type": "daily", "time": "09:00", "timezone": "Asia/Shanghai" }
                }),
            },
            &mut TurnEvidence::default(),
        )
        .await;
    assert!(blocked.is_err(), "InfoOnly MUST NOT create routines");

    // 2. Owner context creates routine via manage_routines with weekday names & flexible keys
    let owner_ctx = ToolContext {
        cfg,
        storage: Arc::clone(&state.storage),
        vault: Arc::clone(&state.vault),
        memory: Arc::clone(&state.memory),
        broker: Arc::clone(&state.broker),
        undo: Arc::clone(&state.undo),
        bus: Arc::clone(&state.bus),
        bot: bot.clone(),
        thread_id: created.main_thread.id.clone(),
        assignment_id: "a-owner".into(),
        authority: Authority::Owner,
        delegation_chain: vec![bot.id.clone()],
        coordinator: None,
        routines: Some(routine_svc),
    };
    let created_tool_out = state
        .runtime
        .execute_tool_guarded(
            &owner_ctx,
            ApprovalMode::Full,
            &LlmToolCall {
                id: "c2".into(),
                name: "manage_routines".into(),
                arguments: json!({
                    "action": "create",
                    "name": "工作日早报",
                    "prompt": "汇报今日状态",
                    "schedule": {
                        "type": "weekly",
                        "time": "08:30",
                        "weekdays": ["mon", "wed", "fri"],
                        "timeZone": "Asia/Shanghai"
                    }
                }),
            },
            &mut TurnEvidence::default(),
        )
        .await
        .unwrap();
    assert!(created_tool_out.contains("工作日早报"));

    let list_before = state.routines.list_routines().unwrap();
    assert_eq!(list_before.len(), 1);
    assert_eq!(list_before[0].bot_id, bot.id);

    // 3. Deleting the bot cascades and deletes its routines
    state
        .storage
        .with_core_write(|c| core_repo::delete_bot(c, &bot.id))
        .unwrap();
    let list_after = state.routines.list_routines().unwrap();
    assert!(list_after.is_empty(), "deleting bot must cascade delete its routines");
}
