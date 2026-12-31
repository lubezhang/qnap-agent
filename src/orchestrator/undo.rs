//! UndoLedger manager supporting reversible `memory_edit`, `bot_patch`, and
//! inode/size-verified `fs_move` rollbacks.

use crate::contracts::{
    BotProfile, MessageRecord, MessageRole, RoutineRecord, UndoAction, UndoEntry,
};
use crate::orchestrator::bus::EventBus;
use crate::orchestrator::memory_layers::MemoryLayers;
use crate::storage::{Storage, core_repo, messages_repo};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

pub struct UndoManager {
    storage: Arc<Storage>,
    bus: Arc<EventBus>,
    memory: Arc<MemoryLayers>,
    revert_lock: std::sync::Mutex<()>,
}

impl UndoManager {
    pub fn new(storage: Arc<Storage>, bus: Arc<EventBus>, memory: Arc<MemoryLayers>) -> Arc<Self> {
        Arc::new(Self {
            storage,
            bus,
            memory,
            revert_lock: std::sync::Mutex::new(()),
        })
    }

    pub fn record(
        &self,
        thread_id: Option<String>,
        bot_id: &str,
        summary: &str,
        action: UndoAction,
    ) -> Result<UndoEntry> {
        let entry = UndoEntry {
            id: Uuid::now_v7().to_string(),
            thread_id: thread_id.clone(),
            bot_id: bot_id.to_string(),
            summary: summary.to_string(),
            action,
            reverted: false,
            reverted_at: None,
            created_at: Utc::now(),
        };
        self.storage
            .with_core_write(|c| core_repo::insert_undo(c, &entry))?;

        if let Some(tid) = thread_id.as_ref() {
            let msg = MessageRecord {
                id: Uuid::now_v7().to_string(),
                thread_id: tid.clone(),
                role: MessageRole::Undo,
                bot_id: Some(bot_id.to_string()),
                content: summary.to_string(),
                reasoning: None,
                metadata: json!({
                    "undo_id": entry.id,
                    "reverted": false,
                }),
                pending_req_id: None,
                created_at: entry.created_at,
            };
            let _ = self
                .storage
                .with_messages_write(|c| messages_repo::insert_message(c, &msg));
        }

        self.bus.emit(
            "undo.recorded",
            thread_id,
            Some(bot_id.to_string()),
            serde_json::to_value(&entry).unwrap_or_else(|_| json!({})),
        );
        Ok(entry)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<UndoEntry>> {
        self.storage.with_core_read(|c| core_repo::list_undo(c, limit))
    }

    pub fn revert(&self, undo_id: &str, actor: &str) -> Result<UndoEntry> {
        let _revert_guard = self.revert_lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = self
            .storage
            .with_core_read(|c| core_repo::get_undo(c, undo_id))?
        else {
            bail!("未找到撤销记录: {undo_id}");
        };
        if entry.reverted {
            bail!("该操作已经撤销过，不能重复回滚");
        }

        match &entry.action {
            UndoAction::FsMove {
                src,
                dst,
                inode,
                size,
            } => {
                // Re-validate both endpoints against the CURRENT global whitelist & Safety Floor (O_NOFOLLOW)
                let global_roots = self
                    .storage
                    .with_core_read(core_repo::get_allowed_roots)
                    .unwrap_or_default();
                let (_sroot, _srel, src_abs) = crate::orchestrator::safety_floor::resolve_in_whitelist(
                    src,
                    &global_roots,
                    self.memory.data_dir(),
                )
                .with_context(|| format!("回滚被安全沙箱拒绝：原始路径不在当前白名单 ({src})"))?;
                let (_droot, _drel, dst_abs) = crate::orchestrator::safety_floor::resolve_in_whitelist(
                    dst,
                    &global_roots,
                    self.memory.data_dir(),
                )
                .with_context(|| format!("回滚被安全沙箱拒绝：目标路径不在当前白名单 ({dst})"))?;

                if !dst_abs.exists() {
                    bail!("回滚失败：目标文件已不存在 ({dst})");
                }
                if src_abs.exists() {
                    bail!("回滚失败：原始路径已存在同名文件 ({src})，为防覆盖已拒绝回滚");
                }
                let meta = std::fs::symlink_metadata(&dst_abs)
                    .with_context(|| format!("stat {dst}"))?;
                if meta.file_type().is_symlink() {
                    bail!("回滚被安全沙箱拒绝：目标路径为软链接 ({dst})");
                }
                if meta.len() != *size {
                    bail!(
                        "回滚失败：目标文件大小已变化（预期 {} 字节，实际 {} 字节），疑似已被修改",
                        size,
                        meta.len()
                    );
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if *inode != 0 && meta.ino() != *inode {
                        bail!(
                            "回滚失败：目标文件 inode 已变化（预期 {}，实际 {}），疑似被替换",
                            inode,
                            meta.ino()
                        );
                    }
                }
                if let Some(parent) = src_abs.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(&dst_abs, &src_abs)
                    .with_context(|| format!("revert move {dst} -> {src}"))?;
            }
            UndoAction::MemoryEdit {
                bot_id,
                rel_path,
                before_text,
                after_hash,
                after_text,
                unblock_term,
            } => {
                if let Some(term) = unblock_term
                    && !term.trim().is_empty()
                {
                    let _ = self.memory.remove_from_blocklist(term);
                }
                self.memory
                    .revert_memory_edit_safely(
                        bot_id,
                        rel_path,
                        before_text,
                        after_text.as_deref(),
                        after_hash,
                        "undo_revert",
                    )
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            UndoAction::BotPatch { before_json, .. } => {
                let bot: BotProfile = serde_json::from_value(before_json.clone())
                    .context("deserialize BotProfile snapshot")?;
                self.storage.with_core_write(|c| core_repo::upsert_bot(c, &bot))?;
                self.bus.emit(
                    "bot.updated",
                    entry.thread_id.clone(),
                    Some(bot.id.clone()),
                    serde_json::to_value(&bot).unwrap_or_else(|_| json!({})),
                );
            }
            UndoAction::BotCreate { bot_id, bot_name } => {
                self.storage.with_core_write(|c| core_repo::delete_bot(c, bot_id))?;
                self.memory.cleanup_bot_files(bot_id);
                self.bus.emit(
                    "bot.deleted",
                    entry.thread_id.clone(),
                    Some(bot_id.clone()),
                    json!({
                        "bot_id": bot_id,
                        "bot_name": bot_name,
                    }),
                );
            }
            UndoAction::RoutineCreate {
                routine_id,
                routine_name,
            } => {
                self.storage
                    .with_core_write(|c| core_repo::delete_routine(c, routine_id))?;
                self.bus.emit(
                    "routine.deleted",
                    entry.thread_id.clone(),
                    Some(entry.bot_id.clone()),
                    json!({
                        "id": routine_id,
                        "name": routine_name,
                    }),
                );
            }
            UndoAction::RoutineUpdate { before_json, .. }
            | UndoAction::RoutineDelete { before_json } => {
                let routine: RoutineRecord = serde_json::from_value(before_json.clone())
                    .context("deserialize RoutineRecord snapshot")?;
                self.storage
                    .with_core_write(|c| core_repo::upsert_routine(c, &routine))?;
                self.bus.emit(
                    "routine.updated",
                    entry.thread_id.clone(),
                    Some(routine.bot_id.clone()),
                    serde_json::to_value(&routine).unwrap_or_else(|_| json!({})),
                );
            }
        }

        self.storage.with_core_write(|c| {
            core_repo::mark_undo_reverted(c, undo_id)?;
            core_repo::append_audit(c, actor, "undo.revert", undo_id, "ok", &entry.summary)?;
            Ok(())
        })?;

        let mut updated = entry;
        updated.reverted = true;
        updated.reverted_at = Some(Utc::now());

        self.bus.emit(
            "undo.recorded",
            updated.thread_id.clone(),
            Some(updated.bot_id.clone()),
            serde_json::to_value(&updated).unwrap_or_else(|_| json!({})),
        );

        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::memory::ZeroClawMemoryEngine;
    use crate::adapters::security::{SandboxVault, VaultSandbox};
    use crate::config::AppConfig;

    #[test]
    fn fs_move_undo_verifies_inode_and_size_and_restores_file() {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::tempdir_in(&base).unwrap();
        let data_dir = dir.path().join("agent-data");
        let share_dir = dir.path().join("share-media");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&share_dir).unwrap();

        let cfg = AppConfig::new(data_dir, "127.0.0.1".into(), 8630).unwrap();
        let storage = Storage::open(&cfg).unwrap();
        storage
            .with_core_write(|c| {
                core_repo::set_allowed_roots(c, &[share_dir.to_string_lossy().to_string()])
            })
            .unwrap();
        let vault = Arc::new(VaultSandbox::open(&cfg).unwrap());
        let bus = EventBus::new(&cfg, Arc::clone(&vault) as Arc<dyn SandboxVault>);
        let engine = Arc::new(ZeroClawMemoryEngine::new(cfg.clone()));
        let memory = MemoryLayers::new(cfg, Arc::clone(&storage), vault, engine).unwrap();
        let undo = UndoManager::new(Arc::clone(&storage), bus, memory);

        let src = share_dir.join("a.txt");
        let dst = share_dir.join("sub/b.txt");
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::write(&src, "hello qnap").unwrap();
        std::fs::rename(&src, &dst).unwrap();

        let meta = std::fs::metadata(&dst).unwrap();
        #[cfg(unix)]
        let ino = {
            use std::os::unix::fs::MetadataExt;
            meta.ino()
        };
        #[cfg(not(unix))]
        let ino = 0;

        let entry = undo
            .record(
                None,
                "xiaozhi_fs",
                "移动 a.txt -> sub/b.txt",
                UndoAction::FsMove {
                    src: src.to_string_lossy().into(),
                    dst: dst.to_string_lossy().into(),
                    inode: ino,
                    size: meta.len(),
                },
            )
            .unwrap();

        let reverted = undo.revert(&entry.id, "owner").unwrap();
        assert!(reverted.reverted);
        assert!(src.exists());
        assert!(!dst.exists());
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "hello qnap");

        // After revoking global whitelist, UndoAction::FsMove MUST be rejected by Safety Floor
        std::fs::rename(&src, &dst).unwrap();
        let entry2 = undo
            .record(
                None,
                "xiaozhi_fs",
                "移动 a.txt -> sub/b.txt (2)",
                UndoAction::FsMove {
                    src: src.to_string_lossy().into(),
                    dst: dst.to_string_lossy().into(),
                    inode: ino,
                    size: meta.len(),
                },
            )
            .unwrap();
        storage
            .with_core_write(|c| core_repo::set_allowed_roots(c, &[]))
            .unwrap();
        assert!(undo.revert(&entry2.id, "owner").is_err());
    }
}
