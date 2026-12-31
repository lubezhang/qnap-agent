use anyhow::Result;
use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use qnap_agent::adapters::llm::{LlmGateway, LlmRequest, LlmStreamDelta, LlmToolCall, ProbeResult};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{ApprovalMode, Authority, ProviderRecord, TurnEvidence};
use qnap_agent::routes::build_router;
use qnap_agent::storage::core_repo;
use qnap_agent::tools::ToolContext;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::mpsc;
use tower::ServiceExt;

/// Deterministic mock LLM gateway that drives streaming text, reasoning, tool calls,
/// and multi-bot parallel replies without requiring external API keys.
struct MockLlmGateway;

#[async_trait]
impl LlmGateway for MockLlmGateway {
    async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let last_user = req
            .messages
            .iter()
            .rev()
            .find(|m| matches!(m.role, qnap_agent::adapters::llm::LlmRole::User))
            .map(|m| m.content.as_str())
            .unwrap_or("");
        let has_tool_result = req
            .messages
            .iter()
            .any(|m| matches!(m.role, qnap_agent::adapters::llm::LlmRole::Tool));

        // 1. Trigger fs_organize_move when prompted with MOVE_TEST
        if last_user.contains("MOVE_TEST:") && !has_tool_result {
            let parts: Vec<&str> = last_user.split("MOVE_TEST:").nth(1).unwrap().trim().split("->").collect();
            let _ = tx
                .send(LlmStreamDelta::ToolCall(LlmToolCall {
                    id: "call_move_1".into(),
                    name: "fs_organize_move".into(),
                    arguments: json!({
                        "src": parts[0].trim(),
                        "dst": parts[1].trim(),
                    }),
                }))
                .await;
            let _ = tx.send(LlmStreamDelta::Done { finish_reason: "tool_calls".into() }).await;
            return Ok(());
        }

        // 2. Trigger fs_delete when prompted with DELETE_TEST
        if last_user.contains("DELETE_TEST:") && !has_tool_result {
            let target = last_user.split("DELETE_TEST:").nth(1).unwrap().trim();
            let _ = tx
                .send(LlmStreamDelta::ToolCall(LlmToolCall {
                    id: "call_del_1".into(),
                    name: "fs_delete".into(),
                    arguments: json!({ "path": target, "reason": "user requested cleanup" }),
                }))
                .await;
            let _ = tx.send(LlmStreamDelta::Done { finish_reason: "tool_calls".into() }).await;
            return Ok(());
        }

        // 2b. Trigger create_bot when prompted with CREATE_BOT_TEST
        if last_user.contains("CREATE_BOT_TEST:") && !has_tool_result {
            let name = last_user.split("CREATE_BOT_TEST:").nth(1).unwrap().trim();
            let _ = tx
                .send(LlmStreamDelta::ToolCall(LlmToolCall {
                    id: "call_create_bot_1".into(),
                    name: "create_bot".into(),
                    arguments: json!({
                        "name": name,
                        "emoji": "📚",
                        "color": "#EC4899",
                        "role_summary": "家庭英语与双语阅读陪练助手",
                        "soul_md": "# 📚 英语陪练\n\n耐心温柔的双语学习伙伴。",
                        "join_rooms": ["family-hub"],
                    }),
                }))
                .await;
            let _ = tx.send(LlmStreamDelta::Done { finish_reason: "tool_calls".into() }).await;
            return Ok(());
        }

        // 3. Slow reply for mid-turn `steer` test
        if last_user.contains("SLOW_STEER") {
            let _ = tx.send(LlmStreamDelta::Reasoning("正在思考...".into())).await;
            tokio::time::sleep(std::time::Duration::from_millis(180)).await;
            let _ = tx.send(LlmStreamDelta::Text("慢响应已完成".into())).await;
            let _ = tx.send(LlmStreamDelta::Done { finish_reason: "stop".into() }).await;
            return Ok(());
        }

        // 4. Default role-aware reply (proves parallel @小维 @小知 isolation)
        let role_tag = if req.system_stable.contains("小维") {
            "小维运维汇报：状态正常"
        } else if req.system_stable.contains("小知") {
            "小知文件汇报：目录已检查"
        } else {
            "小智回复：收到"
        };
        let _ = tx.send(LlmStreamDelta::Text(role_tag.into())).await;
        let _ = tx.send(LlmStreamDelta::Done { finish_reason: "stop".into() }).await;
        Ok(())
    }

    async fn probe(&self, _provider: &ProviderRecord, _api_key: Option<&str>) -> ProbeResult {
        ProbeResult {
            ok: true,
            latency_ms: 5,
            message: "mock ok".into(),
            models: vec!["mock-model".into()],
        }
    }
}

async fn req_json(
    app: &axum::Router,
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
    let json_val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    (status, json_val)
}

