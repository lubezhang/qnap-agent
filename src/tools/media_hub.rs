//! Built-in QnapMediaHub MCP tools:
//! Connects over HTTP REST API to the local/LAN QnapMediaHub QPKG plugin
//! without touching its SQLite database directly.

use crate::contracts::{ToolRisk, ToolSpec};
use crate::integrations::media_hub::{
    self, MEDIA_HUB_TOKEN_ALIAS, get_json, normalize_base_url, post_json,
};
use crate::storage::core_repo;
use crate::tools::{Tool, ToolContext, ToolOutput};
use anyhow::{Result, bail};
use async_trait::async_trait;
use serde_json::{Value, json};

pub const MEDIA_HUB_TOOL_NAMES: &[&str] = &[
    "media_hub_overview",
    "media_hub_libraries",
    "media_hub_search",
    "media_hub_detail",
    "media_hub_scan",
    "media_hub_audit",
    "media_hub_metadata_search",
    "media_hub_rematch",
    "media_hub_subtitles",
];

fn load_connection(ctx: &ToolContext) -> Result<(String, String)> {
    let cfg = ctx
        .storage
        .with_core_read(core_repo::get_media_hub_config)
        .unwrap_or_default();
    let token = ctx
        .vault
        .get_secret(MEDIA_HUB_TOKEN_ALIAS)?
        .map(|z| z.to_string())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "尚未连接 QnapMediaHub 媒体服务插件。请先在「应用中心 → MCP 服务 → QnapMediaHub 媒体服务 MCP」中配置服务地址并登录/填入访问令牌。"
            )
        })?;
    let base_url = normalize_base_url(&cfg.base_url)?;
    Ok((base_url, token))
}

fn validate_path_segment(label: &str, raw: &str) -> Result<String> {
    let s = raw.trim();
    if s.is_empty() {
        bail!("{label} 不能为空");
    }
    if s.contains('/') || s.contains('\\') || s.contains("..") || s.contains('?') || s.contains('#')
    {
        bail!("{label} 包含非法字符");
    }
    Ok(s.to_string())
}

fn render_compact_json(val: &Value, max_chars: usize) -> String {
    let pretty = serde_json::to_string_pretty(val).unwrap_or_else(|_| val.to_string());
    if pretty.chars().count() <= max_chars {
        return pretty;
    }
    let truncated: String = pretty.chars().take(max_chars).collect();
    format!("{truncated}\n... (已截断，请缩小查询范围或分页查看)")
}

// ---------------------------------------------------------------------------
// 1. media_hub_overview
// ---------------------------------------------------------------------------

pub struct MediaHubOverviewTool;

#[async_trait]
impl Tool for MediaHubOverviewTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "media_hub_overview".into(),
            description: "获取 QnapMediaHub 媒体服务运行概览：版本、媒体库统计（电影/剧集/分集/合集/播放列表）、当前活跃播放会话、近期扫描任务、告警与缓存空间占用。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "days": {
                        "type": "integer",
                        "description": "仪表盘播放趋势统计天数（1~90，默认 7）"
                    }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let days = args
            .get("days")
            .and_then(Value::as_u64)
            .unwrap_or(7)
            .clamp(1, 90);
        // Try full admin dashboard first; fall back to /api/admin/status for non-admin tokens
        let res = match get_json(
            &base_url,
            &token,
            "/api/admin/dashboard",
            &[("days", days.to_string())],
        )
        .await
        {
            Ok(v) => v,
            Err(_) => get_json(&base_url, &token, "/api/admin/status", &[]).await?,
        };
        Ok(ToolOutput::plain(render_compact_json(&res, 12000)))
    }
}

// ---------------------------------------------------------------------------
// 2. media_hub_libraries
// ---------------------------------------------------------------------------

pub struct MediaHubLibrariesTool;

#[async_trait]
impl Tool for MediaHubLibrariesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "media_hub_libraries".into(),
            description: "列出 QnapMediaHub 中的所有媒体库（包含 library_id、名称、媒体类型 movie/tv/other、挂载目录路径、刮削语言与启用状态）。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {}
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let res = get_json(&base_url, &token, "/api/admin/libraries", &[]).await?;
        Ok(ToolOutput::plain(render_compact_json(&res, 12000)))
    }
}

