use crate::contracts::{
    ComposioAppRecord, ComposioToolkitCatalogItem, ComposioToolkitSearchResult, McpToolInfo,
};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

pub const COMPOSIO_API_KEY_ALIAS: &str = "composio_api_key";

#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub slug: &'static str,
    pub display_name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
}

/// Curated popular Composio toolkits surfaced in the App Center even before API key setup.
pub fn curated_catalog() -> &'static [CatalogEntry] {
    &[
        CatalogEntry {
            slug: "gmail",
            display_name: "Gmail",
            category: "Messaging",
            description: "读取、搜索、草拟与发送 Gmail 邮件",
            icon: "📧",
        },
        CatalogEntry {
            slug: "googledrive",
            display_name: "Google Drive",
            category: "办公效率",
            description: "浏览、搜索与管理 Google Drive 云盘文件",
            icon: "📁",
        },
        CatalogEntry {
            slug: "googledocs",
            display_name: "Google Docs",
            category: "办公效率",
            description: "读取、创建与更新 Google Docs 文档",
            icon: "📝",
        },
        CatalogEntry {
            slug: "googlecalendar",
            display_name: "Google Calendar",
            category: "办公效率",
            description: "查看日程安排、创建会议与管理日历事件",
            icon: "📅",
        },
        CatalogEntry {
            slug: "github",
            display_name: "GitHub",
            category: "开发者工具",
            description: "管理仓库、Issue、Pull Request 与代码审查",
            icon: "🐙",
        },
        CatalogEntry {
            slug: "notion",
            display_name: "Notion",
            category: "办公效率",
            description: "检索与写入 Notion 页面、数据库与知识库",
            icon: "📓",
        },
        CatalogEntry {
            slug: "tavily",
            display_name: "Tavily",
            category: "分析与搜索",
            description: "实时联网搜索与结构化网页情报提取",
            icon: "🔎",
        },
        CatalogEntry {
            slug: "slack",
            display_name: "Slack",
            category: "Messaging",
            description: "向 Slack 频道发送消息、读取讨论与告警通知",
            icon: "💬",
        },
        CatalogEntry {
            slug: "telegram",
            display_name: "Telegram",
            category: "Messaging",
            description: "通过 Telegram 机器人收发消息与巡检播报",
            icon: "✈️",
        },
        CatalogEntry {
            slug: "linear",
            display_name: "Linear",
            category: "开发者工具",
            description: "创建与跟踪研发任务、缺陷与迭代进度",
            icon: "📐",
        },
        CatalogEntry {
            slug: "discord",
            display_name: "Discord",
            category: "社交",
            description: "发送频道通知、读取服务器消息与社群互动",
            icon: "🎮",
        },
        CatalogEntry {
            slug: "jira",
            display_name: "Jira",
            category: "开发者工具",
            description: "管理 Jira 工单、Sprint 看板与项目状态",
            icon: "📋",
        },
    ]
}

/// Merges persisted Composio app rows with the curated catalog so the App Center always shows
/// both connected accounts and popular one-click integrations.
pub fn merge_with_catalog(stored: Vec<ComposioAppRecord>) -> Vec<ComposioAppRecord> {
    let mut by_slug: HashMap<String, ComposioAppRecord> = stored
        .into_iter()
        .map(|a| (a.toolkit_slug.to_ascii_lowercase(), a))
        .collect();

    let now = Utc::now();
    let mut result = Vec::new();

    for entry in curated_catalog() {
        let slug = entry.slug.to_string();
        if let Some(mut rec) = by_slug.remove(&slug) {
            if rec.display_name.trim().is_empty() {
                rec.display_name = entry.display_name.into();
            }
            if rec.description.trim().is_empty() {
                rec.description = entry.description.into();
            }
            if rec.icon.trim().is_empty() {
                rec.icon = entry.icon.into();
            }
            result.push(rec);
        } else {
            result.push(ComposioAppRecord {
                toolkit_slug: slug,
                display_name: entry.display_name.into(),
                category: entry.category.into(),
                description: entry.description.into(),
                icon: entry.icon.into(),
                connected: false,
                connected_account_id: None,
                account_label: None,
                status: "disconnected".into(),
                allowed_bot_ids: Vec::new(),
                tools: Vec::new(),
                updated_at: now,
            });
        }
    }

    // Append any extra connected accounts from user's Composio project not in curated catalog
    let mut extras: Vec<ComposioAppRecord> = by_slug.into_values().collect();
    extras.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    result.extend(extras);

    // Sort connected apps first, then preserve order
    result.sort_by(|a, b| b.connected.cmp(&a.connected));
    result
}

