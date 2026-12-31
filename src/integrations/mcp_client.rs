use crate::APP_VERSION;
use crate::contracts::McpToolInfo;
use anyhow::{Context, Result, bail};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::Duration;

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

fn build_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("build MCP HTTP client")
}

fn build_headers(
    auth_token: Option<&str>,
    extra: &BTreeMap<String, String>,
    session_id: Option<&str>,
) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/json, text/event-stream"),
    );

    if let Some(tok) = auth_token.map(str::trim).filter(|s| !s.is_empty()) {
        let val = if tok.to_ascii_lowercase().starts_with("bearer ") {
            tok.to_string()
        } else {
            format!("Bearer {tok}")
        };
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&val).context("invalid MCP auth token header")?,
        );
    }

    for (k, v) in extra {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(key.as_bytes()),
            HeaderValue::from_str(v.trim()),
        ) {
            headers.insert(name, val);
        }
    }

    if let Some(sid) = session_id.filter(|s| !s.is_empty())
        && let Ok(val) = HeaderValue::from_str(sid)
    {
        headers.insert(HeaderName::from_static("mcp-session-id"), val);
    }

    Ok(headers)
}

/// Parses either a standard JSON-RPC response body or a Streamable HTTP SSE (`text/event-stream`)
/// body and returns the JSON-RPC response object.
fn parse_mcp_body(content_type: &str, body: &str) -> Result<Value> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(Value::Null);
    }

    if content_type.contains("text/event-stream") || trimmed.starts_with("event:") || trimmed.starts_with("data:") {
        let mut last_json: Option<Value> = None;
        for line in trimmed.lines() {
            let line = line.trim();
            if let Some(payload) = line.strip_prefix("data:") {
                let payload = payload.trim();
                if payload.is_empty() || payload == "[DONE]" {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(payload) {
                    if v.get("result").is_some() || v.get("error").is_some() {
                        return Ok(v);
                    }
                    last_json = Some(v);
                }
            }
        }
        if let Some(v) = last_json {
            return Ok(v);
        }
        bail!("MCP SSE 响应中未找到有效的 JSON-RPC 数据");
    }

    serde_json::from_str::<Value>(trimmed).context("解析 MCP JSON-RPC 响应失败")
}

async fn send_jsonrpc(
    client: &reqwest::Client,
    endpoint_url: &str,
    auth_token: Option<&str>,
    extra_headers: &BTreeMap<String, String>,
    session_id: Option<&str>,
    payload: Value,
) -> Result<(Value, Option<String>)> {
    let headers = build_headers(auth_token, extra_headers, session_id)?;
    let resp = client
        .post(endpoint_url)
        .headers(headers)
        .json(&payload)
        .send()
        .await
        .with_context(|| format!("连接 MCP 服务器失败: {endpoint_url}"))?;

    let status = resp.status();
    let new_sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        bail!("MCP 服务器返回 HTTP {}: {}", status.as_u16(), snippet);
    }

    let parsed = parse_mcp_body(&content_type, &text)?;
    if let Some(err) = parsed.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP JSON-RPC error");
        bail!("MCP 错误: {msg}");
    }

    Ok((parsed, new_sid.or_else(|| session_id.map(str::to_string))))
}

async fn initialize_session(
    client: &reqwest::Client,
    endpoint_url: &str,
    auth_token: Option<&str>,
    extra_headers: &BTreeMap<String, String>,
) -> Result<Option<String>> {
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "QnapAgent",
                "version": APP_VERSION
            }
        }
    });
    let (_, sid) = send_jsonrpc(client, endpoint_url, auth_token, extra_headers, None, init_req).await?;

    // Best-effort initialized notification
    let notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let _ = send_jsonrpc(
        client,
        endpoint_url,
        auth_token,
        extra_headers,
        sid.as_deref(),
        notif,
    )
    .await;

    Ok(sid)
}