// ---------------------------------------------------------------------------
// 3. media_hub_search
// ---------------------------------------------------------------------------

pub struct MediaHubSearchTool;

#[async_trait]
impl Tool for MediaHubSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "media_hub_search".into(),
            description: "在 QnapMediaHub 媒体库中搜索或筛选电影、剧集或单集。支持关键词、媒体库 ID、类型、演员、流派、已看/未看/收藏状态筛选及分页。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "q": { "type": "string", "description": "片名或关键词" },
                    "library_id": { "type": "string", "description": "限定某个媒体库 ID（可先调用 media_hub_libraries 获取）" },
                    "types": { "type": "string", "description": "条目类型，逗号分隔，如 Movie,Series 或 Episode（默认 Movie,Series）" },
                    "person": { "type": "string", "description": "按演员或导演姓名筛选" },
                    "genre": { "type": "string", "description": "按类型标签筛选，如 科幻、动作" },
                    "played": { "type": "boolean", "description": "仅查看已看条目" },
                    "unplayed": { "type": "boolean", "description": "仅查看未看条目" },
                    "favorite": { "type": "boolean", "description": "仅查看收藏条目" },
                    "sort_by": { "type": "string", "description": "排序字段，如 DateCreated、PremiereDate、SortName、CommunityRating" },
                    "sort_order": { "type": "string", "enum": ["asc", "desc"], "description": "排序方向" },
                    "limit": { "type": "integer", "description": "返回条数上限（默认 25，最大 100）" },
                    "offset": { "type": "integer", "description": "分页偏移量（默认 0）" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let mut query: Vec<(&str, String)> = Vec::new();
        for key in ["q", "library_id", "types", "person", "genre", "sort_by", "sort_order"] {
            if let Some(v) = args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                query.push((key, v.to_string()));
            }
        }
        for key in ["played", "unplayed", "favorite"] {
            if args.get(key).and_then(Value::as_bool) == Some(true) {
                query.push((key, "true".to_string()));
            }
        }
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(25)
            .clamp(1, 100);
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
        query.push(("limit", limit.to_string()));
        query.push(("offset", offset.to_string()));

        let res = get_json(&base_url, &token, "/api/admin/media", &query).await?;
        let total = res.get("total").and_then(Value::as_u64).unwrap_or(0);
        let items = res
            .get("items")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|item| {
                        json!({
                            "id": item.get("id"),
                            "library_id": item.get("library_id"),
                            "item_type": item.get("item_type"),
                            "title": item.get("title"),
                            "original_title": item.get("original_title"),
                            "year": item.get("year"),
                            "rating": item.get("rating"),
                            "tmdb_id": item.get("tmdb_id"),
                            "imdb_id": item.get("imdb_id"),
                            "played": item.get("played"),
                            "is_favorite": item.get("is_favorite"),
                            "genres": item.get("genres"),
                            "path": item.get("path"),
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let summary = json!({
            "total": total,
            "offset": offset,
            "returned": items.len(),
            "items": items,
        });
        Ok(ToolOutput::plain(render_compact_json(&summary, 14000)))
    }
}

// ---------------------------------------------------------------------------
// 4. media_hub_detail
// ---------------------------------------------------------------------------

pub struct MediaHubDetailTool;

#[async_trait]
impl Tool for MediaHubDetailTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "media_hub_detail".into(),
            description: "查询 QnapMediaHub 中单部电影/剧集/分集的完整元数据详情，包括剧情简介、演员、物理文件路径、音视频轨道信息及字幕概况。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "required": ["media_id"],
                "properties": {
                    "media_id": { "type": "string", "description": "媒体条目 ID（来自 media_hub_search 或 media_hub_audit）" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let media_id = validate_path_segment(
            "media_id",
            args.get("media_id").and_then(Value::as_str).unwrap_or(""),
        )?;
        let path = format!("/api/admin/media/{media_id}");
        let res = get_json(&base_url, &token, &path, &[]).await?;
        Ok(ToolOutput::plain(render_compact_json(&res, 14000)))
    }
}

// ---------------------------------------------------------------------------
// 5. media_hub_scan
// ---------------------------------------------------------------------------

pub struct MediaHubScanTool;

#[async_trait]
impl Tool for MediaHubScanTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "media_hub_scan".into(),
            description: "触发 QnapMediaHub 扫描媒体库以入库新下载或移动后的影视文件。支持全库扫描、指定媒体库扫描，或仅针对单个子目录执行快速增量路径扫描。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "properties": {
                    "library_id": { "type": "string", "description": "可选：指定要扫描的媒体库 ID；留空则扫描所有媒体库" },
                    "sub_path": { "type": "string", "description": "可选：配合 library_id 使用，仅增量扫描该子目录路径（速度最快、不唤醒无关目录）" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let library_id = args
            .get("library_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let sub_path = args
            .get("sub_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (res, tag) = match (library_id, sub_path) {
            (Some(lid), Some(sp)) => {
                let lid = validate_path_segment("library_id", lid)?;
                let path = format!("/api/admin/libraries/{lid}/scan-path");
                let v = post_json(&base_url, &token, &path, Some(json!({ "path": sp }))).await?;
                (v, format!("media_hub:scan_path:{lid}"))
            }
            (Some(lid), None) => {
                let lid = validate_path_segment("library_id", lid)?;
                let path = format!("/api/admin/libraries/{lid}/scan");
                let v = post_json(&base_url, &token, &path, None).await?;
                (v, format!("media_hub:scan_library:{lid}"))
            }
            (None, _) => {
                let v = post_json(&base_url, &token, "/api/admin/scan", None).await?;
                (v, "media_hub:scan_all".to_string())
            }
        };

        Ok(ToolOutput {
            content: render_compact_json(&res, 10000),
            outward_tag: Some(tag),
            undo_id: None,
        })
    }
}

// ---------------------------------------------------------------------------
// 6. media_hub_audit
// ---------------------------------------------------------------------------

pub struct MediaHubAuditTool;

#[async_trait]
impl Tool for MediaHubAuditTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "media_hub_audit".into(),
            description: "执行 QnapMediaHub 媒体库健康体检，排查未匹配元数据、缺失海报、缺失文件、重复条目或未探测音视频轨道的条目。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "library_id": { "type": "string", "description": "可选：限定媒体库 ID" },
                    "tab": {
                        "type": "string",
                        "description": "体检维度（如 unmatched、missing_poster、duplicates、unprobed、missing_files、trashed，默认 unmatched）"
                    },
                    "limit": { "type": "integer", "description": "返回条数上限（默认 30，最大 100）" },
                    "offset": { "type": "integer", "description": "分页偏移量（默认 0）" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(lid) = args
            .get("library_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("library_id", lid.to_string()));
        }
        let tab = args
            .get("tab")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unmatched");
        query.push(("tab", tab.to_string()));
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(30)
            .clamp(1, 100);
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
        query.push(("limit", limit.to_string()));
        query.push(("offset", offset.to_string()));

        let res = get_json(&base_url, &token, "/api/admin/audit", &query).await?;
        Ok(ToolOutput::plain(render_compact_json(&res, 14000)))
    }
}