fn build_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("build Composio HTTP client")
}

fn composio_headers(api_key: &str) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        HeaderName::from_static("x-api-key"),
        HeaderValue::from_str(api_key.trim()).context("invalid Composio API key header")?,
    );
    Ok(headers)
}

fn normalize_base(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        "https://backend.composio.dev/api/v3".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Fetches connected accounts from Composio REST API v3 and refreshes cached tool definitions
/// for every active toolkit while preserving local `allowed_bot_ids`.
pub async fn sync_accounts(
    base_url: &str,
    api_key: &str,
    existing: &[ComposioAppRecord],
) -> Result<Vec<ComposioAppRecord>> {
    let client = build_client()?;
    let base = normalize_base(base_url);
    let headers = composio_headers(api_key)?;

    let resp = client
        .get(format!("{base}/connected_accounts?limit=100"))
        .headers(headers.clone())
        .send()
        .await
        .context("请求 Composio connected_accounts 失败")?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = body.chars().take(300).collect();
        bail!("Composio API 返回 HTTP {}: {}", status.as_u16(), snippet);
    }

    let parsed: Value = serde_json::from_str(&body).context("解析 Composio 响应 JSON 失败")?;
    let items = parsed
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| parsed.as_array())
        .cloned()
        .unwrap_or_default();

    let existing_map: HashMap<String, &ComposioAppRecord> = existing
        .iter()
        .map(|a| (a.toolkit_slug.to_ascii_lowercase(), a))
        .collect();
    let catalog_map: HashMap<&str, &CatalogEntry> =
        curated_catalog().iter().map(|c| (c.slug, c)).collect();

    // Pick best account per toolkit_slug (prefer ACTIVE)
    let mut best_per_slug: HashMap<String, (String, String, Option<String>)> = HashMap::new();
    for item in items {
        let id = item
            .get("id")
            .or_else(|| item.get("nanoid"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            continue;
        }
        let slug = item
            .get("toolkit")
            .and_then(|t| t.get("slug"))
            .or_else(|| item.get("toolkit_slug"))
            .or_else(|| item.get("appName"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        if slug.is_empty() {
            continue;
        }
        let raw_status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("ACTIVE")
            .to_ascii_lowercase();
        let label = item
            .get("user_id")
            .or_else(|| item.get("entityId"))
            .and_then(Value::as_str)
            .map(|s| s.to_string());

        let replace = match best_per_slug.get(&slug) {
            None => true,
            Some((_, prev_status, _)) => prev_status != "active" && raw_status == "active",
        };
        if replace {
            best_per_slug.insert(slug, (id, raw_status, label));
        }
    }

    let now = Utc::now();
    let mut synced = Vec::new();

    for (slug, (acc_id, acc_status, label)) in &best_per_slug {
        let is_active = acc_status == "active";
        let prev = existing_map.get(slug).copied();
        let cat = catalog_map.get(slug.as_str()).copied();

        let tools = if is_active {
            fetch_toolkit_tools(&client, &base, &headers, slug)
                .await
                .unwrap_or_else(|_| prev.map(|p| p.tools.clone()).unwrap_or_default())
        } else {
            prev.map(|p| p.tools.clone()).unwrap_or_default()
        };

        synced.push(ComposioAppRecord {
            toolkit_slug: slug.clone(),
            display_name: cat
                .map(|c| c.display_name.to_string())
                .or_else(|| prev.map(|p| p.display_name.clone()))
                .unwrap_or_else(|| title_case(slug)),
            category: cat
                .map(|c| c.category.to_string())
                .or_else(|| prev.map(|p| p.category.clone()))
                .unwrap_or_else(|| "其他应用".into()),
            description: cat
                .map(|c| c.description.to_string())
                .or_else(|| prev.map(|p| p.description.clone()))
                .unwrap_or_else(|| format!("Composio {slug} 集成应用")),
            icon: cat
                .map(|c| c.icon.to_string())
                .or_else(|| prev.map(|p| p.icon.clone()))
                .unwrap_or_else(|| "🔌".into()),
            connected: is_active,
            connected_account_id: Some(acc_id.clone()),
            account_label: label.clone(),
            status: acc_status.clone(),
            allowed_bot_ids: prev.map(|p| p.allowed_bot_ids.clone()).unwrap_or_default(),
            tools,
            updated_at: now,
        });
    }

    // Mark previously stored apps that are no longer in Composio as disconnected (preserving bot grants)
    for prev in existing {
        let slug = prev.toolkit_slug.to_ascii_lowercase();
        if !best_per_slug.contains_key(&slug) {
            let mut copy = prev.clone();
            copy.connected = false;
            copy.connected_account_id = None;
            copy.status = "disconnected".into();
            copy.updated_at = now;
            synced.push(copy);
        }
    }

    Ok(synced)
}

fn classify_auth_mode(no_auth: bool, auth_schemes: &[String], managed_schemes: &[String]) -> String {
    if no_auth {
        return "no_auth".into();
    }
    if !managed_schemes.is_empty() {
        return "managed_oauth".into();
    }
    if auth_schemes
        .iter()
        .any(|s| s != "OAUTH2" && s != "OAUTH1" && s != "NO_AUTH")
    {
        return "custom_token".into();
    }
    if auth_schemes.iter().any(|s| s == "OAUTH2" || s == "OAUTH1") {
        return "custom_oauth".into();
    }
    "managed_oauth".into()
}

/// Queries Composio's official toolkit directory (`GET /api/v3/toolkits`) with optional
/// search/category/cursor pagination and merges local connection states.
pub async fn search_toolkits(
    base_url: &str,
    api_key: &str,
    search: Option<&str>,
    category: Option<&str>,
    limit: usize,
    cursor: Option<&str>,
    connected_apps: &[ComposioAppRecord],
) -> Result<ComposioToolkitSearchResult> {
    let client = build_client()?;
    let base = normalize_base(base_url);
    let headers = composio_headers(api_key)?;

    let mut params = vec![
        format!("limit={}", limit.clamp(1, 100)),
        "sort_by=usage".to_string(),
    ];
    if let Some(q) = search.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("search={}", urlencoding_simple(q)));
    }
    if let Some(cat) = category.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("category={}", urlencoding_simple(cat)));
    }
    if let Some(cur) = cursor.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("cursor={}", urlencoding_simple(cur)));
    }

    let url = format!("{base}/toolkits?{}", params.join("&"));
    let resp = client
        .get(&url)
        .headers(headers)
        .send()
        .await
        .context("查询 Composio 应用目录失败")?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let detail = extract_composio_error(&body);
        bail!(
            "Composio 应用目录查询失败 (HTTP {}): {}",
            status.as_u16(),
            detail
        );
    }

    let parsed: Value = serde_json::from_str(&body).context("解析 Composio 应用目录 JSON 失败")?;
    Ok(parse_toolkit_directory_response(&parsed, connected_apps))
}

