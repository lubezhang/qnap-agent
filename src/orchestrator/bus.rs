//! Canonical EventBus:
//! - 50ms coalescing window for high-frequency `content.delta` frames
//! - Bounded 2000-event ring buffer supporting `Last-Event-ID` SSE replay
//! - Redacted per-thread NDJSON persistence with automatic size rotation

use crate::adapters::security::SandboxVault;
use crate::config::AppConfig;
use crate::contracts::RuntimeEvent;
use chrono::Utc;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

pub const REPLAY_CAPACITY: usize = 2000;
const MAX_NDJSON_BYTES: u64 = 2 * 1024 * 1024; // 2 MB rotation cap

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DeltaKey {
    thread_id: String,
    bot_id: String,
    message_id: String,
    channel: String, // "assistant_text" | "reasoning_text"
}

pub enum ReplayOutcome {
    Events(Vec<RuntimeEvent>),
    ResyncRequired { oldest_seq: u64, latest_seq: u64 },
}

pub struct EventBus {
    seq: AtomicU64,
    tx: broadcast::Sender<RuntimeEvent>,
    ring: Mutex<VecDeque<RuntimeEvent>>,
    pending_deltas: Mutex<BTreeMap<DeltaKey, String>>,
    events_dir: PathBuf,
    vault: Arc<dyn SandboxVault>,
}

impl EventBus {
    pub fn new(cfg: &AppConfig, vault: Arc<dyn SandboxVault>) -> Arc<Self> {
        let (tx, _) = broadcast::channel(512);
        Arc::new(Self {
            seq: AtomicU64::new(0),
            tx,
            ring: Mutex::new(VecDeque::with_capacity(REPLAY_CAPACITY)),
            pending_deltas: Mutex::new(BTreeMap::new()),
            events_dir: cfg.events_dir(),
            vault,
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RuntimeEvent> {
        self.tx.subscribe()
    }

    pub fn latest_seq(&self) -> u64 {
        self.seq.load(Ordering::Acquire)
    }

    /// Spawns background 50ms flush loop for coalesced `content.delta` frames.
    pub fn spawn_delta_flusher(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let bus = Arc::clone(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(50));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                bus.flush_deltas();
            }
        })
    }

    /// Enqueues a high-frequency text or reasoning delta into the 50ms coalescing buffer.
    pub fn push_delta(
        &self,
        thread_id: &str,
        bot_id: &str,
        message_id: &str,
        channel: &str,
        chunk: &str,
    ) {
        if chunk.is_empty() {
            return;
        }
        let key = DeltaKey {
            thread_id: thread_id.to_string(),
            bot_id: bot_id.to_string(),
            message_id: message_id.to_string(),
            channel: channel.to_string(),
        };
        let mut map = self.pending_deltas.lock().expect("delta lock poisoned");
        map.entry(key).or_default().push_str(chunk);
    }

    /// Immediately flushes all coalesced `content.delta` chunks (called every 50ms and before turn completion).
    pub fn flush_deltas(&self) {
        let drained: Vec<(DeltaKey, String)> = {
            let mut map = self.pending_deltas.lock().expect("delta lock poisoned");
            if map.is_empty() {
                return;
            }
            std::mem::take(&mut *map).into_iter().collect()
        };

        for (key, text) in drained {
            self.emit(
                "content.delta",
                Some(key.thread_id),
                Some(key.bot_id),
                json!({
                    "message_id": key.message_id,
                    "channel": key.channel,
                    "delta": text,
                }),
            );
        }
    }

    /// Emits a canonical `RuntimeEvent`, redacting sensitive payload strings before broadcasting & persisting.
    /// Allocates `seq` inside the ring lock so ring order and sequence numbers are strictly monotonic.
    pub fn emit(
        &self,
        event_type: &str,
        thread_id: Option<String>,
        bot_id: Option<String>,
        payload: Value,
    ) -> RuntimeEvent {
        let redacted_payload = self.redact_value(payload);
        let ev = {
            let mut ring = self.ring.lock().unwrap_or_else(|e| e.into_inner());
            let seq = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
            let ev = RuntimeEvent {
                seq,
                event_type: event_type.to_string(),
                thread_id: thread_id.clone(),
                bot_id,
                payload: redacted_payload,
                at: Utc::now(),
            };
            if ring.len() >= REPLAY_CAPACITY {
                ring.pop_front();
            }
            ring.push_back(ev.clone());
            ev
        };

        if let Some(tid) = thread_id.as_deref() {
            self.append_ndjson(tid, &ev);
        }

        let _ = self.tx.send(ev.clone());
        ev
    }