// ---------------------------------------------------------------------------
// 7. media_hub_metadata_search
// ---------------------------------------------------------------------------

pub struct MediaHubMetadataSearchTool;

#[async_trait]
impl Tool for MediaHubMetadataSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "media_hub_metadata_search".into(),
            description: "通过 QnapMediaHub 元数据代理（Plex/TMDB/公开聚合源）按片名和年份搜索影视候选元数据，获取 TMDB ID 以便修复错误匹配。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "required": ["q"],
                "properties": {
                    "q": { "type": "string", "description": "要搜索的电影或剧集片名" },
                    "media_type": { "type": "string", "enum": ["movie", "tv"], "description": "媒体类型（movie 或 tv，默认 movie）" },
                    "year": { "type": "integer", "description": "可选：发行年份，提高匹配准确度" },
                    "agent": { "type": "string", "description": "可选：指定刮削源 auto / tmdb / plex / public（默认 auto）" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let q = args
            .get("q")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("q（片名）不能为空"))?;
        let mut query = vec![("q", q.to_string())];
        if let Some(mt) = args
            .get("media_type")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("type", mt.to_string()));
        }
        if let Some(y) = args.get("year").and_then(Value::as_i64) {
            query.push(("year", y.to_string()));
        }
        if let Some(agent) = args
            .get("agent")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("agent", agent.to_string()));
        }

        let res = get_json(&base_url, &token, "/api/admin/metadata/search", &query).await?;
        Ok(ToolOutput::plain(render_compact_json(&res, 12000)))
    }
}

