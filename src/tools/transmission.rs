//! Built-in Transmission (PT/BT) Download Service MCP tools.
//!
//! Extracted from Transmission Remote GUI (`transgui`) RPC protocol implementation:
//! - Automatic `409 Conflict` + `X-Transmission-Session-Id` handshake and HTTP Basic Auth.
//! - Agent-optimized compact JSON payloads with bounded lists, MB/GB/KBps units,
//!   and PT passkey scrubbing (never leaks full tracker announce URLs with passkeys).
//! - Strict safety tiering: `transmission_remove` requires `PhysicalDelete` approval
//!   to protect PT seeding ratios (H&R prevention) and local NAS data.

use crate::contracts::{ToolRisk, ToolSpec};
use crate::integrations::transmission::{
    TRANSMISSION_PASSWORD_ALIAS, normalize_endpoint, rpc_call, rpc_call_with_timeout,
};
use crate::storage::core_repo;
use crate::tools::{Tool, ToolContext, ToolOutput};
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use base64::Engine;
use serde_json::{Map, Value, json};
use std::io::Read;
use std::path::Path;

pub const TRANSMISSION_TOOL_NAMES: &[&str] = &[
    "transmission_overview",
    "transmission_list",
    "transmission_detail",
    "transmission_add",
    "transmission_action",
    "transmission_remove",
    "transmission_update",
    "transmission_files",
    "transmission_session_get",
    "transmission_session_set",
];

struct TrConn {
    base_url: String,
    rpc_path: String,
    username: Option<String>,
    password: Option<String>,
}

fn load_connection(ctx: &ToolContext) -> Result<TrConn> {
    let cfg = ctx
        .storage
        .with_core_read(core_repo::get_transmission_config)
        .unwrap_or_default();
    if !cfg.configured {
        bail!(
            "尚未连接 Transmission PT 下载服务。请先在「应用中心 → MCP 服务 → Transmission PT 下载服务 MCP」中配置 RPC 地址与凭据。"
        );
    }
    let password = ctx
        .vault
        .get_secret(TRANSMISSION_PASSWORD_ALIAS)?
        .map(|z| z.to_string())
        .filter(|s| !s.is_empty());
    let ep = normalize_endpoint(&cfg.base_url, Some(&cfg.rpc_path))?;
    Ok(TrConn {
        base_url: ep.base_url,
        rpc_path: ep.rpc_path,
        username: cfg.username.filter(|s| !s.trim().is_empty()),
        password,
    })
}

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

fn compact_json(val: Value) -> Result<String> {
    Ok(serde_json::to_string(&strip_nulls(val))?)
}

fn bytes_to_mb(bytes: i64) -> f64 {
    ((bytes as f64) / (1024.0 * 1024.0) * 10.0).round() / 10.0
}

fn bytes_to_gb(bytes: i64) -> f64 {
    ((bytes as f64) / (1024.0 * 1024.0 * 1024.0) * 100.0).round() / 100.0
}

fn bps_to_kb_s(bps: i64) -> f64 {
    ((bps as f64) / 1024.0 * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn status_name(code: i64) -> &'static str {
    match code {
        0 => "paused",
        1 => "check_wait",
        2 => "checking",
        3 => "download_wait",
        4 => "downloading",
        5 => "seed_wait",
        6 => "seeding",
        _ => "unknown",
    }
}

fn priority_name(code: i64) -> &'static str {
    match code {
        -1 => "low",
        1 => "high",
        _ => "normal",
    }
}

/// Extracts only scheme + host (no path/query/passkey) from a tracker announce URL.
fn sanitize_tracker_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(u) = url::Url::parse(trimmed)
        && let Some(host) = u.host_str()
    {
        return host.to_lowercase();
    }
    trimmed
        .split('/')
        .nth(2)
        .unwrap_or(trimmed)
        .split('@')
        .next_back()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_lowercase()
}

fn primary_tracker_host(t: &Value) -> Option<String> {
    if let Some(arr) = t.get("trackerStats").and_then(Value::as_array)
        && let Some(first) = arr.first()
    {
        if let Some(host) = first.get("host").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return Some(sanitize_tracker_host(host));
        }
        if let Some(ann) = first.get("announce").and_then(Value::as_str) {
            return Some(sanitize_tracker_host(ann));
        }
    }
    if let Some(arr) = t.get("trackers").and_then(Value::as_array)
        && let Some(first) = arr.first()
        && let Some(ann) = first.get("announce").and_then(Value::as_str)
    {
        return Some(sanitize_tracker_host(ann));
    }
    None
}

fn compact_torrent_summary(t: &Value) -> Value {
    let status_code = t.get("status").and_then(Value::as_i64).unwrap_or(-1);
    let err_code = t.get("error").and_then(Value::as_i64).unwrap_or(0);
    let err_msg = t
        .get("errorString")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let percent_done = t.get("percentDone").and_then(Value::as_f64).unwrap_or(0.0);
    let eta = t.get("eta").and_then(Value::as_i64).unwrap_or(-1);
    let labels: Vec<&str> = t
        .get("labels")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    json!({
        "id": t.get("id").and_then(Value::as_i64),
        "hash": t.get("hashString").and_then(Value::as_str).map(|s| s.chars().take(12).collect::<String>()),
        "name": t.get("name").and_then(Value::as_str),
        "status": status_name(status_code),
        "progress_pct": round2(percent_done * 100.0),
        "size_mb": t.get("totalSize").and_then(Value::as_i64).map(bytes_to_mb),
        "left_mb": t.get("leftUntilDone").and_then(Value::as_i64).filter(|v| *v > 0).map(bytes_to_mb),
        "down_kb_s": t.get("rateDownload").and_then(Value::as_i64).filter(|v| *v > 0).map(bps_to_kb_s),
        "up_kb_s": t.get("rateUpload").and_then(Value::as_i64).filter(|v| *v > 0).map(bps_to_kb_s),
        "ratio": t.get("uploadRatio").and_then(Value::as_f64).map(round2),
        "uploaded_mb": t.get("uploadedEver").and_then(Value::as_i64).filter(|v| *v > 0).map(bytes_to_mb),
        "eta_sec": if eta >= 0 { Some(eta) } else { None },
        "download_dir": t.get("downloadDir").and_then(Value::as_str),
        "is_private": t.get("isPrivate").and_then(Value::as_bool),
        "tracker": primary_tracker_host(t),
        "labels": if labels.is_empty() { Value::Null } else { json!(labels) },
        "queue_pos": t.get("queuePosition").and_then(Value::as_i64),
        "error": if err_code > 0 { err_msg.map(|m| m.to_string()).or_else(|| Some(format!("error #{err_code}"))) } else { None },
    })
}

fn parse_ids_arg(args: &Value) -> Result<Vec<Value>> {
    let Some(arr) = args.get("ids").and_then(Value::as_array) else {
        bail!("请提供 ids 数组（种子数字 ID 或 hashString 列表）");
    };
    if arr.is_empty() {
        bail!("ids 不能为空");
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(n) = item.as_i64() {
            out.push(json!(n));
        } else if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(n) = s.parse::<i64>() {
                out.push(json!(n));
            } else {
                out.push(json!(s));
            }
        } else {
            bail!("ids 元素必须是整数 ID 或种子 hash 字符串");
        }
    }
    Ok(out)
}

fn parse_single_id(args: &Value) -> Result<Value> {
    if let Some(n) = args.get("id").and_then(Value::as_i64) {
        return Ok(json!(n));
    }
    if let Some(s) = args.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(n) = s.parse::<i64>() {
            return Ok(json!(n));
        }
        return Ok(json!(s));
    }
    if let Some(s) = args.get("hash").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(json!(s));
    }
    bail!("请提供种子 id（数字）或 hash")
}

