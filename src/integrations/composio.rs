use crate::contracts::{ComposioAppRecord, McpToolInfo};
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

/// Initiates an OAuth connection link for a Composio toolkit and returns `(redirect_url, connected_account_id)`.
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

    // Step 1: Find existing auth_config for this toolkit, or create a Composio-managed one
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
        && let Some(arr) = v.get("items").and_then(Value::as_array).or_else(|| v.as_array())
    {
        for item in arr {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                auth_config_id = Some(id.to_string());
                break;
            }
        }
    }

    if auth_config_id.is_none() {
        let create_resp = client
            .post(format!("{base}/auth_configs"))
            .headers(headers.clone())
            .json(&json!({
                "toolkit": { "slug": slug },
                "auth_config": {
                    "type": "use_composio_managed_auth"
                }
            }))
            .send()
            .await
            .context("创建 Composio auth_config 失败")?;
        if create_resp.status().is_success()
            && let Ok(v) = create_resp.json::<Value>().await
        {
            auth_config_id = v
                .get("auth_config")
                .and_then(|c| c.get("id"))
                .or_else(|| v.get("id"))
                .and_then(Value::as_str)
                .map(|s| s.to_string());
        }
    }

    let Some(ac_id) = auth_config_id else {
        bail!("未找到或无法自动创建 `{slug}` 的 Composio Auth Config，请先在 Composio 控制台启用该应用");
    };

    // Step 2: Request hosted auth link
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
        .context("请求 Composio OAuth 连接链接失败")?;

    let status = link_resp.status();
    let text = link_resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        bail!("发起 Composio 授权失败 (HTTP {}): {}", status.as_u16(), snippet);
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
