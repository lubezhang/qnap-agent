use anyhow::Result;
use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{Duration as ChronoDuration, TimeZone, Utc};
use http_body_util::BodyExt;
use qnap_agent::adapters::llm::{LlmGateway, LlmRequest, LlmStreamDelta, ProbeResult};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{MessageRecord, MessageRole, ProviderRecord};
use qnap_agent::routes::build_router;
use qnap_agent::storage::messages_repo;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use tower::ServiceExt;

fn test_tempdir() -> tempfile::TempDir {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(&base).unwrap()
}

struct DummyLlm;

#[async_trait]
impl LlmGateway for DummyLlm {
    async fn stream_chat(&self, _req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let _ = tx.send(LlmStreamDelta::Text("ok".into())).await;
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

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[tokio::test]
async fn pagination_e2e_messages_cursor_and_bot_threads() {
    let tmp = test_tempdir();
    let cfg = AppConfig::new(tmp.path().to_path_buf(), "127.0.0.1".into(), 18691).unwrap();
    let handles = compose_app(cfg, Some(Arc::new(DummyLlm))).unwrap();
    let state = handles.state.clone();
    let app = build_router(state.clone());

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

    // -------------------------------------------------------------------------
    // 1. Message history cursor pagination (including same-timestamp tie-break
    //    and visible_only filtering of internal activity/undo records)
    // -------------------------------------------------------------------------
    let base_ts = Utc.with_ymd_and_hms(2026, 12, 1, 8, 0, 0).unwrap();
    let tid = "thread-main-xiaozhi";

    state
        .storage
        .with_messages_write(|c| {
            // 44 regular visible messages (including 3 sharing identical timestamp at idx 14..17
            // right across a page boundary to verify composite `(created_at, id)` cursor!)
            for i in 0..44usize {
                let ts = if (14..=16).contains(&i) {
                    base_ts + ChronoDuration::seconds(15)
                } else {
                    base_ts + ChronoDuration::seconds(i as i64)
                };
                let role = if i % 2 == 0 {
                    MessageRole::User
                } else {
                    MessageRole::Assistant
                };
                messages_repo::insert_message(
                    c,
                    &MessageRecord {
                        thread_id: tid.into(),
                        id: format!("msg-{i:03}"),
                        role,
                        bot_id: if i % 2 == 1 {
                            Some("xiaozhi".into())
                        } else {
                            None
                        },
                        content: format!("第 {i:03} 条对话记录"),
                        reasoning: None,
                        metadata: json!({}),
                        pending_req_id: None,
                        created_at: ts,
                    },
                )?;
            }

            // 1 visible context_boundary divider (total visible = 45)
            messages_repo::insert_message(
                c,
                &MessageRecord {
                    thread_id: tid.into(),
                    id: "msg-boundary".into(),
                    role: MessageRole::Activity,
                    bot_id: None,
                    content: "新起上下文".into(),
                    reasoning: None,
                    metadata: json!({ "context_boundary": true, "reset_at": base_ts.to_rfc3339() }),
                    pending_req_id: None,
                    created_at: base_ts + ChronoDuration::seconds(20) + ChronoDuration::milliseconds(500),
                },
            )?;

            // 5 internal activity/undo messages (hidden when visible_only=true; raw total = 50)
            for j in 0..5usize {
                messages_repo::insert_message(
                    c,
                    &MessageRecord {
                        thread_id: tid.into(),
                        id: format!("hidden-{j:02}"),
                        role: if j % 2 == 0 {
                            MessageRole::Activity
                        } else {
                            MessageRole::Undo
                        },
                        bot_id: Some("xiaozhi".into()),
                        content: format!("internal event {j}"),
                        reasoning: None,
                        metadata: json!({ "tool": "nas_health" }),
                        pending_req_id: None,
                        created_at: base_ts + ChronoDuration::seconds(30 + j as i64)
                            + ChronoDuration::milliseconds(200),
                    },
                )?;
            }
            Ok(())
        })
        .unwrap();

    // Page 1 (newest 15 visible messages)
    let (st, _, p1) = json_request(
        &app,
        "GET",
        "/api/threads/thread-main-xiaozhi/messages?limit=15&visible_only=true",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let m1 = p1["messages"].as_array().unwrap();
    assert_eq!(m1.len(), 15);
    assert_eq!(p1["has_more"].as_bool(), Some(true));
    assert_eq!(p1["total_count"].as_u64(), Some(45));
    assert_eq!(p1["remaining_count"].as_u64(), Some(30));
    assert!(p1["context"].is_object());
    let cursor1 = p1["next_cursor"].as_str().expect("cursor1");

    // Page 2 (middle 15 visible messages, crossing same-timestamp group)
    let (st, _, p2) = json_request(
        &app,
        "GET",
        &format!(
            "/api/threads/thread-main-xiaozhi/messages?limit=15&visible_only=true&before={}",
            percent_encode(cursor1)
        ),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let m2 = p2["messages"].as_array().unwrap();
    assert_eq!(m2.len(), 15);
    assert_eq!(p2["has_more"].as_bool(), Some(true));
    assert_eq!(p2["total_count"].as_u64(), Some(45));
    assert_eq!(p2["remaining_count"].as_u64(), Some(15));
    assert!(p2["context"].is_null());
    let cursor2 = p2["next_cursor"].as_str().expect("cursor2");

    // Page 3 (oldest 15 visible messages)
    let (st, _, p3) = json_request(
        &app,
        "GET",
        &format!(
            "/api/threads/thread-main-xiaozhi/messages?limit=15&visible_only=true&before={}",
            percent_encode(cursor2)
        ),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let m3 = p3["messages"].as_array().unwrap();
    assert_eq!(m3.len(), 15);
    assert_eq!(p3["has_more"].as_bool(), Some(false));
    assert_eq!(p3["remaining_count"].as_u64(), Some(0));
    assert!(p3["next_cursor"].is_null());

    // Combine oldest->newest and verify exact count, no duplicates, no hidden msgs, has boundary
    let mut combined: Vec<&Value> = Vec::new();
    combined.extend(m3.iter());
    combined.extend(m2.iter());
    combined.extend(m1.iter());
    assert_eq!(combined.len(), 45);
    let ids: HashSet<&str> = combined
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 45, "all 45 visible messages must be unique across pages");
    assert!(ids.contains("msg-boundary"), "context_boundary divider must stay visible");
    assert!(!ids.contains("hidden-00"), "internal activity must be filtered when visible_only=true");
    assert!(!ids.contains("hidden-01"), "undo message must be filtered when visible_only=true");
    assert_eq!(combined.first().unwrap()["id"].as_str(), Some("msg-000"));
    assert_eq!(combined.last().unwrap()["id"].as_str(), Some("msg-043"));

    // Raw mode (`visible_only` omitted -> false) sees all 50 records
    let (st, _, raw_p1) = json_request(
        &app,
        "GET",
        "/api/threads/thread-main-xiaozhi/messages?limit=20",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(raw_p1["total_count"].as_u64(), Some(50));
    assert_eq!(raw_p1["remaining_count"].as_u64(), Some(30));

    // -------------------------------------------------------------------------
    // 2. Bot thread list pagination (`GET /api/bots/{bot_id}/threads`)
    // -------------------------------------------------------------------------
    let mut pinned_tid = String::new();
    let mut archived_tid = String::new();
    for i in 1..=14usize {
        let title = if i <= 3 {
            format!("NAS巡检记录 #{i}")
        } else {
            format!("常规会话 #{i}")
        };
        let (st, _, created) = json_request(
            &app,
            "POST",
            "/api/bots/xiaozhi/threads",
            Some(&cookie),
            Some(json!({ "title": title })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let id = created["id"].as_str().unwrap().to_string();
        if i == 2 {
            pinned_tid = id;
        } else if i == 14 {
            archived_tid = id;
        }
    }

    // Pin one thread and archive another
    let (st, _, _) = json_request(
        &app,
        "PATCH",
        &format!("/api/threads/{pinned_tid}"),
        Some(&cookie),
        Some(json!({ "pinned": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = json_request(
        &app,
        "PATCH",
        &format!("/api/threads/{archived_tid}"),
        Some(&cookie),
        Some(json!({ "archived": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Non-archived total = 1 (main) + 13 = 14 -> 3 pages at page_size=5
    let (st, _, tp1) = json_request(
        &app,
        "GET",
        "/api/bots/xiaozhi/threads?page=1&page_size=5",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tp1["total"].as_u64(), Some(14));
    assert_eq!(tp1["page"].as_u64(), Some(1));
    assert_eq!(tp1["total_pages"].as_u64(), Some(3));
    assert_eq!(tp1["has_more"].as_bool(), Some(true));
    let t1 = tp1["threads"].as_array().unwrap();
    assert_eq!(t1.len(), 5);
    assert_eq!(t1[0]["is_main"].as_bool(), Some(true));
    assert_eq!(t1[1]["id"].as_str(), Some(pinned_tid.as_str()));

    let (st, _, tp2) = json_request(
        &app,
        "GET",
        "/api/bots/xiaozhi/threads?page=2&page_size=5",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let t2 = tp2["threads"].as_array().unwrap();
    assert_eq!(t2.len(), 5);
    assert_eq!(tp2["has_more"].as_bool(), Some(true));

    // Out-of-range page=99 clamps cleanly to last page (3) with 4 items
    let (st, _, tp3) = json_request(
        &app,
        "GET",
        "/api/bots/xiaozhi/threads?page=99&page_size=5",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tp3["page"].as_u64(), Some(3));
    assert_eq!(tp3["has_more"].as_bool(), Some(false));
    let t3 = tp3["threads"].as_array().unwrap();
    assert_eq!(t3.len(), 4);

    let all_thread_ids: HashSet<&str> = t1
        .iter()
        .chain(t2.iter())
        .chain(t3.iter())
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(all_thread_ids.len(), 14);
    assert!(!all_thread_ids.contains(archived_tid.as_str()));

    // Query filter with pagination
    let (st, _, filtered) = json_request(
        &app,
        "GET",
        &format!(
            "/api/bots/xiaozhi/threads?page=1&page_size=2&q={}",
            percent_encode("NAS巡检")
        ),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(filtered["total"].as_u64(), Some(3));
    assert_eq!(filtered["total_pages"].as_u64(), Some(2));
    assert_eq!(filtered["threads"].as_array().unwrap().len(), 2);

    // Unknown bot -> 404
    let (st, _, _) = json_request(
        &app,
        "GET",
        "/api/bots/non-existent-bot/threads",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Verify SQLite uses the Schema v3 covering index `idx_messages_visible_page` for both
    // visible pagination and COUNT(*) so large histories never scan main table pages.
    let (page_plan, count_plan): (String, String) = state
        .storage
        .with_messages_read(|c| {
            let mut stmt1 = c.prepare(
                "EXPLAIN QUERY PLAN
                 SELECT thread_id, id, role, bot_id, content, reasoning, metadata_json, pending_req_id, created_at
                 FROM messages
                 WHERE thread_id = ?1 AND is_visible = 1
                 ORDER BY created_at DESC, id DESC
                 LIMIT 21",
            )?;
            let p1: Vec<String> = stmt1
                .query_map([tid], |r| r.get::<_, String>(3))?
                .filter_map(Result::ok)
                .collect();

            let mut stmt2 = c.prepare(
                "EXPLAIN QUERY PLAN
                 SELECT COUNT(*)
                 FROM messages
                 WHERE thread_id = ?1 AND is_visible = 1",
            )?;
            let p2: Vec<String> = stmt2
                .query_map([tid], |r| r.get::<_, String>(3))?
                .filter_map(Result::ok)
                .collect();
            Ok((p1.join(" | "), p2.join(" | ")))
        })
        .unwrap();
    assert!(
        page_plan.contains("idx_messages_visible_page"),
        "expected visible pagination to use covering index, got: {page_plan}"
    );
    assert!(
        count_plan.contains("COVERING INDEX idx_messages_visible_page"),
        "expected visible COUNT(*) to use covering index, got: {count_plan}"
    );
}
