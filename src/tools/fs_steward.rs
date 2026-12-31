//! Whitelisted file governance tools for 📂 小知:
//! - Strictly confined via `safety_floor::resolve_in_whitelist` + `cap-std` (`O_NOFOLLOW`)
//! - Filters QTS noise dirs (`.@__thumb`, `@Recycle`, `#recycle`, `@Recently-Snapshot`, `._*`)
//! - `fs_read_preview`: hard 64 KB cap, rejects binary files, redacts secrets
//! - `fs_organize_move`: same-mountpoint atomic rename + `UndoLedger` (`inode`/`size`)
//! - `fs_dedup_scan`: size grouping + streaming SHA-256 report ONLY (never auto-deletes)
//! - `fs_delete`: `ToolRisk::PhysicalDelete` (ALWAYS gated by `ApprovalBroker` even in `Full` mode)

use crate::contracts::{ToolRisk, ToolSpec, UndoAction};
use crate::orchestrator::safety_floor::resolve_in_whitelist;
use crate::tools::{Tool, ToolContext, ToolOutput};
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_PREVIEW_BYTES: usize = 64 * 1024;
const MAX_LIST_RESULTS: usize = 200;
const MAX_LIST_DEPTH: usize = 6;
const MAX_DEDUP_SCAN_FILES: usize = 5000;

pub fn is_noise_entry(name: &str) -> bool {
    matches!(
        name,
        ".@__thumb" | "@Recycle" | "#recycle" | "@Recently-Snapshot" | ".DS_Store" | "Thumbs.db"
    ) || name.starts_with("._")
}

pub struct FsListSearchTool;

#[async_trait]
impl Tool for FsListSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "fs_list_search".into(),
            description: "在白名单共享目录内按路径、文件名关键词或扩展名检索文件（自动过滤 .@__thumb/@Recycle 等噪音目录，严防软链逃逸）。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "要检索的白名单目录路径" },
                    "keyword": { "type": "string", "description": "文件名模糊匹配关键词（可选）" },
                    "extension": { "type": "string", "description": "扩展名过滤如 pdf / mkv（可选）" },
                    "max_depth": { "type": "integer", "default": 4 }
                },
                "required": ["path"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let path_str = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let keyword = args.get("keyword").and_then(|v| v.as_str()).map(|s| s.to_lowercase());
        let ext = args
            .get("extension")
            .and_then(|v| v.as_str())
            .map(|s| s.trim_start_matches('.').to_lowercase());
        let max_depth = args
            .get("max_depth")
            .and_then(|v| v.as_u64())
            .unwrap_or(4)
            .min(MAX_LIST_DEPTH as u64) as usize;

        let (root, rel, abs) = resolve_in_whitelist(path_str, &ctx.bot.allowed_roots, &ctx.cfg.data_dir)?;
        let vault = std::sync::Arc::clone(&ctx.vault);
        let abs_for_task = abs.clone();
        let results = tokio::task::spawn_blocking(move || -> Result<Vec<Value>> {
            let cap_root = vault.open_scoped_dir(&root)?;
            let start_dir = if rel.as_os_str().is_empty() {
                cap_root
            } else {
                cap_root.open_dir(&rel).with_context(|| {
                    format!(
                        "403: 无法通过 cap-std 安全打开目录: {}",
                        abs_for_task.display()
                    )
                })?
            };
            let mut results = Vec::new();
            walk_cap_dir(
                &start_dir,
                &abs_for_task,
                0,
                max_depth,
                keyword.as_deref(),
                ext.as_deref(),
                &mut results,
            );
            Ok(results)
        })
        .await
        .context("fs_list_search blocking task failed")??;

        Ok(ToolOutput::plain(serde_json::to_string_pretty(&json!({
            "root": abs.display().to_string(),
            "count": results.len(),
            "truncated": results.len() >= MAX_LIST_RESULTS,
            "entries": results,
        }))?))
    }
}

