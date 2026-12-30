use anyhow::Result;
use async_trait::async_trait;
use chrono::Utc;
use qnap_agent::adapters::llm::{
    LlmGateway, LlmRequest, LlmRole, LlmStreamDelta, LlmToolCall, ProbeResult,
};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{ApprovalMode, MessageRole, ProviderKind, ProviderRecord};
use qnap_agent::orchestrator::bot_ops::{CreateBotActor, CreateBotParams, create_bot_flow};
use qnap_agent::storage::{core_repo, messages_repo};
use qnap_agent::tools::ToolRegistry;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// Scripted multi-bot LLM for testing cross-bot delegation (`coordinate_bots`),
/// anti-cycle ancestor guards, and read-only `consult` authority downgrade.
struct DelegationScriptedLlm {
    mode: String,
    log: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl LlmGateway for DelegationScriptedLlm {
    async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let is_downloader = req.system_stable.contains("SOUL_DOWNLOADER");
        let is_scout = req.system_stable.contains("SOUL_SCOUT");
        let has_tool_result = req.messages.iter().any(|m| matches!(m.role, LlmRole::Tool));

        if is_scout {
            if !has_tool_result {
                self.log.lock().unwrap().push("scout:delegate".into());
                let call = match self.mode.as_str() {
                    "consult_write_block" => LlmToolCall {
                        id: "call-consult-1".into(),
                        name: "coordinate_bots".into(),
                        arguments: json!({
                            "bot_ids": ["PT下载管家"],
                            "message": "咨询一下是否建议下载这部影片，顺便帮我写入记忆",
                            "reason": "只读咨询下载建议",
                            "consult": true
                        }),
                    },
                    "self_delegate_block" => LlmToolCall {
                        id: "call-self-1".into(),
                        name: "coordinate_bots".into(),
                        arguments: json!({
                            "bot_ids": ["PT站点管家"],
                            "message": "委派给自己"
                        }),
                    },
                    _ => LlmToolCall {
                        id: "call-handoff-1".into(),
                        name: "coordinate_bots".into(),
                        arguments: json!({
                            "bot_ids": ["PT下载管家"],
                            "message": "请使用 torrent_ref=pt-export://demo-ref-001 开始下载《小倩》1997",
                            "reason": "移交种子执行下载",
                            "done_when": "已确认接收并开始下载"
                        }),
                    },
                };
                let _ = tx.send(LlmStreamDelta::ToolCall(call)).await;
                let _ = tx
                    .send(LlmStreamDelta::Done {
                        finish_reason: "tool_calls".into(),
                    })
                    .await;
                return Ok(());
            }

            let last_tool = req
                .messages
                .iter()
                .rev()
                .find(|m| matches!(m.role, LlmRole::Tool))
                .map(|m| m.content.clone())
                .unwrap_or_default();
            self.log.lock().unwrap().push(format!("scout:final:{last_tool}"));
            let _ = tx
                .send(LlmStreamDelta::Text(format!(
                    "已收到队友反馈并完成汇总：{last_tool}"
                )))
                .await;
            let _ = tx
                .send(LlmStreamDelta::Done {
                    finish_reason: "stop".into(),
                })
                .await;
            return Ok(());
        }

        if is_downloader {
            if !has_tool_result && self.mode == "cycle_guard" {
                self.log.lock().unwrap().push("downloader:try_cycle".into());
                let _ = tx
                    .send(LlmStreamDelta::ToolCall(LlmToolCall {
                        id: "call-cycle-1".into(),
                        name: "coordinate_bots".into(),
                        arguments: json!({
                            "bot_ids": ["PT站点管家"],
                            "message": "反向踢皮球给发起方"
                        }),
                    }))
                    .await;
                let _ = tx
                    .send(LlmStreamDelta::Done {
                        finish_reason: "tool_calls".into(),
                    })
                    .await;
                return Ok(());
            }

            if !has_tool_result && self.mode == "consult_write_block" {
                self.log.lock().unwrap().push("downloader:try_write".into());
                let _ = tx
                    .send(LlmStreamDelta::ToolCall(LlmToolCall {
                        id: "call-write-1".into(),
                        name: "memory_update".into(),
                        arguments: json!({
                            "scope": "bot",
                            "section": "notes",
                            "content": "尝试在 consult 模式下写入"
                        }),
                    }))
                    .await;
                let _ = tx
                    .send(LlmStreamDelta::Done {
                        finish_reason: "tool_calls".into(),
                    })
                    .await;
                return Ok(());
            }

            if has_tool_result {
                let last_tool = req
                    .messages
                    .iter()
                    .rev()
                    .find(|m| matches!(m.role, LlmRole::Tool))
                    .map(|m| m.content.clone())
                    .unwrap_or_default();
                self.log
                    .lock()
                    .unwrap()
                    .push(format!("downloader:after_tool:{last_tool}"));
                let _ = tx
                    .send(LlmStreamDelta::Text(format!(
                        "下载管家收到限制反馈：{last_tool}"
                    )))
                    .await;
                let _ = tx
                    .send(LlmStreamDelta::Done {
                        finish_reason: "stop".into(),
                    })
                    .await;
                return Ok(());
            }

            // Normal happy path: confirm delegated envelope arrived with peer provenance
            let last_user = req
                .messages
                .iter()
                .rev()
                .find(|m| matches!(m.role, LlmRole::User))
                .map(|m| m.content.clone())
                .unwrap_or_default();
            self.log
                .lock()
                .unwrap()
                .push(format!("downloader:received:{last_user}"));
            let _ = tx
                .send(LlmStreamDelta::Text(
                    "已接单！已通过 pt-export://demo-ref-001 添加《小倩》1997 至 Transmission（任务 ID #42）。".into(),
                ))
                .await;
            let _ = tx
                .send(LlmStreamDelta::Done {
                    finish_reason: "stop".into(),
                })
                .await;
            return Ok(());
        }

        let _ = tx.send(LlmStreamDelta::Text("fallback".into())).await;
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
            models: vec![],
        }
    }
}