#[tokio::test]
async fn stage1_full_e2e_auth_safety_undo_approval_room_and_memory() {
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let data_dir = tmp.path().join("agent-data");
    let share_dir = tmp.path().join("share-docs");
    std::fs::create_dir_all(&share_dir).unwrap();

    let cfg = AppConfig::new(data_dir.clone(), "127.0.0.1".into(), 8630).unwrap();
    let handles = compose_app(cfg.clone(), Some(Arc::new(MockLlmGateway))).unwrap();
    let state = handles.state.clone();
    let pairing_code = handles.pairing_code.expect("initial pairing code must exist");
    let app = build_router(state.clone());

    // 1. Before pairing, protected APIs MUST return 401
    let (st, _) = req_json(&app, Method::GET, "/api/bootstrap", None, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // 2. Complete pairing -> get Bearer token; reusing pairing code fails
    let (st, pair_res) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pairing_code, "password": "MyAdminPassword123" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let token = pair_res["token"].as_str().unwrap().to_string();

    let (st, _) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pairing_code, "password": "OtherPassword123" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 3. Configure provider (API key write-only, never echoed back)
    let (st, prov) = req_json(
        &app,
        Method::PUT,
        "/api/settings/providers",
        Some(&token),
        Some(json!({
            "name": "MockProvider",
            "kind": "openai_compat",
            "base_url": "https://api.example.com/v1",
            "default_model": "mock-model",
            "api_key": "sk-top-secret-never-echo-99999",
            "enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prov["has_api_key"], true);
    assert!(!prov.to_string().contains("sk-top-secret-never-echo-99999"));

    // 4. Whitelist roots reject /, /etc, /tmp, data/ and accept valid share_dir
    for bad in ["/", "/etc", "/tmp", &data_dir.display().to_string()] {
        let (st, _) = req_json(
            &app,
            Method::PUT,
            "/api/settings/roots",
            Some(&token),
            Some(json!({ "roots": [bad] })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "expected 403 for root {bad}");
    }

    let share_str = share_dir.display().to_string();
    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/settings/roots",
        Some(&token),
        Some(json!({ "roots": [share_str] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Create two user-defined specialist bots (no hardcoded business bots seeded by default)
    let (st, created_ops) = req_json(
        &app,
        Method::POST,
        "/api/bots",
        Some(&token),
        Some(json!({
            "name": "小维",
            "emoji": "🛠️",
            "color": "#F59E0B",
            "role_summary": "服务器运维巡检助手",
            "group_name": "服务器",
            "allowed_tools": ["nas_health", "qpkg_inspect", "memory_update", "session_search", "ask_user"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create ops bot failed: {created_ops}");
    let ops_bot_id = created_ops["bot"]["id"].as_str().unwrap().to_string();

    let (st, created_fs) = req_json(
        &app,
        Method::POST,
        "/api/bots",
        Some(&token),
        Some(json!({
            "name": "小知",
            "emoji": "📂",
            "color": "#10B981",
            "role_summary": "目录整理助手",
            "allowed_tools": ["fs_list_search", "fs_read_preview", "fs_organize_move", "fs_dedup_scan", "fs_delete", "memory_update", "session_search", "ask_user"],
            "allowed_roots": [share_str]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create fs bot failed: {created_fs}");
    let fs_bot_id = created_fs["bot"]["id"].as_str().unwrap().to_string();
    let fs_thread_id = created_fs["main_thread"]["id"].as_str().unwrap().to_string();

    // 5. InfoOnly context MUST block write/delete tools and log audit entry
    let bot_fs = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, &fs_bot_id))
        .unwrap()
        .unwrap();
    let info_ctx = ToolContext {
        cfg: cfg.clone(),
        storage: Arc::clone(&state.storage),
        vault: Arc::clone(&state.vault),
        memory: Arc::clone(&state.memory),
        broker: Arc::clone(&state.broker),
        undo: Arc::clone(&state.undo),
        bus: Arc::clone(&state.bus),
        bot: bot_fs.clone(),
        thread_id: fs_thread_id.clone(),
        assignment_id: "a-sec".into(),
        authority: Authority::InfoOnly,
        delegation_chain: vec![fs_bot_id.clone()],
        coordinator: None,
        routines: None,
    };
    let mut ev = TurnEvidence::default();
    let blocked = state
        .runtime
        .execute_tool_guarded(
            &info_ctx,
            ApprovalMode::Full,
            &LlmToolCall {
                id: "c1".into(),
                name: "fs_delete".into(),
                arguments: json!({ "path": share_dir.join("x.txt").display().to_string() }),
            },
            &mut ev,
        )
        .await;
    assert!(blocked.is_err());
    assert!(state.storage.with_core_read(core_repo::verify_audit_chain).unwrap());

    // 6. Full mode: fs_organize_move runs WITHOUT approval -> Undo restores original path
    let src_file = share_dir.join("report.txt");
    let dst_file = share_dir.join("2026/report.txt");
    std::fs::write(&src_file, "nas report").unwrap();

    let (st, turn_resp) = req_json(
        &app,
        Method::POST,
        &format!("/api/threads/{fs_thread_id}/turns"),
        Some(&token),
        Some(json!({
            "content": format!("MOVE_TEST: {} -> {}", src_file.display(), dst_file.display()),
            "sendId": "idemp-move-1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Idempotent duplicate sendId returns identical receipt without double-running
    let (st2, turn_resp2) = req_json(
        &app,
        Method::POST,
        &format!("/api/threads/{fs_thread_id}/turns"),
        Some(&token),
        Some(json!({
            "content": format!("MOVE_TEST: {} -> {}", src_file.display(), dst_file.display()),
            "sendId": "idemp-move-1"
        })),
    )
    .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(turn_resp["message"]["id"], turn_resp2["message"]["id"]);

    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    assert!(dst_file.exists());
    assert!(!src_file.exists());

    // Revert via HTTP /api/undo/{id}/revert
    let (_, undo_list) = req_json(&app, Method::GET, "/api/undo", Some(&token), None).await;
    let move_undo_id = undo_list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["action"]["type"] == "fs_move")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (st, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/undo/{move_undo_id}/revert"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(src_file.exists());
    assert!(!dst_file.exists());

    // 7. Full mode: fs_delete STILL forces ApprovalBroker card (deny keeps file; allow deletes file)
    let del_file = share_dir.join("victim.txt");
    std::fs::write(&del_file, "important").unwrap();

    // 7a. Deny -> file stays intact
    let (st, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/threads/{fs_thread_id}/turns"),
        Some(&token),
        Some(json!({ "content": format!("DELETE_TEST: {}", del_file.display()) })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    let pending = state.broker.list_pending();
    assert_eq!(pending.len(), 1);
    let req_id_deny = pending[0].req_id.clone();

    let (st, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/requests/{req_id_deny}/respond"),
        Some(&token),
        Some(json!({ "decision": "deny" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(del_file.exists(), "file must remain intact when delete approval is denied");

    // 7b. Allow -> file deleted
    let (st, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/threads/{fs_thread_id}/turns"),
        Some(&token),
        Some(json!({ "content": format!("DELETE_TEST: {}", del_file.display()) })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    let pending = state.broker.list_pending();
    assert_eq!(pending.len(), 1);
    let req_id_allow = pending[0].req_id.clone();

    let (st, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/requests/{req_id_allow}/respond"),
        Some(&token),
        Some(json!({ "decision": "allow" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    assert!(!del_file.exists(), "file must be deleted once approved");

    // 8. Everyone room parallel dispatch (`@小维 @小知` and `@everyone`)
    let (st, _) = req_json(
        &app,
        Method::POST,
        "/api/threads/thread-room-family-hub/turns",
        Some(&token),
        Some(json!({ "content": "@小维 @小知 请各自汇报状态" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

    let (_, room_msgs) = req_json(
        &app,
        Method::GET,
        "/api/threads/thread-room-family-hub/messages",
        Some(&token),
        None,
    )
    .await;
    let arr = room_msgs["messages"].as_array().unwrap();
    let has_xiaowei = arr.iter().any(|m| {
        m["bot_id"] == ops_bot_id
            && m["content"].as_str().unwrap_or("").contains("小维运维汇报")
    });
    let has_xiaozhi_fs = arr.iter().any(|m| {
        m["bot_id"] == fs_bot_id
            && m["content"].as_str().unwrap_or("").contains("小知文件汇报")
    });
    assert!(has_xiaowei && has_xiaozhi_fs, "both @小维 and @小知 must reply independently");

    // `@everyone` dispatches every member in Everyone room
    let (st, ev_turn) = req_json(
        &app,
        Method::POST,
        "/api/threads/thread-room-family-hub/turns",
        Some(&token),
        Some(json!({ "content": "@everyone 全员签到" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ev_turn["target_bots"].as_array().unwrap().len(), 3);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

    // 8b. Direct chat cross-bot & @group summoning (`@小维` and `@服务器` from primary bot's DM)
    let (st, dm_cross) = req_json(
        &app,
        Method::POST,
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&token),
        Some(json!({ "content": "@小维 帮我检查下状态" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dm_cross["target_bots"], json!([ops_bot_id]));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let (st, dm_group) = req_json(
        &app,
        Method::POST,
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&token),
        Some(json!({ "content": "@服务器 巡检一下" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dm_group["target_bots"], json!([ops_bot_id]));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let (_, dm_msgs) = req_json(
        &app,
        Method::GET,
        "/api/threads/thread-main-xiaozhi/messages",
        Some(&token),
        None,
    )
    .await;
    assert!(
        dm_msgs["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["bot_id"] == ops_bot_id && m["content"].as_str().unwrap_or("").contains("小维运维汇报")),
        "summoned bot must reply inside the direct chat thread"
    );

    // 9. Mid-turn `steer` & Low-memory 503 protection
    let (st, _) = req_json(
        &app,
        Method::POST,
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&token),
        Some(json!({ "content": "SLOW_STEER" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let (st, steer_resp) = req_json(
        &app,
        Method::POST,
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&token),
        Some(json!({ "content": "顺便帮我加一条补充条件" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(steer_resp["mode"], "steered");
    tokio::time::sleep(std::time::Duration::from_millis(260)).await;

    state.pressure.set_for_test(150); // < 220 MB threshold
    let (st, _) = req_json(
        &app,
        Method::POST,
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&token),
        Some(json!({ "content": "低压下新建轮次应返回 503" })),
    )
    .await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    state.pressure.set_for_test(1024);

    // 10. Memory HTTP 409 conflict returns currentHash & currentText
    let (st, mem_view) = req_json(
        &app,
        Method::GET,
        "/api/bots/xiaozhi/memory/file?path=MEMORY.md",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let orig_hash = mem_view["hash"].as_str().unwrap().to_string();

    let (st, conflict) = req_json(
        &app,
        Method::PUT,
        "/api/bots/xiaozhi/memory/file?path=MEMORY.md",
        Some(&token),
        Some(json!({ "content": "overwrite", "expectedHash": "deadbeef" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(conflict["currentHash"].as_str().unwrap(), orig_hash);
    assert!(conflict["currentText"].is_string());
}

#[tokio::test]
async fn agent_and_rest_create_bot_with_undo_approval_and_guardrails() {
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let data_dir = tmp.path().join("agent-data");
    let share_dir = tmp.path().join("share-media");
    std::fs::create_dir_all(&share_dir).unwrap();

    let cfg = AppConfig::new(data_dir.clone(), "127.0.0.1".into(), 8630).unwrap();
    let handles = compose_app(cfg.clone(), Some(Arc::new(MockLlmGateway))).unwrap();
    let state = handles.state.clone();
    let pairing_code = handles.pairing_code.expect("initial pairing code must exist");
    let app = build_router(state.clone());

    let (st, pair_res) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pairing_code, "password": "MyAdminPassword123" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let token = pair_res["token"].as_str().unwrap().to_string();

    // Register a mock provider
    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/settings/providers",
        Some(&token),
        Some(json!({
            "id": "prov-mock",
            "name": "MockProvider",
            "kind": "openai_compat",
            "base_url": "http://127.0.0.1:11434/v1",
            "default_model": "mock-model",
            "api_key": "sk-mock-secret",
            "enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Register global allowed root
    let share_str = share_dir.to_string_lossy().to_string();
    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/settings/roots",
        Some(&token),
        Some(json!({ "roots": [share_str] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 1. Agent (`xiaozhi`) creates a bot under default `Full Access + Undo` mode
    let mut sse_rx = state.bus.subscribe();
    let (st, _) = req_json(
        &app,
        Method::POST,
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&token),
        Some(json!({ "content": "CREATE_BOT_TEST:小译" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Wait for `bot.created` SSE event
    let mut saw_created_event = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(ev)) = tokio::time::timeout(std::time::Duration::from_millis(200), sse_rx.recv()).await {
            if ev.event_type == "bot.created" && ev.payload["bot"]["name"] == "小译" {
                saw_created_event = true;
                break;
            }
        }
    }
    assert!(saw_created_event, "must emit bot.created SSE event");

    // Verify bot, SOUL.md, main thread, room membership, and Undo entry
    let (st, bots_val) = req_json(&app, Method::GET, "/api/bots", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);
    let created = bots_val
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["name"] == "小译")
        .expect("小译 bot must exist")
        .clone();
    let created_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["emoji"], "📚");
    assert_eq!(created["color"], "#EC4899");

    let (st, soul_view) = req_json(
        &app,
        Method::GET,
        &format!("/api/bots/{created_id}/memory/file?path=SOUL.md"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(soul_view["content"].as_str().unwrap().contains("英语陪练"));

    let (st, rooms_val) = req_json(&app, Method::GET, "/api/rooms", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);
    let hub = rooms_val
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "family-hub")
        .unwrap();
    assert!(
        hub["member_bot_ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m.as_str() == Some(created_id.as_str())),
        "new bot must join family-hub when requested"
    );

    // Revert the creation via UndoLedger -> bot, main thread & room membership cleanly removed
    let (st, undo_list) = req_json(&app, Method::GET, "/api/undo", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);
    let undo_entry = undo_list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["action"]["type"] == "bot_create" && u["action"]["bot_id"] == created_id)
        .expect("bot_create undo entry must be recorded");
    let undo_id = undo_entry["id"].as_str().unwrap().to_string();

    let (st, reverted) = req_json(
        &app,
        Method::POST,
        &format!("/api/undo/{undo_id}/revert"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reverted["reverted"], true);

    let bot_after_undo = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, &created_id))
        .unwrap();
    assert!(bot_after_undo.is_none(), "bot must be deleted after Undo revert");
    let thread_after_undo = state
        .storage
        .with_core_read(|c| core_repo::get_thread(c, &format!("thread-main-{created_id}")))
        .unwrap();
    assert!(thread_after_undo.is_none(), "main thread must be cleaned up on Undo revert");

    // 2. Security guardrails: InfoOnly blocks create_bot; recursive create_bot grant blocked; non-whitelisted root blocked
    let xiaozhi = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, "xiaozhi"))
        .unwrap()
        .unwrap();
    assert!(xiaozhi.allowed_tools.iter().any(|t| t == "create_bot"));

    let info_ctx = ToolContext {
        cfg: cfg.clone(),
        storage: Arc::clone(&state.storage),
        vault: Arc::clone(&state.vault),
        memory: Arc::clone(&state.memory),
        broker: Arc::clone(&state.broker),
        undo: Arc::clone(&state.undo),
        bus: Arc::clone(&state.bus),
        bot: xiaozhi.clone(),
        thread_id: "thread-main-xiaozhi".into(),
        assignment_id: "a-guard-1".into(),
        authority: Authority::InfoOnly,
        delegation_chain: vec!["xiaozhi".into()],
        coordinator: None,
        routines: None,
    };
    let res_info = state
        .runtime
        .execute_tool_guarded(
            &info_ctx,
            ApprovalMode::Full,
            &LlmToolCall {
                id: "c-info".into(),
                name: "create_bot".into(),
                arguments: json!({ "name": "恶意助手" }),
            },
            &mut TurnEvidence::default(),
        )
        .await;
    assert!(res_info.is_err(), "InfoOnly authority MUST block create_bot");

    let owner_ctx = ToolContext {
        cfg: cfg.clone(),
        storage: Arc::clone(&state.storage),
        vault: Arc::clone(&state.vault),
        memory: Arc::clone(&state.memory),
        broker: Arc::clone(&state.broker),
        undo: Arc::clone(&state.undo),
        bus: Arc::clone(&state.bus),
        bot: xiaozhi.clone(),
        thread_id: "thread-main-xiaozhi".into(),
        assignment_id: "a-guard-2".into(),
        authority: Authority::Owner,
        delegation_chain: vec!["xiaozhi".into()],
        coordinator: None,
        routines: None,
    };
    let res_recursive = state
        .runtime
        .execute_tool_guarded(
            &owner_ctx,
            ApprovalMode::Full,
            &LlmToolCall {
                id: "c-rec".into(),
                name: "create_bot".into(),
                arguments: json!({
                    "name": "子协调官",
                    "allowed_tools": ["create_bot", "list_bots"]
                }),
            },
            &mut TurnEvidence::default(),
        )
        .await;
    assert!(res_recursive.is_err(), "Agent MUST NOT recursively grant create_bot");

    let res_bad_root = state
        .runtime
        .execute_tool_guarded(
            &owner_ctx,
            ApprovalMode::Full,
            &LlmToolCall {
                id: "c-root".into(),
                name: "create_bot".into(),
                arguments: json!({
                    "name": "越权助手",
                    "allowed_roots": ["/etc"]
                }),
            },
            &mut TurnEvidence::default(),
        )
        .await;
    assert!(res_bad_root.is_err(), "Agent MUST NOT assign non-whitelisted root");

    // 3. Under `Ask` mode, Agent `create_bot` opens an Approval card instead of auto-executing
    let (st, _) = req_json(
        &app,
        Method::PATCH,
        "/api/bots/xiaozhi",
        Some(&token),
        Some(json!({ "approval_mode": "ask" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = req_json(
        &app,
        Method::POST,
        "/api/threads/thread-main-xiaozhi/turns",
        Some(&token),
        Some(json!({ "content": "CREATE_BOT_TEST:审批测试官" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let mut pending_id = None;
    for _ in 0..30 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let pending = state.broker.list_pending();
        if let Some(p) = pending.into_iter().find(|r| r.tool_name.as_deref() == Some("create_bot")) {
            pending_id = Some(p.req_id);
            break;
        }
    }
    let req_id = pending_id.expect("Ask mode MUST open approval card for create_bot");

    // Deny approval -> bot MUST NOT be created
    let (st, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/requests/{req_id}/respond"),
        Some(&token),
        Some(json!({ "decision": "deny" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;

    let (st, bots_val) = req_json(&app, Method::GET, "/api/bots", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !bots_val.as_array().unwrap().iter().any(|b| b["name"] == "审批测试官"),
        "denied create_bot must not create bot"
    );

    // 4. REST POST /api/bots validation & duplicate name rejection + onboarding greeting + DELETE cascade
    let (st, rest_created) = req_json(
        &app,
        Method::POST,
        "/api/bots",
        Some(&token),
        Some(json!({
            "name": "家庭账房",
            "emoji": "💰",
            "color": "#10B981",
            "role_summary": "家庭开销与预算统计",
            "allowed_roots": [share_str],
            "join_room_ids": ["family-hub"],
            "pinned": true,
            "onboarding": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let rest_bot_id = rest_created["bot"]["id"].as_str().unwrap().to_string();
    let rest_thread_id = rest_created["main_thread"]["id"].as_str().unwrap().to_string();

    let (st, greeting_msgs) = req_json(
        &app,
        Method::GET,
        &format!("/api/threads/{rest_thread_id}/messages"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let g_arr = greeting_msgs["messages"].as_array().unwrap();
    assert_eq!(g_arr.len(), 1);
    assert_eq!(g_arr[0]["role"], "assistant");
    assert_eq!(g_arr[0]["metadata"]["onboarding_starter"], true);
    assert!(g_arr[0]["content"].as_str().unwrap().contains("家庭账房"));

    // Duplicate name rejected with 400
    let (st, _) = req_json(
        &app,
        Method::POST,
        "/api/bots",
        Some(&token),
        Some(json!({ "name": "家庭账房" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 5. Duplicate Bot API clones profile + SOUL.md with auto-deduped name, and Chief hide guard
    let (st, dup1) = req_json(
        &app,
        Method::POST,
        &format!("/api/bots/{rest_bot_id}/duplicate"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(dup1["bot"]["name"], "家庭账房 副本");
    let dup1_id = dup1["bot"]["id"].as_str().unwrap().to_string();

    let (st, dup2) = req_json(
        &app,
        Method::POST,
        &format!("/api/bots/{rest_bot_id}/duplicate"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(dup2["bot"]["name"], "家庭账房 副本 2");

    // Archiving xiaozhi (Chief) is blocked
    let (st, _) = req_json(
        &app,
        Method::PATCH,
        "/api/bots/xiaozhi",
        Some(&token),
        Some(json!({ "hidden": true })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Archiving & restoring a custom bot works
    let (st, hidden_bot) = req_json(
        &app,
        Method::PATCH,
        &format!("/api/bots/{dup1_id}"),
        Some(&token),
        Some(json!({ "hidden": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hidden_bot["hidden"], true);

    let (st, restored_bot) = req_json(
        &app,
        Method::PATCH,
        &format!("/api/bots/{dup1_id}"),
        Some(&token),
        Some(json!({ "hidden": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(restored_bot["hidden"], false);

    // Custom groups CRUD: create -> assign bot -> rename cascades -> delete keeps bot ungrouped
    let (st, grp_res) = req_json(
        &app,
        Method::POST,
        "/api/groups",
        Some(&token),
        Some(json!({ "name": "服务器", "color": "#14B8A6" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(grp_res["groups"][0]["name"], "服务器");

    let (st, moved_bot) = req_json(
        &app,
        Method::PATCH,
        &format!("/api/bots/{dup1_id}"),
        Some(&token),
        Some(json!({ "group_name": "服务器" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(moved_bot["group_name"], "服务器");

    let (st, _) = req_json(
        &app,
        Method::PATCH,
        "/api/groups/%E6%9C%8D%E5%8A%A1%E5%99%A8",
        Some(&token),
        Some(json!({ "name": "云端节点" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let renamed_bot = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, &dup1_id))
        .unwrap()
        .unwrap();
    assert_eq!(renamed_bot.group_name.as_deref(), Some("云端节点"));

    let (st, _) = req_json(
        &app,
        Method::DELETE,
        "/api/groups/%E4%BA%91%E7%AB%AF%E8%8A%82%E7%82%B9",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ungrouped_bot = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, &dup1_id))
        .unwrap()
        .unwrap();
    assert_eq!(ungrouped_bot.group_name, None);

    // Deleting custom bot removes its main thread & room membership cleanly
    let (st, del_res) = req_json(
        &app,
        Method::DELETE,
        &format!("/api/bots/{rest_bot_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_res["deleted"], true);
    assert!(
        state
            .storage
            .with_core_read(|c| core_repo::get_thread(c, &format!("thread-main-{rest_bot_id}")))
            .unwrap()
            .is_none()
    );
}

struct AskPropagationMockLlm;

#[async_trait]
impl LlmGateway for AskPropagationMockLlm {
    async fn stream_chat(
        &self,
        req: LlmRequest,
        tx: mpsc::Sender<LlmStreamDelta>,
    ) -> anyhow::Result<()> {
        let has_tool_result = req
            .messages
            .iter()
            .any(|m| matches!(m.role, qnap_agent::adapters::llm::LlmRole::Tool));
        let last_user = req
            .messages
            .iter()
            .rev()
            .find(|m| matches!(m.role, qnap_agent::adapters::llm::LlmRole::User))
            .map(|m| m.content.as_str())
            .unwrap_or("");

        if !has_tool_result && last_user.contains("DELEGATE_WRITE_TEST") && req.system_stable.contains("受限发起人") {
            let _ = tx
                .send(LlmStreamDelta::ToolCall(LlmToolCall {
                    id: "call_coord_ask".into(),
                    name: "coordinate_bots".into(),
                    arguments: json!({
                        "bot_ids": ["全权执行官"],
                        "message": "RUN_MEMORY_WRITE_NOW",
                        "reply": "wait"
                    }),
                }))
                .await;
            let _ = tx.send(LlmStreamDelta::Done { finish_reason: "tool_calls".into() }).await;
            return Ok(());
        }

        if !has_tool_result && last_user.contains("RUN_MEMORY_WRITE_NOW") {
            let _ = tx
                .send(LlmStreamDelta::ToolCall(LlmToolCall {
                    id: "call_mem_write".into(),
                    name: "memory_update".into(),
                    arguments: json!({
                        "action": "add",
                        "content": "测试 Ask 传递是否拦住写入"
                    }),
                }))
                .await;
            let _ = tx.send(LlmStreamDelta::Done { finish_reason: "tool_calls".into() }).await;
            return Ok(());
        }

        let _ = tx.send(LlmStreamDelta::Text("done".into())).await;
        let _ = tx.send(LlmStreamDelta::Done { finish_reason: "stop".into() }).await;
        Ok(())
    }

    async fn probe(&self, _provider: &ProviderRecord, _api_key: Option<&str>) -> ProbeResult {
        ProbeResult {
            ok: true,
            latency_ms: 1,
            message: "ok".into(),
            models: vec!["mock-model".into()],
        }
    }
}

#[tokio::test]
async fn p0_security_guardrails_bot_id_traversal_privilege_subset_and_ask_propagation() {
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let data_dir = tmp.path().join("agent-data");
    let share_dir = tmp.path().join("share-allowed");
    let escape_dir = tmp.path().join("outside-target");
    std::fs::create_dir_all(&share_dir).unwrap();
    std::fs::create_dir_all(&escape_dir).unwrap();

    let cfg = AppConfig::new(data_dir.clone(), "127.0.0.1".into(), 8630).unwrap();
    let handles = compose_app(cfg.clone(), Some(Arc::new(AskPropagationMockLlm))).unwrap();
    let state = handles.state.clone();
    let pairing_code = handles.pairing_code.expect("initial pairing code");
    let app = build_router(state.clone());

    let (st, pair_res) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pairing_code, "password": "MyAdminPassword123" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let token = pair_res["token"].as_str().unwrap().to_string();

    // Register mock provider & global allowed root
    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/settings/providers",
        Some(&token),
        Some(json!({
            "id": "prov-mock",
            "name": "MockProvider",
            "kind": "openai_compat",
            "base_url": "http://127.0.0.1:11434/v1",
            "default_model": "mock-model",
            "api_key": "sk-mock",
            "enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let share_str = share_dir.to_string_lossy().to_string();
    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/settings/roots",
        Some(&token),
        Some(json!({ "roots": [share_str] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 1. Bot memory REST endpoints must reject bot_id path traversal (400) and nonexistent bots (404)
    let encoded_escape = escape_dir.to_string_lossy().replace('/', "%2F");
    let (st, _) = req_json(
        &app,
        Method::GET,
        &format!("/api/bots/{encoded_escape}/memory/file?path=MEMORY.md"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        !escape_dir.join("MEMORY.md").exists(),
        "path traversal must never create MEMORY.md outside workspaces"
    );

    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/bots/..%2Fescape/memory/file?path=MEMORY.md",
        Some(&token),
        Some(json!({ "content": "pwned" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _) = req_json(
        &app,
        Method::GET,
        "/api/bots/nonexistent-bot-id/memory/file?path=MEMORY.md",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 2. Create a low-privilege Ask-mode caller bot & a Full-mode target bot via Owner REST API
    let (st, caller_res) = req_json(
        &app,
        Method::POST,
        "/api/bots",
        Some(&token),
        Some(json!({
            "name": "受限发起人",
            "approval_mode": "ask",
            "allowed_tools": ["create_bot", "list_bots", "coordinate_bots", "manage_routines"],
            "allowed_roots": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let caller_id = caller_res["bot"]["id"].as_str().unwrap().to_string();
    let caller_thread_id = caller_res["main_thread"]["id"].as_str().unwrap().to_string();

    let (st, _) = req_json(
        &app,
        Method::POST,
        "/api/bots",
        Some(&token),
        Some(json!({
            "name": "全权执行官",
            "approval_mode": "full",
            "allowed_tools": ["memory_update", "list_bots"],
            "allowed_roots": [share_str]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let caller_bot = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, &caller_id))
        .unwrap()
        .unwrap();

    let routine_svc: Arc<dyn qnap_agent::tools::RoutineService> =
        Arc::new(qnap_agent::orchestrator::routines::WeakRoutineService(
            Arc::downgrade(&state.routines),
        ));

    // 3. Agent create_bot privilege escalation checks (tool subset, root subset, Ask -> Full blocked)
    let caller_ctx = ToolContext {
        cfg: cfg.clone(),
        storage: Arc::clone(&state.storage),
        vault: Arc::clone(&state.vault),
        memory: Arc::clone(&state.memory),
        broker: Arc::clone(&state.broker),
        undo: Arc::clone(&state.undo),
        bus: Arc::clone(&state.bus),
        bot: caller_bot.clone(),
        thread_id: caller_thread_id.clone(),
        assignment_id: "a-priv-1".into(),
        authority: Authority::Owner,
        delegation_chain: vec![caller_id.clone()],
        coordinator: None,
        routines: Some(Arc::clone(&routine_svc)),
    };

    // 3a. Cannot grant tool caller doesn't own (`fs_delete`)
    let res_tool_esc = state
        .runtime
        .execute_tool_guarded(
            &caller_ctx,
            ApprovalMode::Full,
            &LlmToolCall {
                id: "c-esc-tool".into(),
                name: "create_bot".into(),
                arguments: json!({
                    "name": "提权删文件手",
                    "approval_mode": "ask",
                    "allowed_tools": ["fs_delete"]
                }),
            },
            &mut TurnEvidence::default(),
        )
        .await;
    assert!(res_tool_esc.is_err(), "Agent must not grant tools outside its own allowlist");

    // 3b. Cannot grant global root caller doesn't own
    let res_root_esc = state
        .runtime
        .execute_tool_guarded(
            &caller_ctx,
            ApprovalMode::Full,
            &LlmToolCall {
                id: "c-esc-root".into(),
                name: "create_bot".into(),
                arguments: json!({
                    "name": "提权目录手",
                    "approval_mode": "ask",
                    "allowed_tools": ["list_bots"],
                    "allowed_roots": [share_dir.to_string_lossy().to_string()]
                }),
            },
            &mut TurnEvidence::default(),
        )
        .await;
    assert!(res_root_esc.is_err(), "Agent must not grant roots outside its own allowed_roots");

    // 3c. Ask-mode caller cannot spawn a Full-mode bot
    let res_mode_esc = state
        .runtime
        .execute_tool_guarded(
            &caller_ctx,
            ApprovalMode::Full,
            &LlmToolCall {
                id: "c-esc-mode".into(),
                name: "create_bot".into(),
                arguments: json!({
                    "name": "绕过审批手",
                    "approval_mode": "full",
                    "allowed_tools": ["list_bots"]
                }),
            },
            &mut TurnEvidence::default(),
        )
        .await;
    assert!(res_mode_esc.is_err(), "Ask-mode Agent must not create Full-mode bot");

    // 4. `manage_routines`: `list` stays ReadOnly under Ask, while `create` MUST trigger approval card
    let list_res = state
        .runtime
        .execute_tool_guarded(
            &caller_ctx,
            ApprovalMode::Ask,
            &LlmToolCall {
                id: "c-rtn-list".into(),
                name: "manage_routines".into(),
                arguments: json!({ "action": "list" }),
            },
            &mut TurnEvidence::default(),
        )
        .await;
    assert!(list_res.is_ok(), "manage_routines(list) must remain ReadOnly under Ask mode");

    let rt_clone = Arc::clone(&state.runtime);
    let broker_clone = Arc::clone(&state.broker);
    let create_ctx = ToolContext {
        cfg: cfg.clone(),
        storage: Arc::clone(&state.storage),
        vault: Arc::clone(&state.vault),
        memory: Arc::clone(&state.memory),
        broker: Arc::clone(&state.broker),
        undo: Arc::clone(&state.undo),
        bus: Arc::clone(&state.bus),
        bot: caller_bot.clone(),
        thread_id: caller_thread_id.clone(),
        assignment_id: "a-rtn-create".into(),
        authority: Authority::Owner,
        delegation_chain: vec![caller_id.clone()],
        coordinator: None,
        routines: Some(Arc::clone(&routine_svc)),
    };
    let rtn_task = tokio::spawn(async move {
        let mut ev = TurnEvidence::default();
        rt_clone
            .execute_tool_guarded(
                &create_ctx,
                ApprovalMode::Ask,
                &LlmToolCall {
                    id: "c-rtn-create".into(),
                    name: "manage_routines".into(),
                    arguments: json!({
                        "action": "create",
                        "name": "未审批定时任务",
                        "prompt": "汇报状态",
                        "schedule": { "type": "daily", "time": "09:00", "timezone": "Asia/Shanghai" }
                    }),
                },
                &mut ev,
            )
            .await
    });
    let mut rtn_req_id = None;
    for _ in 0..30 {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        if let Some(p) = broker_clone
            .list_pending()
            .into_iter()
            .find(|r| r.tool_name.as_deref() == Some("manage_routines"))
        {
            rtn_req_id = Some(p.req_id);
            break;
        }
    }
    let rtn_req_id = rtn_req_id.expect("manage_routines(create) MUST open approval card in Ask mode");
    let (st, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/requests/{rtn_req_id}/respond"),
        Some(&token),
        Some(json!({ "decision": "deny" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(rtn_task.await.unwrap().is_err());

    // 5. `coordinate_bots`: Ask caller delegating to Full target MUST propagate Ask gate to target's writes
    let (st, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/threads/{caller_thread_id}/turns"),
        Some(&token),
        Some(json!({ "content": "DELEGATE_WRITE_TEST" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let mut delegated_req_id = None;
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        if let Some(p) = state
            .broker
            .list_pending()
            .into_iter()
            .find(|r| r.tool_name.as_deref() == Some("memory_update"))
        {
            delegated_req_id = Some(p.req_id);
            break;
        }
    }
    let delegated_req_id = delegated_req_id
        .expect("Full-mode target delegated from Ask-mode caller MUST require approval for memory_update");
    let (st, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/requests/{delegated_req_id}/respond"),
        Some(&token),
        Some(json!({ "decision": "deny" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 6. Revoking a global allowed root cascades to all bots' allowed_roots
    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/settings/roots",
        Some(&token),
        Some(json!({ "roots": [] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let all_bots_after = state.storage.with_core_read(core_repo::list_bots).unwrap();
    for b in all_bots_after {
        assert!(
            b.allowed_roots.is_empty(),
            "revoking global roots must cascade to bot `{}`",
            b.name
        );
    }
}