/// Safely reads a local `.torrent` file only if it resides inside an allowed NAS root via cap-std.
fn read_sandboxed_torrent_file(ctx: &ToolContext, raw_path: &str) -> Result<Vec<u8>> {
    let target = Path::new(raw_path.trim());
    if !target.is_absolute() {
        bail!("torrent_file_path 必须是绝对路径");
    }
    let roots = ctx
        .storage
        .with_core_read(core_repo::get_allowed_roots)
        .unwrap_or_default();
    if roots.is_empty() {
        bail!("尚未在设置中配置允许访问的 NAS 目录白名单，无法读取本地 .torrent 文件");
    }
    for root in &roots {
        let root_path = Path::new(root);
        if let Ok(rel) = target.strip_prefix(root_path) {
            let dir = ctx
                .vault
                .open_scoped_dir(root_path)
                .with_context(|| format!("打开受控目录失败: {root}"))?;
            let mut file = dir
                .open(rel)
                .with_context(|| format!("读取本地种子文件失败: {}", target.display()))?;
            let meta = file.metadata()?;
            if meta.len() > 20 * 1024 * 1024 {
                bail!("种子文件过大（超过 20 MB），已拒绝读取");
            }
            let mut buf = Vec::with_capacity(meta.len() as usize);
            file.read_to_end(&mut buf)?;
            return Ok(buf);
        }
    }
    bail!(
        "路径不在允许访问的 NAS 目录白名单内: {}",
        target.display()
    )
}

// ---------------------------------------------------------------------------
// 1. transmission_overview
// ---------------------------------------------------------------------------

pub struct TransmissionOverviewTool;

#[async_trait]
impl Tool for TransmissionOverviewTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_overview".into(),
            description: "获取 Transmission PT 下载服务总览：服务端版本、默认下载目录与剩余空间、实时上下行速率、活跃/暂停种子数、龟速限速状态及累计上传/下载统计。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {}
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let session = rpc_call(
            &conn.base_url,
            &conn.rpc_path,
            conn.username.as_deref(),
            conn.password.as_deref(),
            "session-get",
            None,
        )
        .await?;
        let stats = rpc_call(
            &conn.base_url,
            &conn.rpc_path,
            conn.username.as_deref(),
            conn.password.as_deref(),
            "session-stats",
            None,
        )
        .await?;

        let download_dir = session
            .get("download-dir")
            .and_then(Value::as_str)
            .unwrap_or("");
        let rpc_version = session.get("rpc-version").and_then(Value::as_i64).unwrap_or(0);
        let mut free_bytes = session
            .get("download-dir-free-space")
            .and_then(Value::as_i64)
            .filter(|v| *v >= 0);
        if free_bytes.is_none() && !download_dir.is_empty() && rpc_version >= 15 {
            if let Ok(fs_val) = rpc_call(
                &conn.base_url,
                &conn.rpc_path,
                conn.username.as_deref(),
                conn.password.as_deref(),
                "free-space",
                Some(json!({ "path": download_dir })),
            )
            .await
            {
                free_bytes = fs_val.get("size-bytes").and_then(Value::as_i64);
            }
        }

        let compact_stats_bucket = |b: Option<&Value>| -> Value {
            let Some(obj) = b else {
                return Value::Null;
            };
            let dl = obj.get("downloadedBytes").and_then(Value::as_i64).unwrap_or(0);
            let ul = obj.get("uploadedBytes").and_then(Value::as_i64).unwrap_or(0);
            let ratio = if dl > 0 {
                Some(round2(ul as f64 / dl as f64))
            } else {
                None
            };
            json!({
                "downloaded_gb": bytes_to_gb(dl),
                "uploaded_gb": bytes_to_gb(ul),
                "ratio": ratio,
                "files_added": obj.get("filesAdded").and_then(Value::as_i64),
                "active_hours": obj.get("secondsActive").and_then(Value::as_i64).map(|s| round2(s as f64 / 3600.0)),
            })
        };

        let summary = json!({
            "server": {
                "version": session.get("version").and_then(Value::as_str),
                "rpc_version": rpc_version,
                "download_dir": download_dir,
                "free_space_gb": free_bytes.map(bytes_to_gb),
                "peer_port": session.get("peer-port").and_then(Value::as_i64),
                "alt_speed_enabled": session.get("alt-speed-enabled").and_then(Value::as_bool),
                "speed_limit_down_kb": if session.get("speed-limit-down-enabled").and_then(Value::as_bool).unwrap_or(false) {
                    session.get("speed-limit-down").and_then(Value::as_i64)
                } else { None },
                "speed_limit_up_kb": if session.get("speed-limit-up-enabled").and_then(Value::as_bool).unwrap_or(false) {
                    session.get("speed-limit-up").and_then(Value::as_i64)
                } else { None },
            },
            "counts": {
                "total": stats.get("torrentCount").and_then(Value::as_i64).unwrap_or(0),
                "active": stats.get("activeTorrentCount").and_then(Value::as_i64).unwrap_or(0),
                "paused": stats.get("pausedTorrentCount").and_then(Value::as_i64).unwrap_or(0),
            },
            "speed_kb_s": {
                "download": bps_to_kb_s(stats.get("downloadSpeed").and_then(Value::as_i64).unwrap_or(0)),
                "upload": bps_to_kb_s(stats.get("uploadSpeed").and_then(Value::as_i64).unwrap_or(0)),
            },
            "current_session": compact_stats_bucket(stats.get("current-stats")),
            "cumulative": compact_stats_bucket(stats.get("cumulative-stats")),
        });
        Ok(ToolOutput::plain(compact_json(summary)?))
    }
}

// ---------------------------------------------------------------------------
// 2. transmission_list
// ---------------------------------------------------------------------------

pub struct TransmissionListTool;

