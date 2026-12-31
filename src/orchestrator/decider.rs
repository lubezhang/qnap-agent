//! Auto Room Router (FR-03.3):
//! - Lightweight fast LLM classifier with a strict 1500 ms wall-clock timeout
//! - Selects the best-matching room member when `room.routing_mode == Auto` and the user
//!   did not explicitly `@mention` anyone
//! - Fail-open guarantee: timeouts, missing provider/API key, low memory, budget block,
//!   malformed JSON, unknown bot_id, or confidence < 0.60 seamlessly fall back to `lead_bot_id`

use crate::adapters::llm::{
    LlmGateway, LlmMessage, LlmRequest, LlmRole, LlmStreamDelta, LlmUsage,
    estimate_llm_usage_with_input, estimate_request_input_tokens,
};
use crate::adapters::security::SandboxVault;
use crate::contracts::{BotProfile, ProviderRecord, Room, UsageSource};
use crate::orchestrator::pressure::PressureMonitor;
use crate::orchestrator::usage::{BudgetDecision, RecordUsageInput, UsageTracker};
use crate::storage::{Storage, core_repo, messages_repo};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub const AUTO_ROUTER_TIMEOUT_MS: u64 = 1500;
pub const AUTO_ROUTER_MIN_CONFIDENCE: f32 = 0.60;

