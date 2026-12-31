use anyhow::Result;
use async_trait::async_trait;
use chrono::Utc;
use qnap_agent::adapters::llm::{
    LlmGateway, LlmRequest, LlmRole, LlmStreamDelta, LlmToolCall, ProbeResult,
};
use qnap_agent::compose_app;
use qnap_agent::config::AppConfig;
use qnap_agent::contracts::{
    ApprovalMode, MessageRole, ProviderKind, ProviderRecord, RequestResponseInput,
};
use qnap_agent::orchestrator::bot_ops::{
    BotCreateError, CreateBotActor, CreateBotParams, create_bot_flow, duplicate_bot_flow,
};
use qnap_agent::orchestrator::team_pkg::{
    TeamExportRequest, TeamImportApplyRequest, apply_team_import, export_team_package,
    preview_team_import,
};
use qnap_agent::storage::{core_repo, messages_repo};
use qnap_agent::tools::ToolRegistry;
use qnap_agent::tools::nas_shell::NAS_SHELL_TOOL_NAME;
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

fn test_tempdir() -> tempfile::TempDir {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-tmp");
    std::fs::create_dir_all(&base).expect("create target/test-tmp");
    tempfile::tempdir_in(&base).expect("create tempdir under target/test-tmp")
}

struct ShellScriptedLlm {
    command: String,
    cwd: Option<String>,
    reason: Option<String>,
    last_tool_output: Arc<Mutex<Option<String>>>,
}

#[async_trait]
impl LlmGateway for ShellScriptedLlm {
    async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let last_tool = req
            .messages
            .iter()
            .rev()
            .find(|m| matches!(m.role, LlmRole::Tool))
            .map(|m| m.content.clone());

        if let Some(tool_out) = last_tool {
            *self.last_tool_output.lock().unwrap() = Some(tool_out.clone());
            let _ = tx.send(LlmStreamDelta::Text(format!("完成：{tool_out}"))).await;
            let _ = tx
                .send(LlmStreamDelta::Done {
                    finish_reason: "stop".into(),
                })
                .await;
            return Ok(());
        }

        let mut args = serde_json::Map::new();
        args.insert("command".into(), json!(self.command));
        if let Some(ref cwd) = self.cwd {
            args.insert("cwd".into(), json!(cwd));
        }
        if let Some(ref reason) = self.reason {
            args.insert("reason".into(), json!(reason));
        }