fn walk_cap_dir(
    dir: &cap_std::fs::Dir,
    abs_prefix: &Path,
    depth: usize,
    max_depth: usize,
    keyword: Option<&str>,
    ext: Option<&str>,
    out: &mut Vec<Value>,
) {
    if depth > max_depth || out.len() >= MAX_LIST_RESULTS {
        return;
    }
    let Ok(entries) = dir.entries() else { return };
    for entry in entries.flatten() {
        if out.len() >= MAX_LIST_RESULTS {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if is_noise_entry(&name) {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        // Never follow symlinks
        if ft.is_symlink() {
            continue;
        }
        let full = abs_prefix.join(&name);
        let is_dir = ft.is_dir();

        let matches_kw = keyword.is_none_or(|kw| name.to_lowercase().contains(kw));
        let matches_ext = ext.is_none_or(|e| {
            !is_dir
                && full
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case(e))
        });

        if matches_kw && matches_ext {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(json!({
                "path": full.display().to_string(),
                "name": name,
                "is_dir": is_dir,
                "size": size,
            }));
        }

        if is_dir && depth < max_depth {
            if let Ok(sub) = dir.open_dir(&name) {
                walk_cap_dir(&sub, &full, depth + 1, max_depth, keyword, ext, out);
            }
        }
    }
}

pub struct FsReadPreviewTool;

#[async_trait]
impl Tool for FsReadPreviewTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "fs_read_preview".into(),
            description: "安全预览白名单内文本或日志文件片段（硬上限 64 KB，拒绝二进制文件，自动脱敏凭据）。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "目标文件绝对路径" },
                    "max_bytes": { "type": "integer", "default": 16384 }
                },
                "required": ["path"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let path_str = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let max_bytes = args
            .get("max_bytes")
            .and_then(|v| v.as_u64())
            .unwrap_or(16384)
            .min(MAX_PREVIEW_BYTES as u64) as usize;

        let (root, rel, abs) = resolve_in_whitelist(path_str, &ctx.bot.allowed_roots, &ctx.cfg.data_dir)?;
        let vault = std::sync::Arc::clone(&ctx.vault);
        let abs_for_task = abs.clone();
        let (total_size, preview_bytes, truncated, redacted) =
            tokio::task::spawn_blocking(move || -> Result<(u64, usize, bool, String)> {
                let cap_root = vault.open_scoped_dir(&root)?;
                let mut file = cap_root.open(&rel).with_context(|| {
                    format!("403: cap-std 拒绝打开文件: {}", abs_for_task.display())
                })?;
                let total_size = file.metadata()?.len();

                let mut buf = vec![0u8; max_bytes];
                let n = file.read(&mut buf)?;
                buf.truncate(n);
                let truncated = (n as u64) < total_size;

                // Reject binary files
                if buf.contains(&0u8) {
                    bail!(
                        "拒绝读取二进制文件（检测到 NUL 字节）: {}",
                        abs_for_task.display()
                    );
                }

                // When truncated mid-UTF-8 multibyte character (e.g. CJK), trim trailing incomplete bytes
                let text = match std::str::from_utf8(&buf) {
                    Ok(s) => s.to_string(),
                    Err(e) if truncated && e.error_len().is_none() => {
                        std::str::from_utf8(&buf[..e.valid_up_to()])
                            .unwrap_or("")
                            .to_string()
                    }
                    Err(_) => {
                        bail!(
                            "拒绝读取非 UTF-8 文本/二进制文件: {}",
                            abs_for_task.display()
                        );
                    }
                };
                let preview_bytes = text.len();
                let redacted = vault.redact_text(&text);
                Ok((total_size, preview_bytes, truncated, redacted))
            })
            .await
            .context("fs_read_preview blocking task failed")??;

        Ok(ToolOutput::plain(serde_json::to_string_pretty(&json!({
            "path": abs.display().to_string(),
            "total_bytes": total_size,
            "preview_bytes": preview_bytes,
            "truncated": truncated,
            "content": redacted,
        }))?))
    }
}

pub struct FsOrganizeMoveTool;

