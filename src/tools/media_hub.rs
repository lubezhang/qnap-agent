//! Built-in QnapMediaHub MCP tools:
//! Connects over HTTP REST API to the local/LAN QnapMediaHub QPKG plugin
//! without touching its SQLite database directly.
//!
//! All tool outputs are shaped specifically for LLM Agent consumption:
//! - High-signal summary fields (counts, status, IDs) are always preserved first.
//! - Verbose/unbounded arrays (play history, scan jobs, 500-episode lists, subtitle targets)
//!   are compacted and bounded so critical statistics are never truncated.
//! - Null/empty noise fields are stripped to minimize context token usage.

use crate::contracts::{ToolRisk, ToolSpec};
use crate::integrations::media_hub::{
    self, MEDIA_HUB_TOKEN_ALIAS, get_json, normalize_base_url, post_json,
};
use crate::storage::core_repo;
use crate::tools::{Tool, ToolContext, ToolOutput};
use anyhow::{Result, bail};
use async_trait::async_trait;
use serde_json::{Map, Value, json};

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

/// Recursively strips `null` values from JSON objects to save Agent context tokens.
fn strip_nulls(val: Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if !v.is_null() {
                    out.insert(k, strip_nulls(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(strip_nulls).collect()),
        other => other,
    }
}

fn truncate_str(raw: Option<&str>, max_chars: usize) -> Value {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Value::Null;
    };
    if s.chars().count() <= max_chars {
        Value::String(s.to_string())
    } else {
        let head: String = s.chars().take(max_chars).collect();
        Value::String(format!("{head}…"))
    }
}

fn bytes_to_mb(bytes: Option<u64>) -> Value {
    match bytes {
        Some(b) => json!(((b as f64 / (1024.0 * 1024.0)) * 100.0).round() / 100.0),
        None => Value::Null,
    }
}

fn render_agent_json(val: Value, max_chars: usize) -> String {
    let cleaned = strip_nulls(val);
    let compact = serde_json::to_string(&cleaned).unwrap_or_else(|_| cleaned.to_string());
    if compact.chars().count() <= max_chars {
        return compact;
    }
    let truncated: String = compact.chars().take(max_chars).collect();
    format!("{truncated}...(已达输出上限，请缩小查询范围或分页)")
}

