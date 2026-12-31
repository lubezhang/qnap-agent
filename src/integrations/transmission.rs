use anyhow::{Context, Result, bail};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

pub const TRANSMISSION_PASSWORD_ALIAS: &str = "transmission_rpc_password";
pub const DEFAULT_TRANSMISSION_URL: &str = "http://127.0.0.1:9091";
pub const DEFAULT_TRANSMISSION_RPC_PATH: &str = "/transmission/rpc";

const SESSION_ID_HEADER: &str = "x-transmission-session-id";
const MAX_409_RETRIES: usize = 2;

#[derive(Debug, Clone)]
pub struct TransmissionEndpoint {
    pub base_url: String,
    pub rpc_path: String,
}

impl TransmissionEndpoint {
    pub fn full_url(&self) -> String {
        format!("{}{}", self.base_url, self.rpc_path)
    }
}

#[derive(Debug, Clone)]
pub struct TransmissionProbeInfo {
    pub version: String,
    pub rpc_version: i64,
    pub download_dir: String,
    pub free_space_bytes: Option<i64>,
    pub torrent_count: i64,
    pub active_torrent_count: i64,
    pub paused_torrent_count: i64,
}

fn session_cache() -> &'static RwLock<HashMap<String, String>> {
    static CACHE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn get_cached_session_id(endpoint: &str) -> Option<String> {
    session_cache()
        .read()
        .ok()
        .and_then(|m| m.get(endpoint).cloned())
}

fn set_cached_session_id(endpoint: &str, sid: String) {
    if let Ok(mut m) = session_cache().write() {
        m.insert(endpoint.to_string(), sid);
    }
}

pub fn normalize_rpc_path(raw_path: Option<&str>) -> String {
    let trimmed = raw_path.unwrap_or("").trim();
    if trimmed.is_empty() {
        return DEFAULT_TRANSMISSION_RPC_PATH.to_string();
    }
    if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    }
}

/// Normalizes user-supplied Transmission URL and optional RPC path.
/// Accepts either `http://host:9091` or `http://host:9091/transmission/rpc`.
pub fn normalize_endpoint(raw_url: &str, raw_path: Option<&str>) -> Result<TransmissionEndpoint> {
    let trimmed = raw_url.trim().trim_end_matches('/');
    let url_str = if trimmed.is_empty() {
        DEFAULT_TRANSMISSION_URL
    } else {
        trimmed
    };
    if !(url_str.starts_with("http://") || url_str.starts_with("https://")) {
        bail!("Transmission 服务地址必须以 http:// 或 https:// 开头");
    }

    let parsed = reqwest::Url::parse(url_str)
        .with_context(|| format!("无效的 Transmission 服务地址: {url_str}"))?;
    crate::orchestrator::safety_floor::validate_outbound_url(url_str)?;
    let scheme = parsed.scheme();
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("Transmission 服务地址缺少主机名"))?;
    let mut base_url = format!("{scheme}://{host}");
    if let Some(port) = parsed.port() {
        base_url.push_str(&format!(":{port}"));
    }

    let explicit_path = raw_path.map(str::trim).filter(|s| !s.is_empty());
    let url_path = parsed.path().trim_end_matches('/');
    let rpc_path = if let Some(p) = explicit_path {
        normalize_rpc_path(Some(p))
    } else if !url_path.is_empty() && url_path != "/" {
        normalize_rpc_path(Some(url_path))
    } else {
        DEFAULT_TRANSMISSION_RPC_PATH.to_string()
    };

    Ok(TransmissionEndpoint { base_url, rpc_path })
}

fn build_client(timeout_secs: u64) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("build Transmission HTTP client")
}

fn extract_http_error(status: u16, body: &str) -> String {
    if status == 401 {
        return "HTTP 401: 认证失败，请检查 Transmission RPC 用户名和密码".to_string();
    }
    if status == 403 {
        return "HTTP 403: 访问被拒绝，请检查 Transmission rpc-whitelist 白名单设置".to_string();
    }
    let snippet: String = body.trim().chars().take(240).collect();
    if snippet.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {snippet}")
    }
}

/// Executes a Transmission JSON-RPC request with automatic 409 X-Transmission-Session-Id handshake.
pub async fn rpc_call(
    base_url: &str,
    rpc_path: &str,
    username: Option<&str>,
    password: Option<&str>,
    method: &str,
    arguments: Option<Value>,
) -> Result<Value> {
    rpc_call_with_timeout(base_url, rpc_path, username, password, method, arguments, 25).await
}

