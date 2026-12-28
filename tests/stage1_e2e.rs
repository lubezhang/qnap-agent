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

    // Assign share_dir to xiaozhi_fs (📂 小知)
    let (st, _) = req_json(
        &app,
        Method::PATCH,
        "/api/bots/xiaozhi_fs",
        Some(&token),
        Some(json!({ "allowed_roots": [share_str] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 5. InfoOnly context MUST block write/delete tools and log audit entry
    let bot_fs = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, "xiaozhi_fs"))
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
        thread_id: "thread-main-xiaozhi_fs".into(),
        assignment_id: "a-sec".into(),
        authority: Authority::InfoOnly,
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
        "/api/threads/thread-main-xiaozhi_fs/turns",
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
        "/api/threads/thread-main-xiaozhi_fs/turns",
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
        "/api/threads/thread-main-xiaozhi_fs/turns",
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
        "/api/threads/thread-main-xiaozhi_fs/turns",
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

    // 8. Room parallel dispatch `@小维 @小知` replies independently without cross-talk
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
        m["bot_id"] == "xiaowei"
            && m["content"].as_str().unwrap_or("").contains("小维运维汇报")
    });
    let has_xiaozhi_fs = arr.iter().any(|m| {
        m["bot_id"] == "xiaozhi_fs"
            && m["content"].as_str().unwrap_or("").contains("小知文件汇报")
    });
    assert!(has_xiaowei && has_xiaozhi_fs, "both @小维 and @小知 must reply independently");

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