#[async_trait]
impl Tool for FsOrganizeMoveTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "fs_organize_move".into(),
            description: "在白名单目录内执行同挂载点可逆移动/重命名归档，自动写入 Undo 账本支持一键撤销（禁跨挂载点静默拷贝）。".into(),
            risk: ToolRisk::ReversibleWrite,
            parameters: json!({
                "type": "object",
                "properties": {
                    "src": { "type": "string", "description": "源文件绝对路径" },
                    "dst": { "type": "string", "description": "目标绝对路径" }
                },
                "required": ["src", "dst"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let src_str = args.get("src").and_then(|v| v.as_str()).unwrap_or("");
        let dst_str = args.get("dst").and_then(|v| v.as_str()).unwrap_or("");

        let (_sroot, _srel, src_abs) =
            resolve_in_whitelist(src_str, &ctx.bot.allowed_roots, &ctx.cfg.data_dir)?;
        let (_droot, _drel, dst_abs) =
            resolve_in_whitelist(dst_str, &ctx.bot.allowed_roots, &ctx.cfg.data_dir)?;

        if !src_abs.exists() {
            bail!("源文件不存在: {}", src_abs.display());
        }
        if dst_abs.exists() {
            bail!("目标路径已存在同名文件，为防覆盖已中止: {}", dst_abs.display());
        }

        let src_meta = std::fs::symlink_metadata(&src_abs)?;
        if src_meta.file_type().is_symlink() {
            bail!("403: 禁止移动软链接文件");
        }

        let dst_parent = dst_abs
            .parent()
            .ok_or_else(|| anyhow::anyhow!("目标路径缺少父目录"))?;
        std::fs::create_dir_all(dst_parent)?;
        let dst_parent_meta = std::fs::metadata(dst_parent)?;

        // Enforce same mountpoint (zero silent cross-mount copy+delete)
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt;
            if src_meta.dev() != dst_parent_meta.dev() {
                bail!(
                    "禁止静默跨挂载点移动/拷贝文件（源 dev={} != 目标 dev={}）",
                    src_meta.dev(),
                    dst_parent_meta.dev()
                );
            }
            src_meta.ino()
        };
        #[cfg(not(unix))]
        let inode = 0u64;
        let size = src_meta.len();

        std::fs::rename(&src_abs, &dst_abs)
            .with_context(|| format!("move {} -> {}", src_abs.display(), dst_abs.display()))?;

        let summary = format!(
            "移动 {} → {}",
            src_abs.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            dst_abs.display()
        );
        let entry = ctx.undo.record(
            Some(ctx.thread_id.clone()),
            &ctx.bot.id,
            &summary,
            UndoAction::FsMove {
                src: src_abs.display().to_string(),
                dst: dst_abs.display().to_string(),
                inode,
                size,
            },
        )?;

        Ok(ToolOutput {
            content: serde_json::to_string_pretty(&json!({
                "status": "moved",
                "src": src_abs.display().to_string(),
                "dst": dst_abs.display().to_string(),
                "undo_id": entry.id,
                "size": size,
            }))?,
            outward_tag: Some("fs_organize_move".into()),
            undo_id: Some(entry.id),
        })
    }
}

pub struct FsDedupScanTool;

