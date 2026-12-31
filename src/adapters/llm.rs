//! Anti-corruption layer for LLM streaming & connectivity probing.
//!
//! Supports OpenAI-Compatible (DeepSeek reasoning_content, OpenAI, OpenRouter, Ollama, vLLM)
//! and Anthropic Messages API (with ephemeral prompt-cache breakpoint on `system_stable`
//! and Extended Thinking streaming). Strictly uses rustls + ring (zero OpenSSL).

use crate::contracts::{ProviderKind, ProviderRecord, ToolSpec};
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LlmRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmImage {
    pub mime_type: String,
    pub base64_data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmThinkingBlock {
    pub thinking: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmMessage {
    pub role: LlmRole,
    pub content: String,
    #[serde(default)]
    pub images: Vec<LlmImage>,
    #[serde(default)]
    pub thinking_blocks: Vec<LlmThinkingBlock>,
    #[serde(default)]
    pub tool_calls: Vec<LlmToolCall>,
    pub tool_call_id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub provider: ProviderRecord,
    pub api_key: Option<String>,
    pub model: String,
    /// Byte-stable prefix (SOUL + tools contract + provenance) for cache hit maximization.
    pub system_stable: String,
    /// Dynamic roster / memory / 48h brief injected after the cache breakpoint.
    pub system_volatile: String,
    pub messages: Vec<LlmMessage>,
    pub tools: Vec<ToolSpec>,
    pub max_tokens: u32,
    pub thinking_level: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmUsage {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cached_input_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub estimated: bool,
}

impl LlmUsage {
    pub fn normalized(mut self) -> Self {
        if self.total_tokens == 0 {
            self.total_tokens = self
                .input_tokens
                .saturating_add(self.output_tokens)
                .saturating_add(self.cache_creation_tokens);
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.input_tokens == 0 && self.output_tokens == 0 && self.total_tokens == 0
    }
}

#[derive(Debug, Clone)]
pub enum LlmStreamDelta {
    Text(String),
    Reasoning(String),
    ThinkingBlock(LlmThinkingBlock),
    ToolCall(LlmToolCall),
    Usage(LlmUsage),
    Done { finish_reason: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub message: String,
    pub models: Vec<String>,
}

#[async_trait]
pub trait LlmGateway: Send + Sync {
    async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()>;
    async fn probe(&self, provider: &ProviderRecord, api_key: Option<&str>) -> ProbeResult;
}

pub struct HttpLlmGateway {
    client: reqwest::Client,
}

impl HttpLlmGateway {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(180))
            .user_agent(format!("QnapAgent/{}", crate::APP_VERSION))
            .build()
            .context("build rustls reqwest client")?;
        // Touch zeroclaw-providers types to ensure ACL alignment with upstream crate
        let _ = std::mem::size_of::<zeroclaw_providers::traits::NonRetryableProviderError>();
        Ok(Self { client })
    }

    async fn stream_openai(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let base = req.provider.base_url.trim_end_matches('/');
        let url = if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        };

        let mut messages: Vec<Value> = Vec::new();
        if !req.system_stable.trim().is_empty() {
            messages.push(json!({ "role": "system", "content": req.system_stable }));
        }
        if !req.system_volatile.trim().is_empty() {
            messages.push(json!({ "role": "system", "content": req.system_volatile }));
        }
        for m in &req.messages {
            match m.role {
                LlmRole::System => {
                    messages.push(json!({ "role": "system", "content": m.content }));
                }
                LlmRole::User => {
                    if m.images.is_empty() {
                        messages.push(json!({ "role": "user", "content": m.content }));
                    } else {
                        let mut parts: Vec<Value> = Vec::with_capacity(m.images.len() + 1);
                        if !m.content.trim().is_empty() {
                            parts.push(json!({ "type": "text", "text": m.content }));
                        }
                        for img in &m.images {
                            parts.push(json!({
                                "type": "image_url",
                                "image_url": {
                                    "url": format!("data:{};base64,{}", img.mime_type, img.base64_data)
                                }
                            }));
                        }
                        messages.push(json!({ "role": "user", "content": parts }));
                    }
                }
                LlmRole::Assistant => {
                    if m.tool_calls.is_empty() {
                        messages.push(json!({ "role": "assistant", "content": m.content }));
                    } else {
                        let tcs: Vec<Value> = m
                            .tool_calls
                            .iter()
                            .map(|tc| {
                                json!({
                                    "id": tc.id,
                                    "type": "function",
                                    "function": {
                                        "name": tc.name,
                                        "arguments": tc.arguments.to_string(),
                                    }
                                })
                            })
                            .collect();
                        messages.push(json!({
                            "role": "assistant",
                            "content": if m.content.is_empty() { Value::Null } else { Value::String(m.content.clone()) },
                            "tool_calls": tcs,
                        }));
                    }
                }
                LlmRole::Tool => {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                        "content": m.content,
                    }));
                }
            }
        }

        let mut body = json!({
            "model": req.model,
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true },
            "max_tokens": req.max_tokens,
        });

        if let Some(level) = req.thinking_level.as_deref() {
            match level {
                "off" => {
                    body["reasoning_effort"] = json!("none");
                }
                "low" | "medium" | "high" | "xhigh" => {
                    body["reasoning_effort"] = json!(level);
                }
                _ => {}
            }
        }

        if !req.tools.is_empty() {
            let tools_val: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters,
                        }
                    })
                })
                .collect();
            body["tools"] = Value::Array(tools_val);
        }

        let mut resp = {
            let mut builder = self.client.post(&url).json(&body);
            if let Some(key) = req.api_key.as_deref().filter(|k| !k.is_empty()) {
                builder = builder.bearer_auth(key);
            }
            builder.send().await.context("send OpenAI-compat chat request")?
        };

        // Graceful 400 fallback for OpenAI-compatible gateways & reasoning models (o1/o3/o4-mini/GPT-5/DeepSeek):
        // - drop `stream_options` if unsupported
        // - rewrite `max_tokens` -> `max_completion_tokens` when required by reasoning models
        // - drop `reasoning_effort` (especially `"none"`) when rejected by gateway
        for _ in 0..3 {
            if resp.status() != reqwest::StatusCode::BAD_REQUEST {
                break;
            }
            let err_text = resp.text().await.unwrap_or_default();
            let err_lower = err_text.to_ascii_lowercase();
            let mut patched = false;
            if let Some(obj) = body.as_object_mut() {
                if err_lower.contains("stream_options") && obj.remove("stream_options").is_some() {
                    patched = true;
                }
                if err_lower.contains("max_completion_tokens")
                    && let Some(mt) = obj.remove("max_tokens")
                {
                    obj.insert("max_completion_tokens".into(), mt);
                    patched = true;
                }
                if (err_lower.contains("reasoning_effort")
                    || (err_lower.contains("reasoning") && err_lower.contains("none")))
                    && obj.remove("reasoning_effort").is_some()
                {
                    patched = true;
                }
            }
            if !patched {
                bail!("模型接口返回 HTTP 400 Bad Request: {}", truncate_err(&err_text));
            }
            let mut retry_builder = self.client.post(&url).json(&body);
            if let Some(key) = req.api_key.as_deref().filter(|k| !k.is_empty()) {
                retry_builder = retry_builder.bearer_auth(key);
            }
            resp = retry_builder
                .send()
                .await
                .context("retry OpenAI-compat chat request after 400 downgrade")?;
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            bail!("模型接口返回 HTTP {status}: {}", truncate_err(&err_text));
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        // Fallback if upstream ignored stream=true and returned plain JSON
        if content_type.contains("application/json") {
            let val: Value = resp.json().await.context("parse non-stream OpenAI JSON")?;
            if let Some(usage) = parse_openai_usage(&val) {
                let _ = tx.send(LlmStreamDelta::Usage(usage)).await;
            }
            if let Some(choice) = val.pointer("/choices/0") {
                if let Some(reasoning) = choice
                    .pointer("/message/reasoning_content")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    let _ = tx.send(LlmStreamDelta::Reasoning(reasoning.to_string())).await;
                }
                if let Some(content) = choice
                    .pointer("/message/content")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    let _ = tx.send(LlmStreamDelta::Text(content.to_string())).await;
                }
                if let Some(arr) = choice.pointer("/message/tool_calls").and_then(|v| v.as_array()) {
                    for tc in arr {
                        let id = tc.get("id").and_then(|v| v.as_str()).unwrap_or("call_0").to_string();
                        let name = tc.pointer("/function/name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let args_str = tc.pointer("/function/arguments").and_then(|v| v.as_str()).unwrap_or("");
                        if !name.is_empty() {
                            let arguments = parse_tool_arguments(&name, args_str)?;
                            let _ = tx.send(LlmStreamDelta::ToolCall(LlmToolCall { id, name, arguments })).await;
                        }
                    }
                }
            }
            let _ = tx.send(LlmStreamDelta::Done { finish_reason: "stop".into() }).await;
            return Ok(());
        }

        let mut stream = resp.bytes_stream();
        let mut raw_buf: Vec<u8> = Vec::new();
        let mut tool_acc: BTreeMap<usize, (String, String, String)> = BTreeMap::new();
        let mut finish_reason = "stop".to_string();
        let mut observed_usage: Option<LlmUsage> = None;
        let mut stream_done = false;

        while let Some(chunk) = stream.next().await {
            let bytes = chunk.context("read OpenAI SSE chunk")?;
            raw_buf.extend_from_slice(&bytes);

            for line in drain_sse_lines(&mut raw_buf, false) {
                let Some(data) = line.strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim();
                if data.is_empty() {
                    continue;
                }
                if data == "[DONE]" {
                    stream_done = true;
                    break;
                }
                let Ok(val) = serde_json::from_str::<Value>(data) else {
                    continue;
                };
                if let Some(u) = parse_openai_usage(&val) {
                    observed_usage = Some(u);
                }
                let Some(choice) = val.pointer("/choices/0") else {
                    continue;
                };
                if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                    finish_reason = fr.to_string();
                }
                if let Some(delta) = choice.get("delta") {
                    if let Some(r) = delta
                        .get("reasoning_content")
                        .or_else(|| delta.get("reasoning"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        let _ = tx.send(LlmStreamDelta::Reasoning(r.to_string())).await;
                    }
                    if let Some(c) = delta
                        .get("content")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        let _ = tx.send(LlmStreamDelta::Text(c.to_string())).await;
                    }
                    if let Some(tcs) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                        for tc in tcs {
                            let idx = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                            let entry = tool_acc.entry(idx).or_insert_with(|| {
                                (format!("call_{idx}"), String::new(), String::new())
                            });
                            if let Some(id) = tc.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                                entry.0 = id.to_string();
                            }
                            if let Some(name) = tc.pointer("/function/name").and_then(|v| v.as_str()) {
                                entry.1.push_str(name);
                            }
                            if let Some(args) = tc.pointer("/function/arguments").and_then(|v| v.as_str()) {
                                entry.2.push_str(args);
                            }
                        }
                    }
                }
            }
            if stream_done {
                break;
            }
        }

        if !stream_done {
            for line in drain_sse_lines(&mut raw_buf, true) {
                if let Some(data) = line.strip_prefix("data:").map(str::trim)
                    && !data.is_empty()
                    && data != "[DONE]"
                    && let Ok(val) = serde_json::from_str::<Value>(data)
                {
                    if let Some(u) = parse_openai_usage(&val) {
                        observed_usage = Some(u);
                    }
                    if let Some(choice) = val.pointer("/choices/0") {
                        if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                            finish_reason = fr.to_string();
                        }
                        if let Some(c) = choice
                            .pointer("/delta/content")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            let _ = tx.send(LlmStreamDelta::Text(c.to_string())).await;
                        }
                    }
                }
            }
        }

        for (_, (id, name, args_str)) in tool_acc {
            if !name.is_empty() {
                let arguments = parse_tool_arguments(&name, &args_str)?;
                let _ = tx.send(LlmStreamDelta::ToolCall(LlmToolCall { id, name, arguments })).await;
            }
        }

        if let Some(u) = observed_usage {
            let _ = tx.send(LlmStreamDelta::Usage(u)).await;
        }

        let _ = tx.send(LlmStreamDelta::Done { finish_reason }).await;
        Ok(())
    }

    async fn stream_anthropic(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        let base = req.provider.base_url.trim_end_matches('/');
        let url = if base.ends_with("/messages") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        };

        let mut system_blocks: Vec<Value> = Vec::new();
        if !req.system_stable.trim().is_empty() {
            system_blocks.push(json!({
                "type": "text",
                "text": req.system_stable,
                "cache_control": { "type": "ephemeral" }
            }));
        }
        if !req.system_volatile.trim().is_empty() {
            system_blocks.push(json!({
                "type": "text",
                "text": req.system_volatile
            }));
        }

        let messages = build_anthropic_messages(&req.messages);

        let mut max_tokens = req.max_tokens.max(1024);
        let thinking_payload = match req.thinking_level.as_deref() {
            Some("off") => Some(json!({ "type": "disabled" })),
            Some("low") => {
                max_tokens = max_tokens.max(6144);
                Some(json!({ "type": "enabled", "budget_tokens": 2048 }))
            }
            Some("medium") => {
                max_tokens = max_tokens.max(12288);
                Some(json!({ "type": "enabled", "budget_tokens": 8192 }))
            }
            Some("high") => {
                max_tokens = max_tokens.max(20480);
                Some(json!({ "type": "enabled", "budget_tokens": 16384 }))
            }
            Some("xhigh") => {
                max_tokens = max_tokens.max(36864);
                Some(json!({ "type": "enabled", "budget_tokens": 32768 }))
            }
            _ => None,
        };

        let mut body = json!({
            "model": req.model,
            "max_tokens": max_tokens,
            "stream": true,
            "messages": messages,
        });
        if let Some(tp) = thinking_payload {
            body["thinking"] = tp;
        }
        if !system_blocks.is_empty() {
            body["system"] = Value::Array(system_blocks);
        }
        if !req.tools.is_empty() {
            let tools_val: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "input_schema": t.parameters,
                    })
                })
                .collect();
            body["tools"] = Value::Array(tools_val);
        }

        let api_key = req.api_key.as_deref().unwrap_or("");
        let resp = self
            .client
            .post(&url)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .send()
            .await
            .context("send Anthropic messages request")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            bail!("Anthropic 接口返回 HTTP {status}: {}", truncate_err(&err_text));
        }

        let mut stream = resp.bytes_stream();
        let mut raw_buf: Vec<u8> = Vec::new();
        let mut tool_acc: BTreeMap<usize, (String, String, String)> = BTreeMap::new();
        let mut thinking_acc: BTreeMap<usize, (String, String)> = BTreeMap::new();
        let mut finish_reason = "end_turn".to_string();
        let mut anthropic_usage = LlmUsage::default();
        let mut saw_usage = false;

        let mut process_anthropic_line = |line: &str| -> Result<Option<LlmStreamDelta>> {
            let Some(data) = line.strip_prefix("data:") else {
                return Ok(None);
            };
            let data = data.trim();
            let Ok(val) = serde_json::from_str::<Value>(data) else {
                return Ok(None);
            };
            let ev_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
            match ev_type {
                "error" => {
                    let err_type = val
                        .pointer("/error/type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("stream_error");
                    let err_msg = val
                        .pointer("/error/message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("未知流式错误");
                    bail!("Anthropic 流式返回错误 ({err_type}): {}", truncate_err(err_msg));
                }
                "message_start" => {
                    if let Some(u) = val.pointer("/message/usage")
                        && merge_anthropic_usage(&mut anthropic_usage, u)
                    {
                        saw_usage = true;
                    }
                }
                "content_block_start" => {
                    let idx = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    match val.pointer("/content_block/type").and_then(|v| v.as_str()) {
                        Some("tool_use") => {
                            let id = val
                                .pointer("/content_block/id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("tool_0")
                                .to_string();
                            let name = val
                                .pointer("/content_block/name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            tool_acc.insert(idx, (id, name, String::new()));
                        }
                        Some("thinking") => {
                            let init_thinking = val
                                .pointer("/content_block/thinking")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let init_sig = val
                                .pointer("/content_block/signature")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            thinking_acc.insert(idx, (init_thinking, init_sig));
                        }
                        _ => {}
                    }
                }
                "content_block_delta" => {
                    let idx = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    let dtype = val.pointer("/delta/type").and_then(|v| v.as_str()).unwrap_or("");
                    match dtype {
                        "text_delta" => {
                            if let Some(t) = val.pointer("/delta/text").and_then(|v| v.as_str()) {
                                return Ok(Some(LlmStreamDelta::Text(t.to_string())));
                            }
                        }
                        "thinking_delta" => {
                            if let Some(t) = val.pointer("/delta/thinking").and_then(|v| v.as_str()) {
                                let entry = thinking_acc.entry(idx).or_default();
                                entry.0.push_str(t);
                                return Ok(Some(LlmStreamDelta::Reasoning(t.to_string())));
                            }
                        }
                        "signature_delta" => {
                            if let Some(sig) = val.pointer("/delta/signature").and_then(|v| v.as_str()) {
                                let entry = thinking_acc.entry(idx).or_default();
                                entry.1.push_str(sig);
                            }
                        }
                        "input_json_delta" => {
                            if let Some(p) = val.pointer("/delta/partial_json").and_then(|v| v.as_str())
                                && let Some(entry) = tool_acc.get_mut(&idx)
                            {
                                entry.2.push_str(p);
                            }
                        }
                        _ => {}
                    }
                }
                "content_block_stop" => {
                    let idx = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    if let Some((thinking, sig)) = thinking_acc.remove(&idx)
                        && (!thinking.is_empty() || !sig.is_empty())
                    {
                        return Ok(Some(LlmStreamDelta::ThinkingBlock(LlmThinkingBlock {
                            thinking,
                            signature: if sig.is_empty() { None } else { Some(sig) },
                        })));
                    }
                }
                "message_delta" => {
                    if let Some(sr) = val.pointer("/delta/stop_reason").and_then(|v| v.as_str()) {
                        finish_reason = sr.to_string();
                    }
                    if let Some(u) = val.get("usage")
                        && merge_anthropic_usage(&mut anthropic_usage, u)
                    {
                        saw_usage = true;
                    }
                }
                _ => {}
            }
            Ok(None)
        };

        while let Some(chunk) = stream.next().await {
            let bytes = chunk.context("read Anthropic SSE chunk")?;
            raw_buf.extend_from_slice(&bytes);

            for line in drain_sse_lines(&mut raw_buf, false) {
                if let Some(delta) = process_anthropic_line(&line)? {
                    let _ = tx.send(delta).await;
                }
            }
        }

        for line in drain_sse_lines(&mut raw_buf, true) {
            if let Some(delta) = process_anthropic_line(&line)? {
                let _ = tx.send(delta).await;
            }
        }

        for (_, (thinking, sig)) in thinking_acc {
            if !thinking.is_empty() || !sig.is_empty() {
                let _ = tx
                    .send(LlmStreamDelta::ThinkingBlock(LlmThinkingBlock {
                        thinking,
                        signature: if sig.is_empty() { None } else { Some(sig) },
                    }))
                    .await;
            }
        }

        for (_, (id, name, args_str)) in tool_acc {
            if !name.is_empty() {
                let arguments = parse_tool_arguments(&name, &args_str)?;
                let _ = tx.send(LlmStreamDelta::ToolCall(LlmToolCall { id, name, arguments })).await;
            }
        }

        if saw_usage {
            let _ = tx
                .send(LlmStreamDelta::Usage(anthropic_usage.normalized()))
                .await;
        }

        let _ = tx.send(LlmStreamDelta::Done { finish_reason }).await;
        Ok(())
    }
}

#[async_trait]
impl LlmGateway for HttpLlmGateway {
    async fn stream_chat(&self, req: LlmRequest, tx: mpsc::Sender<LlmStreamDelta>) -> Result<()> {
        match req.provider.kind {
            ProviderKind::OpenaiCompat => self.stream_openai(req, tx).await,
            ProviderKind::Anthropic => self.stream_anthropic(req, tx).await,
        }
    }

    async fn probe(&self, provider: &ProviderRecord, api_key: Option<&str>) -> ProbeResult {
        let start = Instant::now();
        let base = provider.base_url.trim_end_matches('/');

        let mut candidate_urls: Vec<String> = Vec::new();
        match provider.kind {
            ProviderKind::OpenaiCompat => {
                if base.ends_with("/chat/completions") {
                    let prefix = base.trim_end_matches("/chat/completions");
                    candidate_urls.push(format!("{prefix}/models"));
                } else {
                    candidate_urls.push(format!("{base}/models"));
                    if !base.ends_with("/v1") && !base.contains("/v1/") {
                        candidate_urls.push(format!("{base}/v1/models"));
                    }
                }
            }
            ProviderKind::Anthropic => {
                if base.ends_with("/v1") {
                    candidate_urls.push(format!("{base}/models"));
                } else {
                    candidate_urls.push(format!("{base}/v1/models"));
                    candidate_urls.push(format!("{base}/models"));
                }
            }
        }

        let mut last_err = String::new();
        let mut last_ok_empty = false;

        for url in &candidate_urls {
            let req = match provider.kind {
                ProviderKind::OpenaiCompat => {
                    let mut b = self.client.get(url).timeout(Duration::from_secs(12));
                    if let Some(k) = api_key.filter(|k| !k.is_empty()) {
                        b = b.bearer_auth(k);
                    }
                    b
                }
                ProviderKind::Anthropic => self
                    .client
                    .get(url)
                    .header("x-api-key", api_key.unwrap_or(""))
                    .header("anthropic-version", "2023-06-01")
                    .timeout(Duration::from_secs(12)),
            };

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        let body: Value = resp.json().await.unwrap_or(Value::Null);
                        let models = extract_model_ids(&body);
                        if !models.is_empty() {
                            return ProbeResult {
                                ok: true,
                                latency_ms: start.elapsed().as_millis() as u64,
                                message: format!("连通成功（发现 {} 个模型）", models.len()),
                                models,
                            };
                        }
                        last_ok_empty = true;
                    } else {
                        let text = resp.text().await.unwrap_or_default();
                        last_err = format!("HTTP {status}: {}", truncate_err(&text));
                    }
                }
                Err(e) => {
                    last_err = format!("网络请求失败: {e}");
                }
            }
        }

        let latency_ms = start.elapsed().as_millis() as u64;
        if last_ok_empty {
            ProbeResult {
                ok: true,
                latency_ms,
                message: "连通成功（未返回模型列表）".into(),
                models: Vec::new(),
            }
        } else {
            ProbeResult {
                ok: false,
                latency_ms,
                message: if last_err.is_empty() {
                    "无法获取模型列表".into()
                } else {
                    last_err
                },
                models: Vec::new(),
            }
        }
    }
}