#[async_trait]
impl Tool for TransmissionListTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_list".into(),
            description: "列出并筛选 Transmission 中的 PT/BT 种子，支持按状态、名称/目录关键词、标签、Tracker 站点域名过滤以及排序和分页。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "status": {
                        "type": "string",
                        "enum": ["all", "downloading", "seeding", "paused", "checking", "queued", "error"],
                        "description": "按状态筛选（默认 all）"
                    },
                    "query": {
                        "type": "string",
                        "description": "关键词（模糊匹配种子名称、保存目录或错误信息）"
                    },
                    "tracker": {
                        "type": "string",
                        "description": "按 Tracker 域名模糊筛选（如 m-team、hdsky）"
                    },
                    "label": {
                        "type": "string",
                        "description": "按标签筛选"
                    },
                    "sort": {
                        "type": "string",
                        "enum": ["added_desc", "size_desc", "ratio_desc", "progress_asc", "upload_speed_desc", "download_speed_desc", "name_asc"],
                        "description": "排序方式（默认 added_desc）"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "每页返回数量（默认 30，最大 100）"
                    },
                    "offset": {
                        "type": "integer",
                        "description": "分页偏移量（默认 0）"
                    }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let status_filter = args.get("status").and_then(Value::as_str).unwrap_or("all");
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let tracker_filter = args
            .get("tracker")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let label_filter = args
            .get("label")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let sort = args.get("sort").and_then(Value::as_str).unwrap_or("added_desc");
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(30)
            .clamp(1, 100) as usize;
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;

        let fields = json!([
            "id", "hashString", "name", "status", "percentDone", "totalSize",
            "leftUntilDone", "rateDownload", "rateUpload", "uploadRatio",
            "uploadedEver", "eta", "downloadDir", "isPrivate", "addedDate",
            "queuePosition", "error", "errorString", "labels", "trackerStats"
        ]);
        let res = rpc_call(
            &conn.base_url,
            &conn.rpc_path,
            conn.username.as_deref(),
            conn.password.as_deref(),
            "torrent-get",
            Some(json!({ "fields": fields })),
        )
        .await?;

        let all_torrents = res
            .get("torrents")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let total_all = all_torrents.len();

        let mut filtered: Vec<Value> = all_torrents
            .into_iter()
            .filter(|t| {
                let st = t.get("status").and_then(Value::as_i64).unwrap_or(-1);
                let err = t.get("error").and_then(Value::as_i64).unwrap_or(0);
                let status_ok = match status_filter {
                    "downloading" => st == 4,
                    "seeding" => st == 6,
                    "paused" => st == 0,
                    "checking" => st == 1 || st == 2,
                    "queued" => st == 3 || st == 5,
                    "error" => err > 0,
                    _ => true,
                };
                if !status_ok {
                    return false;
                }
                if let Some(q) = &query {
                    let name = t.get("name").and_then(Value::as_str).unwrap_or("").to_lowercase();
                    let dir = t
                        .get("downloadDir")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_lowercase();
                    let emsg = t
                        .get("errorString")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_lowercase();
                    if !(name.contains(q) || dir.contains(q) || emsg.contains(q)) {
                        return false;
                    }
                }
                if let Some(tf) = &tracker_filter {
                    let host = primary_tracker_host(t).unwrap_or_default();
                    if !host.contains(tf) {
                        return false;
                    }
                }
                if let Some(lf) = &label_filter {
                    let has_label = t
                        .get("labels")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .any(|l| l.to_lowercase().contains(lf))
                        })
                        .unwrap_or(false);
                    if !has_label {
                        return false;
                    }
                }
                true
            })
            .collect();

        filtered.sort_by(|a, b| match sort {
            "size_desc" => b
                .get("totalSize")
                .and_then(Value::as_i64)
                .cmp(&a.get("totalSize").and_then(Value::as_i64)),
            "ratio_desc" => b
                .get("uploadRatio")
                .and_then(Value::as_f64)
                .partial_cmp(&a.get("uploadRatio").and_then(Value::as_f64))
                .unwrap_or(std::cmp::Ordering::Equal),
            "progress_asc" => a
                .get("percentDone")
                .and_then(Value::as_f64)
                .partial_cmp(&b.get("percentDone").and_then(Value::as_f64))
                .unwrap_or(std::cmp::Ordering::Equal),
            "upload_speed_desc" => b
                .get("rateUpload")
                .and_then(Value::as_i64)
                .cmp(&a.get("rateUpload").and_then(Value::as_i64)),
            "download_speed_desc" => b
                .get("rateDownload")
                .and_then(Value::as_i64)
                .cmp(&a.get("rateDownload").and_then(Value::as_i64)),
            "name_asc" => a
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase()
                .cmp(&b.get("name").and_then(Value::as_str).unwrap_or("").to_lowercase()),
            _ => b
                .get("addedDate")
                .and_then(Value::as_i64)
                .cmp(&a.get("addedDate").and_then(Value::as_i64)),
        });

        let matched = filtered.len();
        let items: Vec<Value> = filtered
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|t| compact_torrent_summary(&t))
            .collect();

        Ok(ToolOutput::plain(compact_json(json!({
            "total_all": total_all,
            "matched": matched,
            "offset": offset,
            "returned": items.len(),
            "torrents": items,
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 3. transmission_detail
// ---------------------------------------------------------------------------

pub struct TransmissionDetailTool;

#[async_trait]
impl Tool for TransmissionDetailTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_detail".into(),
            description: "查看单个 PT/BT 种子的详细信息：进度、限速/做种策略、文件清单（含索引、大小、完成度与是否下载）、Tracker 汇报状态（自动脱敏 passkey）及可选 Peer 列表。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": { "description": "种子数字 ID 或 hashString" },
                    "include_files": { "type": "boolean", "description": "是否返回文件清单（默认 true，最多 40 条）" },
                    "file_offset": { "type": "integer", "description": "文件清单分页偏移（默认 0）" },
                    "file_limit": { "type": "integer", "description": "文件清单每页条数（默认 40，最大 100）" },
                    "include_trackers": { "type": "boolean", "description": "是否返回 Tracker 汇报状态（默认 true）" },
                    "include_peers": { "type": "boolean", "description": "是否返回活跃 Peer 列表（默认 false，最多 20 条）" }
                },
                "required": ["id"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let id = parse_single_id(&args)?;
        let include_files = args.get("include_files").and_then(Value::as_bool).unwrap_or(true);
        let file_offset = args.get("file_offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let file_limit = args
            .get("file_limit")
            .and_then(Value::as_u64)
            .unwrap_or(40)
            .clamp(1, 100) as usize;
        let include_trackers = args
            .get("include_trackers")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let include_peers = args
            .get("include_peers")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut fields = vec![
            "id",
            "hashString",
            "name",
            "status",
            "percentDone",
            "totalSize",
            "sizeWhenDone",
            "leftUntilDone",
            "downloadedEver",
            "uploadedEver",
            "uploadRatio",
            "rateDownload",
            "rateUpload",
            "eta",
            "downloadDir",
            "isPrivate",
            "labels",
            "addedDate",
            "doneDate",
            "activityDate",
            "secondsSeeding",
            "queuePosition",
            "bandwidthPriority",
            "downloadLimited",
            "downloadLimit",
            "uploadLimited",
            "uploadLimit",
            "honorsSessionLimits",
            "seedRatioMode",
            "seedRatioLimit",
            "seedIdleMode",
            "seedIdleLimit",
            "peer-limit",
            "peersConnected",
            "peersSendingToUs",
            "peersGettingFromUs",
            "error",
            "errorString",
            "comment",
            "creator",
        ];
        if include_files {
            fields.extend(["files", "fileStats"]);
        }
        if include_trackers {
            fields.push("trackerStats");
        }
        if include_peers {
            fields.push("peers");
        }

        let res = rpc_call(
            &conn.base_url,
            &conn.rpc_path,
            conn.username.as_deref(),
            conn.password.as_deref(),
            "torrent-get",
            Some(json!({ "ids": [id], "fields": fields })),
        )
        .await?;

        let Some(t) = res
            .get("torrents")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
        else {
            bail!("未找到指定种子");
        };

        let mut out = json!({
            "summary": compact_torrent_summary(t),
            "transfer": {
                "downloaded_mb": t.get("downloadedEver").and_then(Value::as_i64).map(bytes_to_mb),
                "uploaded_mb": t.get("uploadedEver").and_then(Value::as_i64).map(bytes_to_mb),
                "size_when_done_mb": t.get("sizeWhenDone").and_then(Value::as_i64).map(bytes_to_mb),
                "seeding_hours": t.get("secondsSeeding").and_then(Value::as_i64).map(|s| round2(s as f64 / 3600.0)),
                "peers_connected": t.get("peersConnected").and_then(Value::as_i64),
                "peers_sending": t.get("peersSendingToUs").and_then(Value::as_i64),
                "peers_getting": t.get("peersGettingFromUs").and_then(Value::as_i64),
            },
            "limits": {
                "bandwidth_priority": t.get("bandwidthPriority").and_then(Value::as_i64).map(priority_name),
                "honors_session_limits": t.get("honorsSessionLimits").and_then(Value::as_bool),
                "download_limited": t.get("downloadLimited").and_then(Value::as_bool),
                "download_limit_kb": t.get("downloadLimit").and_then(Value::as_i64),
                "upload_limited": t.get("uploadLimited").and_then(Value::as_bool),
                "upload_limit_kb": t.get("uploadLimit").and_then(Value::as_i64),
                "seed_ratio_mode": t.get("seedRatioMode").and_then(Value::as_i64),
                "seed_ratio_limit": t.get("seedRatioLimit").and_then(Value::as_f64),
                "seed_idle_mode": t.get("seedIdleMode").and_then(Value::as_i64),
                "seed_idle_limit_min": t.get("seedIdleLimit").and_then(Value::as_i64),
                "peer_limit": t.get("peer-limit").and_then(Value::as_i64),
            },
        });

        if include_files {
            let files = t.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
            let stats = t
                .get("fileStats")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let total_files = files.len();
            let unwanted_count = stats
                .iter()
                .filter(|s| !s.get("wanted").and_then(Value::as_bool).unwrap_or(true))
                .count();
            let slice: Vec<Value> = files
                .iter()
                .enumerate()
                .skip(file_offset)
                .take(file_limit)
                .map(|(idx, f)| {
                    let st = stats.get(idx);
                    let len = f.get("length").and_then(Value::as_i64).unwrap_or(0);
                    let done = f.get("bytesCompleted").and_then(Value::as_i64).unwrap_or(0);
                    let pct = if len > 0 {
                        round2((done as f64 / len as f64) * 100.0)
                    } else {
                        100.0
                    };
                    json!({
                        "index": idx,
                        "name": f.get("name").and_then(Value::as_str),
                        "size_mb": bytes_to_mb(len),
                        "progress_pct": pct,
                        "wanted": st.and_then(|s| s.get("wanted")).and_then(Value::as_bool).unwrap_or(true),
                        "priority": priority_name(st.and_then(|s| s.get("priority")).and_then(Value::as_i64).unwrap_or(0)),
                    })
                })
                .collect();
            let omitted = total_files.saturating_sub(file_offset + slice.len());
            out["files"] = json!({
                "total": total_files,
                "unwanted_count": unwanted_count,
                "offset": file_offset,
                "omitted": if omitted > 0 { Some(omitted) } else { None },
                "items": slice,
            });
        }

        if include_trackers {
            let trackers: Vec<Value> = t
                .get("trackerStats")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .take(15)
                        .map(|tr| {
                            let host = tr
                                .get("host")
                                .and_then(Value::as_str)
                                .or_else(|| tr.get("announce").and_then(Value::as_str))
                                .map(sanitize_tracker_host)
                                .unwrap_or_default();
                            json!({
                                "id": tr.get("id").and_then(Value::as_i64),
                                "host": host,
                                "tier": tr.get("tier").and_then(Value::as_i64),
                                "seeder_count": tr.get("seederCount").and_then(Value::as_i64),
                                "leecher_count": tr.get("leecherCount").and_then(Value::as_i64),
                                "last_ok": tr.get("lastAnnounceSucceeded").and_then(Value::as_bool),
                                "last_result": tr.get("lastAnnounceResult").and_then(Value::as_str).filter(|s| !s.is_empty()),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            out["trackers"] = json!(trackers);
        }

        if include_peers {
            let peers: Vec<Value> = t
                .get("peers")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .take(20)
                        .map(|p| {
                            json!({
                                "address": p.get("address").and_then(Value::as_str),
                                "client": p.get("clientName").and_then(Value::as_str),
                                "progress_pct": p.get("progress").and_then(Value::as_f64).map(|v| round2(v * 100.0)),
                                "down_kb_s": p.get("rateToClient").and_then(Value::as_i64).filter(|v| *v > 0).map(bps_to_kb_s),
                                "up_kb_s": p.get("rateToPeer").and_then(Value::as_i64).filter(|v| *v > 0).map(bps_to_kb_s),
                                "encrypted": p.get("isEncrypted").and_then(Value::as_bool),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            out["peers"] = json!(peers);
        }

        Ok(ToolOutput::plain(compact_json(out)?))
    }
}

// ---------------------------------------------------------------------------
// 4. transmission_add
// ---------------------------------------------------------------------------

pub struct TransmissionAddTool;

#[async_trait]
impl Tool for TransmissionAddTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_add".into(),
            description: "向 Transmission 添加新 PT/BT 种子：支持 PT 站点工具产出的安全种子引用（torrent_ref，如 pt-export://...）、磁力链/HTTP 种子链接（magnet_or_url）、Base64 种子内容（metainfo_base64）或 NAS 白名单内的本地 .torrent 文件路径（torrent_file_path）。可指定下载目录、是否暂停添加、标签与优先级。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "properties": {
                    "torrent_ref": { "type": "string", "description": "由 PT 站点 MCP (pt_sites_torrent_info) 产出的安全暂存引用（pt-export://...），经后端可信通道读取，不暴露 passkey" },
                    "magnet_or_url": { "type": "string", "description": "磁力链接或 .torrent HTTP/HTTPS URL" },
                    "metainfo_base64": { "type": "string", "description": "Base64 编码的 .torrent 文件内容" },
                    "torrent_file_path": { "type": "string", "description": "NAS 本地 .torrent 绝对路径（须在白名单目录内）" },
                    "download_dir": { "type": "string", "description": "自定义保存目录（留空使用 Transmission 默认目录）" },
                    "paused": { "type": "boolean", "description": "添加后是否保持暂停（默认 false）" },
                    "labels": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "种子标签列表（Transmission 3.0+ / RPC>=16 支持）"
                    },
                    "bandwidth_priority": {
                        "type": "integer",
                        "enum": [-1, 0, 1],
                        "description": "带宽优先级：-1 低、0 正常、1 高"
                    },
                    "peer_limit": { "type": "integer", "description": "单种最大连接数" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let mut rpc_args = Map::new();

        if let Some(tref) = args
            .get("torrent_ref")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let bytes = crate::integrations::pt_sites::read_staged_torrent(tref)?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            rpc_args.insert("metainfo".into(), Value::String(b64));
        } else if let Some(local_path) = args
            .get("torrent_file_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let bytes = read_sandboxed_torrent_file(ctx, local_path)?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            rpc_args.insert("metainfo".into(), Value::String(b64));
        } else if let Some(b64) = args
            .get("metainfo_base64")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            rpc_args.insert("metainfo".into(), Value::String(b64.to_string()));
        } else if let Some(link) = args
            .get("magnet_or_url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if link.starts_with("magnet:") {
                // Valid magnet URI
            } else if link.starts_with("http://") || link.starts_with("https://") {
                crate::orchestrator::safety_floor::validate_outbound_url(link)
                    .with_context(|| "403: magnet_or_url 链接未通过出站 SSRF 安全校验")?;
            } else {
                bail!("403: magnet_or_url 仅允许 magnet:、http:// 或 https:// 链接，禁止传入宿主机本地路径");
            }
            rpc_args.insert("filename".into(), Value::String(link.to_string()));
        } else {
            bail!("请提供 torrent_ref、magnet_or_url、metainfo_base64 或 torrent_file_path 之一");
        }

        if let Some(dir) = args
            .get("download_dir")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let norm = crate::orchestrator::safety_floor::validate_whitelist_root(
                std::path::Path::new(dir),
                &ctx.cfg.data_dir,
            )
            .with_context(|| format!("403: download_dir 目录不安全: {dir}"))?;
            rpc_args.insert("download-dir".into(), Value::String(norm.display().to_string()));
        }
        if let Some(paused) = args.get("paused").and_then(Value::as_bool) {
            rpc_args.insert("paused".into(), Value::Bool(paused));
        }
        if let Some(prio) = args.get("bandwidth_priority").and_then(Value::as_i64) {
            rpc_args.insert("bandwidthPriority".into(), json!(prio.clamp(-1, 1)));
        }
        if let Some(pl) = args.get("peer_limit").and_then(Value::as_i64).filter(|v| *v > 0) {
            rpc_args.insert("peer-limit".into(), json!(pl));
        }

        let res = rpc_call(
            &conn.base_url,
            &conn.rpc_path,
            conn.username.as_deref(),
            conn.password.as_deref(),
            "torrent-add",
            Some(Value::Object(rpc_args)),
        )
        .await?;

        let (status, info) = if let Some(added) = res.get("torrent-added") {
            ("added", added)
        } else if let Some(dup) = res.get("torrent-duplicate") {
            ("duplicate", dup)
        } else {
            ("ok", &res)
        };

        let torrent_id = info.get("id").and_then(Value::as_i64);
        // Apply labels via torrent-set if requested (compatible with RPC >= 16)
        if let (Some(tid), Some(labels_arr)) =
            (torrent_id, args.get("labels").and_then(Value::as_array))
        {
            let clean_labels: Vec<String> = labels_arr
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !clean_labels.is_empty() {
                let _ = rpc_call(
                    &conn.base_url,
                    &conn.rpc_path,
                    conn.username.as_deref(),
                    conn.password.as_deref(),
                    "torrent-set",
                    Some(json!({ "ids": [tid], "labels": clean_labels })),
                )
                .await;
            }
        }

        Ok(ToolOutput::plain(compact_json(json!({
            "status": status,
            "id": torrent_id,
            "name": info.get("name").and_then(Value::as_str),
            "hash": info.get("hashString").and_then(Value::as_str),
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 5. transmission_action
// ---------------------------------------------------------------------------

pub struct TransmissionActionTool;

#[async_trait]
impl Tool for TransmissionActionTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_action".into(),
            description: "对单个、多个或全部种子执行控制动作：启动（start）、立即强制启动（start_now）、暂停（stop）、校验数据（verify）、立即向 Tracker 汇报（reannounce）以及调整队列顺序（queue_top/up/down/bottom）。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["start", "start_now", "stop", "verify", "reannounce", "queue_top", "queue_up", "queue_down", "queue_bottom"],
                        "description": "要执行的控制动作"
                    },
                    "ids": {
                        "type": "array",
                        "description": "目标种子 ID 或 hash 列表；若 all=true 可省略"
                    },
                    "all": {
                        "type": "boolean",
                        "description": "仅对 start/stop 生效：是否对全部种子执行"
                    }
                },
                "required": ["action"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let method = match action {
            "start" => "torrent-start",
            "start_now" => "torrent-start-now",
            "stop" => "torrent-stop",
            "verify" => "torrent-verify",
            "reannounce" => "torrent-reannounce",
            "queue_top" => "queue-move-top",
            "queue_up" => "queue-move-up",
            "queue_down" => "queue-move-down",
            "queue_bottom" => "queue-move-bottom",
            _ => bail!("不支持的 action: {action}"),
        };

        let all_flag = args.get("all").and_then(Value::as_bool).unwrap_or(false);
        let rpc_args = if all_flag {
            if !matches!(action, "start" | "stop") {
                bail!("all=true 仅允许用于 start 或 stop 动作");
            }
            None
        } else {
            let ids = parse_ids_arg(&args)?;
            Some(json!({ "ids": ids }))
        };

        rpc_call(
            &conn.base_url,
            &conn.rpc_path,
            conn.username.as_deref(),
            conn.password.as_deref(),
            method,
            rpc_args,
        )
        .await?;

        Ok(ToolOutput::plain(compact_json(json!({
            "ok": true,
            "action": action,
            "method": method,
            "scope": if all_flag { "all" } else { "selected" },
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 6. transmission_remove (PhysicalDelete — always triggers approval card)
// ---------------------------------------------------------------------------

pub struct TransmissionRemoveTool;

#[async_trait]
impl Tool for TransmissionRemoveTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_remove".into(),
            description: "删除 Transmission 中的种子（高危操作，必经用户审批，防止 PT 误删触发 H&R 或误删本地数据）。默认仅移除种子任务，设置 delete_local_data=true 时同时物理删除已下载的本地文件。".into(),
            risk: ToolRisk::PhysicalDelete,
            parameters: json!({
                "type": "object",
                "properties": {
                    "ids": {
                        "type": "array",
                        "description": "要删除的种子 ID 或 hash 列表"
                    },
                    "delete_local_data": {
                        "type": "boolean",
                        "description": "是否同时物理删除 NAS 本地已下载数据（默认 false，请务必谨慎确认）"
                    }
                },
                "required": ["ids"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let ids = parse_ids_arg(&args)?;
        let delete_local_data = args
            .get("delete_local_data")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        rpc_call(
            &conn.base_url,
            &conn.rpc_path,
            conn.username.as_deref(),
            conn.password.as_deref(),
            "torrent-remove",
            Some(json!({
                "ids": ids,
                "delete-local-data": delete_local_data,
            })),
        )
        .await?;

        Ok(ToolOutput::plain(compact_json(json!({
            "ok": true,
            "removed_count": ids.len(),
            "delete_local_data": delete_local_data,
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 7. transmission_update
// ---------------------------------------------------------------------------

pub struct TransmissionUpdateTool;

#[async_trait]
impl Tool for TransmissionUpdateTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_update".into(),
            description: "修改种子属性：单种上下行限速、做种分享率/空闲时间策略、带宽优先级、连接数、标签（labels）以及 Tracker 增删改（支持 PT 更换 passkey/域名）。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "properties": {
                    "ids": { "type": "array", "description": "目标种子 ID 或 hash 列表" },
                    "download_limited": { "type": "boolean", "description": "是否启用单种下载限速" },
                    "download_limit_kb": { "type": "integer", "description": "单种下载限速（KB/s）" },
                    "upload_limited": { "type": "boolean", "description": "是否启用单种上传限速" },
                    "upload_limit_kb": { "type": "integer", "description": "单种上传限速（KB/s）" },
                    "honors_session_limits": { "type": "boolean", "description": "是否遵循全局限速设置" },
                    "bandwidth_priority": { "type": "integer", "enum": [-1, 0, 1], "description": "带宽优先级（-1低/0正常/1高）" },
                    "peer_limit": { "type": "integer", "description": "单种最大连接数" },
                    "queue_position": { "type": "integer", "description": "队列位置索引" },
                    "seed_ratio_mode": { "type": "integer", "enum": [0, 1, 2], "description": "做种分享率模式：0遵循全局、1单种限值、2无限做种" },
                    "seed_ratio_limit": { "type": "number", "description": "单种做种分享率上限（如 2.0）" },
                    "seed_idle_mode": { "type": "integer", "enum": [0, 1, 2], "description": "空闲停止模式：0遵循全局、1单种限值、2无限" },
                    "seed_idle_limit_min": { "type": "integer", "description": "空闲停止分钟数" },
                    "labels": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "覆盖设置种子标签列表（传空数组可清空标签）"
                    },
                    "tracker_add": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "追加的 Tracker Announce URL 列表"
                    },
                    "tracker_remove": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "要移除的 Tracker ID 列表"
                    },
                    "tracker_replace": {
                        "type": "array",
                        "description": "替换 Tracker，格式为 [tracker_id, new_announce_url, ...]"
                    }
                },
                "required": ["ids"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let ids = parse_ids_arg(&args)?;
        let mut rpc_args = Map::new();
        rpc_args.insert("ids".into(), Value::Array(ids.clone()));

        let mut updated_fields: Vec<&str> = Vec::new();
        let mappings: &[(&str, &str)] = &[
            ("download_limited", "downloadLimited"),
            ("download_limit_kb", "downloadLimit"),
            ("upload_limited", "uploadLimited"),
            ("upload_limit_kb", "uploadLimit"),
            ("honors_session_limits", "honorsSessionLimits"),
            ("bandwidth_priority", "bandwidthPriority"),
            ("peer_limit", "peer-limit"),
            ("queue_position", "queuePosition"),
            ("seed_ratio_mode", "seedRatioMode"),
            ("seed_ratio_limit", "seedRatioLimit"),
            ("seed_idle_mode", "seedIdleMode"),
            ("seed_idle_limit_min", "seedIdleLimit"),
            ("labels", "labels"),
            ("tracker_add", "trackerAdd"),
            ("tracker_remove", "trackerRemove"),
            ("tracker_replace", "trackerReplace"),
        ];

        for (src, dst) in mappings {
            if let Some(v) = args.get(*src)
                && !v.is_null()
            {
                rpc_args.insert((*dst).into(), v.clone());
                updated_fields.push(*src);
            }
        }

        if updated_fields.is_empty() {
            bail!("请至少提供一个要修改的种子属性字段");
        }

        rpc_call(
            &conn.base_url,
            &conn.rpc_path,
            conn.username.as_deref(),
            conn.password.as_deref(),
            "torrent-set",
            Some(Value::Object(rpc_args)),
        )
        .await?;

        Ok(ToolOutput::plain(compact_json(json!({
            "ok": true,
            "target_count": ids.len(),
            "updated_fields": updated_fields,
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 8. transmission_files (Download file management)
// ---------------------------------------------------------------------------

pub struct TransmissionFilesTool;

#[async_trait]
impl Tool for TransmissionFilesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_files".into(),
            description: "管理种子下载文件：选择性下载/跳过内部文件与调整文件优先级（set_files）、不中断做种移动数据目录（move_location）、重命名种子内文件或顶层目录（rename_path）。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["set_files", "move_location", "rename_path"],
                        "description": "文件管理动作"
                    },
                    "id": { "description": "单个种子 ID 或 hash（rename_path 必填；set_files/move_location 可用 id 或 ids）" },
                    "ids": { "type": "array", "description": "批量操作的种子 ID 列表（set_files/move_location 可选）" },
                    "files_wanted": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "action=set_files：要下载的文件索引列表（从 transmission_detail 获取）"
                    },
                    "files_unwanted": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "action=set_files：跳过不下载的文件索引列表"
                    },
                    "priority_high": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "action=set_files：设为高优先级的文件索引列表"
                    },
                    "priority_normal": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "action=set_files：设为普通优先级的文件索引列表"
                    },
                    "priority_low": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "action=set_files：设为低优先级的文件索引列表"
                    },
                    "location": {
                        "type": "string",
                        "description": "action=move_location：目标 NAS 目录绝对路径"
                    },
                    "move_data": {
                        "type": "boolean",
                        "description": "action=move_location：是否实际移动磁盘数据（默认 true；false 仅修改路径指向以重新校验/辅种）"
                    },
                    "path": {
                        "type": "string",
                        "description": "action=rename_path：种子内当前相对路径或顶层目录名"
                    },
                    "new_name": {
                        "type": "string",
                        "description": "action=rename_path：新名称（仅文件名或目录名，不含斜杠）"
                    }
                },
                "required": ["action"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let action = args.get("action").and_then(Value::as_str).unwrap_or("").trim();

        match action {
            "set_files" => {
                let ids = if args.get("ids").is_some() {
                    parse_ids_arg(&args)?
                } else {
                    vec![parse_single_id(&args)?]
                };
                let mut rpc_args = Map::new();
                rpc_args.insert("ids".into(), Value::Array(ids.clone()));

                let mut touched = false;
                for (src, dst) in [
                    ("files_wanted", "files-wanted"),
                    ("files_unwanted", "files-unwanted"),
                    ("priority_high", "priority-high"),
                    ("priority_normal", "priority-normal"),
                    ("priority_low", "priority-low"),
                ] {
                    if let Some(arr) = args.get(src).and_then(Value::as_array) {
                        rpc_args.insert(dst.into(), Value::Array(arr.clone()));
                        touched = true;
                    }
                }
                if !touched {
                    bail!("set_files 至少需要提供 files_wanted、files_unwanted 或 priority_* 之一");
                }

                rpc_call(
                    &conn.base_url,
                    &conn.rpc_path,
                    conn.username.as_deref(),
                    conn.password.as_deref(),
                    "torrent-set",
                    Some(Value::Object(rpc_args)),
                )
                .await?;

                Ok(ToolOutput::plain(compact_json(json!({
                    "ok": true,
                    "action": "set_files",
                    "target_count": ids.len(),
                }))?))
            }
            "move_location" => {
                let ids = if args.get("ids").is_some() {
                    parse_ids_arg(&args)?
                } else {
                    vec![parse_single_id(&args)?]
                };
                let location = args
                    .get("location")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("move_location 需要提供目标目录 location"))?;
                let move_data = args.get("move_data").and_then(Value::as_bool).unwrap_or(true);

                rpc_call_with_timeout(
                    &conn.base_url,
                    &conn.rpc_path,
                    conn.username.as_deref(),
                    conn.password.as_deref(),
                    "torrent-set-location",
                    Some(json!({
                        "ids": ids,
                        "location": location,
                        "move": move_data,
                    })),
                    60,
                )
                .await?;

                Ok(ToolOutput::plain(compact_json(json!({
                    "ok": true,
                    "action": "move_location",
                    "target_count": ids.len(),
                    "location": location,
                    "move_data": move_data,
                }))?))
            }
            "rename_path" => {
                let id = parse_single_id(&args)?;
                let path = args
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("rename_path 需要提供当前相对路径 path"))?;
                let new_name = args
                    .get("new_name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("rename_path 需要提供新名称 new_name"))?;
                if new_name.contains('/') || new_name.contains('\\') {
                    bail!("new_name 不能包含路径分隔符");
                }

                let res = rpc_call(
                    &conn.base_url,
                    &conn.rpc_path,
                    conn.username.as_deref(),
                    conn.password.as_deref(),
                    "torrent-rename-path",
                    Some(json!({
                        "ids": [id],
                        "path": path,
                        "name": new_name,
                    })),
                )
                .await?;

                Ok(ToolOutput::plain(compact_json(json!({
                    "ok": true,
                    "action": "rename_path",
                    "id": res.get("id").and_then(Value::as_i64),
                    "path": res.get("path").and_then(Value::as_str).unwrap_or(path),
                    "name": res.get("name").and_then(Value::as_str).unwrap_or(new_name),
                }))?))
            }
            _ => bail!("不支持的 action: {action}"),
        }
    }
}

// ---------------------------------------------------------------------------
// 9. transmission_session_get (PT service config & diagnostics)
// ---------------------------------------------------------------------------

pub struct TransmissionSessionGetTool;

#[async_trait]
impl Tool for TransmissionSessionGetTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_session_get".into(),
            description: "读取 Transmission 全局 PT 下载服务配置（目录、全局/龟速限速、端口与加密、DHT/PEX/LPD/uTP 开关、队列与做种规则、黑名单），并可选执行入站端口连通性测试（port_test）和任意目录剩余空间查询（check_path）。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "port_test": {
                        "type": "boolean",
                        "description": "是否同时执行 port-test 检测 PT 入站端口是否开放（默认 false）"
                    },
                    "check_path": {
                        "type": "string",
                        "description": "可选：额外检查指定 NAS 目录的可用磁盘空间（GB）"
                    }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let s = rpc_call(
            &conn.base_url,
            &conn.rpc_path,
            conn.username.as_deref(),
            conn.password.as_deref(),
            "session-get",
            None,
        )
        .await?;

        let port_open = if args.get("port_test").and_then(Value::as_bool).unwrap_or(false) {
            rpc_call_with_timeout(
                &conn.base_url,
                &conn.rpc_path,
                conn.username.as_deref(),
                conn.password.as_deref(),
                "port-test",
                None,
                30,
            )
            .await
            .ok()
            .and_then(|v| v.get("port-is-open").and_then(Value::as_bool))
        } else {
            None
        };

        let check_path_space = if let Some(p) = args
            .get("check_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match rpc_call(
                &conn.base_url,
                &conn.rpc_path,
                conn.username.as_deref(),
                conn.password.as_deref(),
                "free-space",
                Some(json!({ "path": p })),
            )
            .await
            {
                Ok(v) => Some(json!({
                    "path": p,
                    "free_gb": v.get("size-bytes").and_then(Value::as_i64).map(bytes_to_gb),
                })),
                Err(e) => Some(json!({
                    "path": p,
                    "error": e.to_string(),
                })),
            }
        } else {
            None
        };

        let payload = json!({
            "version": s.get("version").and_then(Value::as_str),
            "rpc_version": s.get("rpc-version").and_then(Value::as_i64),
            "directories": {
                "download_dir": s.get("download-dir").and_then(Value::as_str),
                "incomplete_dir_enabled": s.get("incomplete-dir-enabled").and_then(Value::as_bool),
                "incomplete_dir": s.get("incomplete-dir").and_then(Value::as_str),
                "rename_partial_files": s.get("rename-partial-files").and_then(Value::as_bool),
                "start_added_torrents": s.get("start-added-torrents").and_then(Value::as_bool),
            },
            "speed": {
                "limit_down_enabled": s.get("speed-limit-down-enabled").and_then(Value::as_bool),
                "limit_down_kb": s.get("speed-limit-down").and_then(Value::as_i64),
                "limit_up_enabled": s.get("speed-limit-up-enabled").and_then(Value::as_bool),
                "limit_up_kb": s.get("speed-limit-up").and_then(Value::as_i64),
                "alt_speed_enabled": s.get("alt-speed-enabled").and_then(Value::as_bool),
                "alt_speed_down_kb": s.get("alt-speed-down").and_then(Value::as_i64),
                "alt_speed_up_kb": s.get("alt-speed-up").and_then(Value::as_i64),
                "alt_speed_time_enabled": s.get("alt-speed-time-enabled").and_then(Value::as_bool),
                "alt_speed_time_begin_min": s.get("alt-speed-time-begin").and_then(Value::as_i64),
                "alt_speed_time_end_min": s.get("alt-speed-time-end").and_then(Value::as_i64),
                "alt_speed_time_day": s.get("alt-speed-time-day").and_then(Value::as_i64),
            },
            "network_and_pt": {
                "peer_port": s.get("peer-port").and_then(Value::as_i64),
                "peer_port_random_on_start": s.get("peer-port-random-on-start").and_then(Value::as_bool),
                "port_forwarding_enabled": s.get("port-forwarding-enabled").and_then(Value::as_bool),
                "port_is_open": port_open,
                "encryption": s.get("encryption").and_then(Value::as_str),
                "peer_limit_global": s.get("peer-limit-global").and_then(Value::as_i64),
                "peer_limit_per_torrent": s.get("peer-limit-per-torrent").and_then(Value::as_i64),
                "dht_enabled": s.get("dht-enabled").and_then(Value::as_bool),
                "pex_enabled": s.get("pex-enabled").and_then(Value::as_bool),
                "lpd_enabled": s.get("lpd-enabled").and_then(Value::as_bool),
                "utp_enabled": s.get("utp-enabled").and_then(Value::as_bool),
            },
            "queues_and_seeding": {
                "download_queue_enabled": s.get("download-queue-enabled").and_then(Value::as_bool),
                "download_queue_size": s.get("download-queue-size").and_then(Value::as_i64),
                "seed_queue_enabled": s.get("seed-queue-enabled").and_then(Value::as_bool),
                "seed_queue_size": s.get("seed-queue-size").and_then(Value::as_i64),
                "queue_stalled_enabled": s.get("queue-stalled-enabled").and_then(Value::as_bool),
                "queue_stalled_minutes": s.get("queue-stalled-minutes").and_then(Value::as_i64),
                "seed_ratio_limited": s.get("seedRatioLimited").and_then(Value::as_bool),
                "seed_ratio_limit": s.get("seedRatioLimit").and_then(Value::as_f64),
                "idle_seeding_limited": s.get("idle-seeding-limit-enabled").and_then(Value::as_bool),
                "idle_seeding_limit_min": s.get("idle-seeding-limit").and_then(Value::as_i64),
            },
            "blocklist": {
                "enabled": s.get("blocklist-enabled").and_then(Value::as_bool),
                "size": s.get("blocklist-size").and_then(Value::as_i64),
                "url": s.get("blocklist-url").and_then(Value::as_str),
            },
            "checked_path_space": check_path_space,
        });
        Ok(ToolOutput::plain(compact_json(payload)?))
    }
}

// ---------------------------------------------------------------------------
// 10. transmission_session_set (Update PT service config)
// ---------------------------------------------------------------------------

pub struct TransmissionSessionSetTool;

#[async_trait]
impl Tool for TransmissionSessionSetTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "transmission_session_set".into(),
            description: "修改 Transmission 全局 PT 下载服务配置（部分更新：仅传需修改的字段），支持全局/龟速限速、下载与未完成目录、DHT/PEX/LPD/uTP 协议开关、端口与加密、队列与做种规则，以及触发黑名单更新（update_blocklist）。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: serde_json::from_str(r#"{
                "type": "object",
                "properties": {
                    "download_dir": { "type": "string", "description": "默认下载目录" },
                    "incomplete_dir_enabled": { "type": "boolean" },
                    "incomplete_dir": { "type": "string" },
                    "rename_partial_files": { "type": "boolean" },
                    "start_added_torrents": { "type": "boolean" },
                    "speed_limit_down_enabled": { "type": "boolean" },
                    "speed_limit_down_kb": { "type": "integer", "description": "全局下载限速（KB/s）" },
                    "speed_limit_up_enabled": { "type": "boolean" },
                    "speed_limit_up_kb": { "type": "integer", "description": "全局上传限速（KB/s）" },
                    "alt_speed_enabled": { "type": "boolean", "description": "是否开启龟速模式" },
                    "alt_speed_down_kb": { "type": "integer" },
                    "alt_speed_up_kb": { "type": "integer" },
                    "alt_speed_time_enabled": { "type": "boolean" },
                    "alt_speed_time_begin_min": { "type": "integer", "description": "定时龟速开始分钟数（0-1439，如 1380=23:00）" },
                    "alt_speed_time_end_min": { "type": "integer", "description": "定时龟速结束分钟数（0-1439）" },
                    "alt_speed_time_day": { "type": "integer", "description": "定时龟速星期位掩码（127=每天）" },
                    "peer_port": { "type": "integer" },
                    "peer_port_random_on_start": { "type": "boolean" },
                    "port_forwarding_enabled": { "type": "boolean" },
                    "encryption": { "type": "string", "enum": ["required", "preferred", "tolerated"] },
                    "peer_limit_global": { "type": "integer" },
                    "peer_limit_per_torrent": { "type": "integer" },
                    "dht_enabled": { "type": "boolean", "description": "PT 建议关闭（false）" },
                    "pex_enabled": { "type": "boolean", "description": "PT 建议关闭（false）" },
                    "lpd_enabled": { "type": "boolean", "description": "PT 建议关闭（false）" },
                    "utp_enabled": { "type": "boolean" },
                    "download_queue_enabled": { "type": "boolean" },
                    "download_queue_size": { "type": "integer" },
                    "seed_queue_enabled": { "type": "boolean" },
                    "seed_queue_size": { "type": "integer" },
                    "seed_ratio_limited": { "type": "boolean" },
                    "seed_ratio_limit": { "type": "number" },
                    "idle_seeding_limited": { "type": "boolean" },
                    "idle_seeding_limit_min": { "type": "integer" },
                    "blocklist_enabled": { "type": "boolean" },
                    "blocklist_url": { "type": "string" },
                    "update_blocklist": { "type": "boolean", "description": "是否立即触发 blocklist-update 更新 IP 黑名单" }
                }
            }"#).expect("valid transmission_session_set schema"),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let conn = load_connection(ctx)?;
        let mut rpc_args = Map::new();
        let mut updated_fields: Vec<&str> = Vec::new();

        let mappings: &[(&str, &str)] = &[
            ("download_dir", "download-dir"),
            ("incomplete_dir_enabled", "incomplete-dir-enabled"),
            ("incomplete_dir", "incomplete-dir"),
            ("rename_partial_files", "rename-partial-files"),
            ("start_added_torrents", "start-added-torrents"),
            ("speed_limit_down_enabled", "speed-limit-down-enabled"),
            ("speed_limit_down_kb", "speed-limit-down"),
            ("speed_limit_up_enabled", "speed-limit-up-enabled"),
            ("speed_limit_up_kb", "speed-limit-up"),
            ("alt_speed_enabled", "alt-speed-enabled"),
            ("alt_speed_down_kb", "alt-speed-down"),
            ("alt_speed_up_kb", "alt-speed-up"),
            ("alt_speed_time_enabled", "alt-speed-time-enabled"),
            ("alt_speed_time_begin_min", "alt-speed-time-begin"),
            ("alt_speed_time_end_min", "alt-speed-time-end"),
            ("alt_speed_time_day", "alt-speed-time-day"),
            ("peer_port", "peer-port"),
            ("peer_port_random_on_start", "peer-port-random-on-start"),
            ("port_forwarding_enabled", "port-forwarding-enabled"),
            ("encryption", "encryption"),
            ("peer_limit_global", "peer-limit-global"),
            ("peer_limit_per_torrent", "peer-limit-per-torrent"),
            ("dht_enabled", "dht-enabled"),
            ("pex_enabled", "pex-enabled"),
            ("lpd_enabled", "lpd-enabled"),
            ("utp_enabled", "utp-enabled"),
            ("download_queue_enabled", "download-queue-enabled"),
            ("download_queue_size", "download-queue-size"),
            ("seed_queue_enabled", "seed-queue-enabled"),
            ("seed_queue_size", "seed-queue-size"),
            ("seed_ratio_limited", "seedRatioLimited"),
            ("seed_ratio_limit", "seedRatioLimit"),
            ("idle_seeding_limited", "idle-seeding-limit-enabled"),
            ("idle_seeding_limit_min", "idle-seeding-limit"),
            ("blocklist_enabled", "blocklist-enabled"),
            ("blocklist_url", "blocklist-url"),
        ];

        for (src, dst) in mappings {
            if let Some(v) = args.get(*src)
                && !v.is_null()
            {
                if matches!(*src, "download_dir" | "incomplete_dir") {
                    let dir_str = v.as_str().map(str::trim).unwrap_or("");
                    if dir_str.is_empty() {
                        bail!("{src} 不能为空");
                    }
                    let norm = crate::orchestrator::safety_floor::validate_whitelist_root(
                        std::path::Path::new(dir_str),
                        &ctx.cfg.data_dir,
                    )
                    .with_context(|| format!("403: {src} 目录不安全: {dir_str}"))?;
                    rpc_args.insert((*dst).into(), Value::String(norm.display().to_string()));
                } else if *src == "blocklist_url" {
                    let url_str = v.as_str().map(str::trim).unwrap_or("");
                    if !url_str.is_empty() {
                        crate::orchestrator::safety_floor::validate_outbound_url(url_str)
                            .with_context(|| "403: blocklist_url 未通过出站 SSRF 安全校验")?;
                    }
                    rpc_args.insert((*dst).into(), Value::String(url_str.to_string()));
                } else {
                    rpc_args.insert((*dst).into(), v.clone());
                }
                updated_fields.push(*src);
            }
        }

        let update_blocklist = args
            .get("update_blocklist")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if updated_fields.is_empty() && !update_blocklist {
            bail!("请至少提供一个要修改的配置项或设置 update_blocklist=true");
        }

        if !updated_fields.is_empty() {
            rpc_call(
                &conn.base_url,
                &conn.rpc_path,
                conn.username.as_deref(),
                conn.password.as_deref(),
                "session-set",
                Some(Value::Object(rpc_args)),
            )
            .await?;
        }

        let blocklist_size = if update_blocklist {
            let res = rpc_call_with_timeout(
                &conn.base_url,
                &conn.rpc_path,
                conn.username.as_deref(),
                conn.password.as_deref(),
                "blocklist-update",
                None,
                90,
            )
            .await?;
            res.get("blocklist-size").and_then(Value::as_i64)
        } else {
            None
        };

        Ok(ToolOutput::plain(compact_json(json!({
            "ok": true,
            "updated_fields": updated_fields,
            "blocklist_updated": if update_blocklist { Some(true) } else { None },
            "blocklist_size": blocklist_size,
        }))?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_host_sanitization_strips_pt_passkey() {
        assert_eq!(
            sanitize_tracker_host("https://kp.m-team.cc/announce.php?passkey=supersecret123456"),
            "kp.m-team.cc"
        );
        assert_eq!(
            sanitize_tracker_host("http://tracker.hdsky.me:8080/announce?key=abc"),
            "tracker.hdsky.me"
        );
    }

    #[test]
    fn compact_torrent_summary_omits_nulls_and_keeps_core_fields() {
        let raw = json!({
            "id": 7,
            "hashString": "abcdef1234567890abcdef1234567890abcdef12",
            "name": "Dune.Part.Two.2024.2160p.REMUX",
            "status": 6,
            "percentDone": 1.0,
            "totalSize": 64424509440_i64,
            "leftUntilDone": 0,
            "rateDownload": 0,
            "rateUpload": 5242880,
            "uploadRatio": 3.4567,
            "uploadedEver": 222666900000_i64,
            "eta": -1,
            "downloadDir": "/share/CACHEDEV5_DATA/PT/Movies",
            "isPrivate": true,
            "error": 0,
            "errorString": "",
            "labels": ["PT", "4K"],
            "trackerStats": [{"host": "https://kp.m-team.cc:443", "announce": "https://kp.m-team.cc/announce.php?passkey=SECRET"}]
        });
        let s = compact_json(compact_torrent_summary(&raw)).unwrap();
        assert!(!s.contains("SECRET"));
        assert!(!s.contains("passkey"));
        assert!(s.contains("\"status\":\"seeding\""));
        assert!(s.contains("\"tracker\":\"kp.m-team.cc\""));
        assert!(s.contains("\"ratio\":3.46"));
    }
}
