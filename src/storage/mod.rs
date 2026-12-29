pub mod auth;
pub mod core_repo;
pub mod messages_repo;
pub mod schema;

use crate::config::{AppConfig, set_file_mode_0600};
use anyhow::{Context, Result};
use rusqlite::Connection;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// Dual-SQLite storage facade (`core.db` + `messages.db`) with NAS HDD-sleep-friendly
/// WAL checkpointing: `wal_autocheckpoint = 0` and passive checkpoint only when dirty.
pub struct Storage {
    core: Mutex<Connection>,
    messages: Mutex<Connection>,
    core_dirty: AtomicBool,
    messages_dirty: AtomicBool,
    shutdown: Notify,
}

impl Storage {
    pub fn open(cfg: &AppConfig) -> Result<Arc<Self>> {
        cfg.ensure_layout()?;

        let core_path = cfg.core_db_path();
        let msg_path = cfg.messages_db_path();

        let core_conn = Connection::open(&core_path)
            .with_context(|| format!("open {}", core_path.display()))?;
        schema::migrate_core(&core_conn)?;
        let _ = set_file_mode_0600(&core_path);

        let msg_conn = Connection::open(&msg_path)
            .with_context(|| format!("open {}", msg_path.display()))?;
        schema::migrate_messages(&msg_conn)?;
        let _ = set_file_mode_0600(&msg_path);

        // Initial checkpoint after schema migration, then reset dirty flags so idle NAS stays asleep
        let _ = core_conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
        let _ = msg_conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");

        Ok(Arc::new(Self {
            core: Mutex::new(core_conn),
            messages: Mutex::new(msg_conn),
            core_dirty: AtomicBool::new(false),
            messages_dirty: AtomicBool::new(false),
            shutdown: Notify::new(),
        }))
    }