fn extract_model_ids(body: &Value) -> Vec<String> {
    let arr = body
        .get("data")
        .and_then(|d| d.as_array())
        .or_else(|| body.get("models").and_then(|d| d.as_array()))
        .or_else(|| body.as_array());
    let Some(items) = arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let candidate = item
            .as_str()
            .or_else(|| item.get("id").and_then(|v| v.as_str()))
            .or_else(|| item.get("name").and_then(|v| v.as_str()));
        if let Some(raw) = candidate {
            let trimmed = raw.trim().trim_start_matches("models/");
            if !trimmed.is_empty()
                && trimmed != "-"
                && trimmed != "null"
                && !out.iter().any(|x| x == trimmed)
            {
                out.push(trimmed.to_string());
                if out.len() >= 200 {
                    break;
                }
            }
        }
    }
    out
}

fn truncate_err(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= 240 {
        trimmed.to_string()
    } else {
        let sub: String = trimmed.chars().take(240).collect();
        format!("{sub}…")
    }
}

/// Parses OpenAI-compatible (OpenAI / DeepSeek / OpenRouter / Gemini-compat / vLLM) `usage` blocks.
pub fn parse_openai_usage(val: &Value) -> Option<LlmUsage> {
    let u = val.get("usage").and_then(|v| v.as_object())?;
    let input = u
        .get("prompt_tokens")
        .or_else(|| u.get("input_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let output = u
        .get("completion_tokens")
        .or_else(|| u.get("output_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let total = u.get("total_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
    let cached = u
        .get("prompt_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(|v| v.as_u64())
        .or_else(|| u.get("prompt_cache_hit_tokens").and_then(|v| v.as_u64()))
        .or_else(|| u.get("cache_read_input_tokens").and_then(|v| v.as_u64()))
        .unwrap_or(0);
    let cache_creation = u
        .get("cache_creation_input_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let parsed = LlmUsage {
        input_tokens: input,
        output_tokens: output,
        cached_input_tokens: cached.min(input),
        cache_creation_tokens: cache_creation,
        total_tokens: total,
        estimated: false,
    }
    .normalized();

    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

/// Merges Anthropic `message_start.message.usage` and `message_delta.usage` fields.
pub fn merge_anthropic_usage(acc: &mut LlmUsage, u: &Value) -> bool {
    let Some(obj) = u.as_object() else {
        return false;
    };
    let mut changed = false;
    if let Some(v) = obj.get("input_tokens").and_then(|v| v.as_u64()) {
        // Anthropic reports non-cached input in `input_tokens`; total input includes cache reads
        acc.input_tokens = v;
        changed = true;
    }
    if let Some(v) = obj.get("cache_read_input_tokens").and_then(|v| v.as_u64()) {
        acc.cached_input_tokens = v;
        changed = true;
    }
    if let Some(v) = obj.get("cache_creation_input_tokens").and_then(|v| v.as_u64()) {
        acc.cache_creation_tokens = v;
        changed = true;
    }
    if let Some(v) = obj.get("output_tokens").and_then(|v| v.as_u64()) {
        acc.output_tokens = acc.output_tokens.max(v);
        changed = true;
    }
    if changed {
        // In Anthropic API, total billable input = input_tokens + cache_read_input_tokens + cache_creation_input_tokens
        let total_input = acc
            .input_tokens
            .saturating_add(acc.cached_input_tokens)
            .saturating_add(acc.cache_creation_tokens);
        acc.total_tokens = total_input.saturating_add(acc.output_tokens);
        acc.estimated = false;
    }
    changed
}

/// Conservative local token estimator when an upstream endpoint omits `usage` metadata.
pub fn estimate_text_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut non_ascii = 0u64;
    let mut ascii = 0u64;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            non_ascii += 1;
        }
    }
    // ~1 token per 4 ASCII chars; ~0.7 tokens per CJK char (conservative upper-ish bound)
    let est = ascii.div_ceil(4) + (non_ascii * 7).div_ceil(10);
    est.max(1)
}

pub fn estimate_request_input_tokens(req: &LlmRequest) -> u64 {
    let mut input_tokens = estimate_text_tokens(&req.system_stable)
        .saturating_add(estimate_text_tokens(&req.system_volatile));
    for m in &req.messages {
        input_tokens = input_tokens
            .saturating_add(4)
            .saturating_add(estimate_text_tokens(&m.content));
        // Rough vision token budget per attached image
        input_tokens = input_tokens.saturating_add((m.images.len() as u64) * 768);
        for tc in &m.tool_calls {
            input_tokens = input_tokens
                .saturating_add(estimate_text_tokens(&tc.name))
                .saturating_add(estimate_text_tokens(&tc.arguments.to_string()));
        }
    }
    for t in &req.tools {
        input_tokens = input_tokens
            .saturating_add(estimate_text_tokens(&t.name))
            .saturating_add(estimate_text_tokens(&t.description))
            .saturating_add(estimate_text_tokens(&t.parameters.to_string()));
    }
    input_tokens
}

pub fn estimate_llm_usage_with_input(
    input_tokens: u64,
    output_text: &str,
    output_reasoning: &str,
    tool_calls: &[LlmToolCall],
) -> LlmUsage {
    let mut output_tokens = estimate_text_tokens(output_text)
        .saturating_add(estimate_text_tokens(output_reasoning));
    for tc in tool_calls {
        output_tokens = output_tokens
            .saturating_add(estimate_text_tokens(&tc.name))
            .saturating_add(estimate_text_tokens(&tc.arguments.to_string()));
    }

    LlmUsage {
        input_tokens,
        output_tokens,
        cached_input_tokens: 0,
        cache_creation_tokens: 0,
        total_tokens: input_tokens.saturating_add(output_tokens),
        estimated: true,
    }
}

pub fn estimate_llm_usage(
    req: &LlmRequest,
    output_text: &str,
    output_reasoning: &str,
    tool_calls: &[LlmToolCall],
) -> LlmUsage {
    let input_tokens = estimate_request_input_tokens(req);
    estimate_llm_usage_with_input(input_tokens, output_text, output_reasoning, tool_calls)
}

/// Splits SSE lines on raw `b'\n'` boundaries BEFORE decoding UTF-8 so multi-byte CJK/Emoji
/// characters split across TCP chunks are never corrupted into U+FFFD replacement chars.
fn drain_sse_lines(buf: &mut Vec<u8>, flush: bool) -> Vec<String> {
    let mut lines = Vec::new();
    while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
        let mut raw_line: Vec<u8> = buf.drain(..=pos).collect();
        raw_line.pop(); // drop '\n'
        if raw_line.last() == Some(&b'\r') {
            raw_line.pop();
        }
        lines.push(String::from_utf8_lossy(&raw_line).into_owned());
    }
    if flush && !buf.is_empty() {
        let mut raw_line = std::mem::take(buf);
        if raw_line.last() == Some(&b'\r') {
            raw_line.pop();
        }
        lines.push(String::from_utf8_lossy(&raw_line).into_owned());
    }
    lines
}

/// Parses streamed tool call JSON arguments.
/// Empty/whitespace strings remain valid `{}` for zero-argument tools (e.g. `list_bots`, `nas_health`),
/// while non-empty malformed JSON returns an explicit error instead of silently running with empty args.
fn parse_tool_arguments(tool_name: &str, args_str: &str) -> Result<Value> {
    let trimmed = args_str.trim();
    if trimmed.is_empty() {
        return Ok(json!({}));
    }
    let val: Value = serde_json::from_str(trimmed)
        .with_context(|| format!("工具 `{tool_name}` 的参数 JSON 解析失败（可能被流式截断）"))?;
    if !val.is_object() {
        bail!("工具 `{tool_name}` 的参数必须为 JSON 对象");
    }
    Ok(val)
}

/// Normalizes internal conversation messages into Anthropic Messages API format:
/// - merges consecutive `tool_result` and adjacent same-role turns (preserving strict user/assistant alternation)
/// - replays `thinking` blocks that carry a non-empty `signature` before text/tool_use
/// - drops empty assistant blocks so `content: []` is never sent
/// - ensures the first message has `role: "user"`
fn build_anthropic_messages(messages: &[LlmMessage]) -> Vec<Value> {
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    let push_blocks = |out: &mut Vec<(String, Vec<Value>)>, role: &str, mut blocks: Vec<Value>| {
        if blocks.is_empty() {
            return;
        }
        if let Some((last_role, last_blocks)) = out.last_mut()
            && last_role == role
        {
            last_blocks.append(&mut blocks);
        } else {
            out.push((role.to_string(), blocks));
        }
    };

    for m in messages {
        match m.role {
            LlmRole::User => {
                let mut blocks: Vec<Value> = Vec::with_capacity(m.images.len() + 1);
                for img in &m.images {
                    blocks.push(json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": img.mime_type,
                            "data": img.base64_data,
                        }
                    }));
                }
                if !m.content.is_empty() {
                    blocks.push(json!({ "type": "text", "text": m.content }));
                } else if blocks.is_empty() {
                    blocks.push(json!({ "type": "text", "text": " " }));
                }
                push_blocks(&mut out, "user", blocks);
            }
            LlmRole::Assistant => {
                let mut blocks: Vec<Value> = Vec::new();
                for tb in &m.thinking_blocks {
                    if let Some(sig) = tb.signature.as_deref().filter(|s| !s.is_empty()) {
                        blocks.push(json!({
                            "type": "thinking",
                            "thinking": tb.thinking,
                            "signature": sig,
                        }));
                    }
                }
                if !m.content.is_empty() {
                    blocks.push(json!({ "type": "text", "text": m.content }));
                }
                for tc in &m.tool_calls {
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": tc.id,
                        "name": tc.name,
                        "input": tc.arguments,
                    }));
                }
                push_blocks(&mut out, "assistant", blocks);
            }
            LlmRole::Tool => {
                let block = json!({
                    "type": "tool_result",
                    "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": m.content,
                });
                push_blocks(&mut out, "user", vec![block]);
            }
            LlmRole::System => {}
        }
    }

    if out.first().is_some_and(|(r, _)| r != "user") {
        out.insert(
            0,
            (
                "user".to_string(),
                vec![json!({ "type": "text", "text": "(continue)" })],
            ),
        );
    }

    out.into_iter()
        .map(|(role, blocks)| json!({ "role": role, "content": blocks }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openai_stream_final_usage_with_cached_tokens() {
        let chunk = json!({
            "id": "chatcmpl-123",
            "choices": [],
            "usage": {
                "prompt_tokens": 1200,
                "completion_tokens": 350,
                "total_tokens": 1550,
                "prompt_tokens_details": { "cached_tokens": 800 }
            }
        });
        let u = parse_openai_usage(&chunk).expect("should parse usage");
        assert_eq!(u.input_tokens, 1200);
        assert_eq!(u.output_tokens, 350);
        assert_eq!(u.cached_input_tokens, 800);
        assert_eq!(u.total_tokens, 1550);
        assert!(!u.estimated);
    }

    #[test]
    fn parses_deepseek_cache_hit_tokens() {
        let chunk = json!({
            "usage": {
                "prompt_tokens": 1000,
                "completion_tokens": 200,
                "prompt_cache_hit_tokens": 600
            }
        });
        let u = parse_openai_usage(&chunk).expect("should parse deepseek usage");
        assert_eq!(u.cached_input_tokens, 600);
        assert_eq!(u.total_tokens, 1200);
    }

    #[test]
    fn merges_anthropic_start_and_delta_usage() {
        let mut acc = LlmUsage::default();
        assert!(merge_anthropic_usage(
            &mut acc,
            &json!({
                "input_tokens": 300,
                "cache_read_input_tokens": 1500,
                "cache_creation_input_tokens": 200,
                "output_tokens": 12
            })
        ));
        assert!(merge_anthropic_usage(
            &mut acc,
            &json!({ "output_tokens": 410 })
        ));
        assert_eq!(acc.input_tokens, 300);
        assert_eq!(acc.cached_input_tokens, 1500);
        assert_eq!(acc.cache_creation_tokens, 200);
        assert_eq!(acc.output_tokens, 410);
        assert_eq!(acc.total_tokens, 2410);
        assert!(!acc.estimated);
    }

    #[test]
    fn drain_sse_lines_preserves_multibyte_utf8_across_chunks() {
        let full = "data: {\"text\":\"你好世界🚀\"}\n";
        let bytes = full.as_bytes();
        // Split right in the middle of a 3-byte CJK char and 4-byte emoji
        let mut buf = Vec::new();
        let mut collected = Vec::new();
        for &b in bytes {
            buf.push(b);
            collected.extend(drain_sse_lines(&mut buf, false));
        }
        collected.extend(drain_sse_lines(&mut buf, true));
        assert_eq!(collected, vec!["data: {\"text\":\"你好世界🚀\"}"]);
    }

    #[test]
    fn parse_tool_arguments_allows_empty_and_rejects_malformed() {
        assert_eq!(parse_tool_arguments("list_bots", "").unwrap(), json!({}));
        assert_eq!(parse_tool_arguments("nas_health", "   ").unwrap(), json!({}));
        assert_eq!(
            parse_tool_arguments("fs_delete", r#"{"path":"/share/a"}"#).unwrap(),
            json!({ "path": "/share/a" })
        );
        assert!(parse_tool_arguments("fs_delete", r#"{"path":"/share/"#).is_err());
        assert!(parse_tool_arguments("fs_delete", "not-json").is_err());
    }

    #[test]
    fn build_anthropic_messages_merges_tool_results_alternates_roles_and_preserves_thinking() {
        let msgs = vec![
            LlmMessage {
                role: LlmRole::User,
                content: "检查硬盘".into(),
                images: vec![],
                thinking_blocks: vec![],
                tool_calls: vec![],
                tool_call_id: None,
                name: None,
            },
            LlmMessage {
                role: LlmRole::User,
                content: "[主人插话补充] 顺便查下载".into(),
                images: vec![],
                thinking_blocks: vec![],
                tool_calls: vec![],
                tool_call_id: None,
                name: None,
            },
            // Empty assistant turn must be omitted
            LlmMessage {
                role: LlmRole::Assistant,
                content: String::new(),
                images: vec![],
                thinking_blocks: vec![],
                tool_calls: vec![],
                tool_call_id: None,
                name: None,
            },
            LlmMessage {
                role: LlmRole::Assistant,
                content: String::new(),
                images: vec![],
                thinking_blocks: vec![LlmThinkingBlock {
                    thinking: "先并发查两个工具".into(),
                    signature: Some("sig_abc123".into()),
                }],
                tool_calls: vec![
                    LlmToolCall {
                        id: "tu_1".into(),
                        name: "nas_health".into(),
                        arguments: json!({}),
                    },
                    LlmToolCall {
                        id: "tu_2".into(),
                        name: "transmission_overview".into(),
                        arguments: json!({}),
                    },
                ],
                tool_call_id: None,
                name: None,
            },
            LlmMessage {
                role: LlmRole::Tool,
                content: "ok1".into(),
                images: vec![],
                thinking_blocks: vec![],
                tool_calls: vec![],
                tool_call_id: Some("tu_1".into()),
                name: Some("nas_health".into()),
            },
            LlmMessage {
                role: LlmRole::Tool,
                content: "ok2".into(),
                images: vec![],
                thinking_blocks: vec![],
                tool_calls: vec![],
                tool_call_id: Some("tu_2".into()),
                name: Some("transmission_overview".into()),
            },
        ];

        let built = build_anthropic_messages(&msgs);
        assert_eq!(built.len(), 3);
        assert_eq!(built[0]["role"], "user");
        assert_eq!(built[0]["content"].as_array().unwrap().len(), 2);
        assert_eq!(built[1]["role"], "assistant");
        let a_blocks = built[1]["content"].as_array().unwrap();
        assert_eq!(a_blocks[0]["type"], "thinking");
        assert_eq!(a_blocks[0]["signature"], "sig_abc123");
        assert_eq!(a_blocks[1]["type"], "tool_use");
        assert_eq!(a_blocks[2]["type"], "tool_use");
        assert_eq!(built[2]["role"], "user");
        let r_blocks = built[2]["content"].as_array().unwrap();
        assert_eq!(r_blocks.len(), 2);
        assert_eq!(r_blocks[0]["type"], "tool_result");
        assert_eq!(r_blocks[1]["type"], "tool_result");
    }
}
