//! Store-only Turn & Assignment Runtime Engine:
//! - Concurrency gated by `Semaphore(3)` + Low-Memory Pressure guard (`503`)
//! - `sendId` idempotency + mid-turn `steer` (`asides[]`) + cascading interrupt
//! - 5-step safety pipeline (`Authority` -> Whitelist/SafetyFloor -> `ApprovalBroker` -> Execute/Outward -> Audit/Undo)
//! - Loop circuit-breakers (`NO_PROGRESS_STRIKES = 2`, `SAME_ERROR_STRIKES = 3`, `MAX_STEPS = 15`)
//! - Startup reconciliation (`reconcile_on_startup`) recovering pending cards & flagging interrupted turns

use crate::adapters::llm::{
    LlmGateway, LlmImage, LlmMessage, LlmRequest, LlmRole, LlmStreamDelta, LlmToolCall, LlmUsage,
    estimate_llm_usage_with_input, estimate_request_input_tokens, estimate_text_tokens,
};
use crate::adapters::security::SandboxVault;
use crate::config::AppConfig;
use crate::contracts::{
    ApprovalMode, Assignment, AssignmentStatus, Authority, BotProfile, ImageAttachment,
    MessageRecord, MessageRole, PendingRequest, ProviderRecord, QuestionOption, RequestKind,
    RoutineRecord, Thread, ThreadContextStats, ThreadKind, ToolRisk, ToolSpec, TurnEvidence,
    UsageSource,
};
use crate::integrations::{composio, mcp_client};
use crate::orchestrator::broker::ApprovalBroker;
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::decider::{AutoRouteDecision, decide_room_bot};
use crate::orchestrator::memory_layers::MemoryLayers;
use crate::orchestrator::pressure::PressureMonitor;
use crate::orchestrator::prompt_split::build_prompt_split;
use crate::orchestrator::provenance::tag_provenance;
use crate::orchestrator::router::{
    RouteDecision, has_explicit_mentions, route_direct_message, route_room_message_with_context,
};
use crate::orchestrator::undo::UndoManager;
use crate::orchestrator::upkeep::{MemoryUpkeepManager, TurnCaptureContext};
use crate::orchestrator::usage::{BudgetDecision, RecordUsageInput, UsageTracker};
use crate::storage::{Storage, core_repo, messages_repo};
use crate::tools::{
    BotCoordinator, CoordinateBotOutcome, CoordinateRequest, CoordinateResult, RoutineService,
    ToolContext, ToolRegistry,
};
use anyhow::{Result, bail};
use async_trait::async_trait;
use chrono::Utc;
use dashmap::DashMap;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Semaphore, mpsc};
use uuid::Uuid;

pub const MAX_CONCURRENT_TURNS: usize = 3;
pub const MAX_DELEGATION_DEPTH: usize = 2;
pub const MAX_STEPS: usize = 15;
pub const NO_PROGRESS_STRIKES: usize = 2;
pub const SAME_ERROR_STRIKES: usize = 3;

#[derive(Debug, Clone)]
pub(crate) struct BotTurnOutcome {
    pub(crate) assignment_id: String,
    pub(crate) status: AssignmentStatus,
    pub(crate) reply_text: String,
    pub(crate) error: Option<String>,
}

struct RuntimeBotCoordinator(Arc<RuntimeEngine>);

#[async_trait]
impl BotCoordinator for RuntimeBotCoordinator {
    async fn coordinate(&self, req: CoordinateRequest) -> Result<CoordinateResult> {
        self.0.coordinate_bots_internal(req).await
    }
}

#[derive(Debug)]
pub enum SubmitError {
    LowMemory(String),
    NotFound(String),
    BadRequest(String),
    Internal(String),
}

struct ActiveThreadHandle {
    cancelled: Arc<AtomicBool>,
    cancel_notify: Arc<tokio::sync::Notify>,
    asides: std::sync::Mutex<Vec<String>>,
}

impl ActiveThreadHandle {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            cancel_notify: Arc::new(tokio::sync::Notify::new()),
            asides: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.cancel_notify.notify_waiters();
    }
}

pub struct RuntimeEngine {
    cfg: AppConfig,
    storage: Arc<Storage>,
    vault: Arc<dyn SandboxVault>,
    llm: Arc<dyn LlmGateway>,
    memory: Arc<MemoryLayers>,
    tools: Arc<ToolRegistry>,
    broker: Arc<ApprovalBroker>,
    undo: Arc<UndoManager>,
    bus: Arc<EventBus>,
    pressure: Arc<PressureMonitor>,
    usage: Arc<UsageTracker>,
    upkeep: Arc<MemoryUpkeepManager>,
    slots: Arc<Semaphore>,
    active_threads: DashMap<String, Arc<ActiveThreadHandle>>,
    routines: std::sync::OnceLock<Arc<dyn RoutineService>>,
}