#[async_trait]
impl Tool for FsDedupScanTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "fs_dedup_scan".into(),
            description: "扫描白名单目录内的重复文件（先按大小分组再流式 SHA-256），仅输出节省空间报告，绝不自动删除。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "要扫描的白名单目录" },
                    "max_files": { "type": "integer", "default": 1000 }
                },
                "required": ["path"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let path_str = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let max_files = args
            .get("max_files")
            .and_then(|v| v.as_u64())
            .unwrap_or(1000)
            .min(MAX_DEDUP_SCAN_FILES as u64) as usize;

        let (root, rel, abs) = resolve_in_whitelist(path_str, &ctx.bot.allowed_roots, &ctx.cfg.data_dir)?;
        let vault = std::sync::Arc::clone(&ctx.vault);

        let report = tokio::task::spawn_blocking(move || -> Result<Value> {
            let cap_root = vault.open_scoped_dir(&root)?;
            let start_dir = if rel.as_os_str().is_empty() {
                cap_root
            } else {
                cap_root.open_dir(&rel)?
            };

            let mut by_size: HashMap<u64, Vec<ScannedEntry>> = HashMap::new();
            let mut scanned = 0usize;
            collect_files_by_size(
                &start_dir,
                &abs,
                Path::new(""),
                0,
                max_files,
                &mut scanned,
                &mut by_size,
            );

            let mut dup_groups: Vec<Value> = Vec::new();
            let mut reclaimable_bytes: u64 = 0;
            let mut hardlinks_skipped: usize = 0;

            for (size, entries) in by_size {
                if entries.len() < 2 || size == 0 {
                    continue;
                }

                // Deduplicate hardlinks sharing the same physical (dev, ino) before hashing:
                // PT seeding + MediaHub libraries rely heavily on hardlinks, which consume 0 extra bytes.
                let mut physical_entries: Vec<(ScannedEntry, Vec<String>)> = Vec::new();
                let mut by_inode: HashMap<(u64, u64), usize> = HashMap::new();
                for entry in entries {
                    if let Some((dev, ino)) = entry.dev_ino {
                        if let Some(&idx) = by_inode.get(&(dev, ino)) {
                            physical_entries[idx]
                                .1
                                .push(entry.abs_path.display().to_string());
                            hardlinks_skipped += 1;
                            continue;
                        }
                        let idx = physical_entries.len();
                        by_inode.insert((dev, ino), idx);
                        let p_str = entry.abs_path.display().to_string();
                        physical_entries.push((entry, vec![p_str]));
                    } else {
                        let p_str = entry.abs_path.display().to_string();
                        physical_entries.push((entry, vec![p_str]));
                    }
                }

                if physical_entries.len() < 2 {
                    continue;
                }

                let mut by_hash: HashMap<String, Vec<Vec<String>>> = HashMap::new();
                for (entry, hardlink_paths) in physical_entries {
                    if let Ok(h) = streaming_sha256_cap(&start_dir, &entry.rel_path) {
                        by_hash.entry(h).or_default().push(hardlink_paths);
                    }
                }
                for (hash, inode_groups) in by_hash {
                    if inode_groups.len() >= 2 {
                        reclaimable_bytes += size * (inode_groups.len() as u64 - 1);
                        let flat_files: Vec<String> = inode_groups
                            .iter()
                            .filter_map(|g| g.first().cloned())
                            .collect();
                        let hardlink_sets: Vec<&Vec<String>> =
                            inode_groups.iter().filter(|g| g.len() > 1).collect();
                        let mut item = json!({
                            "sha256": &hash[..16],
                            "size_bytes": size,
                            "physical_copies": inode_groups.len(),
                            "files": flat_files,
                        });
                        if !hardlink_sets.is_empty() {
                            item["hardlink_aliases"] = json!(hardlink_sets);
                        }
                        dup_groups.push(item);
                    }
                }
            }

            Ok(json!({
                "scanned_files": scanned,
                "hardlinks_skipped": hardlinks_skipped,
                "duplicate_groups": dup_groups,
                "reclaimable_bytes": reclaimable_bytes,
                "note": "仅生成重复文件报告，未删除任何文件；同 inode 硬链接已自动去重不计入可释放空间；如需清理请经主人确认后逐项走 fs_delete 审批卡。"
            }))
        })
        .await
        .context("fs_dedup_scan blocking task failed")??;

        Ok(ToolOutput::plain(serde_json::to_string_pretty(&report)?))
    }
}

struct ScannedEntry {
    rel_path: PathBuf,
    abs_path: PathBuf,
    dev_ino: Option<(u64, u64)>,
}