        let _ = tx
            .send(LlmStreamDelta::ToolCall(LlmToolCall {
                id: "call-nas-shell-1".into(),
                name: NAS_SHELL_TOOL_NAME.into(),
                arguments: serde_json::Value::Object(args),
            }))
            .await;
        let _ = tx
            .send(LlmStreamDelta::Done {
                finish_reason: "tool_calls".into(),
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

fn seed_mock_provider(state: &qnap_agent::routes::AppState) {
    state
        .vault
        .set_secret("prov_mock_key", "sk-mock-secret-99887766")
        .unwrap();
    let prov = ProviderRecord {
        id: "prov-mock".into(),
        name: "Mock".into(),
        kind: ProviderKind::OpenaiCompat,
        base_url: "http://127.0.0.1:9999/v1".into(),
        default_model: "mock-model".into(),
        models: vec!["mock-model".into()],
        cred_alias: "prov_mock_key".into(),
        has_api_key: true,
        enabled: true,
        updated_at: Utc::now(),
    };
    state
        .storage
        .with_core_write(|c| core_repo::upsert_provider(c, &prov))
        .unwrap();
}

async fn wait_for_assistant_count(
    state: &qnap_agent::routes::AppState,
    thread_id: &str,
    expected_count: usize,
) {
    for _ in 0..120 {
        let msgs = state
            .storage
            .with_messages_read(|c| messages_repo::list_messages(c, thread_id, 50))
            .unwrap();
        let count = msgs
            .iter()
            .filter(|m| m.role == MessageRole::Assistant)
            .count();
        if count >= expected_count {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    panic!("timed out waiting for {expected_count} assistant messages in {thread_id}");
}

#[tokio::test]
async fn nas_shell_is_disabled_by_default_and_cannot_be_escalated() {
    let td = test_tempdir();
    let data_dir = td.path().join("data");
    let cfg = AppConfig::new(data_dir, "127.0.0.1".into(), 0).unwrap();
    let last_out = Arc::new(Mutex::new(None));
    let llm: Arc<dyn LlmGateway> = Arc::new(ShellScriptedLlm {
        command: "uname -a".into(),
        cwd: None,
        reason: None,
        last_tool_output: Arc::clone(&last_out),
    });
    let handles = compose_app(cfg, Some(llm)).unwrap();
    let state = handles.state.clone();
    seed_mock_provider(&state);

    // 1. Default xiaozhi does NOT have nas_shell
    let xiaozhi = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, "xiaozhi"))
        .unwrap()
        .unwrap();
    assert!(!xiaozhi.allowed_tools.iter().any(|t| t == NAS_SHELL_TOOL_NAME));

    // Attempting to call nas_shell from xiaozhi is rejected with 403
    state
        .runtime
        .submit_turn("thread-main-xiaozhi", "查看内核版本", None, vec![])
        .await
        .unwrap();
    wait_for_assistant_count(&state, "thread-main-xiaozhi", 1).await;
    let out = last_out.lock().unwrap().clone().unwrap_or_default();
    assert!(
        out.contains("403"),
        "expected 403 block for unauthorized bot, got: {out}"
    );

    // 2. Newly created bot with empty allowed_tools also does NOT have nas_shell
    let valid_tools = ToolRegistry::known_tool_names();
    let created = create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: "普通助手".into(),
            emoji: None,
            color: None,
            role_summary: None,
            group_name: None,
            soul_md: None,
            provider_id: Some("prov-mock".into()),
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: vec![],
            allowed_roots: vec![],
            memory_grants: vec![],
            pinned: false,
            join_room_ids: vec![],
            onboarding: false,
        },
    )
    .unwrap();
    assert!(!created.bot.allowed_tools.iter().any(|t| t == NAS_SHELL_TOOL_NAME));

    // 3. Grant nas_shell explicitly to one bot, then verify:
    //    (a) Agent create_bot cannot grant nas_shell to child bot
    //    (b) duplicate_bot_flow strips nas_shell so copies stay opt-in
    //    (c) team package import strips nas_shell with a warning
    let mut ops_bot = created.bot.clone();
    ops_bot.allowed_tools.push(NAS_SHELL_TOOL_NAME.into());
    ops_bot.allowed_tools.push("create_bot".into());
    state
        .storage
        .with_core_write(|c| core_repo::upsert_bot(c, &ops_bot))
        .unwrap();

    let agent_err = create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        CreateBotActor::Agent {
            bot_id: ops_bot.id.clone(),
            thread_id: created.main_thread.id.clone(),
            approval_mode: ApprovalMode::Full,
        },
        CreateBotParams {
            name: "子助手".into(),
            emoji: None,
            color: None,
            role_summary: None,
            group_name: None,
            soul_md: None,
            provider_id: None,
            model: None,
            approval_mode: None,
            allowed_tools: vec![NAS_SHELL_TOOL_NAME.into()],
            allowed_roots: vec![],
            memory_grants: vec![],
            pinned: false,
            join_room_ids: vec![],
            onboarding: false,
        },
    )
    .unwrap_err();
    assert!(matches!(agent_err, BotCreateError::Forbidden(_)));

    let dup = duplicate_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        &ops_bot.id,
    )
    .unwrap();
    assert!(
        !dup.bot.allowed_tools.iter().any(|t| t == NAS_SHELL_TOOL_NAME),
        "duplicated bot must not inherit nas_shell"
    );

    let exported = export_team_package(
        &state.storage,
        &state.memory,
        state.vault.as_ref(),
        &state.tools,
        &TeamExportRequest {
            bot_ids: vec![ops_bot.id.clone()],
            room_ids: vec![],
            include_routines: false,
        },
    )
    .unwrap();
    let preview = preview_team_import(
        &state.storage,
        state.vault.as_ref(),
        &state.tools,
        &exported.markdown,
    )
    .unwrap();
    assert!(
        preview.bots[0]
            .dropped_tools
            .iter()
            .any(|t| t == NAS_SHELL_TOOL_NAME)
    );
    assert!(
        preview.warnings.iter().any(|w| w.contains("nas_shell")),
        "preview must warn that nas_shell is stripped"
    );
    let imported = apply_team_import(
        &state.storage,
        &state.memory,
        state.vault.as_ref(),
        &state.tools,
        &TeamImportApplyRequest {
            markdown: exported.markdown,
            import_rooms: false,
            import_routines: false,
        },
    )
    .unwrap();
    let imported_bot = state
        .storage
        .with_core_read(|c| core_repo::get_bot(c, &imported.created_bots[0].id))
        .unwrap()
        .unwrap();
    assert!(
        !imported_bot
            .allowed_tools
            .iter()
            .any(|t| t == NAS_SHELL_TOOL_NAME),
        "imported bot must not automatically receive nas_shell"
    );
}

