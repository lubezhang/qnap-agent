//! NAS system inspection tools for 🛠️ 小维:
//! - `nas_health`: CPU load, memory (`/proc/meminfo`), volume capacities (`statvfs`), disk temp & SMART (graceful `unavailable` fallback)
//! - `qpkg_inspect`: read-only INI parser for `/etc/config/qpkg.conf` with automatic credential scrubbing

use crate::contracts::{ToolRisk, ToolSpec};
use crate::orchestrator::pressure::{LOW_MEMORY_THRESHOLD_MB, sample_system_pressure};
use crate::tools::{Tool, ToolContext, ToolOutput};
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::CString;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeStat {
    pub mount_point: String,
    pub total_gb: f64,
    pub used_gb: f64,
    pub avail_gb: f64,
    pub used_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskHealthReport {
    pub status: String, // "ok" | "unavailable"
    pub source: String,
    pub detail: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QpkgEntry {
    pub name: String,
    pub display_name: Option<String>,
    pub version: Option<String>,
    pub enable: bool,
    pub install_path: Option<String>,
    pub web_port: Option<String>,
    pub author: Option<String>,
    pub extra: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NasOverview {
    pub mem_total_mb: u64,
    pub mem_available_mb: u64,
    pub low_memory: bool,
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub volumes: Vec<VolumeStat>,
    pub disks: DiskHealthReport,
    pub qpkgs: Vec<QpkgEntry>,
    pub qpkg_source_available: bool,
}

pub fn collect_nas_overview(qpkg_conf_override: Option<&Path>) -> NasOverview {
    let pressure = sample_system_pressure(LOW_MEMORY_THRESHOLD_MB);
    let volumes = collect_volumes();
    let disks = collect_disk_smart();
    let conf_path = qpkg_conf_override.unwrap_or_else(|| Path::new("/etc/config/qpkg.conf"));
    let (qpkg_source_available, qpkgs) = match std::fs::read_to_string(conf_path) {
        Ok(raw) => (true, parse_qpkg_conf(&raw)),
        Err(_) => (false, Vec::new()),
    };

    NasOverview {
        mem_total_mb: pressure.mem_total_mb,
        mem_available_mb: pressure.mem_available_mb,
        low_memory: pressure.low_memory,
        load_1m: pressure.load_1m,
        load_5m: pressure.load_5m,
        load_15m: pressure.load_15m,
        volumes,
        disks,
        qpkgs,
        qpkg_source_available,
    }
}

pub fn collect_volumes() -> Vec<VolumeStat> {
    let mut mounts: Vec<String> = Vec::new();
    if let Ok(raw) = std::fs::read_to_string("/proc/mounts") {
        for line in raw.lines() {
            let mut parts = line.split_whitespace();
            let _dev = parts.next();
            let Some(mp) = parts.next() else { continue };
            let Some(fstype) = parts.next() else { continue };
            if matches!(fstype, "ext4" | "ext3" | "xfs" | "btrfs" | "zfs" | "apfs")
                && (mp == "/" || mp.starts_with("/share/"))
                && !mounts.iter().any(|m| m == mp)
            {
                mounts.push(mp.to_string());
            }
        }
    }
    if mounts.is_empty() {
        mounts.push("/".to_string());
    }

    mounts.into_iter().filter_map(|mp| stat_volume(&mp)).collect()
}

#[cfg(unix)]
fn stat_volume(mount_point: &str) -> Option<VolumeStat> {
    let c_path = CString::new(mount_point).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let frsize = if stat.f_frsize > 0 { stat.f_frsize as u64 } else { stat.f_bsize as u64 };
    let total = (stat.f_blocks as u64).saturating_mul(frsize);
    let avail = (stat.f_bavail as u64).saturating_mul(frsize);
    let free = (stat.f_bfree as u64).saturating_mul(frsize);
    let used = total.saturating_sub(free);
    let gb = 1024.0 * 1024.0 * 1024.0;
    let total_gb = (total as f64) / gb;
    let used_gb = (used as f64) / gb;
    let avail_gb = (avail as f64) / gb;
    let used_pct = if total > 0 {
        ((used as f64) / (total as f64)) * 100.0
    } else {
        0.0
    };
    Some(VolumeStat {
        mount_point: mount_point.to_string(),
        total_gb: (total_gb * 100.0).round() / 100.0,
        used_gb: (used_gb * 100.0).round() / 100.0,
        avail_gb: (avail_gb * 100.0).round() / 100.0,
        used_pct: (used_pct * 10.0).round() / 10.0,
    })
}

#[cfg(not(unix))]
fn stat_volume(_mount_point: &str) -> Option<VolumeStat> {
    None
}

/// Attempts QTS `hal_app` or `smartctl`; degrades smoothly to `unavailable` when absent.
pub fn collect_disk_smart() -> DiskHealthReport {
    // 1. QNAP QTS native `hal_app`
    if Path::new("/sbin/hal_app").exists() {
        if let Ok(out) = Command::new("/sbin/hal_app")
            .args(["--pd_enum", "enc_id=0"])
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return DiskHealthReport {
                    status: "ok".into(),
                    source: "hal_app".into(),
                    detail: json!({ "raw": text }),
                };
            }
        }
    }

    // 2. Fallback to `smartctl --scan`
    if let Ok(scan) = Command::new("smartctl").arg("--scan").output()
        && scan.status.success()
    {
        let stdout = String::from_utf8_lossy(&scan.stdout);
        let mut devices = Vec::new();
        for line in stdout.lines().take(8) {
            if let Some(dev) = line.split_whitespace().next() {
                let health = Command::new("smartctl")
                    .args(["-H", "-A", dev])
                    .output()
                    .ok()
                    .map(|o| String::from_utf8_lossy(&o.stdout).chars().take(1200).collect::<String>());
                devices.push(json!({ "device": dev, "output": health }));
            }
        }
        if !devices.is_empty() {
            return DiskHealthReport {
                status: "ok".into(),
                source: "smartctl".into(),
                detail: Value::Array(devices),
            };
        }
    }

    DiskHealthReport {
        status: "unavailable".into(),
        source: "none".into(),
        detail: json!({
            "reason": "未检测到 QTS hal_app 或 smartctl 命令（或权限受限），已优雅降级"
        }),
    }
}

/// Parses QTS `/etc/config/qpkg.conf` INI format while stripping any credential-like fields.
pub fn parse_qpkg_conf(raw: &str) -> Vec<QpkgEntry> {
    let mut entries = Vec::new();
    let mut current: Option<QpkgEntry> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() > 2 {
            if let Some(prev) = current.take() {
                entries.push(prev);
            }
            let section = trimmed[1..trimmed.len() - 1].trim().to_string();
            current = Some(QpkgEntry {
                name: section,
                display_name: None,
                version: None,
                enable: false,
                install_path: None,
                web_port: None,
                author: None,
                extra: BTreeMap::new(),
            });
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=')
            && let Some(ref mut entry) = current
        {
            let key = k.trim();
            let val = v.trim().trim_matches('"').to_string();
            let key_lower = key.to_ascii_lowercase();
            // Automatically hide credential-like keys
            if key_lower.contains("pass")
                || key_lower.contains("secret")
                || key_lower.contains("token")
                || key_lower.contains("cookie")
                || key_lower.contains("apikey")
                || key_lower.contains("api_key")
            {
                continue;
            }
            match key {
                "Display_Name" => entry.display_name = Some(val),
                "Version" => entry.version = Some(val),
                "Enable" => entry.enable = val.eq_ignore_ascii_case("TRUE") || val == "1",
                "Install_Path" => entry.install_path = Some(val),
                "Web_Port" => {
                    entry.web_port = val
                        .parse::<i32>()
                        .ok()
                        .filter(|&p| p > 0)
                        .map(|p| p.to_string());
                }
                "Author" => entry.author = Some(val),
                "Name" | "Shell" | "WebUI" | "QPKG_File" => {
                    entry.extra.insert(key.to_string(), val);
                }
                _ => {}
            }
        }
    }
    if let Some(last) = current {
        entries.push(last);
    }
    entries
}

pub struct NasHealthTool;

#[async_trait]
impl Tool for NasHealthTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "nas_health".into(),
            description: "采集 NAS 实时 CPU 负载、内存可用量、数据卷容量、硬盘温度与 SMART 健康（缺命令时平滑降级 unavailable）。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({ "type": "object", "properties": {} }),
        }
    }

    async fn execute(&self, _ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let overview = tokio::task::spawn_blocking(|| collect_nas_overview(None)).await?;
        let payload = json!({
            "mem_total_mb": overview.mem_total_mb,
            "mem_available_mb": overview.mem_available_mb,
            "low_memory": overview.low_memory,
            "load": {
                "1m": overview.load_1m,
                "5m": overview.load_5m,
                "15m": overview.load_15m,
            },
            "volumes": overview.volumes,
            "disks": overview.disks,
        });
        Ok(ToolOutput::plain(serde_json::to_string_pretty(&payload)?))
    }
}

