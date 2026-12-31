use anyhow::{Context, Result, bail};
use reqwest::Method;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use std::time::Duration;

pub const MEDIA_HUB_TOKEN_ALIAS: &str = "media_hub_access_token";
pub const DEFAULT_MEDIA_HUB_URL: &str = "http://127.0.0.1:8620";

#[derive(Debug, Clone)]
pub struct MediaHubLoginResult {
    pub token: String,
    pub username: String,
    pub is_admin: bool,
}

#[derive(Debug, Clone)]
pub struct MediaHubProbeInfo {
    pub server_name: String,
    pub version: String,
    pub username: Option<String>,
    pub is_admin: bool,
    pub stats: Value,
}

pub fn normalize_base_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(DEFAULT_MEDIA_HUB_URL.to_string());
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        bail!("QnapMediaHub 服务地址必须以 http:// 或 https:// 开头");
    }
    crate::orchestrator::safety_floor::validate_outbound_url(trimmed)?;
    Ok(trimmed.to_string())
}

fn build_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("build QnapMediaHub HTTP client")
}

fn build_headers(token: Option<&str>) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    if let Some(tok) = token.map(str::trim).filter(|s| !s.is_empty()) {
        headers.insert(
            HeaderName::from_static("x-emby-token"),
            HeaderValue::from_str(tok).context("invalid QnapMediaHub token header")?,
        );
    }
    Ok(headers)
}

fn extract_error_message(status: u16, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body)
        && let Some(msg) = v.get("error").and_then(Value::as_str)
    {
        return format!("HTTP {status}: {msg}");
    }
    let snippet: String = body.trim().chars().take(240).collect();
    if snippet.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {snippet}")
    }
}

pub async fn request_json(
    method: Method,
    base_url: &str,
    token: Option<&str>,
    path: &str,
    query: &[(&str, String)],
    body: Option<Value>,
) -> Result<Value> {
    let base = normalize_base_url(base_url)?;
    let url = format!("{base}{path}");
    let client = build_client()?;
    let mut headers = build_headers(token)?;
    if body.is_some() {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }

    let mut req = client.request(method, &url).headers(headers);
    if !query.is_empty() {
        req = req.query(query);
    }
    if let Some(payload) = body {
        req = req.json(&payload);
    }

    let resp = req
        .send()
        .await
        .with_context(|| format!("连接 QnapMediaHub 失败: {url}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        bail!(
            "QnapMediaHub 请求失败 ({}): {}",
            path,
            extract_error_message(status.as_u16(), &text)
        );
    }

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(json!({ "ok": true }));
    }
    serde_json::from_str::<Value>(trimmed).with_context(|| format!("解析 QnapMediaHub 响应失败 ({path})"))
}

pub async fn get_json(
    base_url: &str,
    token: &str,
    path: &str,
    query: &[(&str, String)],
) -> Result<Value> {
    request_json(Method::GET, base_url, Some(token), path, query, None).await
}

pub async fn post_json(
    base_url: &str,
    token: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value> {
    request_json(Method::POST, base_url, Some(token), path, &[], body).await
}

pub async fn put_json(
    base_url: &str,
    token: &str,
    path: &str,
    body: Value,
) -> Result<Value> {
    request_json(Method::PUT, base_url, Some(token), path, &[], Some(body)).await
}

pub async fn delete_json(
    base_url: &str,
    token: &str,
    path: &str,
) -> Result<Value> {
    request_json(Method::DELETE, base_url, Some(token), path, &[], None).await
}

/// Logs in to QnapMediaHub via `POST /api/admin/login` and returns an access token.
/// Plaintext password is used only transiently over HTTP and never persisted by QnapAgent.
pub async fn login_with_password(
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<MediaHubLoginResult> {
    let uname = username.trim();
    if uname.is_empty() || password.is_empty() {
        bail!("用户名和密码不能为空");
    }
    let val = request_json(
        Method::POST,
        base_url,
        None,
        "/api/admin/login",
        &[],
        Some(json!({
            "username": uname,
            "password": password,
        })),
    )
    .await?;

    let token = val
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("QnapMediaHub 登录响应缺少 token"))?
        .to_string();

    let resolved_user = val
        .get("user")
        .and_then(|u| u.get("username"))
        .and_then(Value::as_str)
        .unwrap_or(uname)
        .to_string();
    let is_admin = val
        .get("user")
        .and_then(|u| u.get("is_admin"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    Ok(MediaHubLoginResult {
        token,
        username: resolved_user,
        is_admin,
    })
}

/// Verifies connectivity and token validity against `GET /api/admin/status`.
pub async fn probe_connection(base_url: &str, token: &str) -> Result<MediaHubProbeInfo> {
    let status = get_json(base_url, token, "/api/admin/status", &[]).await?;
    let server_name = status
        .get("server_name")
        .and_then(Value::as_str)
        .unwrap_or("QnapMediaHub")
        .to_string();
    let version = status
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let username = status
        .get("user")
        .and_then(|u| u.get("username"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let is_admin = status
        .get("user")
        .and_then(|u| u.get("is_admin"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let stats = status.get("stats").cloned().unwrap_or(Value::Null);

    Ok(MediaHubProbeInfo {
        server_name,
        version,
        username,
        is_admin,
        stats,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_url_trims_and_validates() {
        assert_eq!(
            normalize_base_url("http://127.0.0.1:8620/").unwrap(),
            "http://127.0.0.1:8620"
        );
        assert_eq!(normalize_base_url("   ").unwrap(), DEFAULT_MEDIA_HUB_URL);
        assert!(normalize_base_url("ftp://127.0.0.1:8620").is_err());
    }
}