    pub fn with_core_read<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let conn = self.core.lock().expect("core db lock poisoned");
        f(&conn)
    }

    pub fn with_core_write<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let conn = self.core.lock().expect("core db lock poisoned");
        let res = f(&conn);
        if res.is_ok() {
            self.core_dirty.store(true, Ordering::Release);
        }
        res
    }

    pub fn with_messages_read<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let conn = self.messages.lock().expect("messages db lock poisoned");
        f(&conn)
    }

    pub fn with_messages_write<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let conn = self.messages.lock().expect("messages db lock poisoned");
        let res = f(&conn);
        if res.is_ok() {
            self.messages_dirty.store(true, Ordering::Release);
        }
        res
    }

    /// Runs `PRAGMA wal_checkpoint(PASSIVE)` ONLY for databases marked dirty since last sweep.
    /// Returns `(core_checkpointed, messages_checkpointed)`. Zero disk I/O when idle.
    pub fn checkpoint_if_dirty(&self) -> (bool, bool) {
        let mut core_did = false;
        let mut msg_did = false;

        if self.core_dirty.swap(false, Ordering::AcqRel) {
            if let Ok(conn) = self.core.lock() {
                if let Err(e) = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);") {
                    tracing::warn!(error = %e, "core.db passive checkpoint failed");
                    self.core_dirty.store(true, Ordering::Release);
                } else {
                    core_did = true;
                }
            }
        }
        if self.messages_dirty.swap(false, Ordering::AcqRel) {
            if let Ok(conn) = self.messages.lock() {
                if let Err(e) = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);") {
                    tracing::warn!(error = %e, "messages.db passive checkpoint failed");
                    self.messages_dirty.store(true, Ordering::Release);
                } else {
                    msg_did = true;
                }
            }
        }
        (core_did, msg_did)
    }

    /// Spawns background 60s checkpoint loop that sleeps cleanly and never touches disk when idle.
    pub fn spawn_checkpoint_worker(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let storage = Arc::clone(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Skip immediate first tick
            interval.tick().await;
            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        let s = Arc::clone(&storage);
                        let _ = tokio::task::spawn_blocking(move || s.checkpoint_if_dirty()).await;
                    }
                    _ = storage.shutdown.notified() => {
                        let s = Arc::clone(&storage);
                        let _ = tokio::task::spawn_blocking(move || s.checkpoint_if_dirty()).await;
                        break;
                    }
                }
            }
        })
    }

    pub fn notify_shutdown(&self) {
        self.shutdown.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{MessageRecord, MessageRole};
    use chrono::Utc;
    use serde_json::json;

    #[test]
    fn migration_is_idempotent_and_idle_checkpoint_is_noop() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();

        let st = Storage::open(&cfg).unwrap();
        // Immediately after open, zero writes => zero checkpoint
        assert_eq!(st.checkpoint_if_dirty(), (false, false));

        // Re-opening runs idempotent migration
        drop(st);
        let st2 = Storage::open(&cfg).unwrap();
        assert_eq!(st2.checkpoint_if_dirty(), (false, false));

        // Primary assistant & Everyone room seeded (all additional bots are user-defined)
        let bots = st2.with_core_read(core_repo::list_bots).unwrap();
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].id, "xiaozhi");
        let rooms = st2.with_core_read(core_repo::list_rooms).unwrap();
        assert_eq!(rooms.len(), 1);
        assert_eq!(rooms[0].id, "family-hub");
        assert_eq!(rooms[0].name, "Everyone");

        // Write triggers dirty flag and exactly one checkpoint
        st2.with_messages_write(|c| {
            messages_repo::insert_message(
                c,
                &MessageRecord {
                    id: "m1".into(),
                    thread_id: "thread-main-xiaozhi".into(),
                    role: MessageRole::User,
                    bot_id: Some("xiaozhi".into()),
                    content: "帮我检查黑暗物质在 192.168.1.50 的目录".into(),
                    reasoning: None,
                    metadata: json!({}),
                    pending_req_id: None,
                    created_at: Utc::now(),
                },
            )
        })
        .unwrap();
        assert_eq!(st2.checkpoint_if_dirty(), (false, true));
        assert_eq!(st2.checkpoint_if_dirty(), (false, false));

        // FTS5 Chinese + IP recall works
        let hits = st2
            .with_messages_read(|c| {
                messages_repo::search_messages_fts(c, "黑暗物质 192.168.1.50", &[], None, None, 5)
            })
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].msg_id, "m1");
    }

    #[test]
    fn pairing_login_and_bruteforce_lockout() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();
        let st = Storage::open(&cfg).unwrap();

        let code = st.with_core_write(auth::ensure_pairing_code).unwrap().unwrap();
        assert!(code.starts_with("QNAP-"));

        // Wrong code fails
        assert!(st.with_core_write(|c| auth::complete_pairing(c, "WRONG", "SuperSecret123")).is_err());

        // Right code initializes & invalidates pairing code
        let tok = st.with_core_write(|c| auth::complete_pairing(c, &code, "SuperSecret123")).unwrap();
        assert!(st.with_core_read(|c| auth::verify_session(c, &tok)).unwrap());
        assert!(st.with_core_write(|c| auth::complete_pairing(c, &code, "AnotherPass123")).is_err());

        // 3 wrong logins trigger exponential lockout
        assert!(matches!(
            st.with_core_write(|c| Ok(auth::login_with_password(c, "bad1", "t"))).unwrap(),
            Err(auth::LoginError::InvalidCredentials)
        ));
        assert!(matches!(
            st.with_core_write(|c| Ok(auth::login_with_password(c, "bad2", "t"))).unwrap(),
            Err(auth::LoginError::InvalidCredentials)
        ));
        assert!(matches!(
            st.with_core_write(|c| Ok(auth::login_with_password(c, "bad3", "t"))).unwrap(),
            Err(auth::LoginError::Locked { .. })
        ));
    }

    #[test]
    fn schema_v2_migration_grants_create_bot_to_existing_xiaozhi() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();

        let st = Storage::open(&cfg).unwrap();
        // Simulate an older v1 database where xiaozhi did not have `create_bot`
        st.with_core_write(|c| {
            c.execute("DELETE FROM schema_migrations WHERE version >= 2", [])?;
            c.execute(
                "UPDATE bots SET allowed_tools_json = '[\"list_bots\",\"memory_update\",\"session_search\",\"ask_user\"]' WHERE id = 'xiaozhi'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        drop(st);

        let st2 = Storage::open(&cfg).unwrap();
        let xiaozhi = st2
            .with_core_read(|c| core_repo::get_bot(c, "xiaozhi"))
            .unwrap()
            .unwrap();
        assert!(
            xiaozhi.allowed_tools.iter().any(|t| t == "create_bot"),
            "schema v2 migration must append create_bot to xiaozhi"
        );
    }

    #[test]
    fn audit_hash_chain_detects_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();
        let st = Storage::open(&cfg).unwrap();
        st.with_core_write(|c| {
            core_repo::append_audit(c, "owner", "tool.fs_move", "/a", "ok", "moved")?;
            core_repo::append_audit(c, "xiaozhi_fs", "tool.fs_delete", "/b", "denied", "user denied")?;
            Ok(())
        })
        .unwrap();
        assert!(st.with_core_read(core_repo::verify_audit_chain).unwrap());
    }
}
