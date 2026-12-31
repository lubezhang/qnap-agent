//! Approval & Question Broker:
//! - Single-consumption oneshot channels (`DashMap<req_id, PendingSlot>`) preventing double-click races
//! - Default 15-minute timeout with automatic deny / cancel
//! - Thread-level cascading cancellation when a Turn is interrupted
//! - Startup recovery for unfinished `needs_input` cards

use crate::contracts::{MessageRecord, MessageRole, PendingRequest, RequestKind, RequestResponseInput};
use crate::orchestrator::bus::EventBus;
use crate::storage::{Storage, core_repo, messages_repo};
use anyhow::{Result, bail};
use chrono::{Duration, Utc};
use dashmap::{DashMap, DashSet};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use uuid::Uuid;

pub const DEFAULT_APPROVAL_TIMEOUT_SECS: u64 = 15 * 60;

#[derive(Debug, Clone)]
pub struct RequestOutcome {
    pub approved: bool,
    pub decision: String,
    pub selected: Vec<String>,
    pub free_text: Option<String>,
    pub timed_out: bool,
}

struct PendingSlot {
    request: PendingRequest,
    responder: Mutex<Option<oneshot::Sender<RequestOutcome>>>,
}

pub struct ApprovalBroker {
    pending: DashMap<String, Arc<PendingSlot>>,
    /// Session-scoped approval grants keyed by `(thread_id, bot_id, tool_name)`.
    /// Never populated for `PhysicalDelete` tools; cleared on context reset / thread delete / restart.
    session_grants: DashSet<(String, String, String)>,
    storage: Arc<Storage>,
    bus: Arc<EventBus>,
    timeout: std::time::Duration,
}

impl ApprovalBroker {
    pub fn new(storage: Arc<Storage>, bus: Arc<EventBus>) -> Arc<Self> {
        Self::with_timeout(
            storage,
            bus,
            std::time::Duration::from_secs(DEFAULT_APPROVAL_TIMEOUT_SECS),
        )
    }