fn parse_toolkit_directory_response(
    parsed: &Value,
    connected_apps: &[ComposioAppRecord],
) -> ComposioToolkitSearchResult {
    let connected_map: HashMap<String, &ComposioAppRecord> = connected_apps
        .iter()
        .map(|a| (a.toolkit_slug.to_ascii_lowercase(), a))
        .collect();

    let raw_items = parsed
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| parsed.as_array())
        .cloned()
        .unwrap_or_default();

    let mut items = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let slug = item
            .get("slug")
            .or_else(|| item.get("key"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if slug.is_empty() {
            continue;
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| title_case(&slug));
        let meta_obj = item.get("meta");
        let description = meta_obj
            .and_then(|m| m.get("description"))
            .or_else(|| item.get("description"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let logo = meta_obj
            .and_then(|m| m.get("logo"))
            .or_else(|| item.get("logo"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
            .map(String::from);
        let category = meta_obj
            .and_then(|m| m.get("categories"))
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("name").or_else(|| c.get("id")).or(Some(c)))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("其他应用")
            .to_string();

        let auth_meta = parse_toolkit_auth_meta(&item);
        let auth_mode = classify_auth_mode(
            auth_meta.no_auth,
            &auth_meta.auth_schemes,
            &auth_meta.managed_schemes,
        );
        let existing = connected_map.get(&slug).copied();

        items.push(ComposioToolkitCatalogItem {
            slug,
            name,
            description,
            category,
            logo,
            no_auth: auth_meta.no_auth,
            auth_mode,
            auth_schemes: auth_meta.auth_schemes,
            managed_schemes: auth_meta.managed_schemes,
            connected: existing.is_some_and(|a| a.connected),
            connected_account_id: existing.and_then(|a| a.connected_account_id.clone()),
        });
    }

    let next_cursor = parsed
        .get("next_cursor")
        .or_else(|| parsed.get("nextCursor"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    ComposioToolkitSearchResult { items, next_cursor }
}

async fn fetch_toolkit_tools(
    client: &reqwest::Client,
    base: &str,
    headers: &HeaderMap,
    toolkit_slug: &str,
) -> Result<Vec<McpToolInfo>> {
    let resp = client
        .get(format!(
            "{base}/tools?toolkit_slug={}&limit=20",
            urlencoding_simple(toolkit_slug)
        ))
        .headers(headers.clone())
        .send()
        .await?;
    if !resp.status().is_success() {
        bail!("fetch tools HTTP {}", resp.status().as_u16());
    }
    let val: Value = resp.json().await?;
    let items = val
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| val.as_array())
        .cloned()
        .unwrap_or_default();

    let mut out = Vec::new();
    for item in items {
        let Some(slug) = item
            .get("slug")
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let desc = item
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let schema = item
            .get("input_parameters")
            .or_else(|| item.get("parameters"))
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        out.push(McpToolInfo {
            name: slug.to_string(),
            description: desc,
            input_schema: schema,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Default)]
struct ToolkitAuthMeta {
    no_auth: bool,
    auth_schemes: Vec<String>,
    managed_schemes: Vec<String>,
}

fn parse_string_array(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn parse_toolkit_auth_meta(val: &Value) -> ToolkitAuthMeta {
    let no_auth = val
        .get("no_auth")
        .or_else(|| val.get("noAuth"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let auth_schemes = parse_string_array(
        val.get("auth_schemes")
            .or_else(|| val.get("authSchemes")),
    );
    let managed_schemes = parse_string_array(
        val.get("composio_managed_auth_schemes")
            .or_else(|| val.get("composioManagedAuthSchemes")),
    );
    ToolkitAuthMeta {
        no_auth,
        auth_schemes,
        managed_schemes,
    }
}

fn pick_best_auth_config_id(val: &Value, slug: &str) -> Option<String> {
    let arr = val
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| val.as_array())?;
    let mut fallback: Option<String> = None;
    for item in arr {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        if id.trim().is_empty() {
            continue;
        }
        let item_slug = item
            .get("toolkit")
            .and_then(|t| t.get("slug"))
            .or_else(|| item.get("toolkit_slug"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase());
        if let Some(ref s) = item_slug
            && s != slug
        {
            continue;
        }
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("ENABLED")
            .to_ascii_uppercase();
        if status == "ENABLED" || status == "ACTIVE" {
            return Some(id.to_string());
        }
        if fallback.is_none() && status != "DELETED" {
            fallback = Some(id.to_string());
        }
    }
    fallback
}

fn extract_composio_error(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        for ptr in [
            "/error/message",
            "/message",
            "/error/details",
            "/detail",
            "/error",
        ] {
            if let Some(s) = v.pointer(ptr).and_then(Value::as_str) {
                let t = s.trim();
                if !t.is_empty() {
                    return t.chars().take(240).collect();
                }
            }
        }
    }
    body.trim().chars().take(240).collect()
}

fn extract_auth_config_id_from_create(v: &Value) -> Option<String> {
    v.get("auth_config")
        .and_then(|c| c.get("id"))
        .or_else(|| v.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
}

/// Plans ordered `POST /auth_configs` payloads based on the toolkit's declared auth schemes.
/// - Toolkits with Composio-managed auth try `use_composio_managed_auth` first.
/// - Token / API-key toolkits (e.g. Telegram, Tavily, News API) create `use_custom_auth`
///   with the appropriate `auth_scheme` (API_KEY / BEARER_TOKEN / BASIC / etc.) so Composio
///   can issue a hosted Connect Link form for the user to enter their Bot Token / API Key.
fn plan_auth_config_attempts(slug: &str, meta: Option<&ToolkitAuthMeta>) -> Vec<Value> {
    let mut attempts = Vec::new();
    let mut tried_schemes: Vec<String> = Vec::new();

    let push_custom = |attempts: &mut Vec<Value>, tried: &mut Vec<String>, scheme: &str| {
        let up = scheme.trim().to_ascii_uppercase();
        if up.is_empty() || up == "OAUTH2" || up == "OAUTH1" || up == "NO_AUTH" {
            return;
        }
        if tried.iter().any(|s| s == &up) {
            return;
        }
        tried.push(up.clone());
        attempts.push(json!({
            "toolkit": { "slug": slug },
            "auth_config": {
                "type": "use_custom_auth",
                "auth_scheme": up,
                "name": format!("{} Auth", title_case(slug)),
                "credentials": {}
            }
        }));
    };

    match meta {
        Some(m) => {
            if !m.managed_schemes.is_empty() {
                attempts.push(json!({
                    "toolkit": { "slug": slug },
                    "auth_config": {
                        "type": "use_composio_managed_auth"
                    }
                }));
            }
            // Prefer API_KEY / BEARER_TOKEN / BASIC in order for non-OAuth toolkits (e.g., Telegram)
            for preferred in ["API_KEY", "BEARER_TOKEN", "BASIC", "BASIC_WITH_JWT", "CALCOM_AUTH"] {
                if m.auth_schemes.iter().any(|s| s == preferred) {
                    push_custom(&mut attempts, &mut tried_schemes, preferred);
                }
            }
            for other in &m.auth_schemes {
                push_custom(&mut attempts, &mut tried_schemes, other);
            }
            // If toolkit metadata listed no custom schemes and no managed schemes, still try managed + API_KEY
            if attempts.is_empty() && !m.no_auth {
                attempts.push(json!({
                    "toolkit": { "slug": slug },
                    "auth_config": {
                        "type": "use_composio_managed_auth"
                    }
                }));
                push_custom(&mut attempts, &mut tried_schemes, "API_KEY");
                push_custom(&mut attempts, &mut tried_schemes, "BEARER_TOKEN");
            }
        }
        None => {
            // Fallback when `/toolkits/{slug}` lookup failed: try managed auth, then API_KEY / BEARER_TOKEN
            attempts.push(json!({
                "toolkit": { "slug": slug },
                "auth_config": {
                    "type": "use_composio_managed_auth"
                }
            }));
            push_custom(&mut attempts, &mut tried_schemes, "API_KEY");
            push_custom(&mut attempts, &mut tried_schemes, "BEARER_TOKEN");
        }
    }

    attempts
}

async fn fetch_toolkit_auth_meta(
    client: &reqwest::Client,
    base: &str,
    headers: &HeaderMap,
    slug: &str,
) -> Option<ToolkitAuthMeta> {
    let resp = client
        .get(format!("{base}/toolkits/{}", urlencoding_simple(slug)))
        .headers(headers.clone())
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    Some(parse_toolkit_auth_meta(&val))
}

/// Initiates an OAuth or API-Key/Token hosted connection link for a Composio toolkit
/// and returns `(redirect_url, connected_account_id)`.
pub async fn initiate_connection(
    base_url: &str,
    api_key: &str,
    entity_id: &str,
    toolkit_slug: &str,
    callback_url: Option<&str>,
) -> Result<(String, Option<String>)> {
    let client = build_client()?;
    let base = normalize_base(base_url);
    let headers = composio_headers(api_key)?;
    let slug = toolkit_slug.trim().to_ascii_lowercase();

    // Step 1: Find existing enabled auth_config for this toolkit
    let cfg_resp = client
        .get(format!(
            "{base}/auth_configs?toolkit_slug={}",
            urlencoding_simple(&slug)
        ))
        .headers(headers.clone())
        .send()
        .await
        .context("查询 Composio auth_configs 失败")?;

    let mut auth_config_id: Option<String> = None;
    if cfg_resp.status().is_success()
        && let Ok(v) = cfg_resp.json::<Value>().await
    {
        auth_config_id = pick_best_auth_config_id(&v, &slug);
    }

    // Step 2: Inspect toolkit auth schemes & create an appropriate auth_config if missing
    let mut last_create_err: Option<String> = None;
    let mut toolkit_meta: Option<ToolkitAuthMeta> = None;
    if auth_config_id.is_none() {
        toolkit_meta = fetch_toolkit_auth_meta(&client, &base, &headers, &slug).await;
        if toolkit_meta.as_ref().is_some_and(|m| m.no_auth) {
            bail!("`{slug}` 为免授权应用，无需 OAuth 连接，直接在 Composio 中启用后刷新即可使用");
        }
        let attempts = plan_auth_config_attempts(&slug, toolkit_meta.as_ref());
        for payload in attempts {
            let create_resp = client
                .post(format!("{base}/auth_configs"))
                .headers(headers.clone())
                .json(&payload)
                .send()
                .await
                .context("创建 Composio auth_config 失败")?;
            let status = create_resp.status();
            let text = create_resp.text().await.unwrap_or_default();
            if status.is_success()
                && let Ok(v) = serde_json::from_str::<Value>(&text)
                && let Some(id) = extract_auth_config_id_from_create(&v)
            {
                auth_config_id = Some(id);
                break;
            }
            let detail = extract_composio_error(&text);
            last_create_err = Some(if detail.is_empty() {
                format!("HTTP {}", status.as_u16())
            } else {
                format!("HTTP {}: {}", status.as_u16(), detail)
            });
        }
    }

    let Some(ac_id) = auth_config_id else {
        let oauth_only = toolkit_meta.as_ref().is_some_and(|m| {
            m.managed_schemes.is_empty()
                && !m.auth_schemes.is_empty()
                && m.auth_schemes
                    .iter()
                    .all(|s| s == "OAUTH2" || s == "OAUTH1")
        });
        if oauth_only {
            bail!(
                "`{slug}` 不支持 Composio 托管 OAuth，需要先在 Composio 控制台为 `{slug}` 创建自定义 OAuth Auth Config（填入 Client ID / Secret），然后再回来点击连接"
            );
        }
        if let Some(detail) = last_create_err {
            bail!(
                "无法自动创建 `{slug}` 的 Composio Auth Config（{detail}），请先在 Composio 控制台为该应用创建 Auth Config 后重试"
            );
        }
        bail!(
            "未找到或无法自动创建 `{slug}` 的 Composio Auth Config，请先在 Composio 控制台启用该应用"
        );
    };

    // Step 3: Request hosted Connect Link (supports both OAuth redirect and API-Key/Bot-Token input form)
    let mut link_body = json!({
        "auth_config_id": ac_id,
        "user_id": entity_id,
    });
    if let Some(cb) = callback_url.filter(|s| !s.trim().is_empty()) {
        link_body["callback_url"] = json!(cb.trim());
    }

    let link_resp = client
        .post(format!("{base}/connected_accounts/link"))
        .headers(headers)
        .json(&link_body)
        .send()
        .await
        .context("请求 Composio 授权连接链接失败")?;

    let status = link_resp.status();
    let text = link_resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let detail = extract_composio_error(&text);
        bail!(
            "发起 Composio 授权失败 (HTTP {}): {}",
            status.as_u16(),
            detail
        );
    }

    let val: Value = serde_json::from_str(&text).context("解析 Composio 授权链接响应失败")?;
    let redirect_url = val
        .get("redirect_url")
        .or_else(|| val.get("redirectUrl"))
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .context("Composio 未返回授权跳转链接")?;
    let acc_id = val
        .get("connected_account_id")
        .or_else(|| val.get("id"))
        .and_then(Value::as_str)
        .map(|s| s.to_string());

    Ok((redirect_url, acc_id))
}

/// Disconnects (deletes) a connected account in Composio.
pub async fn disconnect_account(
    base_url: &str,
    api_key: &str,
    connected_account_id: &str,
) -> Result<()> {
    let client = build_client()?;
    let base = normalize_base(base_url);
    let headers = composio_headers(api_key)?;

    let resp = client
        .delete(format!(
            "{base}/connected_accounts/{}",
            urlencoding_simple(connected_account_id)
        ))
        .headers(headers)
        .send()
        .await
        .context("断开 Composio 连接失败")?;

    let status = resp.status();
    if !status.is_success() && status.as_u16() != 404 {
        let text = resp.text().await.unwrap_or_default();
        let snippet: String = text.chars().take(240).collect();
        bail!("断开 Composio 账户失败 (HTTP {}): {}", status.as_u16(), snippet);
    }
    Ok(())
}

/// Executes a Composio tool via `POST /api/v3/tools/execute/{tool_slug}`.
pub async fn execute_tool(
    base_url: &str,
    api_key: &str,
    tool_slug: &str,
    connected_account_id: &str,
    entity_id: &str,
    arguments: Value,
) -> Result<String> {
    let client = build_client()?;
    let base = normalize_base(base_url);
    let headers = composio_headers(api_key)?;

    let body = json!({
        "connected_account_id": connected_account_id,
        "user_id": entity_id,
        "version": "latest",
        "arguments": if arguments.is_object() { arguments } else { json!({}) }
    });

    let resp = client
        .post(format!(
            "{base}/tools/execute/{}",
            urlencoding_simple(tool_slug)
        ))
        .headers(headers)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("调用 Composio 工具 `{tool_slug}` 失败"))?;

    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        bail!(
            "Composio 工具 `{tool_slug}` 返回 HTTP {}: {}",
            status.as_u16(),
            snippet
        );
    }

    let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    if parsed.get("successful").and_then(Value::as_bool) == Some(false) {
        let err = parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Composio tool execution returned successful=false");
        bail!("Composio 工具 `{tool_slug}` 执行失败: {err}");
    }

    Ok(serde_json::to_string_pretty(&parsed).unwrap_or(text))
}

/// Generates an LLM-safe function name (`[a-zA-Z0-9_-]`, <= 64 chars) for a Composio tool.
pub fn qualified_tool_name(tool_slug: &str) -> String {
    let clean: String = tool_slug
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut full = format!("composio_{clean}");
    if full.len() > 64 {
        full.truncate(64);
    }
    full
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(f) => f.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

fn urlencoding_simple(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::sync::{Arc, Mutex};

    #[test]
    fn plans_custom_api_key_auth_for_telegram_instead_of_managed_oauth() {
        let meta = parse_toolkit_auth_meta(&json!({
            "slug": "telegram",
            "auth_schemes": ["API_KEY", "BEARER_TOKEN"],
            "composio_managed_auth_schemes": []
        }));
        let attempts = plan_auth_config_attempts("telegram", Some(&meta));
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[0]["auth_config"]["type"], "use_custom_auth");
        assert_eq!(attempts[0]["auth_config"]["auth_scheme"], "API_KEY");
        assert_eq!(attempts[1]["auth_config"]["auth_scheme"], "BEARER_TOKEN");
    }

    #[test]
    fn plans_managed_auth_first_for_oauth_toolkits() {
        let meta = parse_toolkit_auth_meta(&json!({
            "slug": "github",
            "auth_schemes": ["OAUTH2", "API_KEY"],
            "composio_managed_auth_schemes": ["OAUTH2"]
        }));
        let attempts = plan_auth_config_attempts("github", Some(&meta));
        assert_eq!(attempts.len(), 2);
        assert_eq!(
            attempts[0]["auth_config"]["type"],
            "use_composio_managed_auth"
        );
        assert_eq!(attempts[1]["auth_config"]["type"], "use_custom_auth");
        assert_eq!(attempts[1]["auth_config"]["auth_scheme"], "API_KEY");
    }

    #[test]
    fn picks_enabled_matching_auth_config() {
        let resp = json!({
            "items": [
                { "id": "ac_other", "status": "ENABLED", "toolkit": { "slug": "slack" } },
                { "id": "ac_disabled", "status": "DISABLED", "toolkit": { "slug": "telegram" } },
                { "id": "ac_enabled", "status": "ENABLED", "toolkit": { "slug": "telegram" } }
            ]
        });
        assert_eq!(
            pick_best_auth_config_id(&resp, "telegram").as_deref(),
            Some("ac_enabled")
        );
    }

    #[tokio::test]
    async fn initiate_connection_auto_creates_telegram_custom_auth_and_returns_link() {
        let seen_create_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen_create_bodies);

        let app = Router::new()
            .route(
                "/api/v3/auth_configs",
                get(|| async { Json(json!({ "items": [] })) }).post(move |Json(body): Json<Value>| {
                    let seen = Arc::clone(&seen_clone);
                    async move {
                        seen.lock().unwrap().push(body.clone());
                        if body["auth_config"]["type"] == "use_custom_auth"
                            && body["auth_config"]["auth_scheme"] == "API_KEY"
                        {
                            (
                                axum::http::StatusCode::CREATED,
                                Json(json!({ "auth_config": { "id": "ac_tg_123" } })),
                            )
                        } else {
                            (
                                axum::http::StatusCode::BAD_REQUEST,
                                Json(json!({ "error": { "message": "Managed auth not supported for telegram" } })),
                            )
                        }
                    }
                }),
            )
            .route(
                "/api/v3/toolkits/telegram",
                get(|| async {
                    Json(json!({
                        "slug": "telegram",
                        "auth_schemes": ["API_KEY"],
                        "composio_managed_auth_schemes": []
                    }))
                }),
            )
            .route(
                "/api/v3/connected_accounts/link",
                post(|Json(body): Json<Value>| async move {
                    assert_eq!(body["auth_config_id"], "ac_tg_123");
                    Json(json!({
                        "redirect_url": "https://connect.composio.dev/link/ln_tg_ok",
                        "connected_account_id": "ca_tg_999"
                    }))
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let (url, acc_id) = initiate_connection(
            &format!("http://{addr}/api/v3"),
            "test-key",
            "default",
            "telegram",
            Some("http://nas.local:18789/"),
        )
        .await
        .unwrap();

        server.abort();

        assert_eq!(url, "https://connect.composio.dev/link/ln_tg_ok");
        assert_eq!(acc_id.as_deref(), Some("ca_tg_999"));
        let created = seen_create_bodies.lock().unwrap();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0]["auth_config"]["type"], "use_custom_auth");
        assert_eq!(created[0]["auth_config"]["auth_scheme"], "API_KEY");
    }

    #[test]
    fn parses_toolkit_directory_and_classifies_auth_modes() {
        let resp = json!({
            "items": [
                {
                    "slug": "github",
                    "name": "GitHub",
                    "auth_schemes": ["OAUTH2"],
                    "composio_managed_auth_schemes": ["OAUTH2"],
                    "meta": { "description": "Code hosting", "categories": [{"name": "Developer Tools"}] }
                },
                {
                    "slug": "telegram",
                    "name": "Telegram",
                    "auth_schemes": ["API_KEY"],
                    "composio_managed_auth_schemes": [],
                    "meta": { "description": "Messaging bot" }
                },
                {
                    "slug": "hackernews",
                    "name": "Hacker News",
                    "no_auth": true,
                    "auth_schemes": [],
                    "composio_managed_auth_schemes": []
                }
            ],
            "next_cursor": "cur_2"
        });
        let parsed = parse_toolkit_directory_response(&resp, &[]);
        assert_eq!(parsed.next_cursor.as_deref(), Some("cur_2"));
        assert_eq!(parsed.items.len(), 3);
        assert_eq!(parsed.items[0].auth_mode, "managed_oauth");
        assert_eq!(parsed.items[1].auth_mode, "custom_token");
        assert_eq!(parsed.items[2].auth_mode, "no_auth");
    }
}