fn collect_files_by_size(
    dir: &cap_std::fs::Dir,
    abs_prefix: &Path,
    rel_prefix: &Path,
    depth: usize,
    max_files: usize,
    scanned: &mut usize,
    by_size: &mut HashMap<u64, Vec<ScannedEntry>>,
) {
    if depth > MAX_LIST_DEPTH || *scanned >= max_files {
        return;
    }
    let Ok(entries) = dir.entries() else { return };
    for entry in entries.flatten() {
        if *scanned >= max_files {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if is_noise_entry(&name) {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let full = abs_prefix.join(&name);
        let rel = rel_prefix.join(&name);
        if ft.is_dir() {
            if let Ok(sub) = dir.open_dir(&name) {
                collect_files_by_size(&sub, &full, &rel, depth + 1, max_files, scanned, by_size);
            }
        } else if ft.is_file() {
            *scanned += 1;
            if let Ok(meta) = entry.metadata() {
                let dev_ino = file_dev_ino(dir, &name);
                by_size.entry(meta.len()).or_default().push(ScannedEntry {
                    rel_path: rel,
                    abs_path: full,
                    dev_ino,
                });
            }
        }
    }
}

#[cfg(unix)]
fn file_dev_ino(dir: &cap_std::fs::Dir, name: &str) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let f = dir.open(name).ok()?.into_std();
    let meta = f.metadata().ok()?;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn file_dev_ino(_dir: &cap_std::fs::Dir, _name: &str) -> Option<(u64, u64)> {
    None
}

fn streaming_sha256_cap(base_dir: &cap_std::fs::Dir, rel_path: &Path) -> Result<String> {
    let mut f = base_dir.open(rel_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub struct FsDeleteTool;

#[async_trait]
impl Tool for FsDeleteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "fs_delete".into(),
            description: "物理删除白名单内的指定文件或空目录（不可逆高危操作，任何模式下均强制弹出审批卡由主人点击允许）。".into(),
            risk: ToolRisk::PhysicalDelete,
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "要物理删除的文件或空目录绝对路径" },
                    "reason": { "type": "string", "description": "删除原因说明" }
                },
                "required": ["path"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let path_str = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let (root, rel, abs) = resolve_in_whitelist(path_str, &ctx.bot.allowed_roots, &ctx.cfg.data_dir)?;
        if rel.as_os_str().is_empty() {
            bail!("403: 禁止删除白名单根目录本身");
        }
        let cap_root = ctx.vault.open_scoped_dir(&root)?;
        let meta = std::fs::symlink_metadata(&abs)?;
        if meta.file_type().is_symlink() {
            bail!("403: 禁止通过软链接执行删除");
        }

        if meta.is_dir() {
            cap_root
                .remove_dir(&rel)
                .with_context(|| format!("remove empty dir {}", abs.display()))?;
        } else {
            cap_root
                .remove_file(&rel)
                .with_context(|| format!("remove file {}", abs.display()))?;
        }

        Ok(ToolOutput {
            content: serde_json::to_string_pretty(&json!({
                "status": "deleted",
                "path": abs.display().to_string(),
            }))?,
            outward_tag: Some("fs_delete".into()),
            undo_id: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::memory::ZeroClawMemoryEngine;
    use crate::adapters::security::{SandboxVault, VaultSandbox};
    use crate::config::AppConfig;
    use crate::contracts::{ApprovalMode, Authority, BotProfile};
    use crate::orchestrator::broker::ApprovalBroker;
    use crate::orchestrator::bus::EventBus;
    use crate::orchestrator::memory_layers::MemoryLayers;
    use crate::orchestrator::undo::UndoManager;
    use crate::storage::Storage;
    use chrono::Utc;
    use std::sync::Arc;

    fn mk_ctx(share_root: &Path) -> (tempfile::TempDir, ToolContext) {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::tempdir_in(&base).unwrap();
        let cfg = AppConfig::new(dir.path().join("data"), "127.0.0.1".into(), 8630).unwrap();
        let storage = Storage::open(&cfg).unwrap();
        let vault = Arc::new(VaultSandbox::open(&cfg).unwrap());
        vault.set_secret("k", "sk-secret-in-file-999999").unwrap();
        let bus = EventBus::new(&cfg, Arc::clone(&vault) as Arc<dyn SandboxVault>);
        let engine = Arc::new(ZeroClawMemoryEngine::new(cfg.clone()));
        let memory = MemoryLayers::new(cfg.clone(), Arc::clone(&storage), Arc::clone(&vault) as Arc<dyn SandboxVault>, engine).unwrap();
        let broker = ApprovalBroker::new(Arc::clone(&storage), Arc::clone(&bus));
        let undo = UndoManager::new(Arc::clone(&storage), Arc::clone(&bus), Arc::clone(&memory));

        let bot = BotProfile {
            id: "xiaozhi_fs".into(),
            name: "小知".into(),
            emoji: "📂".into(),
            color: "#10B981".into(),
            role_summary: "".into(),
            group_name: None,
            provider_id: None,
            model: None,
            thinking_level: None,
            approval_mode: ApprovalMode::Full,
            allowed_tools: vec![
                "fs_list_search".into(),
                "fs_read_preview".into(),
                "fs_organize_move".into(),
                "fs_dedup_scan".into(),
                "fs_delete".into(),
            ],
            allowed_roots: vec![share_root.to_string_lossy().into()],
            memory_grants: vec![],
            memory_enabled: true,
            auto_upkeep_enabled: false,
            room_capture_enabled: false,
            pinned: true,
            hidden: false,
            builtin: true,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let ctx = ToolContext {
            cfg,
            storage: {
                storage
                    .with_core_write(|c| {
                        crate::storage::core_repo::set_allowed_roots(
                            c,
                            &[share_root.to_string_lossy().to_string()],
                        )
                    })
                    .unwrap();
                storage
            },
            vault,
            memory,
            broker,
            undo,
            bus,
            bot,
            thread_id: "t1".into(),
            assignment_id: "a1".into(),
            authority: Authority::Owner,
            delegation_chain: vec!["b1".into()],
            coordinator: None,
            routines: None,
        };
        (dir, ctx)
    }

    #[tokio::test]
    async fn filters_noise_redacts_preview_moves_and_dedups() {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        std::fs::create_dir_all(&base).unwrap();
        let share_dir = tempfile::tempdir_in(&base).unwrap();
        let share = share_dir.path();
        std::fs::create_dir_all(share.join(".@__thumb")).unwrap();
        std::fs::create_dir_all(share.join("@Recycle")).unwrap();
        std::fs::write(share.join(".@__thumb/thumb.jpg"), "junk").unwrap();
        std::fs::write(share.join("@Recycle/old.txt"), "junk").unwrap();
        std::fs::write(share.join("._appledouble"), "junk").unwrap();
        std::fs::write(share.join("doc1.txt"), "hello sk-secret-in-file-999999").unwrap();
        std::fs::write(share.join("doc2.txt"), "hello sk-secret-in-file-999999").unwrap();

        let (_tmp, ctx) = mk_ctx(share);

        // 1. Noise dirs skipped
        let list_out = FsListSearchTool
            .execute(&ctx, json!({ "path": share.display().to_string() }))
            .await
            .unwrap();
        assert!(!list_out.content.contains(".@__thumb"));
        assert!(!list_out.content.contains("@Recycle"));
        assert!(!list_out.content.contains("._appledouble"));
        assert!(list_out.content.contains("doc1.txt"));

        // 2. Preview redacts vault secrets
        let prev_out = FsReadPreviewTool
            .execute(&ctx, json!({ "path": share.join("doc1.txt").display().to_string() }))
            .await
            .unwrap();
        assert!(!prev_out.content.contains("sk-secret-in-file-999999"));
        assert!(prev_out.content.contains("[REDACTED"));

        // 3. Dedup scans and reports without deleting
        let dedup_out = FsDedupScanTool
            .execute(&ctx, json!({ "path": share.display().to_string() }))
            .await
            .unwrap();
        assert!(dedup_out.content.contains("doc1.txt"));
        assert!(dedup_out.content.contains("doc2.txt"));
        assert!(share.join("doc1.txt").exists() && share.join("doc2.txt").exists());

        // 4. Move + Undo restores cleanly
        let move_out = FsOrganizeMoveTool
            .execute(
                &ctx,
                json!({
                    "src": share.join("doc1.txt").display().to_string(),
                    "dst": share.join("2026/doc1.txt").display().to_string()
                }),
            )
            .await
            .unwrap();
        assert!(share.join("2026/doc1.txt").exists());
        assert!(!share.join("doc1.txt").exists());
        let undo_id = move_out.undo_id.unwrap();
        ctx.undo.revert(&undo_id, "owner").unwrap();
        assert!(share.join("doc1.txt").exists());
        assert!(!share.join("2026/doc1.txt").exists());
    }

    #[tokio::test]
    async fn dedup_skips_hardlinks_and_preview_handles_truncated_cjk() {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        std::fs::create_dir_all(&base).unwrap();
        let share_dir = tempfile::tempdir_in(&base).unwrap();
        let share = share_dir.path();

        // Create a file and a hardlink pointing to the same inode (PT seed + MediaHub layout)
        let pt_file = share.join("movie-seed.mkv");
        let hub_link = share.join("movie-library.mkv");
        std::fs::write(&pt_file, "identical-video-payload-1234567890").unwrap();
        std::fs::hard_link(&pt_file, &hub_link).unwrap();

        // Create a UTF-8 CJK file and preview with max_bytes landing mid-character (5 bytes in 3-byte CJK)
        let cjk_file = share.join("notes.txt");
        std::fs::write(&cjk_file, "你好世界测试截断").unwrap();

        let (_tmp, ctx) = mk_ctx(share);

        let dedup_out = FsDedupScanTool
            .execute(&ctx, json!({ "path": share.display().to_string() }))
            .await
            .unwrap();
        let dedup_val: Value = serde_json::from_str(&dedup_out.content).unwrap();
        assert_eq!(dedup_val["duplicate_groups"].as_array().unwrap().len(), 0);
        assert_eq!(dedup_val["reclaimable_bytes"], 0);
        #[cfg(unix)]
        assert_eq!(dedup_val["hardlinks_skipped"], 1);

        let prev_out = FsReadPreviewTool
            .execute(
                &ctx,
                json!({
                    "path": cjk_file.display().to_string(),
                    "max_bytes": 5
                }),
            )
            .await
            .unwrap();
        let prev_val: Value = serde_json::from_str(&prev_out.content).unwrap();
        assert_eq!(prev_val["content"], "你");
        assert_eq!(prev_val["truncated"], true);
    }
}