    /// Replays events strictly after `last_seq`, or signals `ResyncRequired` if cursor fell behind
    /// the ring buffer OR exceeded `latest_seq` (which happens after a server restart resets seq to 0).
    pub fn replay_since(&self, last_seq: u64) -> ReplayOutcome {
        let ring = self.ring.lock().unwrap_or_else(|e| e.into_inner());
        let latest = self.latest_seq();
        if last_seq > latest {
            let oldest = ring.front().map(|e| e.seq).unwrap_or(0);
            return ReplayOutcome::ResyncRequired {
                oldest_seq: oldest,
                latest_seq: latest,
            };
        }
        if last_seq == latest {
            return ReplayOutcome::Events(Vec::new());
        }
        let Some(first) = ring.front() else {
            return ReplayOutcome::Events(Vec::new());
        };
        if last_seq > 0 && last_seq + 1 < first.seq {
            return ReplayOutcome::ResyncRequired {
                oldest_seq: first.seq,
                latest_seq: latest,
            };
        }
        let missed: Vec<RuntimeEvent> = ring
            .iter()
            .filter(|e| e.seq > last_seq)
            .cloned()
            .collect();
        ReplayOutcome::Events(missed)
    }

    fn redact_value(&self, val: Value) -> Value {
        match val {
            Value::String(s) => Value::String(self.vault.redact_text(&s)),
            Value::Array(arr) => Value::Array(arr.into_iter().map(|v| self.redact_value(v)).collect()),
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(k, v)| (k, self.redact_value(v)))
                    .collect(),
            ),
            other => other,
        }
    }

    fn append_ndjson(&self, thread_id: &str, ev: &RuntimeEvent) {
        let safe_tid: String = thread_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        if safe_tid.is_empty() {
            return;
        }
        let path = self.events_dir.join(format!("{safe_tid}.ndjson"));
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.len() >= MAX_NDJSON_BYTES
        {
            let rotated = self.events_dir.join(format!("{safe_tid}.ndjson.1"));
            let _ = std::fs::rename(&path, rotated);
        }
        if let Ok(line) = serde_json::to_string(ev)
            && let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path)
        {
            let _ = writeln!(f, "{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::security::VaultSandbox;

    #[test]
    fn coalesces_deltas_redacts_ndjson_and_replays_by_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();
        let vault = Arc::new(VaultSandbox::open(&cfg).unwrap());
        vault.set_secret("test/key", "sk-secret-event-123456").unwrap();

        let bus = EventBus::new(&cfg, vault);
        bus.push_delta("t1", "xiaozhi", "m1", "assistant_text", "你");
        bus.push_delta("t1", "xiaozhi", "m1", "assistant_text", "好 ");
        bus.push_delta("t1", "xiaozhi", "m1", "assistant_text", "sk-secret-event-123456");
        bus.flush_deltas();

        match bus.replay_since(0) {
            ReplayOutcome::Events(evs) => {
                assert_eq!(evs.len(), 1);
                let delta = evs[0].payload["delta"].as_str().unwrap();
                assert!(delta.starts_with("你好 "));
                assert!(!delta.contains("sk-secret-event-123456"));
            }
            ReplayOutcome::ResyncRequired { .. } => panic!("unexpected resync"),
        }

        // Verify NDJSON file on disk is redacted
        let ndjson = std::fs::read_to_string(cfg.events_dir().join("t1.ndjson")).unwrap();
        assert!(!ndjson.contains("sk-secret-event-123456"));
    }

    #[test]
    fn signals_resync_when_cursor_overflows_ring() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();
        let vault = Arc::new(VaultSandbox::open(&cfg).unwrap());
        let bus = EventBus::new(&cfg, vault);

        for i in 0..(REPLAY_CAPACITY + 5) {
            bus.emit("ping", None, None, json!({ "i": i }));
        }
        assert!(matches!(bus.replay_since(1), ReplayOutcome::ResyncRequired { .. }));
        match bus.replay_since((REPLAY_CAPACITY + 3) as u64) {
            ReplayOutcome::Events(evs) => assert_eq!(evs.len(), 2),
            _ => panic!("expected events"),
        }
        // Stale high-water cursor from before a server restart must trigger ResyncRequired
        assert!(matches!(
            bus.replay_since((REPLAY_CAPACITY + 999) as u64),
            ReplayOutcome::ResyncRequired { .. }
        ));
    }
}
