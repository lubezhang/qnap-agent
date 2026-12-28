//! Linux 4.2 compatible memory & load pressure monitor (`/proc/meminfo` + `/proc/loadavg`).
//! Protects 2 GB TS-428 hosts from OOM when `MemAvailable < 220 MB`.

use crate::contracts::SystemPressure;
use chrono::Utc;
use std::sync::{Arc, RwLock};

pub const LOW_MEMORY_THRESHOLD_MB: u64 = 220;

pub struct PressureMonitor {
    threshold_mb: u64,
    state: RwLock<SystemPressure>,
}

impl PressureMonitor {
    pub fn new() -> Arc<Self> {
        let initial = sample_system_pressure(LOW_MEMORY_THRESHOLD_MB);
        Arc::new(Self {
            threshold_mb: LOW_MEMORY_THRESHOLD_MB,
            state: RwLock::new(initial),
        })
    }

    pub fn current(&self) -> SystemPressure {
        self.state.read().expect("pressure lock poisoned").clone()
    }

    pub fn is_low_memory(&self) -> bool {
        self.state.read().expect("pressure lock poisoned").low_memory
    }

    pub fn refresh(&self) -> SystemPressure {
        let next = sample_system_pressure(self.threshold_mb);
        *self.state.write().expect("pressure lock poisoned") = next.clone();
        next
    }

    /// Test helper to override sampled pressure deterministically.
    pub fn set_for_test(&self, mem_available_mb: u64) {
        let mut st = self.state.write().expect("pressure lock poisoned");
        st.mem_available_mb = mem_available_mb;
        st.low_memory = mem_available_mb < self.threshold_mb;
        st.sampled_at = Utc::now();
    }

    pub fn spawn_sampler(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let mon = Arc::clone(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                mon.refresh();
            }
        })
    }
}

pub fn sample_system_pressure(threshold_mb: u64) -> SystemPressure {
    let (mem_total_mb, mem_available_mb) = read_meminfo_mb().unwrap_or((2048, 1024));
    let (load_1m, load_5m, load_15m) = read_loadavg().unwrap_or((0.0, 0.0, 0.0));
    SystemPressure {
        mem_total_mb,
        mem_available_mb,
        load_1m,
        load_5m,
        load_15m,
        low_memory: mem_available_mb < threshold_mb,
        threshold_mb,
        sampled_at: Utc::now(),
    }
}

pub fn read_meminfo_mb() -> Option<(u64, u64)> {
    let content = std::fs::read_to_string("/proc/meminfo").ok()?;
    parse_proc_meminfo(&content)
}

pub fn parse_proc_meminfo(content: &str) -> Option<(u64, u64)> {
    let mut total_kb: Option<u64> = None;
    let mut avail_kb: Option<u64> = None;
    let mut free_kb: u64 = 0;
    let mut buffers_kb: u64 = 0;
    let mut cached_kb: u64 = 0;

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(val_str) = parts.next() else { continue };
        let Ok(val) = val_str.parse::<u64>() else { continue };
        match key {
            "MemTotal:" => total_kb = Some(val),
            "MemAvailable:" => avail_kb = Some(val),
            "MemFree:" => free_kb = val,
            "Buffers:" => buffers_kb = val,
            "Cached:" => cached_kb = val,
            _ => {}
        }
    }
    let total = total_kb? / 1024;
    let avail = avail_kb.unwrap_or(free_kb + buffers_kb + cached_kb) / 1024;
    Some((total, avail))
}

pub fn read_loadavg() -> Option<(f64, f64, f64)> {
    if let Ok(content) = std::fs::read_to_string("/proc/loadavg") {
        let mut parts = content.split_whitespace();
        let l1 = parts.next()?.parse::<f64>().ok()?;
        let l5 = parts.next()?.parse::<f64>().ok()?;
        let l15 = parts.next()?.parse::<f64>().ok()?;
        return Some((l1, l5, l15));
    }
    #[cfg(unix)]
    {
        let mut loads = [0.0f64; 3];
        let n = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
        if n == 3 {
            return Some((loads[0], loads[1], loads[2]));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_4_2_meminfo() {
        let sample = "MemTotal:        2048000 kB\nMemFree:          100000 kB\nMemAvailable:     180000 kB\n";
        let (total, avail) = parse_proc_meminfo(sample).unwrap();
        assert_eq!(total, 2000);
        assert_eq!(avail, 175);
        assert!(avail < LOW_MEMORY_THRESHOLD_MB);
    }
}
