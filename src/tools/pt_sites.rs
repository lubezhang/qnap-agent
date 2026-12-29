use crate::contracts::{PtSiteRecord, PtSitesConfigRecord, ToolRisk, ToolSpec};
use crate::integrations::pt_sites::{
    self, PtSortRule, cookie_vault_alias, format_bytes, get_site_profile,
};
use crate::integrations::transmission::{self, TRANSMISSION_PASSWORD_ALIAS};
use crate::storage::core_repo;
use crate::tools::{Tool, ToolContext, ToolOutput};
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use base64::Engine;
use futures_util::future::join_all;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub const PT_SITES_TOOL_NAMES: &[&str] = &[
    "pt_sites_list",
    "pt_sites_describe",
    "pt_sites_account",
    "pt_sites_search",
    "pt_sites_detail",
    "pt_sites_files",
    "pt_sites_export_to_transmission",
];

fn load_pt_sites_config(ctx: &ToolContext) -> Result<PtSitesConfigRecord> {
    ctx.storage
        .with_core_read(core_repo::get_pt_sites_config)
        .context("读取 PT 站点配置失败")
}

fn require_enabled_site(
    ctx: &ToolContext,
    site_id: &str,
) -> Result<(PtSiteRecord, String)> {
    let cfg = load_pt_sites_config(ctx)?;
    let site = cfg
        .sites
        .into_iter()
        .find(|s| s.id == site_id)
        .ok_or_else(|| anyhow!("未找到已配置的 PT 站点: {site_id}"))?;
    if !site.enabled {
        bail!("PT 站点 {site_id} 当前已禁用，请在应用中心启用");
    }
    let alias = cookie_vault_alias(&site.id);
    let cookie = ctx
        .vault
        .get_secret(&alias)?
        .map(|z| z.to_string())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow!("PT 站点 {site_id} 尚未配置有效 Cookie，请在应用中心重新保存"))?;
    Ok((site, cookie))
}

fn compact_json(value: &Value) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn validate_torrent_id(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 40
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        bail!("无效的 torrent_id: {trimmed}");
    }
    Ok(trimmed.to_string())
}

// ---------------------------------------------------------------------------
// 1. pt_sites_list
// ---------------------------------------------------------------------------

pub struct PtSitesListTool;