pub async fn rpc_call_with_timeout(
    base_url: &str,
    rpc_path: &str,
    username: Option<&str>,
    password: Option<&str>,
    method: &str,
    arguments: Option<Value>,
    timeout_secs: u64,
) -> Result<Value> {
    let ep = normalize_endpoint(base_url, Some(rpc_path))?;
    let full_url = ep.full_url();
    let client = build_client(timeout_secs)?;

    let mut payload = json!({ "method": method });
    if let Some(args) = arguments {
        payload["arguments"] = args;
    }

    let uname = username.map(str::trim).filter(|s| !s.is_empty());
    let pwd = password.filter(|s| !s.is_empty());

    let mut session_id = get_cached_session_id(&full_url);

    for attempt in 0..=MAX_409_RETRIES {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(sid) = session_id.as_deref().filter(|s| !s.is_empty()) {
            headers.insert(
                HeaderName::from_static(SESSION_ID_HEADER),
                HeaderValue::from_str(sid).context("invalid X-Transmission-Session-Id header")?,
            );
        }

        let mut req = client.post(&full_url).headers(headers).json(&payload);
        if let Some(u) = uname {
            req = req.basic_auth(u, pwd);
        } else if let Some(p) = pwd {
            req = req.basic_auth("", Some(p));
        }

        let resp = req
            .send()
            .await
            .with_context(|| format!("连接 Transmission RPC 失败: {full_url}"))?;
        let status = resp.status();

        if status.as_u16() == 409 {
            let new_sid = resp
                .headers()
                .get(SESSION_ID_HEADER)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(sid) = new_sid {
                set_cached_session_id(&full_url, sid.clone());
                session_id = Some(sid);
                if attempt < MAX_409_RETRIES {
                    continue;
                }
            }
            bail!("Transmission RPC 会话握手失败（409 Conflict，未返回有效的 X-Transmission-Session-Id）");
        }

        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!(
                "Transmission RPC 请求失败 ({}): {}",
                method,
                extract_http_error(status.as_u16(), &text)
            );
        }

        let parsed: Value = serde_json::from_str(text.trim())
            .with_context(|| format!("解析 Transmission RPC 响应失败 ({method})"))?;
        let result_str = parsed
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        if result_str != "success" {
            bail!("Transmission RPC 返回错误 ({method}): {result_str}");
        }

        return Ok(parsed.get("arguments").cloned().unwrap_or_else(|| json!({})));
    }

    bail!("Transmission RPC 请求重试次数超限 ({method})")
}

/// Probes Transmission connectivity via `session-get`, `session-stats`, and optional `free-space`.
pub async fn probe_connection(
    base_url: &str,
    rpc_path: &str,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<TransmissionProbeInfo> {
    let session = rpc_call(base_url, rpc_path, username, password, "session-get", None).await?;
    let version = session
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let rpc_version = session
        .get("rpc-version")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let download_dir = session
        .get("download-dir")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let mut free_space_bytes = session
        .get("download-dir-free-space")
        .and_then(Value::as_i64)
        .filter(|v| *v >= 0);

    if free_space_bytes.is_none() && !download_dir.is_empty() && rpc_version >= 15 {
        if let Ok(fs_val) = rpc_call(
            base_url,
            rpc_path,
            username,
            password,
            "free-space",
            Some(json!({ "path": download_dir })),
        )
        .await
        {
            free_space_bytes = fs_val.get("size-bytes").and_then(Value::as_i64);
        }
    }

    let stats = rpc_call(base_url, rpc_path, username, password, "session-stats", None)
        .await
        .unwrap_or_else(|_| json!({}));

    Ok(TransmissionProbeInfo {
        version,
        rpc_version,
        download_dir,
        free_space_bytes,
        torrent_count: stats.get("torrentCount").and_then(Value::as_i64).unwrap_or(0),
        active_torrent_count: stats
            .get("activeTorrentCount")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        paused_torrent_count: stats
            .get("pausedTorrentCount")
            .and_then(Value::as_i64)
            .unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_endpoint_handles_base_and_full_urls() {
        let ep1 = normalize_endpoint("http://192.168.1.5:9091", None).unwrap();
        assert_eq!(ep1.base_url, "http://192.168.1.5:9091");
        assert_eq!(ep1.rpc_path, "/transmission/rpc");
        assert_eq!(ep1.full_url(), "http://192.168.1.5:9091/transmission/rpc");

        let ep2 =
            normalize_endpoint("https://nas.local:9443/custom/rpc/", None).unwrap();
        assert_eq!(ep2.base_url, "https://nas.local:9443");
        assert_eq!(ep2.rpc_path, "/custom/rpc");

        let ep3 = normalize_endpoint("http://127.0.0.1:9091/old", Some("/transmission/rpc")).unwrap();
        assert_eq!(ep3.base_url, "http://127.0.0.1:9091");
        assert_eq!(ep3.rpc_path, "/transmission/rpc");
    }
}