pub struct QpkgInspectTool;

#[async_trait]
impl Tool for QpkgInspectTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "qpkg_inspect".into(),
            description: "只读解析 /etc/config/qpkg.conf，列出已安装的 QPKG 插件名称、版本、启停状态、安装路径与端口（自动隐藏凭据字段）。".into(),
            risk: ToolRisk::ReadOnly,
            parameters: json!({
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "description": "按插件名模糊过滤（可选）" }
                }
            }),
        }
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let filter = args
            .get("filter")
            .and_then(|v| v.as_str())
            .map(|s| s.to_ascii_lowercase());

        let path = Path::new("/etc/config/qpkg.conf");
        if !path.exists() {
            return Ok(ToolOutput::plain(
                serde_json::to_string_pretty(&json!({
                    "status": "unavailable",
                    "reason": "/etc/config/qpkg.conf 不存在（当前可能运行在非 QNAP QTS 宿主机上）",
                    "qpkgs": []
                }))?,
            ));
        }

        let raw = std::fs::read_to_string(path)?;
        let mut list = parse_qpkg_conf(&raw);
        if let Some(f) = filter {
            list.retain(|e| {
                e.name.to_ascii_lowercase().contains(&f)
                    || e.display_name
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&f)
            });
        }
        Ok(ToolOutput::plain(serde_json::to_string_pretty(&json!({
            "status": "ok",
            "count": list.len(),
            "qpkgs": list
        }))?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qpkg_conf_and_hides_credentials() {
        let ini = r#"
[QnapAgent]
Name = QnapAgent
Display_Name = QnapAgent
Version = 0.1.0
Enable = TRUE
Install_Path = /share/CACHEDEV1_DATA/.qpkg/QnapAgent
Web_Port = 8630
Api_Key = super-secret-key
Password = should-never-appear

[qnap-media-hub]
Display_Name = Media Hub
Version = 1.2.0
Enable = FALSE
Web_Port = -1
"#;
        let list = parse_qpkg_conf(ini);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "QnapAgent");
        assert!(list[0].enable);
        assert_eq!(list[0].web_port.as_deref(), Some("8630"));
        assert_eq!(list[1].web_port, None);
        let serialized = serde_json::to_string(&list).unwrap();
        assert!(!serialized.contains("super-secret-key"));
        assert!(!serialized.contains("should-never-appear"));
    }

    #[test]
    fn nas_health_gracefully_handles_missing_smartctl() {
        let overview = collect_nas_overview(Some(Path::new("/nonexistent/qpkg.conf")));
        assert!(!overview.qpkg_source_available);
        assert!(overview.disks.status == "ok" || overview.disks.status == "unavailable");
    }
}