#[async_trait]
impl Tool for PtSitesListTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "pt_sites_list".into(),
            description: "列出已配置且启用的 PT 站点及各站点能力（搜索模式、文件列表、推种导出权限）；不访问外部网络。".into(),
            parameters: json!({
                "type": "object",
                "properties": {}
            }),
            risk: ToolRisk::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let cfg = load_pt_sites_config(ctx)?;
        let sites: Vec<Value> = cfg
            .sites
            .into_iter()
            .filter(|s| s.enabled)
            .map(|s| {
                let profile = get_site_profile(&s.profile);
                let has_cookie = ctx
                    .vault
                    .get_secret(&cookie_vault_alias(&s.id))
                    .ok()
                    .flatten()
                    .is_some_and(|c| !c.trim().is_empty());
                json!({
                    "site_id": s.id,
                    "name": if s.name.is_empty() {
                        profile.as_ref().map(|p| p.name).unwrap_or(&s.profile)
                    } else {
                        &s.name
                    },
                    "profile": s.profile,
                    "status": s.status,
                    "has_cookie": has_cookie,
                    "search_modes": profile.as_ref().map(|p| p.search_modes).unwrap_or(&["keyword"]),
                    "supports_file_list": profile.as_ref().map(|p| p.supports_file_list).unwrap_or(false),
                    "allow_export": s.allow_export && profile.as_ref().map(|p| p.supports_export).unwrap_or(false),
                })
            })
            .collect();

        Ok(ToolOutput::plain(compact_json(&json!({
            "count": sites.len(),
            "sites": sites
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 2. pt_sites_describe
// ---------------------------------------------------------------------------

pub struct PtSitesDescribeTool;

#[async_trait]
impl Tool for PtSitesDescribeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "pt_sites_describe".into(),
            description: "读取指定 PT 站点支持的搜索模式、分类筛选项（cat/medium/codec/standard/spstate 等）与排序字段；不访问外部网络。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "site_id": { "type": "string", "description": "站点 ID（可先通过 pt_sites_list 获取）" }
                },
                "required": ["site_id"]
            }),
            risk: ToolRisk::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let site_id = args["site_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("缺少参数 site_id"))?;
        let cfg = load_pt_sites_config(ctx)?;
        let site = cfg
            .sites
            .into_iter()
            .find(|s| s.id == site_id && s.enabled)
            .ok_or_else(|| anyhow!("未找到已启用的 PT 站点: {site_id}"))?;
        let profile = get_site_profile(&site.profile)
            .ok_or_else(|| anyhow!("不支持的站点 Profile: {}", site.profile))?;

        Ok(ToolOutput::plain(compact_json(&json!({
            "site_id": site.id,
            "name": if site.name.is_empty() { profile.name } else { &site.name },
            "profile": profile.id,
            "search_modes": profile.search_modes,
            "categories": profile.categories,
            "sort_fields": ["promotion", "seeders", "size_bytes", "leechers", "published_at"],
            "supports_file_list": profile.supports_file_list,
            "allow_export": site.allow_export && profile.supports_export,
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 3. pt_sites_account
// ---------------------------------------------------------------------------

pub struct PtSitesAccountTool;

#[async_trait]
impl Tool for PtSitesAccountTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "pt_sites_account".into(),
            description: "验证指定 PT 站点的 Cookie 有效性，并返回当前账号统计（用户名、等级、上传量、下载量、分享率、魔力值等）。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "site_id": { "type": "string", "description": "站点 ID" }
                },
                "required": ["site_id"]
            }),
            risk: ToolRisk::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let site_id = args["site_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("缺少参数 site_id"))?;
        let (site, cookie) = require_enabled_site(ctx, site_id)?;
        let info = pt_sites::fetch_account(&site, &cookie).await?;

        Ok(ToolOutput::plain(compact_json(&json!({
            "site_id": info.site_id,
            "account_id": info.account_id,
            "username": info.username,
            "level": info.level,
            "uploaded_bytes": info.uploaded_bytes,
            "uploaded_human": info.uploaded_bytes.map(format_bytes),
            "downloaded_bytes": info.downloaded_bytes,
            "downloaded_human": info.downloaded_bytes.map(format_bytes),
            "ratio": info.ratio,
            "bonus": info.bonus,
            "seeding_count": info.seeding_count,
            "sampled_at": info.sampled_at,
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 4. pt_sites_search
// ---------------------------------------------------------------------------

pub struct PtSitesSearchTool;

#[async_trait]
impl Tool for PtSitesSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "pt_sites_search".into(),
            description: "跨 1~5 个已配置 PT 站点并行搜索影视/资源种子，支持关键词或 IMDb ID、站点分类筛选、多字段排序（如 promotion 免费优先、seeders 做种数降序）与分页；输出已自动脱敏 Cookie 与 passkey。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "site_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "目标站点 ID 列表（最多 5 个）；省略时默认搜索全部已启用站点"
                    },
                    "query": { "type": "string", "description": "搜索关键词、IMDb ID（如 tt15398776）或 TMDB ID（UNIT3D 支持）" },
                    "query_kind": {
                        "type": "string",
                        "enum": ["keyword", "imdb", "tmdb"],
                        "description": "查询模式：keyword（默认）、imdb 或 tmdb（仅 UNIT3D）"
                    },
                    "filters": {
                        "type": "object",
                        "description": "站点分类筛选键值对（如 {\"cat\":\"401\",\"spstate\":\"2\"}），可用 pt_sites_describe 查看合法值"
                    },
                    "sort": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "field": { "type": "string", "enum": ["promotion", "seeders", "size_bytes", "leechers", "published_at"] },
                                "direction": { "type": "string", "enum": ["asc", "desc"] }
                            },
                            "required": ["field"]
                        },
                        "description": "快照排序规则数组，如 [{\"field\":\"promotion\",\"direction\":\"asc\"},{\"field\":\"seeders\",\"direction\":\"desc\"}]"
                    },
                    "page": { "type": "integer", "description": "页码（1-based，默认 1）" },
                    "limit": { "type": "integer", "description": "每站点最多返回条数（1-20，默认 10）" }
                },
                "required": ["query"]
            }),
            risk: ToolRisk::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let query = args["query"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("缺少参数 query"))?
            .to_string();
        if query.len() > 200 || query.chars().any(|c| c < ' ') {
            bail!("搜索关键词长度超限或包含控制字符");
        }
        let query_kind = args["query_kind"]
            .as_str()
            .unwrap_or("keyword")
            .trim()
            .to_ascii_lowercase();
        if !matches!(query_kind.as_str(), "keyword" | "imdb" | "tmdb") {
            bail!("query_kind 仅支持 keyword、imdb 或 tmdb");
        }

        let page = args["page"].as_u64().unwrap_or(1).clamp(1, 50) as usize;
        let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 20) as usize;

        let mut filters = HashMap::new();
        if let Some(obj) = args["filters"].as_object() {
            for (k, v) in obj {
                let val_str = match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => if *b { "1".into() } else { "0".into() },
                    _ => continue,
                };
                filters.insert(k.clone(), val_str);
            }
        }

        let sort_rules: Vec<PtSortRule> = args
            .get("sort")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();

        let target_ids: Vec<String> = if let Some(arr) = args["site_ids"].as_array() {
            let ids: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect();
            if ids.is_empty() || ids.len() > 5 {
                bail!("site_ids 须包含 1 到 5 个站点");
            }
            ids
        } else {
            let cfg = load_pt_sites_config(ctx)?;
            let ids: Vec<String> = cfg
                .sites
                .into_iter()
                .filter(|s| s.enabled)
                .take(5)
                .map(|s| s.id)
                .collect();
            if ids.is_empty() {
                bail!("尚未配置任何已启用的 PT 站点，请先在应用中心添加 PT 站点");
            }
            ids
        };

        let mut tasks = Vec::new();
        for sid in target_ids {
            let site_pair = require_enabled_site(ctx, &sid);
            let q = query.clone();
            let qk = query_kind.clone();
            let f = filters.clone();
            let sr = sort_rules.clone();
            tasks.push(async move {
                match site_pair {
                    Err(e) => json!({
                        "site_id": sid,
                        "ok": false,
                        "error": e.to_string(),
                        "items": []
                    }),
                    Ok((site, cookie)) => {
                        match pt_sites::search_site(&site, &cookie, &qk, &q, &f, page).await {
                            Ok(mut res) => {
                                pt_sites::sort_torrents(&mut res.items, &sr);
                                let total_fetched = res.items.len();
                                res.items.truncate(limit);
                                json!({
                                    "site_id": site.id,
                                    "ok": true,
                                    "page": page,
                                    "returned": res.items.len(),
                                    "fetched": total_fetched,
                                    "has_more": res.has_more,
                                    "items": res.items,
                                })
                            }
                            Err(e) => json!({
                                "site_id": site.id,
                                "ok": false,
                                "error": e.to_string(),
                                "items": []
                            }),
                        }
                    }
                }
            });
        }

        let results = join_all(tasks).await;
        let succeeded = results
            .iter()
            .filter(|r| r["ok"].as_bool().unwrap_or(false))
            .count();
        let failed = results.len() - succeeded;

        Ok(ToolOutput::plain(compact_json(&json!({
            "query": query,
            "query_kind": query_kind,
            "succeeded": succeeded,
            "failed": failed,
            "results": results,
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 5. pt_sites_detail
// ---------------------------------------------------------------------------

pub struct PtSitesDetailTool;

#[async_trait]
impl Tool for PtSitesDetailTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "pt_sites_detail".into(),
            description: "读取指定 PT 种子的详细信息摘要，可选附带只读文件数与总大小汇总（include_file_summary）。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "site_id": { "type": "string", "description": "站点 ID" },
                    "torrent_id": { "type": "string", "description": "种子 ID" },
                    "include_file_summary": { "type": "boolean", "description": "是否同时抓取只读文件列表并汇总文件数与总大小（默认 false）" }
                },
                "required": ["site_id", "torrent_id"]
            }),
            risk: ToolRisk::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let site_id = args["site_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("缺少参数 site_id"))?;
        let torrent_id = validate_torrent_id(
            args["torrent_id"]
                .as_str()
                .ok_or_else(|| anyhow!("缺少参数 torrent_id"))?,
        )?;
        let include_file_summary = args["include_file_summary"].as_bool().unwrap_or(false);

        let (site, cookie) = require_enabled_site(ctx, site_id)?;
        let summary = pt_sites::fetch_torrent_detail(&site, &cookie, &torrent_id).await?;

        let mut out = serde_json::to_value(&summary)?;
        if include_file_summary {
            match pt_sites::fetch_torrent_files(&site, &cookie, &torrent_id).await {
                Ok(files) => {
                    let total_bytes: u64 = files.iter().filter_map(|f| f.size_bytes).sum();
                    if let Some(obj) = out.as_object_mut() {
                        obj.insert(
                            "file_summary".into(),
                            json!({
                                "file_count": files.len(),
                                "total_size_bytes": total_bytes,
                                "total_size_human": format_bytes(total_bytes),
                            }),
                        );
                    }
                }
                Err(e) => {
                    if let Some(obj) = out.as_object_mut() {
                        obj.insert("file_summary".into(), Value::Null);
                        obj.insert(
                            "file_summary_error".into(),
                            Value::String(e.to_string()),
                        );
                    }
                }
            }
        }
        Ok(ToolOutput::plain(compact_json(&out)?))
    }
}

// ---------------------------------------------------------------------------
// 6. pt_sites_files
// ---------------------------------------------------------------------------

pub struct PtSitesFilesTool;

#[async_trait]
impl Tool for PtSitesFilesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "pt_sites_files".into(),
            description: "读取指定 PT 种子的只读文件清单（支持 offset/limit 分页），便于在下载前核对分集、音轨或字幕文件。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "site_id": { "type": "string", "description": "站点 ID" },
                    "torrent_id": { "type": "string", "description": "种子 ID" },
                    "offset": { "type": "integer", "description": "起始偏移（默认 0）" },
                    "limit": { "type": "integer", "description": "返回条数（1-100，默认 50）" }
                },
                "required": ["site_id", "torrent_id"]
            }),
            risk: ToolRisk::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let site_id = args["site_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("缺少参数 site_id"))?;
        let torrent_id = validate_torrent_id(
            args["torrent_id"]
                .as_str()
                .ok_or_else(|| anyhow!("缺少参数 torrent_id"))?,
        )?;
        let offset = args["offset"].as_u64().unwrap_or(0) as usize;
        let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize;

        let (site, cookie) = require_enabled_site(ctx, site_id)?;
        let all_files = pt_sites::fetch_torrent_files(&site, &cookie, &torrent_id).await?;
        let total_count = all_files.len();
        let total_size_bytes: u64 = all_files.iter().filter_map(|f| f.size_bytes).sum();
        let page: Vec<_> = all_files.into_iter().skip(offset).take(limit).collect();
        let has_more = offset + page.len() < total_count;

        Ok(ToolOutput::plain(compact_json(&json!({
            "site_id": site_id,
            "torrent_id": torrent_id,
            "total_count": total_count,
            "total_size_bytes": total_size_bytes,
            "total_size_human": format_bytes(total_size_bytes),
            "offset": offset,
            "returned": page.len(),
            "has_more": has_more,
            "files": page,
        }))?))
    }
}