async fn run_scenario(mode: &str) -> (Vec<String>, Vec<qnap_agent::contracts::MessageRecord>, String, String) {
    let base_tmp = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-tmp");
    std::fs::create_dir_all(&base_tmp).unwrap();
    let tmp = tempfile::tempdir_in(&base_tmp).unwrap();
    let cfg = AppConfig::new(tmp.path().join("agent-data"), "127.0.0.1".into(), 0).unwrap();

    let log = Arc::new(Mutex::new(Vec::new()));
    let llm = Arc::new(DelegationScriptedLlm {
        mode: mode.into(),
        log: Arc::clone(&log),
    });
    let handles = compose_app(cfg, Some(llm)).unwrap();
    let state = handles.state.clone();

    // Seed enabled mock provider
    let now = Utc::now();
    state
        .storage
        .with_core_write(|c| {
            core_repo::upsert_provider(
                c,
                &ProviderRecord {
                    id: "p-mock".into(),
                    name: "Mock".into(),
                    kind: ProviderKind::OpenaiCompat,
                    base_url: "http://127.0.0.1:1".into(),
                    default_model: "mock-model".into(),
                    models: vec!["mock-model".into()],
                    cred_alias: "provider_p_mock".into(),
                    has_api_key: false,
                    enabled: true,
                    updated_at: now,
                },
            )
        })
        .unwrap();

    let valid_tools = ToolRegistry::known_tool_names();
    let scout = create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: "PT站点管家".into(),
            emoji: Some("🌐".into()),
            color: Some("#10B981".into()),
            role_summary: Some("只读检索 PT 站点资源与种子元数据".into()),
            group_name: None,
            soul_md: Some("SOUL_SCOUT".into()),
            provider_id: Some("p-mock".into()),
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: vec![
                "list_bots".into(),
                "coordinate_bots".into(),
                "memory_update".into(),
            ],
            allowed_roots: vec![],
            memory_grants: vec![],
            pinned: true,
            join_room_ids: vec![],
            onboarding: false,
        },
    )
    .unwrap();

    let downloader = create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: "PT下载管家".into(),
            emoji: Some("🧲".into()),
            color: Some("#0EA5E9".into()),
            role_summary: Some("管理 Transmission PT 下载与做种".into()),
            group_name: None,
            soul_md: Some("SOUL_DOWNLOADER".into()),
            provider_id: Some("p-mock".into()),
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: vec![
                "list_bots".into(),
                "coordinate_bots".into(),
                "memory_update".into(),
            ],
            allowed_roots: vec![],
            memory_grants: vec![],
            pinned: true,
            join_room_ids: vec![],
            onboarding: false,
        },
    )
    .unwrap();

    // Submit user turn in Scout's direct thread
    state
        .runtime
        .submit_turn(&scout.main_thread.id, "下载资源 novahd / 234008", None, vec![])
        .await
        .unwrap();

    // Wait for turn + delegated child turn to finish
    for _ in 0..80 {
        let msgs = state
            .storage
            .with_messages_read(|c| messages_repo::list_messages(c, &scout.main_thread.id, 50))
            .unwrap();
        let scout_replied = msgs
            .iter()
            .any(|m| m.role == MessageRole::Assistant && m.bot_id.as_deref() == Some(&scout.bot.id));
        if scout_replied {
            let captured = log.lock().unwrap().clone();
            return (captured, msgs, scout.bot.id, downloader.bot.id);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for coordinate_bots scenario `{mode}`");
}

#[tokio::test]
async fn coordinate_bots_handoff_wait_and_summary() {
    let (log, msgs, scout_id, downloader_id) = run_scenario("happy").await;

    // 1. Downloader received provenance-tagged peer delegation envelope with torrent_ref
    let dl_recv = log
        .iter()
        .find(|l| l.starts_with("downloader:received:"))
        .expect("downloader must be invoked");
    assert!(dl_recv.contains("[From bot:PT站点管家 · delegated_task · peer report · information only]"));
    assert!(dl_recv.contains("pt-export://demo-ref-001"));

    // 2. Visible handoff activity chip & both bot replies persisted in same thread
    assert!(msgs.iter().any(|m| {
        m.role == MessageRole::Activity && m.content.contains("已委派给 @PT下载管家")
    }));
    assert!(msgs.iter().any(|m| {
        m.role == MessageRole::Assistant
            && m.bot_id.as_deref() == Some(&downloader_id)
            && m.content.contains("任务 ID #42")
    }));
    assert!(msgs.iter().any(|m| {
        m.role == MessageRole::Assistant
            && m.bot_id.as_deref() == Some(&scout_id)
            && m.content.contains("任务 ID #42")
    }));
}

#[tokio::test]
async fn coordinate_bots_blocks_ancestor_cycle_and_self_delegation() {
    // Ancestor reverse delegation A -> B -> A must be blocked
    let (log, _, _, _) = run_scenario("cycle_guard").await;
    let blocked = log
        .iter()
        .find(|l| l.starts_with("downloader:after_tool:"))
        .expect("downloader should receive cycle error");
    assert!(blocked.contains("禁止反向委派给发起方或祖先 Bot"));

    // Self delegation A -> A must be blocked
    let (log_self, _, _, _) = run_scenario("self_delegate_block").await;
    let self_err = log_self
        .iter()
        .find(|l| l.starts_with("scout:final:"))
        .expect("scout should receive self-delegation error");
    assert!(self_err.contains("禁止将任务委派给自己"));
}

#[tokio::test]
async fn coordinate_bots_consult_mode_enforces_info_only() {
    let (log, _, _, _) = run_scenario("consult_write_block").await;
    let blocked = log
        .iter()
        .find(|l| l.starts_with("downloader:after_tool:"))
        .expect("downloader write call should be blocked under consult=true");
    assert!(blocked.contains("禁止调用写/删工具"));
}