    pub fn with_timeout(
        storage: Arc<Storage>,
        bus: Arc<EventBus>,
        timeout: std::time::Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            pending: DashMap::new(),
            session_grants: DashSet::new(),
            storage,
            bus,
            timeout,
        })
    }

    pub fn has_session_grant(&self, thread_id: &str, bot_id: &str, tool_name: &str) -> bool {
        self.session_grants.contains(&(
            thread_id.to_string(),
            bot_id.to_string(),
            tool_name.to_string(),
        ))
    }

    pub fn grant_session(&self, thread_id: &str, bot_id: &str, tool_name: &str) {
        self.session_grants.insert((
            thread_id.to_string(),
            bot_id.to_string(),
            tool_name.to_string(),
        ));
    }

    pub fn clear_session_grants(&self, thread_id: &str) {
        self.session_grants.retain(|k| k.0 != thread_id);
    }

    pub fn list_pending(&self) -> Vec<PendingRequest> {
        self.pending
            .iter()
            .map(|e| e.value().request.clone())
            .collect()
    }

    /// Registers a persisted pending request without waiting (used during startup reconciliation).
    pub fn restore_pending(&self, req: PendingRequest) {
        let (tx, _rx) = oneshot::channel();
        self.pending.insert(
            req.req_id.clone(),
            Arc::new(PendingSlot {
                request: req,
                responder: Mutex::new(Some(tx)),
            }),
        );
    }

    /// Opens an approval or question card, persists it to `messages.db`, broadcasts `request.opened`,
    /// and awaits user decision or timeout (15m auto-deny).
    pub async fn request_and_wait(&self, mut req: PendingRequest) -> Result<RequestOutcome> {
        let now = Utc::now();
        req.created_at = now;
        req.expires_at = now + Duration::seconds(self.timeout.as_secs() as i64);

        let (tx, rx) = oneshot::channel();
        let req_id = req.req_id.clone();
        self.pending.insert(
            req_id.clone(),
            Arc::new(PendingSlot {
                request: req.clone(),
                responder: Mutex::new(Some(tx)),
            }),
        );

        let msg_role = match req.kind {
            RequestKind::Approval => MessageRole::Approval,
            RequestKind::Question => MessageRole::Question,
        };
        let card_msg = MessageRecord {
            id: Uuid::now_v7().to_string(),
            thread_id: req.thread_id.clone(),
            role: msg_role,
            bot_id: Some(req.bot_id.clone()),
            content: req.title.clone(),
            reasoning: None,
            metadata: serde_json::to_value(&req).unwrap_or_else(|_| json!({})),
            pending_req_id: Some(req_id.clone()),
            created_at: now,
        };
        let _ = self
            .storage
            .with_messages_write(|c| messages_repo::insert_message(c, &card_msg));

        self.bus.emit(
            "request.opened",
            Some(req.thread_id.clone()),
            Some(req.bot_id.clone()),
            serde_json::to_value(&req).unwrap_or_else(|_| json!({})),
        );

        let outcome = match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => RequestOutcome {
                approved: false,
                decision: "cancelled".to_string(),
                selected: Vec::new(),
                free_text: None,
                timed_out: false,
            },
            Err(_) => {
                // Timeout -> auto-deny and remove slot atomically
                self.pending.remove(&req_id);
                let out = RequestOutcome {
                    approved: false,
                    decision: "timeout_denied".to_string(),
                    selected: Vec::new(),
                    free_text: None,
                    timed_out: true,
                };
                self.finalize_resolution(&req, &out);
                out
            }
        };

        Ok(outcome)
    }

    /// Consumes a pending request exactly once. Concurrent double-clicks return an error.
    pub fn respond(&self, req_id: &str, input: RequestResponseInput) -> Result<RequestOutcome> {
        let Some((_, slot)) = self.pending.remove(req_id) else {
            bail!("该审批或提问卡片已处理或已超时失效");
        };

        let sender = slot
            .responder
            .lock()
            .expect("broker lock poisoned")
            .take();
        let Some(tx) = sender else {
            bail!("该审批或提问卡片已被并发消费");
        };

        let dec = input.decision.trim().to_ascii_lowercase();
        let allow_session_offered = slot
            .request
            .options
            .iter()
            .any(|o| o.id == "allow_session");
        let granted_session = slot.request.kind == RequestKind::Approval
            && dec == "allow_session"
            && allow_session_offered;
        let approved = match slot.request.kind {
            RequestKind::Approval => {
                dec == "allow" || dec == "approve" || dec == "allow_session"
            }
            RequestKind::Question => {
                dec == "answer"
                    || dec == "submit"
                    || !input.selected.is_empty()
                    || input.free_text.is_some()
            }
        };

        if granted_session
            && let Some(ref tool_name) = slot.request.tool_name
        {
            self.grant_session(&slot.request.thread_id, &slot.request.bot_id, tool_name);
            let _ = self.storage.with_core_write(|c| {
                core_repo::append_audit(
                    c,
                    &slot.request.bot_id,
                    "approval.session_grant",
                    &slot.request.thread_id,
                    "ok",
                    &format!("tool={tool_name}"),
                )?;
                Ok(())
            });
        }

        let normalized_decision = if dec == "allow_session" && !granted_session {
            // Never record `allow_session` when the request did not permit session-level grants (e.g. PhysicalDelete).
            "allow".into()
        } else if dec.is_empty() {
            if approved { "allow".into() } else { "deny".into() }
        } else {
            dec
        };

        let outcome = RequestOutcome {
            approved,
            decision: normalized_decision,
            selected: input.selected,
            free_text: input.free_text,
            timed_out: false,
        };

        self.finalize_resolution(&slot.request, &outcome);
        let _ = tx.send(outcome.clone());
        Ok(outcome)
    }

    /// Cascading cancel for all pending requests belonging to a thread when interrupted.
    pub fn cancel_thread(&self, thread_id: &str) {
        let matching_ids: Vec<String> = self
            .pending
            .iter()
            .filter(|e| e.value().request.thread_id == thread_id)
            .map(|e| e.key().clone())
            .collect();

        for id in matching_ids {
            if let Some((_, slot)) = self.pending.remove(&id) {
                let outcome = RequestOutcome {
                    approved: false,
                    decision: "cancelled".to_string(),
                    selected: Vec::new(),
                    free_text: None,
                    timed_out: false,
                };
                self.finalize_resolution(&slot.request, &outcome);
                if let Some(tx) = slot.responder.lock().expect("broker lock poisoned").take() {
                    let _ = tx.send(outcome);
                }
            }
        }
    }

    fn finalize_resolution(&self, req: &PendingRequest, outcome: &RequestOutcome) {
        let meta = json!({
            "req_id": req.req_id,
            "approved": outcome.approved,
            "decision": outcome.decision,
            "selected": outcome.selected,
            "free_text": outcome.free_text,
            "timed_out": outcome.timed_out,
            "resolved_at": Utc::now().to_rfc3339(),
        });
        let _ = self
            .storage
            .with_messages_write(|c| messages_repo::clear_pending_req(c, &req.req_id, &meta));

        self.bus.emit(
            "request.resolved",
            Some(req.thread_id.clone()),
            Some(req.bot_id.clone()),
            meta,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::security::VaultSandbox;
    use crate::config::AppConfig;

    #[tokio::test]
    async fn broker_single_consumption_and_timeout_auto_deny() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();
        let storage = Storage::open(&cfg).unwrap();
        let vault = Arc::new(VaultSandbox::open(&cfg).unwrap());
        let bus = EventBus::new(&cfg, vault);

        // 1. Concurrent double-click only consumes once
        let broker = ApprovalBroker::with_timeout(
            Arc::clone(&storage),
            Arc::clone(&bus),
            std::time::Duration::from_secs(5),
        );
        let req = PendingRequest {
            req_id: "req-1".into(),
            thread_id: "thread-main-xiaozhi".into(),
            bot_id: "xiaozhi_fs".into(),
            assignment_id: "a1".into(),
            kind: RequestKind::Approval,
            title: "删除文件".into(),
            detail: "确认删除 /share/docs/old.txt".into(),
            tool_name: Some("fs_delete".into()),
            tool_args: None,
            options: Vec::new(),
            multi_select: false,
            created_at: Utc::now(),
            expires_at: Utc::now(),
        };

        let b_wait = Arc::clone(&broker);
        let handle = tokio::spawn(async move { b_wait.request_and_wait(req).await.unwrap() });
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;

        let b1 = Arc::clone(&broker);
        let b2 = Arc::clone(&broker);
        let (r1, r2) = tokio::join!(
            tokio::spawn(async move {
                b1.respond(
                    "req-1",
                    RequestResponseInput {
                        decision: "allow".into(),
                        selected: vec![],
                        free_text: None,
                    },
                )
            }),
            tokio::spawn(async move {
                b2.respond(
                    "req-1",
                    RequestResponseInput {
                        decision: "deny".into(),
                        selected: vec![],
                        free_text: None,
                    },
                )
            }),
        );
        let ok_count = [r1.unwrap().is_ok(), r2.unwrap().is_ok()]
            .into_iter()
            .filter(|x| *x)
            .count();
        assert_eq!(ok_count, 1);
        let _ = handle.await.unwrap();

        // 2. Timeout automatically denies
        let fast_broker = ApprovalBroker::with_timeout(
            storage,
            bus,
            std::time::Duration::from_millis(60),
        );
        let req2 = PendingRequest {
            req_id: "req-timeout".into(),
            thread_id: "thread-main-xiaozhi".into(),
            bot_id: "xiaozhi_fs".into(),
            assignment_id: "a2".into(),
            kind: RequestKind::Approval,
            title: "删除超时测试".into(),
            detail: "".into(),
            tool_name: Some("fs_delete".into()),
            tool_args: None,
            options: Vec::new(),
            multi_select: false,
            created_at: Utc::now(),
            expires_at: Utc::now(),
        };
        let out = fast_broker.request_and_wait(req2).await.unwrap();
        assert!(!out.approved);
        assert!(out.timed_out);
        assert_eq!(out.decision, "timeout_denied");
    }
}