/// Connects to an MCP server over Streamable HTTP / JSON-RPC 2.0 and fetches its tool catalog.
pub async fn discover_tools(
    endpoint_url: &str,
    auth_token: Option<&str>,
    extra_headers: &BTreeMap<String, String>,
) -> Result<Vec<McpToolInfo>> {
    let endpoint = endpoint_url.trim();
    if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
        bail!("MCP 服务器地址必须以 http:// 或 https:// 开头");
    }

    let client = build_client()?;
    let sid = initialize_session(&client, endpoint, auth_token, extra_headers).await?;

    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    });
    let (resp, _) = send_jsonrpc(
        &client,
        endpoint,
        auth_token,
        extra_headers,
        sid.as_deref(),
        list_req,
    )
    .await?;

    let raw_tools = resp
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut tools = Vec::with_capacity(raw_tools.len());
    for item in raw_tools {
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let input_schema = item
            .get("inputSchema")
            .or_else(|| item.get("input_schema"))
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        tools.push(McpToolInfo {
            name: name.to_string(),
            description,
            input_schema,
        });
    }

    Ok(tools)
}

/// Invokes a single tool on an MCP server via `tools/call`.
pub async fn call_tool(
    endpoint_url: &str,
    auth_token: Option<&str>,
    extra_headers: &BTreeMap<String, String>,
    tool_name: &str,
    arguments: Value,
) -> Result<String> {
    let client = build_client()?;
    let sid = initialize_session(&client, endpoint_url.trim(), auth_token, extra_headers).await?;

    let req = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": if arguments.is_object() { arguments } else { json!({}) }
        }
    });
    let (resp, _) = send_jsonrpc(
        &client,
        endpoint_url.trim(),
        auth_token,
        extra_headers,
        sid.as_deref(),
        req,
    )
    .await?;

    let result = resp.get("result").cloned().unwrap_or(Value::Null);
    let is_error = result.get("isError").and_then(Value::as_bool).unwrap_or(false);

    let mut text_parts = Vec::new();
    if let Some(arr) = result.get("content").and_then(Value::as_array) {
        for block in arr {
            if let Some(t) = block.get("text").and_then(Value::as_str) {
                text_parts.push(t.to_string());
            } else {
                text_parts.push(block.to_string());
            }
        }
    }

    let rendered = if !text_parts.is_empty() {
        text_parts.join("\n")
    } else {
        serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string())
    };

    if is_error {
        bail!("MCP 工具 `{tool_name}` 执行失败: {rendered}");
    }
    Ok(rendered)
}

/// Generates an LLM-safe function name (`[a-zA-Z0-9_-]`, <= 64 chars) for an MCP tool.
/// Uses a deterministic 8-hex SHA-256 prefix of the full `server_id` so `mcp-<UUIDv7>` servers
/// created within the same 3.1-day timestamp window never collide.
pub fn qualified_tool_name(server_id: &str, tool_name: &str) -> String {
    let sid_digest = Sha256::digest(server_id.as_bytes());
    let sid = format!(
        "{:02x}{:02x}{:02x}{:02x}",
        sid_digest[0], sid_digest[1], sid_digest[2], sid_digest[3]
    );
    let tname: String = tool_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let full = format!("mcp_{sid}_{tname}");
    if full.len() <= 64 {
        return full;
    }
    let tool_digest = Sha256::digest(tool_name.as_bytes());
    let suffix = format!(
        "_{:02x}{:02x}{:02x}",
        tool_digest[0], tool_digest[1], tool_digest[2]
    );
    let max_prefix = 64 - suffix.len();
    format!("{}{}", &full[..max_prefix], suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualified_tool_name_avoids_uuidv7_prefix_and_long_name_collisions() {
        // Two UUIDv7 server IDs sharing the exact same leading timestamp prefix
        let s1 = "mcp-01967a21-0001-7000-8000-000000000001";
        let s2 = "mcp-01967a21-0001-7000-8000-000000000002";
        let n1 = qualified_tool_name(s1, "search");
        let n2 = qualified_tool_name(s2, "search");
        assert_ne!(n1, n2);
        assert!(n1.len() <= 64 && n2.len() <= 64);

        let long_a = format!("{}_alpha", "very_long_mcp_tool_name_segment".repeat(3));
        let long_b = format!("{}_beta", "very_long_mcp_tool_name_segment".repeat(3));
        let la = qualified_tool_name(s1, &long_a);
        let lb = qualified_tool_name(s1, &long_b);
        assert_ne!(la, lb);
        assert!(la.len() <= 64 && lb.len() <= 64);
    }
}