// ---------------------------------------------------------------------------
// 7. pt_sites_export_to_transmission
// ---------------------------------------------------------------------------

pub struct PtSitesExportToTransmissionTool;

#[async_trait]
impl Tool for PtSitesExportToTransmissionTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "pt_sites_export_to_transmission".into(),
            description: "从已开启导出权限的 PT 站点安全下载 .torrent 种子并校验 BitTorrent v1 元数据，直接经后端可信通道投递到内置 Transmission 下载服务；全程绝不向对话或模型暴露 passkey 或种子二进制。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "site_id": { "type": "string", "description": "PT 站点 ID" },
                    "torrent_id": { "type": "string", "description": "PT 种子 ID" },
                    "download_dir": { "type": "string", "description": "可选：指定 Transmission 保存目录" },
                    "paused": { "type": "boolean", "description": "可选：添加后是否保持暂停（默认 false）" },
                    "labels": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：Transmission 标签列表"
                    },
                    "bandwidth_priority": {
                        "type": "integer",
                        "enum": [-1, 0, 1],
                        "description": "可选：带宽优先级（-1 低 / 0 普通 / 1 高）"
                    }
                },
                "required": ["site_id", "torrent_id"]
            }),
            risk: ToolRisk::ReversibleWrite,
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let site_id = args["site_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("缺少参数 site_id"))?;
        let torrent_id = validate_torrent_id(
            args["torrent_id"]
                .as_str()
                .ok_or_else(|| anyhow!("缺少参数 torrent_id"))?,
        )?;

        let (site, cookie) = require_enabled_site(ctx, site_id)?;

        // Ensure Transmission is configured before pulling the torrent from the PT site
        let tr_cfg = ctx
            .storage
            .with_core_read(core_repo::get_transmission_config)
            .context("读取 Transmission 配置失败")?;
        if !tr_cfg.configured {
            bail!("内置 Transmission 下载服务尚未配置，请先在应用中心连接 Transmission");
        }
        let tr_password = ctx
            .vault
            .get_secret(TRANSMISSION_PASSWORD_ALIAS)
            .ok()
            .flatten()
            .map(|z| z.to_string())
            .filter(|s| !s.is_empty());

        // Download & validate .torrent bytes inside trusted backend code
        let (bytes, meta) = pt_sites::download_torrent_bytes(&site, &cookie, &torrent_id).await?;
        let metainfo_b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);

        let mut rpc_args = Map::new();
        rpc_args.insert("metainfo".into(), Value::String(metainfo_b64));
        if let Some(dir) = args["download_dir"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            rpc_args.insert("download-dir".into(), Value::String(dir.to_string()));
        }
        if let Some(paused) = args["paused"].as_bool() {
            rpc_args.insert("paused".into(), Value::Bool(paused));
        }
        if let Some(labels) = args["labels"].as_array() {
            let clean: Vec<Value> = labels
                .iter()
                .filter_map(|v| v.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_string()))
                .collect();
            if !clean.is_empty() {
                rpc_args.insert("labels".into(), Value::Array(clean));
            }
        }
        if let Some(prio) = args["bandwidth_priority"].as_i64()
            && matches!(prio, -1 | 0 | 1)
        {
            rpc_args.insert("bandwidthPriority".into(), json!(prio));
        }

        let rpc_res = transmission::rpc_call(
            &tr_cfg.base_url,
            &tr_cfg.rpc_path,
            tr_cfg.username.as_deref(),
            tr_password.as_deref(),
            "torrent-add",
            Some(Value::Object(rpc_args)),
        )
        .await
        .context("推送种子至 Transmission 失败")?;

        let (duplicate, added_obj) = if let Some(dup) = rpc_res.get("torrent-duplicate") {
            (true, dup)
        } else if let Some(added) = rpc_res.get("torrent-added") {
            (false, added)
        } else {
            (false, &Value::Null)
        };

        Ok(ToolOutput::plain(compact_json(&json!({
            "ok": true,
            "site_id": site.id,
            "torrent_id": torrent_id,
            "duplicate": duplicate,
            "transmission_id": added_obj["id"],
            "name": meta.name,
            "info_hash": meta.info_hash,
            "file_count": meta.file_count,
            "total_size_bytes": meta.total_size_bytes,
            "total_size_human": format_bytes(meta.total_size_bytes),
        }))?))
    }
}
