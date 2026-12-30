use anyhow::Result;
use async_trait::async_trait;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use qnap_agent::adapters::llm::{LlmGateway, LlmRequest, LlmStreamDelta, ProbeResult};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{ProviderKind, ProviderRecord};
use qnap_agent::integrations::telegram_bot::{TELEGRAM_BOT_TOKEN_ALIAS, TelegramBridgeService};
use qnap_agent::storage::{core_repo, messages_repo};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

fn test_tempdir() -> tempfile::TempDir {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(&base).unwrap()
}

struct TgMockLlm;

#[async_trait]
impl LlmGateway for TgMockLlm {
    async fn stream_chat(&self, _req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let _ = tx
            .send(LlmStreamDelta::Text(
                "收到你的 Telegram 消息，NAS 状态正常。".into(),
            ))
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
            latency_ms: 3,
            message: "ok".into(),
            models: vec!["mock-model".into()],
        }
    }
}

#[tokio::test]
async fn native_telegram_configure_pairing_chat_and_stranger_block_e2e() {
    let sent_messages: Arc<Mutex<Vec<(i64, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let sent_clone = Arc::clone(&sent_messages);
    let token = "123456789:AABBCCDDEEFFGGHHIIJJKKLLMMNNOOPP";

    let tg_mock = Router::new()
        .route(
            &format!("/bot{token}/getMe"),
            get(|| async {
                Json(json!({
                    "ok": true,
                    "result": {
                        "id": 987654321,
                        "is_bot": true,
                        "first_name": "QnapTestBot",
                        "username": "qnap_test_bot"
                    }
                }))
            }),
        )
        .route(
            &format!("/bot{token}/deleteWebhook"),
            post(|| async { Json(json!({ "ok": true, "result": true })) }),
        )
        .route(
            &format!("/bot{token}/sendChatAction"),
            post(|| async { Json(json!({ "ok": true, "result": true })) }),
        )
        .route(
            &format!("/bot{token}/sendMessage"),
            post(move |Json(body): Json<Value>| {
                let sent = Arc::clone(&sent_clone);
                async move {
                    let chat_id = body["chat_id"].as_i64().unwrap_or(0);
                    let text = body["text"].as_str().unwrap_or("").to_string();
                    sent.lock().unwrap().push((chat_id, text));
                    Json(json!({ "ok": true, "result": { "message_id": 1 } }))
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, tg_mock).await;
    });

    let tmp = test_tempdir();
    let cfg = AppConfig::new(tmp.path().join("data"), "127.0.0.1".into(), 0).unwrap();
    let handles = compose_app(cfg.clone(), Some(Arc::new(TgMockLlm))).unwrap();

    // Seed enabled mock LLM provider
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
        updated_at: Utc::now(),
    };
    handles
        .state
        .storage
        .with_core_write(|c| core_repo::upsert_provider(c, &prov))
        .unwrap();

    let svc = TelegramBridgeService::with_api_base(
        cfg,
        Arc::clone(&handles.state.storage),
        Arc::clone(&handles.state.vault),
        Arc::clone(&handles.state.bus),
        Arc::clone(&handles.state.runtime),
        format!("http://{addr}"),
    );

    // 1. Configure Bot Token -> verifies getMe, stores in vault, generates pairing code
    let view = svc.configure_token(token, None, Some("xiaozhi")).await.unwrap();
    assert!(view.configured);
    assert!(view.enabled);
    assert_eq!(view.status, "pairing");
    assert_eq!(view.bot_username.as_deref(), Some("qnap_test_bot"));
    assert!(handles.state.vault.has_secret(TELEGRAM_BOT_TOKEN_ALIAS));
    let code = view.pairing_code.clone().expect("pairing code generated");
    assert!(
        view.pairing_link
            .as_deref()
            .unwrap()
            .contains(&format!("qnap_test_bot?start={code}"))
    );

    let client = reqwest::Client::new();

    // 2. Owner sends `/start <code >` -> pairs account & receives welcome message
    svc.process_updates(
        &client,
        token,
        vec![json!({
            "update_id": 100,
            "message": {
                "message_id": 1,
                "chat": { "id": 777001, "type": "private" },
                "from": { "id": 777001, "username": "owner_tg", "first_name": "Zhang" },
                "text": format!("/start {code}")
            }
        })],
    )
    .await
    .unwrap();

    let linked_view = svc.status_view().unwrap();
    assert!(linked_view.linked);
    assert_eq!(linked_view.status, "connected");
    assert_eq!(linked_view.linked_chat_id, Some(777001));
    assert_eq!(linked_view.linked_username.as_deref(), Some("owner_tg"));

    // 3. Stranger from another chat_id tries to send a command -> silently blocked
    let before_stranger = sent_messages.lock().unwrap().len();
    svc.process_updates(
        &client,
        token,
        vec![json!({
            "update_id": 101,
            "message": {
                "message_id": 2,
                "chat": { "id": 999888, "type": "private" },
                "from": { "id": 999888, "username": "stranger" },
                "text": "帮我查看 NAS 状态"
            }
        })],
    )
    .await
    .unwrap();
    assert_eq!(sent_messages.lock().unwrap().len(), before_stranger);

    // 4. Linked owner sends a real chat message -> synced to Web thread & replied via Telegram
    svc.process_updates(
        &client,
        token,
        vec![json!({
            "update_id": 102,
            "message": {
                "message_id": 3,
                "chat": { "id": 777001, "type": "private" },
                "from": { "id": 777001, "username": "owner_tg" },
                "text": "检查一下 NAS 状态"
            }
        })],
    )
    .await
    .unwrap();

    let msgs_sent = sent_messages.lock().unwrap().clone();
    assert!(
        msgs_sent
            .iter()
            .any(|(cid, t)| *cid == 777001 && t.contains("NAS 状态正常"))
    );
    let thread_msgs = handles
        .state
        .storage
        .with_messages_read(|c| messages_repo::list_messages(c, "thread-main-xiaozhi", 20))
        .unwrap();
    assert!(
        thread_msgs
            .iter()
            .any(|m| m.content.contains("检查一下 NAS 状态"))
    );
    assert!(
        thread_msgs
            .iter()
            .any(|m| m.content.contains("NAS 状态正常"))
    );

    // 5. Disconnect clears vault secret & config
    let disconnected = svc.disconnect().unwrap();
    assert!(!disconnected.configured);
    assert!(!disconnected.linked);
    assert!(!handles.state.vault.has_secret(TELEGRAM_BOT_TOKEN_ALIAS));

    server.abort();
}