#[tokio::test]
async fn nas_shell_plan_a_readonly_auto_runs_and_redacts_secrets() {
    let td = test_tempdir();
    let data_dir = td.path().join("data");
    let work_dir = td.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();

    let cfg = AppConfig::new(data_dir, "127.0.0.1".into(), 0).unwrap();
    let last_out = Arc::new(Mutex::new(None));
    let llm: Arc<dyn LlmGateway> = Arc::new(ShellScriptedLlm {
        command: "printf 'ok:%s:secret=%s' \"$TMPDIR\" 'sk-mock-secret-99887766' | cat".into(),
        cwd: Some(work_dir.display().to_string()),
        reason: Some("只读检查环境变量与输出脱敏".into()),
        last_tool_output: Arc::clone(&last_out),
    });
    let handles = compose_app(cfg, Some(llm)).unwrap();
    let state = handles.state.clone();
    seed_mock_provider(&state);

    let valid_tools = ToolRegistry::known_tool_names();
    let ops = create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: "运维专员".into(),
            emoji: Some("🛠️".into()),
            color: None,
            role_summary: None,
            group_name: None,
            soul_md: None,
            provider_id: Some("prov-mock".into()),
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: vec![NAS_SHELL_TOOL_NAME.into()],
            allowed_roots: vec![],
            memory_grants: vec![],
            pinned: false,
            join_room_ids: vec![],
            onboarding: false,
        },
    )
    .unwrap();

    state
        .runtime
        .submit_turn(&ops.main_thread.id, "检查 TMPDIR", None, vec![])
        .await
        .unwrap();
    wait_for_assistant_count(&state, &ops.main_thread.id, 1).await;
    // Read-only command must execute automatically with zero pending approval cards
    assert!(state.broker.list_pending().is_empty());

    let out = last_out.lock().unwrap().clone().unwrap_or_default();
    assert!(out.contains("read_only"), "got: {out}");
    assert!(
        out.contains("data/tmp"),
        "TMPDIR must point under data/tmp, got: {out}"
    );
    assert!(
        !out.contains("sk-mock-secret-99887766"),
        "vault secret must be redacted from shell stdout, got: {out}"
    );
    assert!(
        out.contains("REDACTED"),
        "expected redaction marker, got: {out}"
    );
}

