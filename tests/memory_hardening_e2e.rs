use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{MessageRecord, MessageRole};
use qnap_agent::orchestrator::memory_layers::MemoryUpdateRequest;
use qnap_agent::routes::build_router;
use qnap_agent::storage::{core_repo, messages_repo};
use serde_json::{Value, json};
use tower::ServiceExt;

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
    let json_val =
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    (status, json_val)
}

#[tokio::test]
async fn memory_hardening_topics_safe_revert_blocklist_privacy_and_cleanup_e2e() {
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    let tmp = tempfile::tempdir_in(&base).unwrap();
    let data_dir = tmp.path().join("agent-data");

    let cfg = AppConfig::new(data_dir.clone(), "127.0.0.1".into(), 8630).unwrap();
    let handles = compose_app(cfg.clone(), None).unwrap();
    let state = handles.state.clone();
    let pairing_code = handles.pairing_code.expect("initial pairing code must exist");
    let app = build_router(state.clone());

    let (st, pair_res) = req_json(
        &app,
        Method::POST,
        "/api/auth/pair",
        None,
        Some(json!({ "pairing_code": pairing_code, "password": "StrongAdminPassword123" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let token = pair_res["token"].as_str().unwrap().to_string();

    // 1. Create & list topic notes, verify core MEMORY.md cannot be deleted
    let (st, topic_created) = req_json(
        &app,
        Method::PUT,
        "/api/bots/xiaozhi/memory/file?path=memory/nas-raid.md",
        Some(&token),
        Some(json!({
            "content": "---\ntitle: NAS 阵列配置\ndescription: TS-428 RAID5 规划\naliases: [raid, 硬盘]\n---\n\n- [2026-12-30] 主存储池采用 4 盘 RAID5\n"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(topic_created["path"], "memory/nas-raid.md");

    let (st, topics_res) = req_json(
        &app,
        Method::GET,
        "/api/bots/xiaozhi/memory/topics",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let topics = topics_res["topics"].as_array().unwrap();
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0]["title"], "NAS 阵列配置");

    // Refuses deleting MEMORY.md
    let (st, _) = req_json(
        &app,
        Method::DELETE,
        "/api/bots/xiaozhi/memory/file?path=MEMORY.md",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Deleting topic succeeds and removes it from derived FTS5 index
    let (st, _) = req_json(
        &app,
        Method::DELETE,
        "/api/bots/xiaozhi/memory/file?path=memory/nas-raid.md",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let fts_hits = state
        .storage
        .with_messages_read(|c| messages_repo::search_memory_fts(c, "xiaozhi", "RAID5", false, 4))
        .unwrap();
    assert!(fts_hits.is_empty());

    // 2. Shared memory journal + line-level safe revert (preserves later edits; 409 on overlapping edit)
    let (st, about_v0) = req_json(&app, Method::GET, "/api/shared-memory/ABOUT_ME.md", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);
    let base_text = about_v0["content"].as_str().unwrap().to_string();
    let h0 = about_v0["hash"].as_str().unwrap().to_string();

    let v1_text = format!("{base_text}\n- 第一偏好：晚上 11 点后静默\n");
    let (st, about_v1) = req_json(
        &app,
        Method::PUT,
        "/api/shared-memory/ABOUT_ME.md",
        Some(&token),
        Some(json!({ "content": v1_text, "expectedHash": h0 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let h1 = about_v1["hash"].as_str().unwrap().to_string();

    let (st, shared_j) = req_json(&app, Method::GET, "/api/shared-memory/journal", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);
    let entry_v1_id = shared_j["entries"][0]["id"].as_str().unwrap().to_string();

    let v2_text = format!("{}- 第二偏好：重要告警发 Telegram\n", about_v1["content"].as_str().unwrap());
    let (st, _) = req_json(
        &app,
        Method::PUT,
        "/api/shared-memory/ABOUT_ME.md",
        Some(&token),
        Some(json!({ "content": v2_text, "expectedHash": h1 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Safe revert of v1 must remove "第一偏好" while preserving "第二偏好"
    let (st, reverted) = req_json(
        &app,
        Method::POST,
        "/api/shared-memory/journal/revert",
        Some(&token),
        Some(json!({ "entry_id": entry_v1_id })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rev_txt = reverted["content"].as_str().unwrap();
    assert!(!rev_txt.contains("晚上 11 点后静默"));
    assert!(rev_txt.contains("重要告警发 Telegram"));

    // Reverting the same entry a second time must conflict (409) since target lines are gone
    let (st, _) = req_json(
        &app,
        Method::POST,
        "/api/shared-memory/journal/revert",
        Some(&token),
        Some(json!({ "entry_id": entry_v1_id })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // 3. Forget blocklist API: view & remove
    state
        .memory
        .apply_memory_update_scoped(MemoryUpdateRequest {
            bot_id: "xiaozhi",
            thread_id: None,
            thread_is_direct_non_main: false,
            action: "forget",
            content: "折耳根",
            match_text: None,
            category: None,
            scope: None,
            topic: None,
            until: None,
        })
        .await
        .unwrap();

    let (st, bl) = req_json(&app, Method::GET, "/api/shared-memory/blocklist", Some(&token), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(bl["terms"].as_array().unwrap().iter().any(|v| v == "折耳根"));

    let (st, bl_after) = req_json(
        &app,
        Method::DELETE,
        "/api/shared-memory/blocklist",
        Some(&token),
        Some(json!({ "term": "折耳根" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bl_after["removed"], true);
    assert!(!bl_after["terms"].as_array().unwrap().iter().any(|v| v == "折耳根"));

    // 4. Room privacy isolation: direct chat secret must NOT be recalled inside a Room
    let now = chrono::Utc::now();
    state
        .storage
        .with_messages_write(|c| {
            messages_repo::insert_message(
                c,
                &MessageRecord {
                    id: "msg-priv-1".into(),
                    thread_id: "thread-main-xiaozhi".into(),
                    role: MessageRole::User,
                    bot_id: Some("xiaozhi".into()),
                    content: "我的私人银行卡尾号秘密是 884899".into(),
                    reasoning: None,
                    metadata: Value::Null,
                    pending_req_id: None,
                    created_at: now,
                },
            )
        })
        .unwrap();
    let bot_xz = state.storage.with_core_read(|c| core_repo::get_bot(c, "xiaozhi")).unwrap().unwrap();
    let room_th = state
        .storage
        .with_core_read(|c| core_repo::get_thread(c, "thread-room-family-hub"))
        .unwrap()
        .unwrap();
    let room_ctx = state
        .memory
        .assemble_memory_context(&bot_xz, &room_th, "银行卡尾号秘密 884899")
        .await;
    assert!(
        !room_ctx.contains("884899"),
        "private 1:1 message must never leak into room recall"
    );

    // 5. Bot memory_enabled toggle + delete_thread & delete_bot disk cleanup
    let (st, created) = req_json(
        &app,
        Method::POST,
        "/api/bots",
        Some(&token),
        Some(json!({
            "name": "测试专员",
            "emoji": "🧪",
            "color": "#38BDF8",
            "role_summary": "测试记忆开关与清理"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bot_id = created["bot"]["id"].as_str().unwrap().to_string();

    // Disable memory_enabled -> assemble_memory_context returns empty
    let (st, patched) = req_json(
        &app,
        Method::PATCH,
        &format!("/api/bots/{bot_id}"),
        Some(&token),
        Some(json!({ "memory_enabled": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched["memory_enabled"], false);
    let disabled_bot = state.storage.with_core_read(|c| core_repo::get_bot(c, &bot_id)).unwrap().unwrap();
    let main_th_id = format!("thread-main-{bot_id}");
    let main_th = state.storage.with_core_read(|c| core_repo::get_thread(c, &main_th_id)).unwrap().unwrap();
    assert!(
        state
            .memory
            .assemble_memory_context(&disabled_bot, &main_th, "你好")
            .await
            .is_empty()
    );

    // Create secondary thread, write thread note, then delete thread -> file must be removed
    let (st, sec_th) = req_json(
        &app,
        Method::POST,
        &format!("/api/bots/{bot_id}/threads"),
        Some(&token),
        Some(json!({ "title": "客户A" })),
    )
    .await;
    assert!(st == StatusCode::OK || st == StatusCode::CREATED);
    let sec_tid = sec_th["id"].as_str().unwrap().to_string();
    let (st, _) = req_json(
        &app,
        Method::PUT,
        &format!("/api/bots/{bot_id}/memory/file?path=memory/threads/{sec_tid}.md"),
        Some(&token),
        Some(json!({ "content": "- 客户A预算 5 万\n" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let thread_note_path = cfg
        .bot_workspace_dir(&bot_id)
        .join("memory/threads")
        .join(format!("{sec_tid}.md"));
    assert!(thread_note_path.exists());

    let (st, _) = req_json(
        &app,
        Method::DELETE,
        &format!("/api/threads/{sec_tid}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!thread_note_path.exists(), "deleted thread note must be cleaned up");

    // Delete bot -> workspace directory & journal file must be cleaned up
    assert!(cfg.bot_workspace_dir(&bot_id).exists());
    assert!(cfg.memory_journal_dir().join(format!("{bot_id}.ndjson")).exists());

    let (st, del_res) = req_json(
        &app,
        Method::DELETE,
        &format!("/api/bots/{bot_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_res["deleted"], true);
    assert!(!cfg.bot_workspace_dir(&bot_id).exists());
    assert!(!cfg.memory_journal_dir().join(format!("{bot_id}.ndjson")).exists());
}