fn compact_overview_payload(raw: &Value, days: u64) -> Value {
    let storage = raw.get("storage");
    let storage_mb = storage.map(|s| {
        json!({
            "db_mb": bytes_to_mb(s.get("db_bytes").and_then(Value::as_u64)),
            "cache_mb": bytes_to_mb(s.get("cache_bytes").and_then(Value::as_u64)),
            "logs_mb": bytes_to_mb(s.get("logs_bytes").and_then(Value::as_u64)),
            "tmp_mb": bytes_to_mb(s.get("tmp_bytes").and_then(Value::as_u64)),
            "backups_mb": bytes_to_mb(s.get("backups_bytes").and_then(Value::as_u64)),
        })
    });

    let active_sessions_arr = raw
        .get("active_sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let active_sessions: Vec<Value> = active_sessions_arr
        .iter()
        .take(5)
        .map(|s| {
            json!({
                "user": s.get("username").or_else(|| s.get("user_name")),
                "title": s.get("item_title").or_else(|| s.get("title")),
                "client": s.get("client"),
                "device": s.get("device"),
                "paused": s.get("is_paused"),
            })
        })
        .collect();

    let analytics_summary = raw.get("analytics").map(|a| {
        json!({
            "days": days,
            "total_plays": a.get("total_plays"),
            "unique_items": a.get("unique_items"),
            "unique_users": a.get("unique_users"),
            "total_duration_sec": a.get("total_duration_sec"),
        })
    });

    let history_arr = raw
        .get("history")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let recent_history: Vec<Value> = history_arr
        .iter()
        .take(5)
        .map(|h| {
            json!({
                "item_id": h.get("item_id"),
                "title": h.get("title").or_else(|| h.get("item_title")),
                "user": h.get("username").or_else(|| h.get("user_name")),
                "played_at": h.get("played_at").or_else(|| h.get("started_at")),
                "completed": h.get("completed"),
            })
        })
        .collect();

    let jobs_arr = raw
        .get("recent_jobs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let recent_jobs: Vec<Value> = jobs_arr
        .iter()
        .take(5)
        .map(|j| {
            json!({
                "id": j.get("id").or_else(|| j.get("job_id")),
                "library_id": j.get("library_id"),
                "status": j.get("status"),
                "added": j.get("added"),
                "updated": j.get("updated"),
                "removed": j.get("removed"),
                "started_at": j.get("started_at"),
                "finished_at": j.get("finished_at"),
            })
        })
        .collect();

    let alerts_arr = raw
        .get("recent_alerts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let recent_alerts: Vec<Value> = alerts_arr
        .iter()
        .take(5)
        .map(|a| {
            json!({
                "level": a.get("level"),
                "category": a.get("category"),
                "message": truncate_str(a.get("message").and_then(Value::as_str), 160),
                "created_at": a.get("created_at"),
            })
        })
        .collect();

    json!({
        "server": {
            "name": raw.get("server_name"),
            "version": raw.get("version"),
            "uptime_sec": raw.get("uptime_sec"),
            "port": raw.get("port"),
            "direct_play_only": raw.get("direct_play_only"),
            "ffprobe_available": raw.get("ffprobe_available"),
        },
        "counts": {
            "stats": raw.get("stats"),
            "collections": raw.get("collections_count"),
            "playlists": raw.get("playlists_count"),
            "trashed": raw.get("trashed_count"),
        },
        "storage_mb": storage_mb,
        "playback": {
            "active_count": active_sessions_arr.len(),
            "active_sessions": active_sessions,
            "analytics": analytics_summary,
            "recent_history_total": history_arr.len(),
            "recent_history": recent_history,
        },
        "recent_jobs": recent_jobs,
        "recent_alerts": recent_alerts,
    })
}

fn compact_libraries_payload(raw: &Value) -> Value {
    let list = raw
        .as_array()
        .or_else(|| raw.get("libraries").and_then(Value::as_array))
        .cloned()
        .unwrap_or_default();
    let libraries: Vec<Value> = list
        .iter()
        .map(|lib| {
            json!({
                "id": lib.get("id"),
                "name": lib.get("name"),
                "type": lib.get("collection_type").or_else(|| lib.get("media_type")),
                "paths": lib.get("paths"),
                "agent": lib.get("agent"),
                "language": lib.get("language"),
                "watch_enabled": lib.get("enable_watch"),
                "prefer_nfo": lib.get("prefer_nfo"),
                "hidden_from_home": lib.get("hidden_from_home"),
            })
        })
        .collect();
    json!({
        "total": libraries.len(),
        "libraries": libraries,
    })
}

fn compact_media_detail_payload(raw: &Value) -> Value {
    let item = raw.get("item").unwrap_or(raw);
    let people: Vec<String> = item
        .get("people")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(10)
                .filter_map(|p| p.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let files: Vec<Value> = raw
        .get("files")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(10)
                .map(|f| {
                    let subs: Vec<Value> = f
                        .get("subtitles")
                        .and_then(Value::as_array)
                        .map(|sa| {
                            sa.iter()
                                .take(12)
                                .map(|s| {
                                    json!({
                                        "language": s.get("language"),
                                        "title": s.get("title"),
                                        "external": s.get("is_external"),
                                        "codec": s.get("codec"),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    json!({
                        "id": f.get("id"),
                        "path": f.get("path"),
                        "size_mb": bytes_to_mb(f.get("size").and_then(Value::as_u64)),
                        "container": f.get("container"),
                        "width": f.get("width"),
                        "height": f.get("height"),
                        "video_codec": f.get("video_codec"),
                        "audio_codec": f.get("audio_codec"),
                        "duration_sec": f.get("duration_sec").or_else(|| f.get("duration")),
                        "subtitles": subs,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let seasons: Vec<Value> = raw
        .get("seasons")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|s| {
                    json!({
                        "id": s.get("id"),
                        "season_number": s.get("season_number").or_else(|| s.get("index_number")),
                        "title": s.get("title"),
                        "episode_count": s.get("episode_count").or_else(|| s.get("child_count")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let episodes_arr = raw
        .get("episodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let episodes_summary = if episodes_arr.is_empty() {
        Value::Null
    } else {
        let unplayed_count = episodes_arr
            .iter()
            .filter(|e| {
                !e.pointer("/user_data/played")
                    .or_else(|| e.get("played"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
            .count();
        let sample: Vec<Value> = episodes_arr
            .iter()
            .take(20)
            .map(|e| {
                json!({
                    "id": e.get("id"),
                    "s": e.get("season_number"),
                    "e": e.get("episode_number").or_else(|| e.get("index_number")),
                    "title": e.get("title"),
                    "played": e.pointer("/user_data/played").or_else(|| e.get("played")),
                })
            })
            .collect();
        json!({
            "total": episodes_arr.len(),
            "unplayed": unplayed_count,
            "omitted": episodes_arr.len().saturating_sub(sample.len()),
            "items": sample,
        })
    };

    let collections: Vec<Value> = raw
        .get("collections")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(10)
                .map(|c| json!({ "id": c.get("id"), "name": c.get("name") }))
                .collect()
        })
        .unwrap_or_default();

    let library = raw.get("library").map(|l| {
        json!({
            "id": l.get("id"),
            "name": l.get("name"),
            "type": l.get("collection_type"),
        })
    });

    json!({
        "item": {
            "id": item.get("id"),
            "item_type": item.get("item_type"),
            "library_id": item.get("library_id"),
            "title": item.get("title"),
            "original_title": item.get("original_title"),
            "year": item.get("year"),
            "rating": item.get("rating"),
            "tmdb_id": item.get("tmdb_id"),
            "imdb_id": item.get("imdb_id"),
            "genres": item.get("genres"),
            "overview": truncate_str(item.get("overview").and_then(Value::as_str), 400),
            "path": item.get("path"),
            "series_id": item.get("series_id"),
            "season_number": item.get("season_number"),
            "episode_number": item.get("episode_number"),
            "played": raw.pointer("/user_data/played").or_else(|| item.get("played")),
            "is_favorite": raw.pointer("/user_data/is_favorite").or_else(|| item.get("is_favorite")),
            "cast_top": if people.is_empty() { Value::Null } else { json!(people) },
        },
        "library": library,
        "files": if files.is_empty() { Value::Null } else { json!(files) },
        "seasons": if seasons.is_empty() { Value::Null } else { json!(seasons) },
        "episodes": episodes_summary,
        "collections": if collections.is_empty() { Value::Null } else { json!(collections) },
    })
}

fn compact_metadata_candidates(raw: &Value) -> Value {
    let arr = raw.as_array().cloned().unwrap_or_default();
    let candidates: Vec<Value> = arr
        .iter()
        .take(10)
        .map(|c| {
            json!({
                "tmdb_id": c.get("tmdb_id").or_else(|| c.get("id")),
                "imdb_id": c.get("imdb_id"),
                "title": c.get("title").or_else(|| c.get("name")),
                "original_title": c.get("original_title").or_else(|| c.get("original_name")),
                "year": c.get("year"),
                "media_type": c.get("media_type"),
                "source": c.get("source"),
                "score": c.get("score"),
                "overview": truncate_str(c.get("overview").and_then(Value::as_str), 180),
            })
        })
        .collect();
    json!({
        "total": candidates.len(),
        "candidates": candidates,
    })
}

fn compact_subtitle_summary(raw: &Value) -> Value {
    let targets = raw
        .get("targets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let missing_targets: Vec<Value> = targets
        .iter()
        .filter(|t| {
            let emb = t.get("has_embedded_zh").and_then(Value::as_bool).unwrap_or(false);
            let ext = t.get("has_external_zh").and_then(Value::as_bool).unwrap_or(false);
            !(emb || ext)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .take(20)
        .map(|t| {
            json!({
                "item_id": t.get("item_id"),
                "file_id": t.get("file_id"),
                "label": t.get("label").or_else(|| t.get("title")),
                "path": t.get("path"),
            })
        })
        .collect();
    let missing_total = raw
        .get("missing_zh")
        .and_then(Value::as_u64)
        .unwrap_or(missing_targets.len() as u64) as usize;

    json!({
        "item_id": raw.get("item_id"),
        "title": raw.get("title"),
        "item_type": raw.get("item_type"),
        "total": raw.get("total"),
        "has_embedded_zh": raw.get("has_embedded_zh"),
        "has_external_zh": raw.get("has_external_zh"),
        "has_any_zh": raw.get("has_any_zh"),
        "missing_zh": raw.get("missing_zh"),
        "providers": raw.get("providers"),
        "running_job": raw.get("running_job"),
        "missing_samples": missing_targets,
        "missing_samples_omitted": missing_total.saturating_sub(missing_targets.len()),
    })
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
            description: "获取 QnapMediaHub 媒体服务精简概览：版本、电影/剧集/分集/合集/播放列表统计、缓存与数据库占用(MB)、活跃播放会话、近 N 天播放汇总以及最近 5 条播放历史/扫描任务/告警。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "days": {
                        "type": "integer",
                        "description": "播放趋势统计天数（1~90，默认 7）"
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
        let raw = match get_json(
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
        let shaped = compact_overview_payload(&raw, days);
        Ok(ToolOutput::plain(render_agent_json(shaped, 16000)))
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
            description: "列出 QnapMediaHub 中的所有媒体库（包含 library_id、名称、类型 movies/tvshows/other、挂载目录路径、刮削器与监听状态）。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {}
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let (base_url, token) = load_connection(ctx)?;
        let raw = get_json(&base_url, &token, "/api/admin/libraries", &[]).await?;
        let shaped = compact_libraries_payload(&raw);
        Ok(ToolOutput::plain(render_agent_json(shaped, 16000)))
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
            if let Some(v) = args
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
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
                            "series_id": item.get("series_id"),
                            "season_number": item.get("season_number"),
                            "episode_number": item.get("episode_number"),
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
        Ok(ToolOutput::plain(render_agent_json(summary, 16000)))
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
            description: "查询 QnapMediaHub 中单部电影/剧集/分集的结构化详情，包括元数据简介、主要演员、物理文件与分辨率/编码、字幕列表、分季清单及分集概况。".into(),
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
        let raw = get_json(&base_url, &token, &path, &[]).await?;
        let shaped = compact_media_detail_payload(&raw);
        Ok(ToolOutput::plain(render_agent_json(shaped, 16000)))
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
            content: render_agent_json(res, 10000),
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
            description: "执行 QnapMediaHub 媒体库健康体检，返回全维度汇总统计（未匹配/元数据残缺/缺集/重复文件/缺中文字幕）以及指定维度的分页明细。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "library_id": { "type": "string", "description": "可选：限定媒体库 ID" },
                    "tab": {
                        "type": "string",
                        "enum": ["unmatched", "incomplete", "missing_episodes", "duplicates", "missing_subtitles"],
                        "description": "体检维度：unmatched(未匹配)、incomplete(元数据缺失)、missing_episodes(缺集)、duplicates(重复文件)、missing_subtitles(缺中文字幕)，默认 unmatched"
                    },
                    "limit": { "type": "integer", "description": "返回条数上限（默认 25，最大 100）" },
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
            .unwrap_or(25)
            .clamp(1, 100);
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
        query.push(("limit", limit.to_string()));
        query.push(("offset", offset.to_string()));

        let raw = get_json(&base_url, &token, "/api/admin/audit", &query).await?;
        let summary = raw.get("summary").map(|s| {
            json!({
                "unmatched": s.get("unmatched_count"),
                "incomplete": s.get("incomplete_count"),
                "missing_episodes": s.get("missing_episodes_count"),
                "duplicate_groups": s.get("duplicate_groups_count"),
                "duplicate_reclaimable_mb": bytes_to_mb(s.get("duplicate_reclaimable_bytes").and_then(Value::as_u64)),
                "missing_subtitles": s.get("missing_subtitles_count"),
            })
        });
        let shaped = json!({
            "tab": raw.get("tab").unwrap_or(&json!(tab)),
            "library_id": raw.get("library_id"),
            "summary": summary,
            "total": raw.get("total"),
            "offset": raw.get("offset"),
            "limit": raw.get("limit"),
            "items": raw.get("items"),
        });
        Ok(ToolOutput::plain(render_agent_json(shaped, 16000)))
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

        let raw = get_json(&base_url, &token, "/api/admin/metadata/search", &query).await?;
        let shaped = compact_metadata_candidates(&raw);
        Ok(ToolOutput::plain(render_agent_json(shaped, 12000)))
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

        let (raw, tag) = if let Some(tid) = tmdb_id {
            let path = format!("/api/admin/media/{media_id}/rematch");
            let v = post_json(&base_url, &token, &path, Some(json!({ "tmdb_id": tid }))).await?;
            (v, format!("media_hub:rematch:{media_id}:{tid}"))
        } else {
            let path = format!("/api/admin/media/{media_id}/refresh");
            let v = post_json(&base_url, &token, &path, None).await?;
            (v, format!("media_hub:refresh:{media_id}"))
        };

        let shaped = json!({
            "id": raw.get("id").unwrap_or(&json!(media_id)),
            "title": raw.get("title"),
            "year": raw.get("year"),
            "tmdb_id": raw.get("tmdb_id"),
            "imdb_id": raw.get("imdb_id"),
            "rating": raw.get("rating"),
            "status": "ok",
        });

        Ok(ToolOutput {
            content: render_agent_json(shaped, 8000),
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
            description: "查询指定电影/剧集的中文字幕覆盖概况（action='summary'，含缺字幕样例），或启动批量中文字幕在线搜索与自动下载任务（action='batch_download'）。".into(),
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
                let raw = get_json(&base_url, &token, &path, &[]).await?;
                let shaped = compact_subtitle_summary(&raw);
                Ok(ToolOutput::plain(render_agent_json(shaped, 12000)))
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
                    content: render_agent_json(res, 8000),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_never_truncates_stats_even_with_huge_history_and_jobs() {
        let huge_history: Vec<Value> = (0..30)
            .map(|i| {
                json!({
                    "item_id": format!("item-{i}"),
                    "title": format!("超长测试电影标题-{i}"),
                    "username": "admin",
                    "played_at": "2026-12-29T10:00:00Z",
                    "completed": true,
                    "extra_blob": "x".repeat(800)
                })
            })
            .collect();
        let huge_jobs: Vec<Value> = (0..20)
            .map(|i| {
                json!({
                    "id": format!("job-{i}"),
                    "library_id": "lib-1",
                    "status": "completed",
                    "added": 3,
                    "updated": 1,
                    "detail": "y".repeat(800)
                })
            })
            .collect();
        let raw = json!({
            "server_name": "客厅 NAS",
            "version": "1.2.3",
            "direct_play_only": true,
            "ffprobe_available": false,
            "collections_count": 12,
            "playlists_count": 3,
            "trashed_count": 1,
            "stats": { "movies": 321, "series": 45, "episodes": 1200 },
            "storage": { "db_bytes": 10485760, "cache_bytes": 52428800 },
            "analytics": { "total_plays": 37, "unique_items": 20, "daily": vec![1; 90] },
            "active_sessions": [],
            "history": huge_history,
            "recent_jobs": huge_jobs,
            "recent_alerts": []
        });

        let rendered = render_agent_json(compact_overview_payload(&raw, 7), 16000);
        assert!(rendered.len() < 3000, "compact overview should be small, got {} bytes", rendered.len());
        assert!(!rendered.contains("已达输出上限"));
        let parsed: Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(parsed["counts"]["stats"]["movies"], 321);
        assert_eq!(parsed["counts"]["stats"]["series"], 45);
        assert_eq!(parsed["counts"]["stats"]["episodes"], 1200);
        assert_eq!(parsed["playback"]["recent_history"].as_array().unwrap().len(), 5);
        assert_eq!(parsed["recent_jobs"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn detail_compacts_500_episodes_without_truncation() {
        let eps: Vec<Value> = (1..=500)
            .map(|i| {
                json!({
                    "id": format!("ep-{i}"),
                    "season_number": 1,
                    "episode_number": i,
                    "title": format!("第 {i} 集"),
                    "overview": "很长的单集简介".repeat(30),
                    "user_data": { "played": i <= 100 }
                })
            })
            .collect();
        let raw = json!({
            "item": { "id": "series-1", "item_type": "Series", "title": "超长番剧", "year": 2020 },
            "episodes": eps,
            "related": vec![json!({ "id": "r1", "overview": "z".repeat(500) }); 12]
        });
        let rendered = render_agent_json(compact_media_detail_payload(&raw), 16000);
        assert!(rendered.len() < 4000, "got {} bytes", rendered.len());
        let parsed: Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(parsed["episodes"]["total"], 500);
        assert_eq!(parsed["episodes"]["unplayed"], 400);
        assert_eq!(parsed["episodes"]["items"].as_array().unwrap().len(), 20);
        assert_eq!(parsed["episodes"]["omitted"], 480);
    }
}