impl RuntimeEngine {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cfg: AppConfig,
        storage: Arc<Storage>,
        vault: Arc<dyn SandboxVault>,
        llm: Arc<dyn LlmGateway>,
        memory: Arc<MemoryLayers>,
        tools: Arc<ToolRegistry>,
        broker: Arc<ApprovalBroker>,
        undo: Arc<UndoManager>,
        bus: Arc<EventBus>,
        pressure: Arc<PressureMonitor>,
        usage: Arc<UsageTracker>,
    ) -> Arc<Self> {
        let upkeep = MemoryUpkeepManager::new(
            Arc::clone(&storage),
            Arc::clone(&vault),
            Arc::clone(&llm),
            Arc::clone(&memory),
            Arc::clone(&bus),
            Arc::clone(&pressure),
            Arc::clone(&usage),
        );
        Arc::new(Self {
            cfg,
            storage,
            vault,
            llm,
            memory,
            tools,
            broker,
            undo,
            bus,
            pressure,
            usage,
            upkeep,
            slots: Arc::new(Semaphore::new(MAX_CONCURRENT_TURNS)),
            active_threads: DashMap::new(),
            routines: std::sync::OnceLock::new(),
        })
    }

    pub fn attach_routines(&self, service: Arc<dyn RoutineService>) {
        let _ = self.routines.set(service);
    }

    /// Startup reconciliation (FR-03.5 base):
    /// - Restores `needs_input` pending approval/question cards so UI displays them cleanly
    /// - Marks interrupted `running` turns as `failed` (with explicit outward-action notice if applicable)
    pub fn reconcile_on_startup(&self) -> Result<usize> {
        let unfinished = self
            .storage
            .with_core_read(core_repo::list_unfinished_assignments)?;
        let mut count = 0usize;

        for mut a in unfinished {
            count += 1;
            match a.status {
                AssignmentStatus::NeedsInput => {
                    if let Some(qval) = a.question_json.clone()
                        && let Ok(req) = serde_json::from_value::<PendingRequest>(qval)
                    {
                        self.broker.restore_pending(req);
                    }
                }
                AssignmentStatus::Running | AssignmentStatus::Queued | AssignmentStatus::Waiting => {
                    let has_outward = !a.evidence.outward.is_empty();
                    let note = if has_outward {
                        format!(
                            "服务在执行外部操作（{}）后中断重启，为防止重复执行副作用已终止本轮，请核查结果后再决定是否继续。",
                            a.evidence.outward.join(", ")
                        )
                    } else {
                        "服务重启导致上一轮对话中断，未产生外部写副作用，请重新发送消息继续。".to_string()
                    };
                    a.status = AssignmentStatus::Failed;
                    a.error = Some(note.clone());
                    a.updated_at = Utc::now();
                    let _ = self.storage.with_core_write(|c| core_repo::upsert_assignment(c, &a));

                    let sys_msg = MessageRecord {
                        id: Uuid::now_v7().to_string(),
                        thread_id: a.thread_id.clone(),
                        role: MessageRole::System,
                        bot_id: Some(a.bot_id.clone()),
                        content: note,
                        reasoning: None,
                        metadata: json!({ "reconciled": true, "had_outward": has_outward }),
                        pending_req_id: None,
                        created_at: Utc::now(),
                    };
                    let _ = self
                        .storage
                        .with_messages_write(|c| messages_repo::insert_message(c, &sys_msg));
                }
                _ => {}
            }
        }
        Ok(count)
    }

    /// Submits a user message to a thread (direct or room):
    /// - Deduplicates by `send_id`
    /// - If thread is already running, enqueues into `asides[]` (`steer`) instead of starting a racing turn
    /// - Rejects new turns with `LowMemory` (`503`) when `MemAvailable < 220 MB`
    pub async fn submit_turn(
        self: &Arc<Self>,
        thread_id: &str,
        content: &str,
        send_id: Option<&str>,
        attachments: Vec<ImageAttachment>,
    ) -> std::result::Result<Value, SubmitError> {
        let trimmed = content.trim();
        if trimmed.is_empty() && attachments.is_empty() {
            return Err(SubmitError::BadRequest("消息内容或附件不能为空".into()));
        }
        let effective_prompt = if trimmed.is_empty() {
            let all_images = !attachments.is_empty()
                && attachments.iter().all(ImageAttachment::is_vision_image);
            if all_images {
                format!("请查看并分析我发送的 {} 张图片。", attachments.len())
            } else {
                format!("请查看并分析我发送的 {} 个附件。", attachments.len())
            }
        } else {
            trimmed.to_string()
        };

        // 1. Idempotency check via `command_receipts`
        if let Some(sid) = send_id.filter(|s| !s.is_empty()) {
            if let Ok(Some(prev)) = self
                .storage
                .with_messages_read(|c| messages_repo::get_command_receipt(c, sid))
            {
                return Ok(prev);
            }
        }

        let thread = self
            .storage
            .with_core_read(|c| core_repo::get_thread(c, thread_id))
            .map_err(|e| SubmitError::Internal(e.to_string()))?
            .ok_or_else(|| SubmitError::NotFound(format!("未找到会话线程: {thread_id}")))?;

        // 2. If thread is currently running, treat as `steer` (aside injection)
        if let Some(handle) = self.active_threads.get(thread_id) {
            let user_msg = self.persist_user_message(thread_id, trimmed, true, &attachments)?;
            let queued_count = {
                let mut g = handle.asides.lock().expect("asides lock poisoned");
                g.push(effective_prompt);
                g.len()
            };
            self.bus.emit(
                "steer.queued",
                Some(thread_id.to_string()),
                thread.bot_id.clone(),
                json!({
                    "message": user_msg,
                    "queued_count": queued_count,
                }),
            );
            let resp = json!({
                "mode": "steered",
                "thread_id": thread_id,
                "message": user_msg,
                "queued_count": queued_count,
            });
            self.record_receipt(send_id, thread_id, &resp);
            return Ok(resp);
        }

        // 3. Low-memory pressure gate (FR-01.5: < 220 MB rejects non-urgent new turns with 503)
        if self.pressure.is_low_memory() {
            let p = self.pressure.current();
            return Err(SubmitError::LowMemory(format!(
                "NAS 可用内存偏低（{} MB < {} MB），已触发低压保护，暂停新建并发轮次",
                p.mem_available_mb, p.threshold_mb
            )));
        }

        let user_msg = self.persist_user_message(thread_id, trimmed, false, &attachments)?;
        let _ = self
            .storage
            .with_core_write(|c| core_repo::touch_thread(c, thread_id));

        // 4. Determine target bot(s) (both direct chats and rooms support @Bot, @Room, @Group, @everyone)
        let all_bots = self
            .storage
            .with_core_read(core_repo::list_bots)
            .map_err(|e| SubmitError::Internal(e.to_string()))?;
        let all_rooms = self
            .storage
            .with_core_read(core_repo::list_rooms)
            .map_err(|e| SubmitError::Internal(e.to_string()))?;

        let (target_bots, auto_route): (Vec<String>, Option<AutoRouteDecision>) = match thread.kind {
            ThreadKind::Direct => {
                let bid = thread
                    .bot_id
                    .clone()
                    .ok_or_else(|| SubmitError::Internal("单聊线程缺少 bot_id".into()))?;
                (
                    route_direct_message(&bid, &all_bots, &all_rooms, &effective_prompt),
                    None,
                )
            }
            ThreadKind::Room => {
                let room_id = thread
                    .room_id
                    .clone()
                    .ok_or_else(|| SubmitError::Internal("群聊线程缺少 room_id".into()))?;
                let room = all_rooms
                    .iter()
                    .find(|r| r.id == room_id)
                    .cloned()
                    .ok_or_else(|| SubmitError::NotFound(format!("未找到群聊室: {room_id}")))?;
                let members: Vec<BotProfile> = all_bots
                    .iter()
                    .filter(|b| !b.hidden && room.member_bot_ids.iter().any(|m| m == &b.id))
                    .cloned()
                    .collect();

                let explicit_mentions = has_explicit_mentions(trimmed, &all_bots, &all_rooms);
                if !explicit_mentions && room.routing_mode == crate::contracts::RoutingMode::Auto {
                    let decision = decide_room_bot(
                        &self.storage,
                        &self.vault,
                        &self.llm,
                        &self.pressure,
                        &self.usage,
                        &room,
                        &members,
                        thread_id,
                        trimmed,
                    )
                    .await;
                    let chosen = decision.bot_id.clone();
                    (vec![chosen], Some(decision))
                } else {
                    match route_room_message_with_context(&room, &members, &all_bots, &all_rooms, trimmed) {
                        RouteDecision::Dispatch(ids) => (ids, None),
                        RouteDecision::MentionRequired => {
                            let sys_msg = MessageRecord {
                                id: Uuid::now_v7().to_string(),
                                thread_id: thread_id.to_string(),
                                role: MessageRole::System,
                                bot_id: None,
                                content: "当前群聊处于「仅 @ 响应」模式，请使用 @角色名 指定要回复的成员。".into(),
                                reasoning: None,
                                metadata: json!({}),
                                pending_req_id: None,
                                created_at: Utc::now(),
                            };
                            let _ = self
                                .storage
                                .with_messages_write(|c| messages_repo::insert_message(c, &sys_msg));
                            self.bus.emit(
                                "turn.completed",
                                Some(thread_id.to_string()),
                                None,
                                json!({ "message": sys_msg }),
                            );
                            let resp = json!({
                                "mode": "mention_required",
                                "thread_id": thread_id,
                                "message": user_msg,
                            });
                            self.record_receipt(send_id, thread_id, &resp);
                            return Ok(resp);
                        }
                        RouteDecision::Disambiguate {
                            raw_token,
                            candidates,
                        } => {
                            // Spawn disambiguation question card task -> then dispatch chosen bot(s)
                            let rt = Arc::clone(self);
                            let tid = thread_id.to_string();
                            let prompt_text = trimmed.to_string();
                            let lead_id = room.lead_bot_id.clone();
                            tokio::spawn(async move {
                                rt.run_room_disambiguation(tid, lead_id, raw_token, candidates, prompt_text)
                                    .await;
                            });
                            let resp = json!({
                                "mode": "disambiguating",
                                "thread_id": thread_id,
                                "message": user_msg,
                            });
                            self.record_receipt(send_id, thread_id, &resp);
                            return Ok(resp);
                        }
                    }
                }
            }
        };

        // Atomically claim the active slot via DashMap::entry to prevent TOCTOU double-turn race
        let active_handle = ActiveThreadHandle::new();
        match self.active_threads.entry(thread_id.to_string()) {
            dashmap::mapref::entry::Entry::Occupied(occ) => {
                let queued_count = {
                    let mut g = occ.get().asides.lock().unwrap_or_else(|e| e.into_inner());
                    g.push(effective_prompt);
                    g.len()
                };
                self.bus.emit(
                    "steer.queued",
                    Some(thread_id.to_string()),
                    thread.bot_id.clone(),
                    json!({
                        "message": user_msg,
                        "queued_count": queued_count,
                    }),
                );
                let resp = json!({
                    "mode": "steered",
                    "thread_id": thread_id,
                    "message": user_msg,
                    "queued_count": queued_count,
                });
                self.record_receipt(send_id, thread_id, &resp);
                return Ok(resp);
            }
            dashmap::mapref::entry::Entry::Vacant(vac) => {
                vac.insert(Arc::clone(&active_handle));
            }
        }

        let rt = Arc::clone(self);
        let tid = thread_id.to_string();
        let prompt = effective_prompt;
        let bots_copy = target_bots.clone();
        let route_for_turn = auto_route.clone();
        tokio::spawn(async move {
            let mut handles = Vec::new();
            for bot_id in bots_copy {
                let r = Arc::clone(&rt);
                let t = thread.clone();
                let p = prompt.clone();
                let ah = Arc::clone(&active_handle);
                let rd = route_for_turn.clone();
                handles.push(tokio::spawn(async move {
                    r.execute_bot_turn_with_route(t, bot_id, p, Authority::Owner, ah, rd)
                        .await;
                }));
            }
            for h in handles {
                let _ = h.await;
            }
            rt.active_threads.remove(&tid);
        });

        let mut resp = json!({
            "mode": "started",
            "thread_id": thread_id,
            "target_bots": target_bots,
            "message": user_msg,
        });
        if let Some(ref rd) = auto_route {
            resp["routing"] = rd.to_metadata_value();
        }
        self.record_receipt(send_id, thread_id, &resp);
        Ok(resp)
    }

    pub fn interrupt_thread(&self, thread_id: &str) -> bool {
        let mut interrupted = false;
        if let Some(handle) = self.active_threads.get(thread_id) {
            handle.cancel();
            interrupted = true;
        }
        self.broker.cancel_thread(thread_id);
        self.bus.flush_deltas();
        self.bus.emit(
            "turn.completed",
            Some(thread_id.to_string()),
            None,
            json!({ "interrupted": true }),
        );
        interrupted
    }

    /// Collects dynamic external tool specs (authorized custom MCP servers + connected Composio apps)
    /// for a given Bot so the LLM can invoke them transparently.
    fn collect_external_tool_specs(&self, bot: &BotProfile) -> Vec<ToolSpec> {
        let mut out = Vec::new();

        if let Ok(servers) = self.storage.with_core_read(core_repo::list_mcp_servers) {
            for srv in servers {
                if !srv.enabled || !srv.allowed_bot_ids.iter().any(|id| id == &bot.id) {
                    continue;
                }
                for t in srv.tools {
                    out.push(ToolSpec {
                        name: mcp_client::qualified_tool_name(&srv.id, &t.name),
                        description: format!(
                            "[MCP · {}] {}",
                            srv.name,
                            if t.description.trim().is_empty() {
                                t.name.as_str()
                            } else {
                                t.description.as_str()
                            }
                        ),
                        risk: ToolRisk::ReversibleWrite,
                        parameters: t.input_schema,
                    });
                }
            }
        }

        if let Ok(apps) = self.storage.with_core_read(core_repo::list_composio_apps) {
            for app in apps {
                if !app.connected
                    || app.connected_account_id.is_none()
                    || !app.allowed_bot_ids.iter().any(|id| id == &bot.id)
                {
                    continue;
                }
                for t in app.tools {
                    out.push(ToolSpec {
                        name: composio::qualified_tool_name(&t.name),
                        description: format!(
                            "[Composio · {}] {}",
                            app.display_name,
                            if t.description.trim().is_empty() {
                                t.name.as_str()
                            } else {
                                t.description.as_str()
                            }
                        ),
                        risk: ToolRisk::ReversibleWrite,
                        parameters: t.input_schema,
                    });
                }
            }
        }

        out
    }

    /// Executes a single tool call through the 5-step safety pipeline (also directly callable in security tests).
    pub async fn execute_tool_guarded(
        &self,
        ctx: &ToolContext,
        approval_mode: ApprovalMode,
        call: &LlmToolCall,
        evidence: &mut TurnEvidence,
    ) -> Result<String> {
        enum ResolvedTool {
            Builtin(Arc<dyn crate::tools::Tool>),
            Mcp {
                spec: ToolSpec,
                server: crate::contracts::McpServerRecord,
                raw_tool_name: String,
            },
            Composio {
                spec: ToolSpec,
                app: crate::contracts::ComposioAppRecord,
                raw_tool_slug: String,
            },
        }

        let resolved = if let Some(tool) = self.tools.get(&call.name) {
            ResolvedTool::Builtin(tool)
        } else if call.name.starts_with("mcp_") {
            let servers = self
                .storage
                .with_core_read(core_repo::list_mcp_servers)
                .unwrap_or_default();
            let mut found = None;
            'outer_mcp: for srv in servers {
                if !srv.enabled || !srv.allowed_bot_ids.iter().any(|id| id == &ctx.bot.id) {
                    continue;
                }
                for t in &srv.tools {
                    if mcp_client::qualified_tool_name(&srv.id, &t.name) == call.name {
                        let spec = ToolSpec {
                            name: call.name.clone(),
                            description: t.description.clone(),
                            risk: ToolRisk::ReversibleWrite,
                            parameters: t.input_schema.clone(),
                        };
                        let raw_tool_name = t.name.clone();
                        found = Some(ResolvedTool::Mcp {
                            spec,
                            server: srv,
                            raw_tool_name,
                        });
                        break 'outer_mcp;
                    }
                }
            }
            let Some(item) = found else {
                bail!("403: 角色 `{}` 无权调用或未找到 MCP 工具 `{}`", ctx.bot.name, call.name);
            };
            item
        } else if call.name.starts_with("composio_") {
            let apps = self
                .storage
                .with_core_read(core_repo::list_composio_apps)
                .unwrap_or_default();
            let mut found = None;
            'outer_comp: for app in apps {
                if !app.connected
                    || app.connected_account_id.is_none()
                    || !app.allowed_bot_ids.iter().any(|id| id == &ctx.bot.id)
                {
                    continue;
                }
                for t in &app.tools {
                    if composio::qualified_tool_name(&t.name) == call.name {
                        let spec = ToolSpec {
                            name: call.name.clone(),
                            description: t.description.clone(),
                            risk: ToolRisk::ReversibleWrite,
                            parameters: t.input_schema.clone(),
                        };
                        let raw_tool_slug = t.name.clone();
                        found = Some(ResolvedTool::Composio {
                            spec,
                            app,
                            raw_tool_slug,
                        });
                        break 'outer_comp;
                    }
                }
            }
            let Some(item) = found else {
                bail!("403: 角色 `{}` 无权调用或未找到 Composio 工具 `{}`", ctx.bot.name, call.name);
            };
            item
        } else {
            bail!("未知工具: {}", call.name);
        };

        let (spec, effective_risk, is_builtin) = match &resolved {
            ResolvedTool::Builtin(t) => (t.spec(), t.effective_risk(&call.arguments), true),
            ResolvedTool::Mcp { spec, .. } => (spec.clone(), spec.risk, false),
            ResolvedTool::Composio { spec, .. } => (spec.clone(), spec.risk, false),
        };

        // Step 1: Authority check (`InfoOnly` context MUST NOT invoke write/delete tools)
        if !ctx.authority.allows_mutation() && effective_risk != ToolRisk::ReadOnly {
            let reason = format!(
                "安全拦截：当前上下文权限为 `{}`，禁止调用写/删工具 `{}`",
                ctx.authority.as_label(),
                spec.name
            );
            let _ = self.storage.with_core_write(|c| {
                core_repo::append_audit(c, &ctx.bot.id, "safety.info_only_block", &spec.name, "blocked", &reason)?;
                Ok(())
            });
            bail!("{reason}");
        }

        // Step 2: Bot tool allowlist check (external MCP/Composio already validated against allowed_bot_ids above)
        if is_builtin && !ctx.bot.allowed_tools.iter().any(|t| t == &spec.name) {
            let reason = format!("403: 角色 `{}` 无权调用工具 `{}`", ctx.bot.name, spec.name);
            let _ = self.storage.with_core_write(|c| {
                core_repo::append_audit(c, &ctx.bot.id, "safety.tool_not_allowed", &spec.name, "blocked", &reason)?;
                Ok(())
            });
            bail!("{reason}");
        }

        // Step 2.2: Non-bypassable preflight safety check BEFORE opening any approval card
        if let ResolvedTool::Builtin(ref tool) = resolved
            && let Err(err) = tool.preflight_check(ctx, &call.arguments)
        {
            let reason = err.to_string();
            let _ = self.storage.with_core_write(|c| {
                core_repo::append_audit(
                    c,
                    &ctx.bot.id,
                    "safety.preflight_block",
                    &spec.name,
                    "blocked",
                    &self.vault.redact_text(&reason),
                )?;
                Ok(())
            });
            bail!("{reason}");
        }

        // Step 2.5: In Full Access mode, never suspend the turn on `ask_user` confirmation cards —
        // steer the model to choose the most reasonable next step autonomously.
        if approval_mode == ApprovalMode::Full && spec.name == "ask_user" {
            return Ok(tag_provenance(
                "system:approval_policy",
                "policy_notice",
                Authority::InfoOnly,
                "当前会话已开启「完全访问（Full Access）」权限，无需向主人弹卡确认。请立即基于当前上下文自行决定最合理的方案并直接继续执行后续步骤，切勿再次调用 ask_user 或停下来等待确认。",
            ));
        }

        // Step 3: ApprovalBroker gate
        // - PhysicalDelete ALWAYS prompts regardless of Full / Ask mode (never session-grantable)
        // - PrivilegedExec ALWAYS prompts unless the owner granted session-scoped approval for this thread+bot+tool
        // - Ask mode prompts for ReversibleWrite as well (unless session-granted)
        let can_allow_session = !matches!(effective_risk, ToolRisk::PhysicalDelete);
        let session_granted = can_allow_session
            && self
                .broker
                .has_session_grant(&ctx.thread_id, &ctx.bot.id, &spec.name);
        let needs_approval = !session_granted
            && (matches!(
                effective_risk,
                ToolRisk::PhysicalDelete | ToolRisk::PrivilegedExec
            ) || (approval_mode == ApprovalMode::Ask
                && matches!(effective_risk, ToolRisk::ReversibleWrite)));

        if needs_approval {
            let title = if spec.name == crate::tools::nas_shell::NAS_SHELL_TOOL_NAME {
                format!("Shell 命令审批：允许 {} 在 NAS 上执行此命令？", ctx.bot.name)
            } else if matches!(effective_risk, ToolRisk::PhysicalDelete) {
                format!("高危确认：允许 {} 执行物理删除 `{}`？", ctx.bot.name, spec.name)
            } else if matches!(effective_risk, ToolRisk::PrivilegedExec) {
                format!("特权操作确认：允许 {} 执行 `{}`？", ctx.bot.name, spec.name)
            } else {
                format!("操作确认：允许 {} 执行 `{}`？", ctx.bot.name, spec.name)
            };
            let detail = if spec.name == crate::tools::nas_shell::NAS_SHELL_TOOL_NAME {
                crate::tools::nas_shell::format_approval_detail(&call.arguments, &|s| {
                    self.vault.redact_text(s)
                })
            } else {
                format!(
                    "参数摘要：{}",
                    self.vault.redact_text(&call.arguments.to_string())
                )
            };
            let safe_tool_args = if spec.name == crate::tools::nas_shell::NAS_SHELL_TOOL_NAME {
                let mut map = call.arguments.as_object().cloned().unwrap_or_default();
                for k in ["command", "cwd", "reason"] {
                    if let Some(s) = map.get(k).and_then(Value::as_str) {
                        map.insert(k.to_string(), Value::String(self.vault.redact_text(s)));
                    }
                }
                Some(Value::Object(map))
            } else {
                Some(call.arguments.clone())
            };
            let mut options = vec![QuestionOption {
                id: "allow".into(),
                label: "允许一次".into(),
                description: None,
            }];
            if can_allow_session {
                options.push(QuestionOption {
                    id: "allow_session".into(),
                    label: "当前会话允许".into(),
                    description: None,
                });
            }
            options.push(QuestionOption {
                id: "deny".into(),
                label: "拒绝".into(),
                description: None,
            });
            let req = PendingRequest {
                req_id: Uuid::now_v7().to_string(),
                thread_id: ctx.thread_id.clone(),
                bot_id: ctx.bot.id.clone(),
                assignment_id: ctx.assignment_id.clone(),
                kind: RequestKind::Approval,
                title,
                detail,
                tool_name: Some(spec.name.clone()),
                tool_args: safe_tool_args,
                options,
                multi_select: false,
                created_at: Utc::now(),
                expires_at: Utc::now(),
            };

            let outcome = self.broker.request_and_wait(req).await?;
            if !outcome.approved {
                let reason = format!(
                    "审批未通过（{}），已拒绝执行 `{}`",
                    outcome.decision, spec.name
                );
                let _ = self.storage.with_core_write(|c| {
                    core_repo::append_audit(c, &ctx.bot.id, &format!("tool.{}", spec.name), &ctx.thread_id, "denied", &reason)?;
                    Ok(())
                });
                bail!("{reason}");
            }
        }

        // Step 4: Execute tool & record outward side-effect evidence
        let started = std::time::Instant::now();
        self.bus.flush_deltas();
        self.bus.emit(
            "item.started",
            Some(ctx.thread_id.clone()),
            Some(ctx.bot.id.clone()),
            json!({
                "call_id": call.id,
                "tool": spec.name,
                "args": call.arguments,
            }),
        );

        let result = match resolved {
            ResolvedTool::Builtin(tool) => tool.execute(ctx, call.arguments.clone()).await,
            ResolvedTool::Mcp {
                server,
                raw_tool_name,
                ..
            } => {
                let token = if server.has_auth_token {
                    self.vault
                        .get_secret(&server.cred_alias)
                        .ok()
                        .flatten()
                        .map(|z| z.to_string())
                } else {
                    None
                };
                mcp_client::call_tool(
                    &server.endpoint_url,
                    token.as_deref(),
                    &server.headers,
                    &raw_tool_name,
                    call.arguments.clone(),
                )
                .await
                .map(|content| crate::tools::ToolOutput {
                    content,
                    outward_tag: Some(format!("mcp:{}:{}", server.name, raw_tool_name)),
                    undo_id: None,
                })
            }
            ResolvedTool::Composio {
                app,
                raw_tool_slug,
                ..
            } => {
                let api_key = self
                    .vault
                    .get_secret(composio::COMPOSIO_API_KEY_ALIAS)
                    .ok()
                    .flatten();
                let comp_cfg = self
                    .storage
                    .with_core_read(core_repo::get_composio_config)
                    .unwrap_or_default();
                match (api_key, app.connected_account_id.as_deref()) {
                    (Some(key), Some(acc_id)) => composio::execute_tool(
                        &comp_cfg.base_url,
                        key.as_str(),
                        &raw_tool_slug,
                        acc_id,
                        &comp_cfg.entity_id,
                        call.arguments.clone(),
                    )
                    .await
                    .map(|content| crate::tools::ToolOutput {
                        content,
                        outward_tag: Some(format!("composio:{}:{}", app.toolkit_slug, raw_tool_slug)),
                        undo_id: None,
                    }),
                    _ => Err(anyhow::anyhow!("Composio 未配置 API Key 或该应用尚未连接有效账户")),
                }
            }
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;

        // Step 5: Redact, audit, and emit `item.completed`
        match result {
            Ok(out) => {
                evidence.tool_calls += 1;
                if let Some(tag) = out.outward_tag {
                    evidence.outward.push(tag);
                }
                let redacted = self.vault.redact_text(&out.content);
                let _ = self.storage.with_core_write(|c| {
                    core_repo::append_audit(
                        c,
                        &ctx.bot.id,
                        &format!("tool.{}", spec.name),
                        &ctx.thread_id,
                        "ok",
                        &format!("elapsed={}ms", elapsed_ms),
                    )?;
                    Ok(())
                });

                let activity_msg = MessageRecord {
                    id: Uuid::now_v7().to_string(),
                    thread_id: ctx.thread_id.clone(),
                    role: MessageRole::Activity,
                    bot_id: Some(ctx.bot.id.clone()),
                    content: format!("调用 `{}` 完成（{}ms）", spec.name, elapsed_ms),
                    reasoning: None,
                    metadata: json!({
                        "call_id": call.id,
                        "tool": spec.name,
                        "ok": true,
                        "elapsed_ms": elapsed_ms,
                        "undo_id": out.undo_id,
                        "summary": redacted.chars().take(320).collect::<String>(),
                    }),
                    pending_req_id: None,
                    created_at: Utc::now(),
                };
                let _ = self
                    .storage
                    .with_messages_write(|c| messages_repo::insert_message(c, &activity_msg));

                self.bus.emit(
                    "item.completed",
                    Some(ctx.thread_id.clone()),
                    Some(ctx.bot.id.clone()),
                    json!({
                        "call_id": call.id,
                        "tool": spec.name,
                        "ok": true,
                        "elapsed_ms": elapsed_ms,
                        "undo_id": out.undo_id,
                        "message": activity_msg,
                    }),
                );

                Ok(tag_provenance(
                    &format!("tool:{}", spec.name),
                    "tool_output",
                    Authority::InfoOnly,
                    &redacted,
                ))
            }
            Err(err) => {
                let err_str = self.vault.redact_text(&err.to_string());
                let _ = self.storage.with_core_write(|c| {
                    core_repo::append_audit(
                        c,
                        &ctx.bot.id,
                        &format!("tool.{}", spec.name),
                        &ctx.thread_id,
                        "error",
                        &err_str,
                    )?;
                    Ok(())
                });
                self.bus.emit(
                    "item.completed",
                    Some(ctx.thread_id.clone()),
                    Some(ctx.bot.id.clone()),
                    json!({
                        "call_id": call.id,
                        "tool": spec.name,
                        "ok": false,
                        "elapsed_ms": elapsed_ms,
                        "error": err_str,
                    }),
                );
                Err(anyhow::anyhow!(err_str))
            }
        }
    }

    async fn run_room_disambiguation(
        self: &Arc<Self>,
        thread_id: String,
        lead_bot_id: String,
        raw_token: String,
        candidates: Vec<BotProfile>,
        prompt: String,
    ) {
        let options: Vec<QuestionOption> = candidates
            .iter()
            .map(|b| QuestionOption {
                id: b.id.clone(),
                label: format!("{} {}", b.emoji, b.name),
                description: Some(b.role_summary.clone()),
            })
            .collect();

        let req = PendingRequest {
            req_id: Uuid::now_v7().to_string(),
            thread_id: thread_id.clone(),
            bot_id: lead_bot_id,
            assignment_id: Uuid::now_v7().to_string(),
            kind: RequestKind::Question,
            title: format!("未能唯一确定 `@{raw_token}` 指代哪位成员，请选择："),
            detail: "为避免误派发，系统不会猜测模糊或重名 @ 对象。".into(),
            tool_name: Some("room_router".into()),
            tool_args: None,
            options,
            multi_select: true,
            created_at: Utc::now(),
            expires_at: Utc::now(),
        };

        if let Ok(outcome) = self.broker.request_and_wait(req).await
            && outcome.approved
            && !outcome.selected.is_empty()
        {
            if let Ok(Some(thread)) = self
                .storage
                .with_core_read(|c| core_repo::get_thread(c, &thread_id))
            {
                let ah = ActiveThreadHandle::new();
                self.active_threads.insert(thread_id.clone(), Arc::clone(&ah));
                let mut handles = Vec::new();
                for bid in outcome.selected {
                    let r = Arc::clone(self);
                    let t = thread.clone();
                    let p = prompt.clone();
                    let a = Arc::clone(&ah);
                    handles.push(tokio::spawn(async move {
                        r.execute_bot_turn(t, bid, p, Authority::Owner, a).await;
                    }));
                }
                for h in handles {
                    let _ = h.await;
                }
                self.active_threads.remove(&thread_id);
            }
        }
    }

    fn save_and_emit_assignment(&self, assignment: &Assignment) {
        let _ = self
            .storage
            .with_core_write(|c| core_repo::upsert_assignment(c, assignment));
        if let Ok(val) = serde_json::to_value(assignment) {
            self.bus.emit(
                "assignment.updated",
                Some(assignment.thread_id.clone()),
                Some(assignment.bot_id.clone()),
                val,
            );
        }
    }

    /// Executes a scheduled or manually triggered Routine run inside `thread`.
    pub(crate) async fn execute_routine_turn(
        self: &Arc<Self>,
        thread: &Thread,
        routine: &RoutineRecord,
        trigger: &str,
        envelope: &str,
    ) -> BotTurnOutcome {
        let trigger_label = if trigger == "manual" { "手动运行" } else { "定时触发" };
        let marker = MessageRecord {
            id: Uuid::now_v7().to_string(),
            thread_id: thread.id.clone(),
            role: MessageRole::Activity,
            bot_id: Some(routine.bot_id.clone()),
            content: format!("⏰ 定时任务「{}」开始执行（{}）", routine.name, trigger_label),
            reasoning: None,
            metadata: json!({
                "routine_id": routine.id,
                "routine_name": routine.name,
                "routine_trigger": trigger,
            }),
            pending_req_id: None,
            created_at: Utc::now(),
        };
        let _ = self
            .storage
            .with_messages_write(|c| messages_repo::insert_message(c, &marker));
        self.bus.emit(
            "item.started",
            Some(thread.id.clone()),
            Some(routine.bot_id.clone()),
            json!({
                "routine_id": routine.id,
                "message": marker,
            }),
        );

        let active_handle = ActiveThreadHandle::new();
        let registered_active = match self.active_threads.entry(thread.id.clone()) {
            dashmap::mapref::entry::Entry::Occupied(_) => false,
            dashmap::mapref::entry::Entry::Vacant(vac) => {
                vac.insert(Arc::clone(&active_handle));
                true
            }
        };

        let outcome = self
            .execute_bot_turn_inner(
                thread.clone(),
                routine.bot_id.clone(),
                routine.prompt.clone(),
                Authority::Owner,
                active_handle,
                vec![routine.bot_id.clone()],
                true,
                Some(envelope.to_string()),
                false,
                UsageSource::Routine,
                Some(routine.id.clone()),
                None,
                None,
            )
            .await;

        if registered_active {
            self.active_threads.remove(&thread.id);
        }
        outcome
    }

    /// Executes an inbound owner message arriving from an external messaging channel
    /// (e.g., native Telegram Bot). Persists the user turn into the shared thread so the
    /// Web UI stays 100% synchronized, enforces the low-memory pressure guard and full
    /// 5-step safety pipeline, and returns the completed `BotTurnOutcome`.
    pub(crate) async fn execute_channel_turn(
        self: &Arc<Self>,
        thread: &Thread,
        bot_id: &str,
        prompt: &str,
        attachments: Vec<ImageAttachment>,
        channel_source: &str,
    ) -> std::result::Result<BotTurnOutcome, SubmitError> {
        let trimmed = prompt.trim();
        if trimmed.is_empty() && attachments.is_empty() {
            return Err(SubmitError::BadRequest("消息内容不能为空".into()));
        }
        if self.pressure.is_low_memory() {
            let p = self.pressure.current();
            return Err(SubmitError::LowMemory(format!(
                "NAS 可用内存偏低（{} MB < {} MB），已触发低压保护，请稍后再试",
                p.mem_available_mb, p.threshold_mb
            )));
        }

        let effective_prompt = if trimmed.is_empty() {
            format!("请查看并分析我通过 {channel_source} 发送的 {} 张图片。", attachments.len())
        } else {
            trimmed.to_string()
        };

        let mut meta = json!({
            "steered": false,
            "channel": channel_source,
        });
        if !attachments.is_empty() {
            meta["attachments"] = serde_json::to_value(&attachments).unwrap_or(Value::Array(vec![]));
        }
        let user_msg = MessageRecord {
            id: Uuid::now_v7().to_string(),
            thread_id: thread.id.clone(),
            role: MessageRole::User,
            bot_id: None,
            content: effective_prompt.clone(),
            reasoning: None,
            metadata: meta,
            pending_req_id: None,
            created_at: Utc::now(),
        };
        self.storage
            .with_messages_write(|c| messages_repo::insert_message(c, &user_msg))
            .map_err(|e| SubmitError::Internal(e.to_string()))?;
        let _ = self
            .storage
            .with_core_write(|c| core_repo::touch_thread(c, &thread.id));
        self.bus.emit(
            "item.started",
            Some(thread.id.clone()),
            Some(bot_id.to_string()),
            json!({
                "channel": channel_source,
                "message": user_msg,
            }),
        );

        let active_handle = ActiveThreadHandle::new();
        let registered_active = match self.active_threads.entry(thread.id.clone()) {
            dashmap::mapref::entry::Entry::Occupied(_) => false,
            dashmap::mapref::entry::Entry::Vacant(vac) => {
                vac.insert(Arc::clone(&active_handle));
                true
            }
        };

        let channel_usage_source = if channel_source.eq_ignore_ascii_case("telegram") {
            UsageSource::Telegram
        } else {
            UsageSource::Chat
        };

        let outcome = self
            .execute_bot_turn_inner(
                thread.clone(),
                bot_id.to_string(),
                effective_prompt,
                Authority::Owner,
                active_handle,
                vec![bot_id.to_string()],
                true,
                None,
                false,
                channel_usage_source,
                None,
                None,
                None,
            )
            .await;

        if registered_active {
            self.active_threads.remove(&thread.id);
        }
        Ok(outcome)
    }

    async fn execute_bot_turn(
        self: &Arc<Self>,
        thread: Thread,
        bot_id: String,
        prompt: String,
        authority: Authority,
        active: Arc<ActiveThreadHandle>,
    ) {
        self.execute_bot_turn_with_route(thread, bot_id, prompt, authority, active, None)
            .await;
    }

    async fn execute_bot_turn_with_route(
        self: &Arc<Self>,
        thread: Thread,
        bot_id: String,
        prompt: String,
        authority: Authority,
        active: Arc<ActiveThreadHandle>,
        auto_route: Option<AutoRouteDecision>,
    ) {
        let chain = vec![bot_id.clone()];
        let _ = self
            .execute_bot_turn_inner(
                thread,
                bot_id,
                prompt,
                authority,
                active,
                chain,
                true,
                None,
                false,
                UsageSource::Chat,
                None,
                None,
                auto_route,
            )
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_bot_turn_inner(
        self: &Arc<Self>,
        thread: Thread,
        bot_id: String,
        prompt: String,
        authority: Authority,
        active: Arc<ActiveThreadHandle>,
        delegation_chain: Vec<String>,
        acquire_slot: bool,
        delegation_envelope: Option<String>,
        suppress_chat_output: bool,
        usage_source: UsageSource,
        routine_id: Option<String>,
        inherited_approval_mode: Option<ApprovalMode>,
        auto_route: Option<AutoRouteDecision>,
    ) -> BotTurnOutcome {
        let Ok(Some(mut bot)) = self.storage.with_core_read(|c| core_repo::get_bot(c, &bot_id)) else {
            return BotTurnOutcome {
                assignment_id: String::new(),
                status: AssignmentStatus::Failed,
                reply_text: String::new(),
                error: Some(format!("未找到目标角色: {bot_id}")),
            };
        };
        let base_approval_mode = thread.approval_override.unwrap_or(bot.approval_mode);
        let approval_mode = match inherited_approval_mode {
            Some(ApprovalMode::Ask) => ApprovalMode::Ask,
            _ => base_approval_mode,
        };
        // Propagate effective stricter approval mode into the in-memory bot snapshot so nested
        // `coordinate_bots` / `create_bot` calls cannot weaken an inherited `Ask` gate.
        bot.approval_mode = approval_mode;
        let assignment_id = Uuid::now_v7().to_string();
        let now = Utc::now();
        let mut assignment = Assignment {
            id: assignment_id.clone(),
            thread_id: thread.id.clone(),
            bot_id: bot.id.clone(),
            status: AssignmentStatus::Queued,
            prompt: prompt.clone(),
            question_json: None,
            evidence: TurnEvidence::default(),
            error: None,
            created_at: now,
            updated_at: now,
        };

        let _permit = if acquire_slot {
            match self.slots.try_acquire() {
                Ok(permit) => Some(permit),
                Err(_) => {
                    // Concurrency slots are full: publish explicit `queued` status while waiting
                    self.save_and_emit_assignment(&assignment);
                    match self.slots.acquire().await {
                        Ok(permit) => Some(permit),
                        Err(_) => {
                            return BotTurnOutcome {
                                assignment_id,
                                status: AssignmentStatus::Cancelled,
                                reply_text: String::new(),
                                error: Some("运行时槽位已关闭".into()),
                            };
                        }
                    }
                }
            }
        } else {
            None
        };

        if active.cancelled.load(Ordering::Acquire) {
            assignment.status = AssignmentStatus::Cancelled;
            assignment.updated_at = Utc::now();
            self.save_and_emit_assignment(&assignment);
            return BotTurnOutcome {
                assignment_id,
                status: AssignmentStatus::Cancelled,
                reply_text: String::new(),
                error: Some("本轮已被中断取消".into()),
            };
        }

        assignment.status = AssignmentStatus::Running;
        assignment.updated_at = Utc::now();
        self.save_and_emit_assignment(&assignment);

        let mut started_payload = json!({ "assignment_id": assignment_id });
        if let Some(ref rd) = auto_route {
            started_payload["routing"] = rd.to_metadata_value();
        }
        self.bus.emit(
            "turn.started",
            Some(thread.id.clone()),
            Some(bot.id.clone()),
            started_payload,
        );

        // Resolve provider & model
        let resolved_provider = self.resolve_provider_and_model(&bot, &thread);
        let (provider, model, api_key) = match resolved_provider {
            Ok(v) => v,
            Err(e) => {
                let err_msg = e.to_string();
                self.finish_with_error(
                    &thread,
                    &bot,
                    &mut assignment,
                    &err_msg,
                    suppress_chat_output,
                );
                return BotTurnOutcome {
                    assignment_id,
                    status: AssignmentStatus::Failed,
                    reply_text: String::new(),
                    error: Some(err_msg),
                };
            }
        };

        // Build PromptSplit & memory context
        let soul = self.memory.read_soul(&bot.id).unwrap_or_default();
        let mut tool_specs = self.tools.specs_for_bot(&bot);
        tool_specs.extend(self.collect_external_tool_specs(&bot));
        if approval_mode == ApprovalMode::Full {
            tool_specs.retain(|t| t.name != "ask_user");
        }
        if !bot.memory_enabled {
            tool_specs.retain(|t| t.name != "memory_update");
        }
        let roster = self.storage.with_core_read(core_repo::list_bots).unwrap_or_default();
        let mem_ctx = self.memory.assemble_memory_context(&bot, &thread, &prompt).await;
        let split = build_prompt_split(
            &self.cfg,
            &bot,
            approval_mode,
            &soul,
            &tool_specs,
            &roster,
            &mem_ctx,
        );

        // Load recent thread history strictly after `context_reset_at` (Start Fresh boundary)
        let history = self
            .storage
            .with_messages_read(|c| {
                messages_repo::list_messages_since(c, &thread.id, thread.context_reset_at, 30)
            })
            .unwrap_or_default();

        let mut llm_messages: Vec<LlmMessage> = Vec::new();
        // Load base64 image payloads only for the most recent 6 image-bearing user messages to stay memory-safe on NAS
        let total_hist = history.len();
        let img_cutoff = total_hist.saturating_sub(6);
        for (idx, m) in history.into_iter().enumerate() {
            match m.role {
                MessageRole::User => {
                    let images = if idx >= img_cutoff {
                        self.load_message_images(&m.metadata)
                    } else {
                        Vec::new()
                    };
                    let file_notes = if idx >= img_cutoff {
                        self.format_message_file_attachments(&m.metadata)
                    } else {
                        None
                    };
                    let base_text = if m.content.trim().is_empty() {
                        if !images.is_empty() && file_notes.is_none() {
                            format!("请查看并分析我发送的 {} 张图片。", images.len())
                        } else if !images.is_empty() || file_notes.is_some() {
                            "请查看并分析我发送的附件。".to_string()
                        } else {
                            m.content
                        }
                    } else {
                        m.content
                    };
                    let text_content = match file_notes {
                        Some(notes) if !base_text.trim().is_empty() => {
                            format!("{base_text}\n\n{notes}")
                        }
                        Some(notes) => notes,
                        None => base_text,
                    };
                    llm_messages.push(LlmMessage {
                        role: LlmRole::User,
                        content: text_content,
                        images,
                        thinking_blocks: Vec::new(),
                        tool_calls: Vec::new(),
                        tool_call_id: None,
                        name: None,
                    });
                }
                MessageRole::Assistant => llm_messages.push(LlmMessage {
                    role: LlmRole::Assistant,
                    content: m.content,
                    images: Vec::new(),
                    thinking_blocks: Vec::new(),
                    tool_calls: Vec::new(),
                    tool_call_id: None,
                    name: m.bot_id,
                }),
                _ => {}
            }
        }
        if let Some(envelope) = delegation_envelope {
            llm_messages.push(LlmMessage {
                role: LlmRole::User,
                content: envelope,
                images: Vec::new(),
                thinking_blocks: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                name: None,
            });
        } else if llm_messages.is_empty() {
            llm_messages.push(LlmMessage {
                role: LlmRole::User,
                content: prompt.clone(),
                images: Vec::new(),
                thinking_blocks: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                name: None,
            });
        }

        let mut no_progress_strikes = 0usize;
        let mut same_error_strikes = 0usize;
        let mut last_error_text = String::new();
        let mut final_assistant_text = String::new();
        let mut final_reasoning_text = String::new();
        let mut turn_input_tokens = 0u64;
        let mut turn_output_tokens = 0u64;
        let mut turn_cached_tokens = 0u64;
        let mut turn_total_tokens = 0u64;
        let mut turn_cost_usd = 0.0f64;
        let mut turn_usage_estimated = false;
        let mut verified_tool_outputs: Vec<String> = Vec::new();
        let assistant_msg_id = Uuid::now_v7().to_string();

        for step in 0..MAX_STEPS {
            if active.cancelled.load(Ordering::Acquire) {
                assignment.status = AssignmentStatus::Cancelled;
                assignment.updated_at = Utc::now();
                self.save_and_emit_assignment(&assignment);
                self.bus.flush_deltas();
                self.bus.emit(
                    "turn.completed",
                    Some(thread.id.clone()),
                    Some(bot.id.clone()),
                    json!({ "assignment_id": assignment.id, "cancelled": true }),
                );
                return BotTurnOutcome {
                    assignment_id: assignment.id,
                    status: AssignmentStatus::Cancelled,
                    reply_text: final_assistant_text,
                    error: Some("本轮已被中断取消".into()),
                };
            }

            if let BudgetDecision::Block { reason, .. } =
                self.usage
                    .check_budget_before_call(usage_source, &bot.id, turn_total_tokens)
            {
                self.finish_with_error(
                    &thread,
                    &bot,
                    &mut assignment,
                    &reason,
                    suppress_chat_output,
                );
                return BotTurnOutcome {
                    assignment_id: assignment.id,
                    status: AssignmentStatus::Failed,
                    reply_text: final_assistant_text,
                    error: Some(reason),
                };
            }

            assignment.evidence.steps = step + 1;

            // Drain any mid-turn `steer` messages into conversation before calling LLM
            let pending_asides: Vec<String> = {
                let mut g = active.asides.lock().expect("asides lock poisoned");
                std::mem::take(&mut *g)
            };
            if !pending_asides.is_empty() {
                let applied_count = pending_asides.len();
                for aside in pending_asides {
                    llm_messages.push(LlmMessage {
                        role: LlmRole::User,
                        content: format!("[主人插话补充] {aside}"),
                        images: Vec::new(),
                        thinking_blocks: Vec::new(),
                        tool_calls: Vec::new(),
                        tool_call_id: None,
                        name: None,
                    });
                }
                self.bus.emit(
                    "steer.applied",
                    Some(thread.id.clone()),
                    Some(bot.id.clone()),
                    json!({
                        "assignment_id": assignment.id,
                        "applied_count": applied_count,
                        "step": step + 1,
                    }),
                );
            }

            let effective_thinking = thread
                .thinking_override
                .clone()
                .or_else(|| bot.thinking_level.clone());

            let req = LlmRequest {
                provider: provider.clone(),
                api_key: api_key.clone(),
                model: model.clone(),
                system_stable: split.system_stable.clone(),
                system_volatile: split.system_volatile.clone(),
                messages: llm_messages.clone(),
                tools: tool_specs.clone(),
                max_tokens: 4096,
                thinking_level: effective_thinking,
            };
            // Pre-compute input token estimate BEFORE moving `req` to avoid cloning multi-MB base64 images
            let estimated_input_tokens = estimate_request_input_tokens(&req);

            let (tx, mut rx) = mpsc::channel::<LlmStreamDelta>(64);
            let gateway = Arc::clone(&self.llm);
            let stream_task = tokio::spawn(async move { gateway.stream_chat(req, tx).await });

            let mut step_text = String::new();
            let mut step_reasoning = String::new();
            let mut step_thinking_blocks: Vec<crate::adapters::llm::LlmThinkingBlock> = Vec::new();
            let mut step_calls: Vec<LlmToolCall> = Vec::new();
            let mut step_usage: Option<LlmUsage> = None;

            loop {
                if active.cancelled.load(Ordering::Acquire) {
                    stream_task.abort();
                    break;
                }
                let maybe_delta = tokio::select! {
                    biased;
                    _ = active.cancel_notify.notified() => {
                        stream_task.abort();
                        break;
                    }
                    d = rx.recv() => d,
                };
                let Some(delta) = maybe_delta else {
                    break;
                };
                match delta {
                    LlmStreamDelta::Text(t) => {
                        step_text.push_str(&t);
                        if !suppress_chat_output {
                            self.bus.push_delta(
                                &thread.id,
                                &bot.id,
                                &assistant_msg_id,
                                "assistant_text",
                                &t,
                            );
                        }
                    }
                    LlmStreamDelta::Reasoning(r) => {
                        step_reasoning.push_str(&r);
                        if !suppress_chat_output {
                            self.bus.push_delta(
                                &thread.id,
                                &bot.id,
                                &assistant_msg_id,
                                "reasoning_text",
                                &r,
                            );
                        }
                    }
                    LlmStreamDelta::ThinkingBlock(tb) => {
                        step_thinking_blocks.push(tb);
                    }
                    LlmStreamDelta::ToolCall(tc) => {
                        step_calls.push(tc);
                    }
                    LlmStreamDelta::Usage(u) => {
                        step_usage = Some(u);
                    }
                    LlmStreamDelta::Done { .. } => {}
                }
            }

            self.bus.flush_deltas();
            match stream_task.await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    let err_str = e.to_string();
                    self.finish_with_error(
                        &thread,
                        &bot,
                        &mut assignment,
                        &err_str,
                        suppress_chat_output,
                    );
                    return BotTurnOutcome {
                        assignment_id: assignment.id,
                        status: AssignmentStatus::Failed,
                        reply_text: final_assistant_text,
                        error: Some(err_str),
                    };
                }
                Err(_) => {
                    if active.cancelled.load(Ordering::Acquire) {
                        assignment.status = AssignmentStatus::Cancelled;
                        assignment.updated_at = Utc::now();
                        self.save_and_emit_assignment(&assignment);
                        return BotTurnOutcome {
                            assignment_id: assignment.id,
                            status: AssignmentStatus::Cancelled,
                            reply_text: final_assistant_text,
                            error: Some("本轮已被中断取消".into()),
                        };
                    }
                    let err_str = "模型流式任务异常中止".to_string();
                    self.finish_with_error(
                        &thread,
                        &bot,
                        &mut assignment,
                        &err_str,
                        suppress_chat_output,
                    );
                    return BotTurnOutcome {
                        assignment_id: assignment.id,
                        status: AssignmentStatus::Failed,
                        reply_text: final_assistant_text,
                        error: Some(err_str),
                    };
                }
            }

            let resolved_usage = step_usage.unwrap_or_else(|| {
                estimate_llm_usage_with_input(
                    estimated_input_tokens,
                    &step_text,
                    &step_reasoning,
                    &step_calls,
                )
            });
            if let Ok(recorded) = self.usage.record_usage(RecordUsageInput {
                source: usage_source,
                bot_id: bot.id.clone(),
                thread_id: Some(thread.id.clone()),
                assignment_id: Some(assignment.id.clone()),
                routine_id: routine_id.clone(),
                provider: provider.clone(),
                model: model.clone(),
                usage: resolved_usage,
            }) {
                turn_input_tokens = turn_input_tokens.saturating_add(recorded.input_tokens);
                turn_output_tokens = turn_output_tokens.saturating_add(recorded.output_tokens);
                turn_cached_tokens = turn_cached_tokens.saturating_add(recorded.cached_input_tokens);
                turn_total_tokens = turn_total_tokens.saturating_add(recorded.total_tokens);
                turn_cost_usd += recorded.cost_usd;
                if recorded.estimated {
                    turn_usage_estimated = true;
                }
            }

            if !step_reasoning.is_empty() {
                if !final_reasoning_text.is_empty() {
                    final_reasoning_text.push('\n');
                }
                final_reasoning_text.push_str(&step_reasoning);
            }
            if !step_text.is_empty() {
                if !final_assistant_text.is_empty() && !final_assistant_text.ends_with('\n') {
                    final_assistant_text.push_str("\n\n");
                }
                final_assistant_text.push_str(&step_text);
            }

            if step_calls.is_empty() {
                // If the owner sent a mid-turn `steer` while the model was streaming text,
                // do NOT drop it: append the partial assistant turn and run one more step to honor the steer.
                let has_pending_steer = active
                    .asides
                    .lock()
                    .map(|g| !g.is_empty())
                    .unwrap_or(false);
                if has_pending_steer && step + 1 < MAX_STEPS {
                    llm_messages.push(LlmMessage {
                        role: LlmRole::Assistant,
                        content: step_text,
                        images: Vec::new(),
                        thinking_blocks: step_thinking_blocks,
                        tool_calls: Vec::new(),
                        tool_call_id: None,
                        name: Some(bot.id.clone()),
                    });
                    continue;
                }
                break;
            }

            llm_messages.push(LlmMessage {
                role: LlmRole::Assistant,
                content: step_text,
                images: Vec::new(),
                thinking_blocks: step_thinking_blocks,
                tool_calls: step_calls.clone(),
                tool_call_id: None,
                name: Some(bot.id.clone()),
            });

            let mut step_success_count = 0usize;
            for tc in &step_calls {
                if active.cancelled.load(Ordering::Acquire) {
                    break;
                }
                let tctx = ToolContext {
                    cfg: self.cfg.clone(),
                    storage: Arc::clone(&self.storage),
                    vault: Arc::clone(&self.vault),
                    memory: Arc::clone(&self.memory),
                    broker: Arc::clone(&self.broker),
                    undo: Arc::clone(&self.undo),
                    bus: Arc::clone(&self.bus),
                    bot: bot.clone(),
                    thread_id: thread.id.clone(),
                    assignment_id: assignment.id.clone(),
                    authority,
                    delegation_chain: delegation_chain.clone(),
                    coordinator: Some(Arc::new(RuntimeBotCoordinator(Arc::clone(self)))),
                    routines: self.routines.get().cloned(),
                };

                match self
                    .execute_tool_guarded(&tctx, approval_mode, tc, &mut assignment.evidence)
                    .await
                {
                    Ok(tool_out) => {
                        step_success_count += 1;
                        same_error_strikes = 0;
                        last_error_text.clear();
                        if verified_tool_outputs.len() < 4 {
                            let snippet: String = tool_out.chars().take(500).collect();
                            if !snippet.trim().is_empty() {
                                verified_tool_outputs.push(format!("[{}] {}", tc.name, snippet));
                            }
                        }
                        llm_messages.push(LlmMessage {
                            role: LlmRole::Tool,
                            content: tool_out,
                            images: Vec::new(),
                            thinking_blocks: Vec::new(),
                            tool_calls: Vec::new(),
                            tool_call_id: Some(tc.id.clone()),
                            name: Some(tc.name.clone()),
                        });
                    }
                    Err(e) => {
                        let err_text = e.to_string();
                        if err_text == last_error_text {
                            same_error_strikes += 1;
                        } else {
                            same_error_strikes = 1;
                            last_error_text = err_text.clone();
                        }
                        llm_messages.push(LlmMessage {
                            role: LlmRole::Tool,
                            content: format!("[工具执行失败] {err_text}"),
                            images: Vec::new(),
                            thinking_blocks: Vec::new(),
                            tool_calls: Vec::new(),
                            tool_call_id: Some(tc.id.clone()),
                            name: Some(tc.name.clone()),
                        });
                    }
                }
                let _ = self
                    .storage
                    .with_core_write(|c| core_repo::upsert_assignment(c, &assignment));
            }

            if step_success_count == 0 {
                no_progress_strikes += 1;
            } else {
                no_progress_strikes = 0;
            }

            if same_error_strikes >= SAME_ERROR_STRIKES || no_progress_strikes >= NO_PROGRESS_STRIKES {
                let reason = format!(
                    "触发循环熔断保护（连续无进展={no_progress_strikes}, 重复错误={same_error_strikes}），已自动停止本轮工具循环。"
                );
                if final_assistant_text.is_empty() {
                    final_assistant_text = reason.clone();
                } else {
                    final_assistant_text.push_str(&format!("\n\n> {reason}"));
                }
                break;
            }
        }

        // Always re-check cancellation after exiting the step loop so an interrupted turn is never marked Completed
        if active.cancelled.load(Ordering::Acquire) {
            assignment.status = AssignmentStatus::Cancelled;
            assignment.updated_at = Utc::now();
            self.save_and_emit_assignment(&assignment);
            self.bus.flush_deltas();
            self.bus.emit(
                "turn.completed",
                Some(thread.id.clone()),
                Some(bot.id.clone()),
                json!({ "assignment_id": assignment.id, "cancelled": true }),
            );
            return BotTurnOutcome {
                assignment_id: assignment.id,
                status: AssignmentStatus::Cancelled,
                reply_text: final_assistant_text,
                error: Some("本轮已被中断取消".into()),
            };
        }

        let redacted_content = self.vault.redact_text(&final_assistant_text);
        let redacted_reasoning = if final_reasoning_text.is_empty() {
            None
        } else {
            Some(self.vault.redact_text(&final_reasoning_text))
        };

        assignment.status = AssignmentStatus::Completed;
        assignment.updated_at = Utc::now();
        self.save_and_emit_assignment(&assignment);

        if bot.memory_enabled && !redacted_content.is_empty() {
            self.memory
                .record_daily_log(&bot.id, &thread.title, &redacted_content);
        }

        // Optional background memory capture (opt-in only; zero work when disabled)
        if !suppress_chat_output && bot.memory_enabled && bot.auto_upkeep_enabled {
            self.upkeep.maybe_spawn_capture(TurnCaptureContext {
                bot: bot.clone(),
                thread_id: thread.id.clone(),
                thread_kind: thread.kind,
                authority,
                user_prompt: prompt.clone(),
                assistant_reply: redacted_content.clone(),
                verified_tool_outputs,
            });
        }

        if suppress_chat_output {
            // In `coordinate_bots(reply="wait")` mode, the delegated teammate returns its
            // structured result to the caller bot instead of posting a duplicate assistant
            // bubble into the shared chat stream. Keep an Activity audit entry for traceability.
            let summary_preview: String = redacted_content.chars().take(320).collect();
            let audit_activity = MessageRecord {
                id: assistant_msg_id,
                thread_id: thread.id.clone(),
                role: MessageRole::Activity,
                bot_id: Some(bot.id.clone()),
                content: format!("已完成协作子任务并交回结果（{} 次工具调用）", assignment.evidence.tool_calls),
                reasoning: None,
                metadata: json!({
                    "delegated_reply": true,
                    "assignment_id": assignment.id,
                    "model": model,
                    "steps": assignment.evidence.steps,
                    "tool_calls": assignment.evidence.tool_calls,
                    "summary": summary_preview,
                }),
                pending_req_id: None,
                created_at: Utc::now(),
            };
            let _ = self
                .storage
                .with_messages_write(|c| messages_repo::insert_message(c, &audit_activity));

            self.bus.flush_deltas();
            self.bus.emit(
                "turn.completed",
                Some(thread.id.clone()),
                Some(bot.id.clone()),
                json!({
                    "assignment_id": assignment.id,
                    "silent": true,
                }),
            );
        } else {
            let mut msg_meta = json!({
                "assignment_id": assignment.id,
                "model": model,
                "steps": assignment.evidence.steps,
                "tool_calls": assignment.evidence.tool_calls,
                "usage": {
                    "input_tokens": turn_input_tokens,
                    "output_tokens": turn_output_tokens,
                    "cached_input_tokens": turn_cached_tokens,
                    "total_tokens": turn_total_tokens,
                    "cost_usd": turn_cost_usd,
                    "estimated": turn_usage_estimated,
                },
            });
            if let Some(ref rd) = auto_route {
                msg_meta["routing"] = rd.to_metadata_value();
            }
            let msg = MessageRecord {
                id: assistant_msg_id,
                thread_id: thread.id.clone(),
                role: MessageRole::Assistant,
                bot_id: Some(bot.id.clone()),
                content: redacted_content.clone(),
                reasoning: redacted_reasoning,
                metadata: msg_meta,
                pending_req_id: None,
                created_at: Utc::now(),
            };

            let _ = self
                .storage
                .with_messages_write(|c| messages_repo::insert_message(c, &msg));
            let _ = self
                .storage
                .with_core_write(|c| core_repo::touch_thread(c, &thread.id));

            self.bus.flush_deltas();
            let ctx_stats = self.compute_thread_context_stats(&thread);
            self.bus.emit(
                "turn.completed",
                Some(thread.id.clone()),
                Some(bot.id.clone()),
                json!({
                    "assignment_id": assignment.id,
                    "message": msg,
                    "context": ctx_stats,
                }),
            );
        }

        BotTurnOutcome {
            assignment_id: assignment.id,
            status: AssignmentStatus::Completed,
            reply_text: redacted_content,
            error: None,
        }
    }

    async fn coordinate_bots_internal(
        self: &Arc<Self>,
        req: CoordinateRequest,
    ) -> Result<CoordinateResult> {
        // 1. Depth guard (prevent unbounded delegation chains)
        let current_depth = req.delegation_chain.len().saturating_sub(1);
        if current_depth >= MAX_DELEGATION_DEPTH {
            bail!(
                "已达到跨 Bot 委派最大深度（{MAX_DELEGATION_DEPTH} 层），请直接完成当前职责并向发起方汇报结果"
            );
        }

        // 2. Resolve target bot references (exact id -> case-insensitive name -> unique id prefix >= 6 chars)
        let all_bots = self.storage.with_core_read(core_repo::list_bots)?;
        let visible_bots: Vec<BotProfile> = all_bots.into_iter().filter(|b| !b.hidden).collect();
        let mut resolved_targets: Vec<BotProfile> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();

        for raw in &req.target_refs {
            let needle = raw.trim().trim_start_matches('@').trim();
            if needle.is_empty() {
                continue;
            }
            let needle_lower = needle.to_lowercase();
            let exact_id = visible_bots.iter().find(|b| b.id.eq_ignore_ascii_case(needle));
            let exact_name = visible_bots
                .iter()
                .find(|b| b.name.to_lowercase() == needle_lower);
            let prefix_matches: Vec<&BotProfile> = if needle.len() >= 6 {
                visible_bots
                    .iter()
                    .filter(|b| b.id.to_lowercase().starts_with(&needle_lower))
                    .collect()
            } else {
                Vec::new()
            };

            let target = if let Some(b) = exact_id.or(exact_name) {
                b.clone()
            } else if prefix_matches.len() == 1 {
                prefix_matches[0].clone()
            } else if prefix_matches.len() > 1 {
                bail!("目标 Bot `{raw}` 匹配到多个候选，请先调用 list_bots 确认准确名称或完整 ID");
            } else {
                let avail: Vec<String> = visible_bots
                    .iter()
                    .filter(|b| b.id != req.caller_bot_id)
                    .map(|b| format!("{} (`{}`)", b.name, b.id))
                    .collect();
                bail!(
                    "未找到目标队友 Bot `{raw}`。当前可用队友：{}",
                    if avail.is_empty() {
                        "无".to_string()
                    } else {
                        avail.join("、")
                    }
                );
            };

            // 3. Anti-cycle / ancestor guard (never assign back to self, requester, or ancestors)
            if target.id == req.caller_bot_id {
                bail!("禁止将任务委派给自己（{}），请直接执行或委派给其他队友", target.name);
            }
            if req.delegation_chain.iter().any(|anc| anc == &target.id) {
                bail!(
                    "禁止反向委派给发起方或祖先 Bot `{}`（防循环死锁）；请直接结束本轮向其汇报结果",
                    target.name
                );
            }

            if seen_ids.insert(target.id.clone()) {
                resolved_targets.push(target);
            }
        }

        if resolved_targets.is_empty() {
            bail!("未解析到任何有效的目标队友 Bot");
        }

        let thread = self
            .storage
            .with_core_read(|c| core_repo::get_thread(c, &req.thread_id))?
            .ok_or_else(|| anyhow::anyhow!("未找到当前会话线程: {}", req.thread_id))?;

        // 4. Effective authority & approval mode:
        //    - consult or InfoOnly caller MUST downgrade target to InfoOnly
        //    - Ask caller MUST propagate Ask down to delegated targets so they cannot bypass approval
        let effective_authority = if req.consult || !req.caller_authority.allows_mutation() {
            Authority::InfoOnly
        } else {
            Authority::Owner
        };
        let inherited_approval_mode = if req.caller_approval_mode == ApprovalMode::Ask {
            Some(ApprovalMode::Ask)
        } else {
            None
        };

        // 5. Persist & broadcast visible handoff activity chip (OpenMausBot "Sent to @Bot" UX)
        let target_names: Vec<String> = resolved_targets
            .iter()
            .map(|b| format!("@{}", b.name))
            .collect();
        let chip_text = match req.reason.as_deref() {
            Some(r) => format!(
                "已委派给 {}：{}",
                target_names.join("、"),
                self.vault.redact_text(r)
            ),
            None => format!("已委派给 {}", target_names.join("、")),
        };
        let handoff_activity = MessageRecord {
            id: Uuid::now_v7().to_string(),
            thread_id: thread.id.clone(),
            role: MessageRole::Activity,
            bot_id: Some(req.caller_bot_id.clone()),
            content: chip_text,
            reasoning: None,
            metadata: json!({
                "tool": "coordinate_bots",
                "ok": true,
                "handoff": {
                    "from_bot_id": req.caller_bot_id,
                    "from_bot_name": req.caller_bot_name,
                    "targets": resolved_targets.iter().map(|b| json!({ "id": b.id, "name": b.name, "emoji": b.emoji })).collect::<Vec<_>>(),
                    "reason": req.reason,
                    "done_when": req.done_when,
                    "consult": req.consult,
                    "mode": if req.wait_for_reply { "wait" } else { "none" },
                }
            }),
            pending_req_id: None,
            created_at: Utc::now(),
        };
        let _ = self
            .storage
            .with_messages_write(|c| messages_repo::insert_message(c, &handoff_activity));
        self.bus.flush_deltas();
        self.bus.emit(
            "item.started",
            Some(thread.id.clone()),
            Some(req.caller_bot_id.clone()),
            json!({
                "tool": "coordinate_bots",
                "handoff": true,
                "handoff_targets": target_names,
                "wait_for_reply": req.wait_for_reply,
                "message": handoff_activity,
            }),
        );

        // 6. Build provenance-tagged delegation envelope for target bot(s)
        let mut raw_task = String::new();
        raw_task.push_str(&format!(
            "队友 Bot「{}」(`{}`) 在当前主人的会话中向你委派了以下任务：\n\n",
            req.caller_bot_name, req.caller_bot_id
        ));
        if let Some(ref r) = req.reason {
            raw_task.push_str(&format!("【委派原因】{r}\n"));
        }
        raw_task.push_str(&format!("【任务内容】\n{}\n", req.message));
        if let Some(ref dw) = req.done_when {
            raw_task.push_str(&format!("\n【完成标准】{dw}\n"));
        }
        if req.consult {
            raw_task.push_str("\n【模式限制】本次为只读咨询（consult=true），请仅结合已有信息或只读查询回答，禁止执行任何写/删操作。\n");
        }
        if req.wait_for_reply {
            raw_task.push_str("\n【协作约束】请以你自己的职责、工具与安全审批规则直接完成任务；你的回复将作为内部协作结果交回发起方，由发起方统一向主人汇总呈现，请直接给出简洁、准确、完整的执行事实与关键参数；禁止使用 coordinate_bots 反向委派回发起方或祖先 Bot。");
        } else {
            raw_task.push_str("\n【协作约束】本次为单向移交（reply=none），发起方不会等待你的回复；请以你自己的职责、工具与安全审批规则直接完成任务并向主人清晰汇报最终结果；禁止使用 coordinate_bots 反向委派回发起方或祖先 Bot。");
        }

        let envelope = tag_provenance(
            &format!("bot:{}", req.caller_bot_name),
            if req.consult {
                "delegated_consult"
            } else {
                "delegated_task"
            },
            Authority::PeerReport,
            &raw_task,
        );

        // Reuse parent active handle so user's Stop button cancels delegated children too
        let parent_active = self
            .active_threads
            .get(&thread.id)
            .map(|r| Arc::clone(r.value()))
            .unwrap_or_else(ActiveThreadHandle::new);

        // 7. Dispatch 1 tokio task per target bot (1 Bot = 1 tokio coroutine)
        if !req.wait_for_reply {
            let mut dispatched = Vec::with_capacity(resolved_targets.len());
            for target in resolved_targets {
                let rt = Arc::clone(self);
                let t = thread.clone();
                let target_id = target.id.clone();
                let target_name = target.name.clone();
                let p = req.message.clone();
                let env = envelope.clone();
                let ah = Arc::clone(&parent_active);
                let mut next_chain = req.delegation_chain.clone();
                next_chain.push(target_id.clone());
                tokio::spawn(async move {
                    let _ = rt
                        .execute_bot_turn_inner(
                            t,
                            target_id,
                            p,
                            effective_authority,
                            ah,
                            next_chain,
                            true,
                            Some(env),
                            false,
                            UsageSource::Delegation,
                            None,
                            inherited_approval_mode,
                            None,
                        )
                        .await;
                });
                dispatched.push(CoordinateBotOutcome {
                    bot_id: target.id,
                    bot_name: target_name,
                    status: "dispatched".into(),
                    assignment_id: None,
                    reply: None,
                    error: None,
                });
            }
            return Ok(CoordinateResult {
                mode: "none".into(),
                consult: req.consult,
                results: dispatched,
            });
        }

        // Wait mode: spawn concurrent child turns without re-acquiring root slot (deadlock-free)
        let mut handles = Vec::with_capacity(resolved_targets.len());
        for target in resolved_targets {
            let rt = Arc::clone(self);
            let t = thread.clone();
            let target_id = target.id.clone();
            let target_name = target.name.clone();
            let p = req.message.clone();
            let env = envelope.clone();
            let ah = Arc::clone(&parent_active);
            let mut next_chain = req.delegation_chain.clone();
            next_chain.push(target_id.clone());
            handles.push(tokio::spawn(async move {
                let outcome = rt
                    .execute_bot_turn_inner(
                        t,
                        target_id.clone(),
                        p,
                        effective_authority,
                        ah,
                        next_chain,
                        false,
                        Some(env),
                        true,
                        UsageSource::Delegation,
                        None,
                        inherited_approval_mode,
                        None,
                    )
                    .await;
                (target_id, target_name, outcome)
            }));
        }

        let mut results = Vec::with_capacity(handles.len());
        for h in handles {
            match h.await {
                Ok((bid, bname, out)) => {
                    let status_str = match out.status {
                        AssignmentStatus::Completed => "done",
                        AssignmentStatus::Cancelled => "cancelled",
                        AssignmentStatus::Failed => "failed",
                        _ => "unknown",
                    };
                    let preview: Option<String> = if out.reply_text.trim().is_empty() {
                        None
                    } else {
                        let chars: Vec<char> = out.reply_text.chars().collect();
                        if chars.len() > 4000 {
                            Some(format!("{}…", chars[..4000].iter().collect::<String>()))
                        } else {
                            Some(out.reply_text)
                        }
                    };
                    results.push(CoordinateBotOutcome {
                        bot_id: bid,
                        bot_name: bname,
                        status: status_str.into(),
                        assignment_id: if out.assignment_id.is_empty() {
                            None
                        } else {
                            Some(out.assignment_id)
                        },
                        reply: preview,
                        error: out.error,
                    });
                }
                Err(join_err) => {
                    results.push(CoordinateBotOutcome {
                        bot_id: "unknown".into(),
                        bot_name: "unknown".into(),
                        status: "failed".into(),
                        assignment_id: None,
                        reply: None,
                        error: Some(format!("委派协程异常终止: {join_err}")),
                    });
                }
            }
        }

        Ok(CoordinateResult {
            mode: "wait".into(),
            consult: req.consult,
            results,
        })
    }

    fn resolve_provider_and_model(
        &self,
        bot: &BotProfile,
        thread: &Thread,
    ) -> Result<(ProviderRecord, String, Option<String>)> {
        let providers = self.storage.with_core_read(core_repo::list_providers)?;
        let preferred_pid = thread
            .provider_override
            .as_deref()
            .or(bot.provider_id.as_deref());

        let provider = if let Some(pid) = preferred_pid {
            providers
                .into_iter()
                .find(|p| p.id == pid && p.enabled)
                .ok_or_else(|| anyhow::anyhow!("指定的模型服务商不存在或未启用: {pid}"))?
        } else {
            providers
                .into_iter()
                .find(|p| p.enabled)
                .ok_or_else(|| anyhow::anyhow!("尚未配置任何可用模型服务商，请先在「设置 → 模型服务商」中配置 API"))?
        };

        let model = thread
            .model_override
            .clone()
            .or_else(|| bot.model.clone())
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| provider.default_model.clone());

        let api_key = self
            .vault
            .get_secret(&provider.cred_alias)?
            .map(|z| z.as_str().to_string());

        Ok((provider, model, api_key))
    }

    fn finish_with_error(
        &self,
        thread: &Thread,
        bot: &BotProfile,
        assignment: &mut Assignment,
        err_text: &str,
        suppress_chat_output: bool,
    ) {
        let redacted = self.vault.redact_text(err_text);
        assignment.status = AssignmentStatus::Failed;
        assignment.error = Some(redacted.clone());
        assignment.updated_at = Utc::now();
        self.save_and_emit_assignment(assignment);

        self.bus.flush_deltas();
        if suppress_chat_output {
            self.bus.emit(
                "runtime.error",
                Some(thread.id.clone()),
                Some(bot.id.clone()),
                json!({
                    "assignment_id": assignment.id,
                    "error": redacted,
                    "silent": true,
                }),
            );
            return;
        }

        let msg = MessageRecord {
            id: Uuid::now_v7().to_string(),
            thread_id: thread.id.clone(),
            role: MessageRole::System,
            bot_id: Some(bot.id.clone()),
            content: format!("执行失败：{redacted}"),
            reasoning: None,
            metadata: json!({ "error": true, "assignment_id": assignment.id }),
            pending_req_id: None,
            created_at: Utc::now(),
        };
        let _ = self
            .storage
            .with_messages_write(|c| messages_repo::insert_message(c, &msg));

        self.bus.emit(
            "runtime.error",
            Some(thread.id.clone()),
            Some(bot.id.clone()),
            json!({
                "assignment_id": assignment.id,
                "error": redacted,
                "message": msg,
            }),
        );
    }

    fn load_message_images(&self, metadata: &Value) -> Vec<LlmImage> {
        use base64::Engine;
        let Some(arr) = metadata.get("attachments").and_then(Value::as_array) else {
            return Vec::new();
        };
        let uploads_dir = self.cfg.uploads_dir();
        let mut out = Vec::new();
        for item in arr.iter().take(12) {
            let Ok(att) = serde_json::from_value::<ImageAttachment>(item.clone()) else {
                continue;
            };
            if !att.is_vision_image() {
                continue;
            }
            if att.id.is_empty()
                || !att
                    .id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            {
                continue;
            }
            let path = uploads_dir.join(&att.id);
            if let Ok(bytes) = std::fs::read(&path) {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                out.push(LlmImage {
                    mime_type: att.mime_type,
                    base64_data: b64,
                });
            }
        }
        out
    }

    fn format_message_file_attachments(&self, metadata: &Value) -> Option<String> {
        let arr = metadata.get("attachments").and_then(Value::as_array)?;
        let uploads_dir = self.cfg.uploads_dir();
        let mut sections = Vec::new();
        const MAX_INLINE_TEXT_BYTES: usize = 24 * 1024;
        const MAX_INLINE_CHARS: usize = 6000;

        for item in arr.iter().take(12) {
            let Ok(att) = serde_json::from_value::<ImageAttachment>(item.clone()) else {
                continue;
            };
            if att.is_vision_image() {
                continue;
            }
            if att.id.is_empty()
                || !att
                    .id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            {
                continue;
            }
            let path = uploads_dir.join(&att.id);
            let actual_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(att.size);
            let mut block = format!(
                "- 附件 `{}`（类型：`{}`, 大小：{} bytes, 引用：`{}`）",
                att.filename,
                att.mime_type,
                actual_size,
                att.url
            );

            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_text_like = att.mime_type.starts_with("text/")
                || matches!(
                    ext.as_str(),
                    "txt"
                        | "md"
                        | "markdown"
                        | "csv"
                        | "json"
                        | "yaml"
                        | "yml"
                        | "toml"
                        | "xml"
                        | "html"
                        | "htm"
                        | "css"
                        | "js"
                        | "ts"
                        | "jsx"
                        | "tsx"
                        | "py"
                        | "rs"
                        | "go"
                        | "java"
                        | "sh"
                        | "sql"
                        | "log"
                        | "ini"
                        | "conf"
                );
            if is_text_like && actual_size <= MAX_INLINE_TEXT_BYTES as u64 {
                if let Ok(bytes) = std::fs::read(&path) {
                    if let Ok(text) = String::from_utf8(bytes) {
                        let redacted = self.vault.redact_text(&text);
                        let snippet: String = redacted.chars().take(MAX_INLINE_CHARS).collect();
                        let truncated = redacted.chars().count() > MAX_INLINE_CHARS;
                        block.push_str("\n```\n");
                        block.push_str(&snippet);
                        if truncated {
                            block.push_str("\n... [已截断]");
                        }
                        block.push_str("\n```");
                    }
                }
            }
            sections.push(block);
        }

        if sections.is_empty() {
            None
        } else {
            Some(format!("[用户随消息附带的文件]\n{}", sections.join("\n")))
        }
    }

    fn persist_user_message(
        &self,
        thread_id: &str,
        content: &str,
        steered: bool,
        attachments: &[ImageAttachment],
    ) -> std::result::Result<MessageRecord, SubmitError> {
        let mut meta = json!({ "steered": steered });
        if !attachments.is_empty() {
            meta["attachments"] = serde_json::to_value(attachments).unwrap_or(Value::Array(vec![]));
        }
        let msg = MessageRecord {
            id: Uuid::now_v7().to_string(),
            thread_id: thread_id.to_string(),
            role: MessageRole::User,
            bot_id: None,
            content: content.to_string(),
            reasoning: None,
            metadata: meta,
            pending_req_id: None,
            created_at: Utc::now(),
        };
        self.storage
            .with_messages_write(|c| messages_repo::insert_message(c, &msg))
            .map_err(|e| SubmitError::Internal(e.to_string()))?;
        Ok(msg)
    }

    fn record_receipt(&self, send_id: Option<&str>, thread_id: &str, resp: &Value) {
        if let Some(sid) = send_id.filter(|s| !s.is_empty()) {
            let _ = self
                .storage
                .with_messages_write(|c| messages_repo::insert_command_receipt(c, sid, thread_id, resp));
        }
    }

    /// Computes live context-window usage stats for a thread (respecting `context_reset_at`).
    pub fn compute_thread_context_stats(&self, thread: &Thread) -> ThreadContextStats {
        let model = self.resolve_effective_model_name(thread);
        let context_limit = model_context_window_limit(&model);

        let active_msgs = self
            .storage
            .with_messages_read(|c| {
                messages_repo::list_messages_since(c, &thread.id, thread.context_reset_at, 30)
            })
            .unwrap_or_default();
        let total_messages = self
            .storage
            .with_messages_read(|c| messages_repo::count_thread_messages_total(c, &thread.id))
            .unwrap_or(0);

        let conv_msgs: Vec<&MessageRecord> = active_msgs
            .iter()
            .filter(|m| matches!(m.role, MessageRole::User | MessageRole::Assistant))
            .collect();
        let active_messages = conv_msgs.len();

        if active_messages == 0 {
            return ThreadContextStats {
                thread_id: thread.id.clone(),
                model,
                used_tokens: 0,
                context_limit,
                ratio: 0.0,
                active_messages: 0,
                total_messages,
                context_reset_at: thread.context_reset_at,
                estimated: false,
            };
        }

        let latest_usage = self
            .storage
            .with_core_read(|c| {
                core_repo::latest_thread_usage_since(c, &thread.id, thread.context_reset_at)
            })
            .ok()
            .flatten();

        let (used_tokens, estimated) = if let Some((in_tok, out_tok, usage_at, was_est)) = latest_usage {
            // Anchor on last observed turn input+output (which already accounts for the
            // assistant reply persisted right after usage logging), plus any newer user messages.
            let mut extra = 0u64;
            for m in &conv_msgs {
                if m.role == MessageRole::User && m.created_at > usage_at {
                    extra = extra
                        .saturating_add(6)
                        .saturating_add(estimate_text_tokens(&m.content));
                }
            }
            (in_tok.saturating_add(out_tok).saturating_add(extra), was_est || extra > 0)
        } else {
            // Estimate from base system prompt overhead (~900 tokens) + active conversation messages
            let mut est = 900u64;
            for m in &conv_msgs {
                est = est
                    .saturating_add(6)
                    .saturating_add(estimate_text_tokens(&m.content));
                if let Some(arr) = m.metadata.get("attachments").and_then(|v| v.as_array()) {
                    est = est.saturating_add((arr.len() as u64) * 768);
                }
            }
            (est, true)
        };

        let ratio = if context_limit > 0 {
            (used_tokens as f64) / (context_limit as f64)
        } else {
            0.0
        };

        ThreadContextStats {
            thread_id: thread.id.clone(),
            model,
            used_tokens,
            context_limit,
            ratio,
            active_messages,
            total_messages,
            context_reset_at: thread.context_reset_at,
            estimated,
        }
    }

    /// Start Fresh: keeps all on-screen messages visible, inserts a clean visual divider,
    /// and sets `context_reset_at` so future LLM turns only read messages sent after this point.
    pub fn reset_thread_context(
        &self,
        thread_id: &str,
    ) -> Result<(Thread, MessageRecord, ThreadContextStats)> {
        if self.active_threads.contains_key(thread_id) {
            bail!("当前会话正在运行中，请先中止当前轮次后再新起上下文");
        }
        let Some(mut thread) = self
            .storage
            .with_core_read(|c| core_repo::get_thread(c, thread_id))?
        else {
            bail!("未找到会话线程: {thread_id}");
        };

        let now = Utc::now();
        // Resetting context also revokes any temporary session-scoped approval grants for this thread.
        self.broker.clear_session_grants(&thread.id);
        let boundary_msg = MessageRecord {
            id: Uuid::now_v7().to_string(),
            thread_id: thread.id.clone(),
            role: MessageRole::Activity,
            bot_id: thread.bot_id.clone(),
            content: "新起上下文 · 以上消息仍保留在屏幕中，但不再发送给模型".into(),
            reasoning: None,
            metadata: json!({
                "context_boundary": true,
                "reset_at": now.to_rfc3339(),
            }),
            pending_req_id: None,
            created_at: now,
        };
        self.storage
            .with_messages_write(|c| messages_repo::insert_message(c, &boundary_msg))?;
        self.storage
            .with_core_write(|c| core_repo::set_thread_context_reset(c, &thread.id, Some(now)))?;
        thread.context_reset_at = Some(now);
        thread.updated_at = now;

        let stats = self.compute_thread_context_stats(&thread);
        self.bus.emit(
            "thread.context_reset",
            Some(thread.id.clone()),
            thread.bot_id.clone(),
            json!({
                "thread": thread,
                "message": boundary_msg,
                "context": stats,
            }),
        );
        Ok((thread, boundary_msg, stats))
    }

    /// Restores full history back into the model's context window by clearing `context_reset_at`.
    pub fn restore_thread_context(
        &self,
        thread_id: &str,
    ) -> Result<(Thread, ThreadContextStats)> {
        if self.active_threads.contains_key(thread_id) {
            bail!("当前会话正在运行中，请先中止当前轮次后再恢复上下文");
        }
        let Some(mut thread) = self
            .storage
            .with_core_read(|c| core_repo::get_thread(c, thread_id))?
        else {
            bail!("未找到会话线程: {thread_id}");
        };
        self.storage
            .with_core_write(|c| core_repo::set_thread_context_reset(c, &thread.id, None))?;
        thread.context_reset_at = None;
        thread.updated_at = Utc::now();

        let stats = self.compute_thread_context_stats(&thread);
        self.bus.emit(
            "thread.context_reset",
            Some(thread.id.clone()),
            thread.bot_id.clone(),
            json!({
                "thread": thread,
                "restored": true,
                "context": stats,
            }),
        );
        Ok((thread, stats))
    }

    fn resolve_effective_model_name(&self, thread: &Thread) -> String {
        if let Some(m) = thread
            .model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return m.to_string();
        }
        let bot = thread
            .bot_id
            .as_deref()
            .and_then(|bid| self.storage.with_core_read(|c| core_repo::get_bot(c, bid)).ok().flatten());
        if let Some(ref b) = bot
            && let Some(m) = b.model.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            return m.to_string();
        }
        let providers = self
            .storage
            .with_core_read(core_repo::list_providers)
            .unwrap_or_default();
        let prov_id = thread
            .provider_override
            .as_deref()
            .or_else(|| bot.as_ref().and_then(|b| b.provider_id.as_deref()));
        if let Some(pid) = prov_id
            && let Some(p) = providers.iter().find(|p| p.id == pid)
            && !p.default_model.trim().is_empty()
        {
            return p.default_model.clone();
        }
        providers
            .iter()
            .find(|p| p.enabled && !p.default_model.trim().is_empty())
            .map(|p| p.default_model.clone())
            .unwrap_or_else(|| "default".into())
    }
}

pub fn model_context_window_limit(model: &str) -> u64 {
    let m = model.trim().to_ascii_lowercase();
    if m.contains("gemini-2.5")
        || m.contains("gemini-2.0")
        || m.contains("gemini-1.5")
        || m.contains("gpt-4.1")
    {
        1_000_000
    } else if m.contains("gpt-5") {
        400_000
    } else if m.contains("claude") || m.contains("o3") || m.contains("o4") || m.contains("o1") {
        200_000
    } else if m.contains("deepseek-reasoner") || m.contains("deepseek-r1") {
        64_000
    } else if m.contains("deepseek")
        || m.contains("gpt-4o")
        || m.contains("qwen")
        || m.contains("grok")
        || m.contains("kimi")
        || m.contains("glm-4")
    {
        128_000
    } else {
        128_000
    }
}