// ---------------------------------------------------------------------------
// 8. media_hub_rematch
// ---------------------------------------------------------------------------

pub struct MediaHubRematchTool;

#[async_trait]
impl Tool for MediaHubRematchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "media_hub_rematch".into(),
            description: "为 QnapMediaHub 中的媒体条目修复匹配（指定 tmdb_id 重新拉取元数据与海报），或仅刷新现有元数据。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "required": ["media_id"],
                "properties": {
                    "media_id": { "type": "string", "description": "媒体条目 ID" },
                    "tmdb_id": { "type": "string", "description": "可选：目标 TMDB ID（来自 media_hub_metadata_search）；提供时执行重新匹配，留空时仅执行元数据刷新" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let media_id = validate_path_segment(
            "media_id",
            args.get("media_id").and_then(Value::as_str).unwrap_or(""),
        )?;
        let tmdb_id = args
            .get("tmdb_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (res, tag) = if let Some(tid) = tmdb_id {
            let path = format!("/api/admin/media/{media_id}/rematch");
            let v = post_json(&base_url, &token, &path, Some(json!({ "tmdb_id": tid }))).await?;
            (v, format!("media_hub:rematch:{media_id}:{tid}"))
        } else {
            let path = format!("/api/admin/media/{media_id}/refresh");
            let v = post_json(&base_url, &token, &path, None).await?;
            (v, format!("media_hub:refresh:{media_id}"))
        };

        Ok(ToolOutput {
            content: render_compact_json(&res, 10000),
            outward_tag: Some(tag),
            undo_id: None,
        })
    }
}

// ---------------------------------------------------------------------------
// 9. media_hub_subtitles
// ---------------------------------------------------------------------------

pub struct MediaHubSubtitlesTool;

#[async_trait]
impl Tool for MediaHubSubtitlesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "media_hub_subtitles".into(),
            description: "查询指定电影/剧集的中文字幕覆盖概况（action='summary'），或启动批量中文字幕在线搜索与自动下载任务（action='batch_download'）。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "required": ["media_id"],
                "properties": {
                    "media_id": { "type": "string", "description": "电影、剧集或季条目 ID" },
                    "action": {
                        "type": "string",
                        "enum": ["summary", "batch_download"],
                        "description": "操作类型：summary（查看覆盖概况，默认）或 batch_download（启动后台批量下载中文字幕）"
                    },
                    "skip_existing": {
                        "type": "boolean",
                        "description": "batch_download 时是否跳过已有中文字幕的视频（默认 true）"
                    }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let media_id = validate_path_segment(
            "media_id",
            args.get("media_id").and_then(Value::as_str).unwrap_or(""),
        )?;
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("summary");

        match action {
            "summary" => {
                let path = format!("/api/admin/media/{media_id}/subtitles/summary");
                let res = get_json(&base_url, &token, &path, &[]).await?;
                Ok(ToolOutput::plain(render_compact_json(&res, 12000)))
            }
            "batch_download" => {
                let skip_existing = args
                    .get("skip_existing")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let path = format!("/api/admin/media/{media_id}/subtitles/batch-download");
                let res = post_json(
                    &base_url,
                    &token,
                    &path,
                    Some(json!({
                        "skip_existing": skip_existing,
                        "trigger_source": "qnap-agent-mcp"
                    })),
                )
                .await?;
                Ok(ToolOutput {
                    content: render_compact_json(&res, 10000),
                    outward_tag: Some(format!("media_hub:subtitles_batch:{media_id}")),
                    undo_id: None,
                })
            }
            other => bail!("不支持的字幕操作 `{other}`，请使用 summary 或 batch_download"),
        }
    }
}

/// Helper re-exported for quick validation in tests.
pub fn is_media_hub_tool(name: &str) -> bool {
    MEDIA_HUB_TOOL_NAMES.contains(&name)
}

#[allow(dead_code)]
fn _touch_media_hub_module() {
    let _ = media_hub::DEFAULT_MEDIA_HUB_URL;
}