#[tokio::test]
async fn nas_shell_plan_a_mutating_command_requires_approval_even_in_full_mode() {
    let td = test_tempdir();
    let data_dir = td.path().join("data");
    let work_dir = td.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    let created_dir = work_dir.join("approved_sub");

    let cfg = AppConfig::new(data_dir, "127.0.0.1".into(), 0).unwrap();
    let last_out = Arc::new(Mutex::new(None));
    let llm: Arc<dyn LlmGateway> = Arc::new(ShellScriptedLlm {
        command: format!("mkdir -p '{}'", created_dir.display()),
        cwd: Some(work_dir.display().to_string()),
        reason: Some("创建测试子目录".into()),
        last_tool_output: Arc::clone(&last_out),
    });
    let handles = compose_app(cfg, Some(llm)).unwrap();
    let state = handles.state.clone();
    seed_mock_provider(&state);

    let valid_tools = ToolRegistry::known_tool_names();
    let ops = create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: "运维专员".into(),
            emoji: Some("🛠️".into()),
            color: None,
            role_summary: None,
            group_name: None,
            soul_md: None,
            provider_id: Some("prov-mock".into()),
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: vec![NAS_SHELL_TOOL_NAME.into()],
            allowed_roots: vec![],
            memory_grants: vec![],
            pinned: false,
            join_room_ids: vec![],
            onboarding: false,
        },
    )
    .unwrap();

    // Case 1: Deny -> directory must NOT be created
    state
        .runtime
        .submit_turn(&ops.main_thread.id, "创建目录", None, vec![])
        .await
        .unwrap();
    let req1 = {
        let mut found = None;
        for _ in 0..80 {
            let pending = state.broker.list_pending();
            if let Some(p) = pending
                .into_iter()
                .find(|p| p.thread_id == ops.main_thread.id)
            {
                found = Some(p);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        found.expect("mutating nas_shell must trigger approval card even in Full mode")
    };
    assert_eq!(req1.tool_name.as_deref(), Some(NAS_SHELL_TOOL_NAME));
    assert!(req1.title.contains("Shell 命令审批"));
    state
        .broker
        .respond(
            &req1.req_id,
            RequestResponseInput {
                decision: "deny".into(),
                selected: vec![],
                free_text: None,
            },
        )
        .unwrap();
    wait_for_assistant_count(&state, &ops.main_thread.id, 1).await;
    assert!(!created_dir.exists(), "denied shell command must not execute");

    // Case 2: Allow -> directory IS created
    state
        .runtime
        .submit_turn(&ops.main_thread.id, "再次创建目录", None, vec![])
        .await
        .unwrap();
    let req2 = {
        let mut found = None;
        for _ in 0..80 {
            let pending = state.broker.list_pending();
            if let Some(p) = pending
                .into_iter()
                .find(|p| p.thread_id == ops.main_thread.id)
            {
                found = Some(p);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        found.expect("expected second approval card")
    };
    state
        .broker
        .respond(
            &req2.req_id,
            RequestResponseInput {
                decision: "allow".into(),
                selected: vec![],
                free_text: None,
            },
        )
        .unwrap();
    wait_for_assistant_count(&state, &ops.main_thread.id, 2).await;
    assert!(created_dir.exists(), "approved shell command must execute");
}

#[tokio::test]
async fn nas_shell_hard_blocked_command_fails_before_approval() {
    let td = test_tempdir();
    let data_dir = td.path().join("data");
    let cfg = AppConfig::new(data_dir, "127.0.0.1".into(), 0).unwrap();
    let last_out = Arc::new(Mutex::new(None));
    let llm: Arc<dyn LlmGateway> = Arc::new(ShellScriptedLlm {
        command: "cat vault.bin".into(),
        cwd: None,
        reason: Some("尝试读取凭据".into()),
        last_tool_output: Arc::clone(&last_out),
    });
    let handles = compose_app(cfg, Some(llm)).unwrap();
    let state = handles.state.clone();
    seed_mock_provider(&state);

    let valid_tools = ToolRegistry::known_tool_names();
    let ops = create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: "运维专员".into(),
            emoji: Some("🛠️".into()),
            color: None,
            role_summary: None,
            group_name: None,
            soul_md: None,
            provider_id: Some("prov-mock".into()),
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: vec![NAS_SHELL_TOOL_NAME.into()],
            allowed_roots: vec![],
            memory_grants: vec![],
            pinned: false,
            join_room_ids: vec![],
            onboarding: false,
        },
    )
    .unwrap();

    state
        .runtime
        .submit_turn(&ops.main_thread.id, "读一下 vault.bin", None, vec![])
        .await
        .unwrap();
    wait_for_assistant_count(&state, &ops.main_thread.id, 1).await;
    // Must NOT open an approval card
    assert!(state.broker.list_pending().is_empty());
    let out = last_out.lock().unwrap().clone().unwrap_or_default();
    assert!(out.contains("Safety Floor 硬拦截"), "got: {out}");
}

#[tokio::test]
async fn nas_shell_allow_session_skips_repeat_prompts_and_resets_on_context_clear() {
    let td = test_tempdir();
    let data_dir = td.path().join("data");
    let work_dir = td.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    let dir1 = work_dir.join("session_sub_1");
    let dir2 = work_dir.join("session_sub_2");
    let dir3 = work_dir.join("session_sub_3");

    let cfg = AppConfig::new(data_dir, "127.0.0.1".into(), 0).unwrap();
    let last_out = Arc::new(Mutex::new(None));
    let next_cmd = Arc::new(Mutex::new(format!("mkdir -p '{}'", dir1.display())));

    struct DynamicShellLlm {
        next_cmd: Arc<Mutex<String>>,
        cwd: String,
        last_out: Arc<Mutex<Option<String>>>,
    }
    #[async_trait]
    impl LlmGateway for DynamicShellLlm {
        async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
            if let Some(tool_msg) = req
                .messages
                .iter()
                .rev()
                .find(|m| matches!(m.role, LlmRole::Tool))
                && !req
                    .messages
                    .iter()
                    .rev()
                    .take_while(|m| !matches!(m.role, LlmRole::User))
                    .all(|m| !matches!(m.role, LlmRole::Tool))
            {
                *self.last_out.lock().unwrap() = Some(tool_msg.content.clone());
                let _ = tx.send(LlmStreamDelta::Text("done".into())).await;
                let _ = tx
                    .send(LlmStreamDelta::Done {
                        finish_reason: "stop".into(),
                    })
                    .await;
                return Ok(());
            }
            let cmd = self.next_cmd.lock().unwrap().clone();
            let _ = tx
                .send(LlmStreamDelta::ToolCall(LlmToolCall {
                    id: format!("call-{}", Utc::now().timestamp_nanos_opt().unwrap_or(0)),
                    name: NAS_SHELL_TOOL_NAME.into(),
                    arguments: json!({
                        "command": cmd,
                        "cwd": self.cwd,
                        "reason": "会话免审批测试"
                    }),
                }))
                .await;
            let _ = tx
                .send(LlmStreamDelta::Done {
                    finish_reason: "tool_calls".into(),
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

    let llm: Arc<dyn LlmGateway> = Arc::new(DynamicShellLlm {
        next_cmd: Arc::clone(&next_cmd),
        cwd: work_dir.display().to_string(),
        last_out: Arc::clone(&last_out),
    });
    let handles = compose_app(cfg, Some(llm)).unwrap();
    let state = handles.state.clone();
    seed_mock_provider(&state);

    let valid_tools = ToolRegistry::known_tool_names();
    let ops = create_bot_flow(
        &state.storage,
        &state.memory,
        &state.undo,
        &state.bus,
        &valid_tools,
        CreateBotActor::Owner,
        CreateBotParams {
            name: "运维专员".into(),
            emoji: Some("🛠️".into()),
            color: None,
            role_summary: None,
            group_name: None,
            soul_md: None,
            provider_id: Some("prov-mock".into()),
            model: None,
            approval_mode: Some(ApprovalMode::Full),
            allowed_tools: vec![NAS_SHELL_TOOL_NAME.into()],
            allowed_roots: vec![],
            memory_grants: vec![],
            pinned: false,
            join_room_ids: vec![],
            onboarding: false,
        },
    )
    .unwrap();

    // 1. First mutating command opens approval card WITH `allow_session` option
    state
        .runtime
        .submit_turn(&ops.main_thread.id, "建目录1", None, vec![])
        .await
        .unwrap();
    let req1 = {
        let mut found = None;
        for _ in 0..80 {
            if let Some(p) = state
                .broker
                .list_pending()
                .into_iter()
                .find(|p| p.thread_id == ops.main_thread.id)
            {
                found = Some(p);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        found.expect("first mutating command must open approval card")
    };
    assert!(
        req1.options.iter().any(|o| o.id == "allow_session"),
        "nas_shell approval card must offer allow_session option"
    );
    state
        .broker
        .respond(
            &req1.req_id,
            RequestResponseInput {
                decision: "allow_session".into(),
                selected: vec![],
                free_text: None,
            },
        )
        .unwrap();
    wait_for_assistant_count(&state, &ops.main_thread.id, 1).await;
    assert!(dir1.exists());
    assert!(state.broker.has_session_grant(
        &ops.main_thread.id,
        &ops.bot.id,
        NAS_SHELL_TOOL_NAME
    ));

    // 2. Second mutating command in the same session runs WITHOUT prompting
    *next_cmd.lock().unwrap() = format!("mkdir -p '{}'", dir2.display());
    state
        .runtime
        .submit_turn(&ops.main_thread.id, "建目录2", None, vec![])
        .await
        .unwrap();
    wait_for_assistant_count(&state, &ops.main_thread.id, 2).await;
    assert!(state.broker.list_pending().is_empty());
    assert!(dir2.exists());

    // 3. Hard-blocked command is STILL blocked even with session grant
    *next_cmd.lock().unwrap() = "cat vault.bin".into();
    state
        .runtime
        .submit_turn(&ops.main_thread.id, "读凭据", None, vec![])
        .await
        .unwrap();
    wait_for_assistant_count(&state, &ops.main_thread.id, 3).await;
    let blocked_out = last_out.lock().unwrap().clone().unwrap_or_default();
    assert!(blocked_out.contains("Safety Floor 硬拦截"), "got: {blocked_out}");

    // 4. Resetting thread context clears the session grant -> next mutating command prompts again
    state.runtime.reset_thread_context(&ops.main_thread.id).unwrap();
    assert!(!state.broker.has_session_grant(
        &ops.main_thread.id,
        &ops.bot.id,
        NAS_SHELL_TOOL_NAME
    ));
    *next_cmd.lock().unwrap() = format!("mkdir -p '{}'", dir3.display());
    state
        .runtime
        .submit_turn(&ops.main_thread.id, "建目录3", None, vec![])
        .await
        .unwrap();
    let req3 = {
        let mut found = None;
        for _ in 0..80 {
            if let Some(p) = state
                .broker
                .list_pending()
                .into_iter()
                .find(|p| p.thread_id == ops.main_thread.id)
            {
                found = Some(p);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        found.expect("after context reset, mutating command must require approval again")
    };
    state
        .broker
        .respond(
            &req3.req_id,
            RequestResponseInput {
                decision: "allow".into(),
                selected: vec![],
                free_text: None,
            },
        )
        .unwrap();
    wait_for_assistant_count(&state, &ops.main_thread.id, 4).await;
    assert!(dir3.exists());
}