const GENERIC_TOOLS: &[&str] = &[
    "memory_update",
    "session_search",
    "ask_user",
    "list_bots",
    "coordinate_bots",
    "manage_routines",
    "create_bot",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoRouteDecision {
    pub bot_id: String,
    pub confidence: f32,
    pub reason: String,
    pub used_auto: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl AutoRouteDecision {
    pub fn to_metadata_value(&self) -> Value {
        json!({
            "mode": "auto",
            "used_auto": self.used_auto,
            "bot_id": self.bot_id,
            "confidence": (self.confidence * 100.0).round() / 100.0,
            "reason": self.reason,
            "fallback_reason": self.fallback_reason,
            "latency_ms": self.latency_ms,
            "model": self.model,
        })
    }
}

#[derive(Debug, Deserialize)]
struct DeciderRawPayload {
    bot_id: String,
    confidence: f32,
    #[serde(default)]
    reason: String,
}

fn fallback_lead_id(room: &Room, members: &[BotProfile]) -> String {
    if members.iter().any(|b| b.id == room.lead_bot_id) {
        room.lead_bot_id.clone()
    } else if let Some(first) = members.first() {
        first.id.clone()
    } else {
        room.lead_bot_id.clone()
    }
}

fn make_fallback(
    lead_id: String,
    fallback_reason: impl Into<String>,
    started: Instant,
    model: Option<String>,
) -> AutoRouteDecision {
    let r = fallback_reason.into();
    AutoRouteDecision {
        bot_id: lead_id,
        confidence: 0.0,
        reason: r.clone(),
        used_auto: false,
        fallback_reason: Some(r),
        latency_ms: started.elapsed().as_millis() as u64,
        model,
    }
}

fn resolve_router_provider(
    storage: &Storage,
    vault: &dyn SandboxVault,
    room: &Room,
    members: &[BotProfile],
) -> Option<(ProviderRecord, String, Option<String>)> {
    let providers = storage.with_core_read(core_repo::list_providers).ok()?;
    let lead_bot = members.iter().find(|b| b.id == room.lead_bot_id);

    let preferred_pid = room
        .router_provider_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            lead_bot
                .and_then(|b| b.provider_id.as_deref())
                .filter(|s| !s.trim().is_empty())
        });

    let provider = if let Some(pid) = preferred_pid {
        providers
            .iter()
            .find(|p| p.id == pid && p.enabled)
            .cloned()
            .or_else(|| providers.iter().find(|p| p.enabled).cloned())
    } else {
        providers.iter().find(|p| p.enabled).cloned()
    }?;

    let model = room
        .router_model
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .or_else(|| {
            // Only inherit lead bot's model when using lead bot's provider (or default)
            if room.router_provider_id.is_none() {
                lead_bot
                    .and_then(|b| b.model.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .map(String::from)
            } else {
                None
            }
        })
        .unwrap_or_else(|| provider.default_model.clone());

    let api_key = vault
        .get_secret(&provider.cred_alias)
        .ok()
        .flatten()
        .map(|z| z.as_str().to_string());

    // Local Ollama / loopback endpoints can operate without an API key; cloud providers require one.
    if api_key.is_none()
        && !provider.base_url.contains("127.0.0.1")
        && !provider.base_url.contains("localhost")
        && !provider.has_api_key
    {
        return None;
    }

    Some((provider, model, api_key))
}

fn build_member_catalog(members: &[BotProfile], lead_id: &str) -> String {
    let mut out = String::new();
    for b in members {
        let specialist_tools: Vec<&str> = b
            .allowed_tools
            .iter()
            .map(String::as_str)
            .filter(|t| !GENERIC_TOOLS.contains(t))
            .take(8)
            .collect();
        let lead_tag = if b.id == lead_id { " [主管/默认兜底]" } else { "" };
        let summary: String = b.role_summary.trim().chars().take(120).collect();
        out.push_str(&format!("- id=`{}` | 名称={}{} | 职责={}", b.id, b.name, lead_tag, summary));
        if !specialist_tools.is_empty() {
            out.push_str(&format!(" | 专职工具=[{}]", specialist_tools.join(", ")));
        }
        out.push('\n');
    }
    out
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        return Some(trimmed);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end > start {
        Some(&trimmed[start..=end])
    } else {
        None
    }
}

/// Decides which room member should handle an unmentioned room message under `RoutingMode::Auto`.
/// Guaranteed to complete within `AUTO_ROUTER_TIMEOUT_MS` (+ minor overhead) and always fail-open
/// back to `room.lead_bot_id`.
#[allow(clippy::too_many_arguments)]
pub async fn decide_room_bot(
    storage: &Arc<Storage>,
    vault: &Arc<dyn SandboxVault>,
    llm: &Arc<dyn LlmGateway>,
    pressure: &Arc<PressureMonitor>,
    usage: &Arc<UsageTracker>,
    room: &Room,
    members: &[BotProfile],
    thread_id: &str,
    user_text: &str,
) -> AutoRouteDecision {
    decide_room_bot_with_timeout(
        storage,
        vault,
        llm,
        pressure,
        usage,
        room,
        members,
        thread_id,
        user_text,
        Duration::from_millis(AUTO_ROUTER_TIMEOUT_MS),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn decide_room_bot_with_timeout(
    storage: &Arc<Storage>,
    vault: &Arc<dyn SandboxVault>,
    llm: &Arc<dyn LlmGateway>,
    pressure: &Arc<PressureMonitor>,
    usage: &Arc<UsageTracker>,
    room: &Room,
    members: &[BotProfile],
    thread_id: &str,
    user_text: &str,
    timeout: Duration,
) -> AutoRouteDecision {
    let started = Instant::now();
    let lead_id = fallback_lead_id(room, members);

    if members.len() <= 1 {
        return AutoRouteDecision {
            bot_id: lead_id,
            confidence: 1.0,
            reason: "群内仅 1 名成员，直接分派".into(),
            used_auto: false,
            fallback_reason: Some("single_member".into()),
            latency_ms: started.elapsed().as_millis() as u64,
            model: None,
        };
    }

    if pressure.is_low_memory() {
        return make_fallback(lead_id, "系统处于低压保护，直接回退主管", started, None);
    }

    if let BudgetDecision::Block { reason, .. } =
        usage.check_budget_before_call(UsageSource::AutoRouter, &lead_id, 400)
    {
        return make_fallback(lead_id, format!("预算受限跳过智能路由：{reason}"), started, None);
    }

    let Some((provider, model, api_key)) = resolve_router_provider(storage, vault.as_ref(), room, members) else {
        return make_fallback(lead_id, "未配置可用路由模型，回退主管", started, None);
    };

    // Grab up to 3 recent visible turns for lightweight context disambiguation
    let recent_context = storage
        .with_messages_read(|c| messages_repo::list_messages(c, thread_id, 4))
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter(|m| !m.content.trim().is_empty())
        .take(3)
        .map(|m| {
            let speaker = m
                .bot_id
                .as_deref()
                .and_then(|bid| members.iter().find(|b| b.id == bid).map(|b| b.name.as_str()))
                .unwrap_or("主人");
            let snippet: String = m.content.replace('\n', " ").chars().take(120).collect();
            format!("- {speaker}: {snippet}")
        })
        .collect::<Vec<_>>()
        .join("\n");

    let member_catalog = build_member_catalog(members, &lead_id);
    let safe_user_text: String = vault.redact_text(user_text).chars().take(600).collect();

    let system_prompt = format!(
        "你是群聊智能路由器。根据成员职责与专职工具，为用户消息选择最匹配的一位成员。\n\
        必须严格只输出单个 JSON 对象（不要输出任何 Markdown 代码块或多余文字）：\n\
        {{\"bot_id\":\"成员id\",\"confidence\":0.0到1.0的小数,\"reason\":\"20字内中文理由\"}}\n\
        规则：\n\
        1. bot_id 必须严格来自候选成员列表；\n\
        2. 若消息涉及特定专员（如 NAS 硬件/SMART、文件整理、PT/下载/影音库等），优先选该专员并给高置信度；\n\
        3. 若消息是泛化闲聊、跨多领域复合协调或意图不明确，选择主管 `{lead_id}`。\n\n\
        候选成员列表：\n{member_catalog}"
    );

    let mut user_payload = String::new();
    if !recent_context.is_empty() {
        user_payload.push_str("最近群聊上下文：\n");
        user_payload.push_str(&recent_context);
        user_payload.push_str("\n\n");
    }
    user_payload.push_str("本轮用户消息：\n");
    user_payload.push_str(&safe_user_text);

    let llm_req = LlmRequest {
        provider: provider.clone(),
        api_key,
        model: model.clone(),
        system_stable: system_prompt,
        system_volatile: String::new(),
        messages: vec![LlmMessage {
            role: LlmRole::User,
            content: user_payload,
            images: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            thinking_blocks: Vec::new(),
            name: None,
        }],
        tools: Vec::new(),
        max_tokens: 120,
        thinking_level: None,
    };
    let est_input = estimate_request_input_tokens(&llm_req);

    let (tx, mut rx) = mpsc::channel::<LlmStreamDelta>(32);
    let llm_clone = Arc::clone(llm);
    let stream_handle = tokio::spawn(async move { llm_clone.stream_chat(llm_req, tx).await });

    let collect_fut = async {
        let mut text = String::new();
        let mut reported_usage: Option<LlmUsage> = None;
        while let Some(ev) = rx.recv().await {
            match ev {
                LlmStreamDelta::Text(t) => text.push_str(&t),
                LlmStreamDelta::Usage(u) => reported_usage = Some(u),
                LlmStreamDelta::Done { .. } => break,
                _ => {}
            }
        }
        let res = stream_handle.await;
        (text, reported_usage, res)
    };

    let (raw_text, reported_usage, stream_res) = match tokio::time::timeout(timeout, collect_fut).await {
        Ok(v) => v,
        Err(_) => {
            return make_fallback(
                lead_id,
                format!("路由超过 {}ms 超时，已回退主管", timeout.as_millis()),
                started,
                Some(model),
            );
        }
    };

    let final_usage = match reported_usage {
        Some(u) => u,
        None => estimate_llm_usage_with_input(est_input, &raw_text, "", &[]),
    };
    let _ = usage.record_usage(RecordUsageInput {
        source: UsageSource::AutoRouter,
        bot_id: lead_id.clone(),
        thread_id: Some(thread_id.to_string()),
        assignment_id: None,
        routine_id: None,
        provider: provider.clone(),
        model: model.clone(),
        usage: final_usage,
    });

    if let Err(e) = stream_res {
        return make_fallback(lead_id, format!("路由任务异常：{e}"), started, Some(model));
    }
    if let Ok(Err(e)) = stream_res {
        return make_fallback(lead_id, format!("路由模型调用失败：{e}"), started, Some(model));
    }

    let Some(json_slice) = extract_json_object(&raw_text) else {
        return make_fallback(lead_id, "路由返回非 JSON 格式，回退主管", started, Some(model));
    };

    let parsed: DeciderRawPayload = match serde_json::from_str(json_slice) {
        Ok(p) => p,
        Err(_) => {
            return make_fallback(lead_id, "路由 JSON 解析失败，回退主管", started, Some(model));
        }
    };

    let chosen_id = parsed.bot_id.trim();
    if !members.iter().any(|b| b.id == chosen_id) {
        return make_fallback(
            lead_id,
            format!("路由返回未知成员 `{chosen_id}`，回退主管"),
            started,
            Some(model),
        );
    }

    let confidence = if parsed.confidence.is_finite() {
        parsed.confidence.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let clean_reason: String = parsed.reason.trim().chars().take(60).collect();

    if confidence < AUTO_ROUTER_MIN_CONFIDENCE {
        return AutoRouteDecision {
            bot_id: lead_id,
            confidence,
            reason: if clean_reason.is_empty() {
                "置信度偏低，回退主管处理".into()
            } else {
                clean_reason
            },
            used_auto: false,
            fallback_reason: Some(format!(
                "置信度 {:.0}% 低于阈值 {:.0}%，回退主管",
                confidence * 100.0,
                AUTO_ROUTER_MIN_CONFIDENCE * 100.0
            )),
            latency_ms: started.elapsed().as_millis() as u64,
            model: Some(model),
        };
    }

    AutoRouteDecision {
        bot_id: chosen_id.to_string(),
        confidence,
        reason: if clean_reason.is_empty() {
            "根据专长自动匹配".into()
        } else {
            clean_reason
        },
        used_auto: true,
        fallback_reason: None,
        latency_ms: started.elapsed().as_millis() as u64,
        model: Some(model),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::llm::ProbeResult;
    use crate::adapters::security::VaultSandbox;
    use crate::config::AppConfig;
    use crate::contracts::{ApprovalMode, ProviderKind, RoutingMode};
    use crate::orchestrator::bus::EventBus;
    use async_trait::async_trait;
    use chrono::Utc;
    use std::path::PathBuf;
    use uuid::Uuid;

    struct ScriptedLlm {
        response: String,
        delay_ms: u64,
    }

    #[async_trait]
    impl LlmGateway for ScriptedLlm {
        async fn stream_chat(
            &self,
            _req: LlmRequest,
            tx: mpsc::Sender<LlmStreamDelta>,
        ) -> anyhow::Result<()> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            let _ = tx.send(LlmStreamDelta::Text(self.response.clone())).await;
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
                models: vec!["fast-mini".into()],
            }
        }
    }

    fn setup_env() -> (
        PathBuf,
        Arc<Storage>,
        Arc<dyn SandboxVault>,
        Arc<PressureMonitor>,
        Arc<UsageTracker>,
        Room,
        Vec<BotProfile>,
    ) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-tmp")
            .join(format!("decider-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = AppConfig::new(dir.clone(), "127.0.0.1".into(), 8630).unwrap();
        let storage = Storage::open(&cfg).unwrap();
        let vault: Arc<dyn SandboxVault> = Arc::new(VaultSandbox::open(&cfg).unwrap());
        let bus = EventBus::new(&cfg, Arc::clone(&vault));
        let pressure = PressureMonitor::new();
        let usage = UsageTracker::new(Arc::clone(&storage), Arc::clone(&bus));

        let now = Utc::now();
        let prov = ProviderRecord {
            id: "prov-test".into(),
            name: "Test".into(),
            kind: ProviderKind::OpenaiCompat,
            base_url: "http://127.0.0.1:11434/v1".into(),
            default_model: "fast-mini".into(),
            models: vec!["fast-mini".into()],
            cred_alias: "cred://provider/prov-test".into(),
            has_api_key: true,
            enabled: true,
            updated_at: now,
        };
        storage
            .with_core_write(|c| core_repo::upsert_provider(c, &prov))
            .unwrap();

        let mk = |id: &str, name: &str, summary: &str, tools: Vec<&str>| BotProfile {
            id: id.into(),
            name: name.into(),
            emoji: "🤖".into(),
            color: "#14B89A".into(),
            role_summary: summary.into(),
            group_name: None,
            provider_id: Some("prov-test".into()),
            model: Some("fast-mini".into()),
            thinking_level: None,
            approval_mode: ApprovalMode::Full,
            allowed_tools: tools.into_iter().map(String::from).collect(),
            allowed_roots: vec![],
            memory_grants: vec![],
            memory_enabled: true,
            auto_upkeep_enabled: false,
            room_capture_enabled: false,
            pinned: false,
            hidden: false,
            builtin: false,
            created_at: now,
            updated_at: now,
        };

        let members = vec![
            mk("xiaozhi", "小智", "总协调官", vec!["list_bots"]),
            mk("xiaowei", "小维", "NAS 运维与硬盘温度巡检", vec!["nas_health", "qpkg_inspect"]),
            mk("xiaoying", "小影", "PT 搜种与 Transmission 下载", vec!["pt_sites_search", "transmission_add"]),
        ];
        let room = Room {
            id: "room-auto".into(),
            name: "家庭群".into(),
            description: "自动路由测试".into(),
            group_name: None,
            lead_bot_id: "xiaozhi".into(),
            routing_mode: RoutingMode::Auto,
            router_provider_id: None,
            router_model: None,
            member_bot_ids: vec!["xiaozhi".into(), "xiaowei".into(), "xiaoying".into()],
            thread_id: "thread-room-auto".into(),
            created_at: now,
            updated_at: now,
        };
        (dir, storage, vault, pressure, usage, room, members)
    }

    #[tokio::test]
    async fn auto_router_selects_specialist_on_high_confidence() {
        let (dir, storage, vault, pressure, usage, room, members) = setup_env();
        let llm: Arc<dyn LlmGateway> = Arc::new(ScriptedLlm {
            response: r#"{"bot_id":"xiaowei","confidence":0.93,"reason":"硬盘温度与SMART巡检"}"#.into(),
            delay_ms: 5,
        });
        let res = decide_room_bot(
            &storage,
            &vault,
            &llm,
            &pressure,
            &usage,
            &room,
            &members,
            &room.thread_id,
            "帮我查下 NAS 硬盘温度是不是过高了",
        )
        .await;
        assert!(res.used_auto);
        assert_eq!(res.bot_id, "xiaowei");
        assert!(res.confidence >= 0.9);
        assert!(res.fallback_reason.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn auto_router_fails_open_on_timeout_and_low_confidence() {
        let (dir, storage, vault, pressure, usage, room, members) = setup_env();

        // 1. Timeout -> fail open to lead
        let slow_llm: Arc<dyn LlmGateway> = Arc::new(ScriptedLlm {
            response: r#"{"bot_id":"xiaoying","confidence":0.95,"reason":"ok"}"#.into(),
            delay_ms: 300,
        });
        let res_timeout = decide_room_bot_with_timeout(
            &storage,
            &vault,
            &slow_llm,
            &pressure,
            &usage,
            &room,
            &members,
            &room.thread_id,
            "找个4K电影",
            Duration::from_millis(60),
        )
        .await;
        assert!(!res_timeout.used_auto);
        assert_eq!(res_timeout.bot_id, "xiaozhi");
        assert!(res_timeout.fallback_reason.as_deref().unwrap_or("").contains("超时"));

        // 2. Low confidence (<0.6) -> fail open to lead
        let unsure_llm: Arc<dyn LlmGateway> = Arc::new(ScriptedLlm {
            response: r#"{"bot_id":"xiaoying","confidence":0.42,"reason":"不确定"}"#.into(),
            delay_ms: 0,
        });
        let res_low = decide_room_bot(
            &storage,
            &vault,
            &unsure_llm,
            &pressure,
            &usage,
            &room,
            &members,
            &room.thread_id,
            "今天天气不错",
        )
        .await;
        assert!(!res_low.used_auto);
        assert_eq!(res_low.bot_id, "xiaozhi");

        // 3. Invalid JSON -> fail open to lead
        let bad_llm: Arc<dyn LlmGateway> = Arc::new(ScriptedLlm {
            response: "我觉得应该让小维回答".into(),
            delay_ms: 0,
        });
        let res_bad = decide_room_bot(
            &storage,
            &vault,
            &bad_llm,
            &pressure,
            &usage,
            &room,
            &members,
            &room.thread_id,
            "查一下空间",
        )
        .await;
        assert!(!res_bad.used_auto);
        assert_eq!(res_bad.bot_id, "xiaozhi");

        let _ = std::fs::remove_dir_all(dir);
    }
}
