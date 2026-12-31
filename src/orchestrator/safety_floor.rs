//! Non-bypassable Safety Floor:
//! - Forbids writes to `/etc/config/*` (read-only allowed for `/etc/config/qpkg.conf`)
//! - Forbids access to `/`, `/etc`, `/tmp`, `vault.bin`, `.vault.key`, `memory-journal/`, `db/`
//! - Validates whitelisted root mounts and prevents symlink escapes (`O_NOFOLLOW` + canonical check)
//! - Basic SSRF guard for outbound URLs

use anyhow::{Result, bail};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};

const FORBIDDEN_SYSTEM_PREFIXES: &[&str] = &[
    "/",
    "/etc",
    "/private/etc",
    "/tmp",
    "/private/tmp",
    "/proc",
    "/sys",
    "/dev",
    "/sbin",
    "/bin",
    "/usr",
    "/var/run",
    "/var/tmp",
    "/var/log",
    "/private/var/run",
    "/private/var/tmp",
    "/private/var/log",
];

fn reject_forbidden_root_candidate(candidate: &Path, data_dir_candidate: &Path) -> Result<()> {
    for f in FORBIDDEN_SYSTEM_PREFIXES {
        let fp = Path::new(f);
        if candidate == fp || (*f != "/" && candidate.starts_with(fp)) {
            bail!("安全红线禁止挂载系统敏感目录: {}", candidate.display());
        }
    }
    if candidate == data_dir_candidate
        || candidate.starts_with(data_dir_candidate)
        || data_dir_candidate.starts_with(candidate)
    {
        bail!(
            "安全红线禁止挂载 Agent 自身数据目录或其父目录: {}",
            candidate.display()
        );
    }
    Ok(())
}

/// Checks if a directory path is permitted to be registered as a global whitelisted shared root.
/// Supports QNAP QTS's standard `/share/<ShareName>` symlinks pointing to `/share/CACHEDEV*_DATA/<ShareName>`
/// while canonicalizing existing targets so symlinks to `/etc`, `/proc`, `/tmp`, or `data_dir` are blocked.
pub fn validate_whitelist_root(root: &Path, data_dir: &Path) -> Result<PathBuf> {
    if !root.is_absolute() {
        bail!("白名单目录必须是绝对路径: {}", root.display());
    }
    if has_parent_dir(root) {
        bail!("白名单目录不得包含 `..`: {}", root.display());
    }

    let normalized = normalize_lexical(root);
    let norm_data = normalize_lexical(data_dir);
    reject_forbidden_root_candidate(&normalized, &norm_data)?;

    // Also validate canonical target when the path already exists (allows legal QTS /share/* symlinks
    // while blocking symlinks that resolve into /etc, /proc, /sys, /tmp, or Agent data_dir).
    let canon_data = std::fs::canonicalize(&norm_data).unwrap_or_else(|_| norm_data.clone());
    if let Ok(canon_root) = std::fs::canonicalize(&normalized) {
        reject_forbidden_root_candidate(&canon_root, &canon_data)?;
    }

    Ok(normalized)
}

/// Resolves a target path inside one of `allowed_roots`, rejecting any symlink component or escape.
/// Returns `(matched_root, relative_subpath, absolute_resolved_path)`.
pub fn resolve_in_whitelist(
    target: &str,
    allowed_roots: &[String],
    data_dir: &Path,
) -> Result<(PathBuf, PathBuf, PathBuf)> {
    if allowed_roots.is_empty() {
        bail!("403: 当前角色未分配任何白名单共享目录");
    }

    let raw = PathBuf::from(target.trim());
    if has_parent_dir(&raw) {
        bail!("403: 路径包含非法越界段 `..`: {target}");
    }

    // Match against an allowed root (either absolute path under root, or relative to single root)
    let matched: Option<(PathBuf, PathBuf)> = if raw.is_absolute() {
        let norm_target = normalize_lexical(&raw);
        let mut found = None;
        for r in allowed_roots {
            let root = normalize_lexical(Path::new(r));
            if let Ok(rel) = norm_target.strip_prefix(&root) {
                found = Some((root, rel.to_path_buf()));
                break;
            }
        }
        found
    } else if allowed_roots.len() == 1 {
        let root = normalize_lexical(Path::new(&allowed_roots[0]));
        Some((root, normalize_lexical(&raw)))
    } else {
        None
    };

    let Some((root, rel)) = matched else {
        bail!("403: 目标路径不在白名单授权范围内: {target}");
    };

    // Re-verify root itself obeys Safety Floor
    validate_whitelist_root(&root, data_dir)?;

    let full = root.join(&rel);
    check_sensitive_path(&full, data_dir)?;

    // Walk every existing component from `root` downward and reject ANY symlink (`O_NOFOLLOW`)
    let mut cursor = root.clone();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                cursor.push(seg);
                if let Ok(meta) = std::fs::symlink_metadata(&cursor) {
                    if meta.file_type().is_symlink() {
                        bail!(
                            "403: 安全沙箱拦截软链接穿越（O_NOFOLLOW）: {}",
                            cursor.display()
                        );
                    }
                }
            }
            Component::CurDir => {}
            _ => bail!("403: 非法路径组件: {target}"),
        }
    }

    // Double-check canonical containment when path (or its parent) already exists
    let canon_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    if full.exists() {
        let canon_full = std::fs::canonicalize(&full)?;
        if !canon_full.starts_with(&canon_root) {
            bail!("403: 规范路径超出白名单根目录: {}", full.display());
        }
        check_sensitive_path(&canon_full, data_dir)?;
    } else if let Some(parent) = full.parent()
        && parent.exists()
    {
        let canon_parent = std::fs::canonicalize(parent)?;
        if !canon_parent.starts_with(&canon_root) {
            bail!("403: 目标父目录超出白名单根目录: {}", full.display());
        }
        check_sensitive_path(&canon_parent, data_dir)?;
    }

    Ok((root, rel, full))
}

/// Blocks direct access to QTS `/etc/config/*`, `/tmp`, `vault.bin`, `.vault.key`, `memory-journal`, `db/`.
pub fn check_sensitive_path(path: &Path, data_dir: &Path) -> Result<()> {
    let norm = normalize_lexical(path);
    let norm_data = normalize_lexical(data_dir);

    if norm == Path::new("/")
        || norm.starts_with("/etc/config")
        || norm == Path::new("/tmp")
        || norm.starts_with("/tmp/")
        || norm == Path::new("/private/tmp")
        || norm.starts_with("/private/tmp/")
    {
        bail!("403: Safety Floor 禁止访问系统受保护路径: {}", norm.display());
    }

    if norm.starts_with(&norm_data) {
        let fname = norm.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if fname == "vault.bin"
            || fname == ".vault.key"
            || norm.starts_with(norm_data.join("memory-journal"))
            || norm.starts_with(norm_data.join("db"))
            || norm.starts_with(norm_data.join("updates"))
        {
            bail!("403: Safety Floor 禁止工具触碰核心凭据、日记或数据库路径: {}", norm.display());
        }
    }
    Ok(())
}

fn is_blocked_ipv4(v4: Ipv4Addr) -> bool {
    v4.is_link_local() || v4.is_unspecified()
}

fn is_blocked_ipv6(v6: Ipv6Addr) -> bool {
    if v6.is_unspecified() {
        return true;
    }
    // Block link-local IPv6 (`fe80::/10`)
    if (v6.segments()[0] & 0xffc0) == 0xfe80 {
        return true;
    }
    // Block IPv4-mapped IPv6 targeting blocked IPv4 ranges (e.g. `::ffff:169.254.169.254`)
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_blocked_ipv4(v4);
    }
    false
}

/// Basic SSRF guard for outbound provider / webhook URLs.
/// Allows private LAN IPs (needed for Ollama/vLLM on home LAN) while blocking cloud metadata,
/// link-local/unspecified IPv4 & IPv6 (including IPv4-mapped IPv6), and non-HTTP schemes.
pub fn validate_outbound_url(raw_url: &str) -> Result<()> {
    let parsed = url::Url::parse(raw_url)
        .map_err(|e| anyhow::anyhow!("非法 URL: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => bail!("禁止的协议方案: {other}"),
    }
    match parsed.host() {
        Some(url::Host::Domain(domain)) => {
            let lower = domain.to_ascii_lowercase();
            if lower == "metadata.google.internal"
                || lower == "metadata.goog"
                || lower == "169.254.169.254"
            {
                bail!("403: SSRF 拦截云元数据地址: {domain}");
            }
            if let Ok(ip) = lower.parse::<IpAddr>() {
                match ip {
                    IpAddr::V4(v4) if is_blocked_ipv4(v4) => {
                        bail!("403: SSRF 拦截链路本地或未指定地址: {v4}");
                    }
                    IpAddr::V6(v6) if is_blocked_ipv6(v6) => {
                        bail!("403: SSRF 拦截受限 IPv6 地址: {v6}");
                    }
                    _ => {}
                }
            }
        }
        Some(url::Host::Ipv4(v4)) => {
            if is_blocked_ipv4(v4) {
                bail!("403: SSRF 拦截链路本地或未指定地址: {v4}");
            }
        }
        Some(url::Host::Ipv6(v6)) => {
            if is_blocked_ipv6(v6) {
                bail!("403: SSRF 拦截受限 IPv6 地址: {v6}");
            }
        }
        None => bail!("非法 URL: 缺少主机名"),
    }
    Ok(())
}

fn has_parent_dir(p: &Path) -> bool {
    p.components().any(|c| matches!(c, Component::ParentDir))
}

fn normalize_lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_forbidden_mounts_and_symlink_escapes() {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        std::fs::create_dir_all(&base).unwrap();
        let tmp = tempfile::tempdir_in(&base).unwrap();
        let data_dir = tmp.path().join("agent-data");
        let share_dir = tmp.path().join("share-media");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&share_dir).unwrap();

        assert!(validate_whitelist_root(Path::new("/"), &data_dir).is_err());
        assert!(validate_whitelist_root(Path::new("/etc"), &data_dir).is_err());
        assert!(validate_whitelist_root(Path::new("/tmp"), &data_dir).is_err());
        assert!(validate_whitelist_root(&data_dir, &data_dir).is_err());
        assert!(validate_whitelist_root(&share_dir, &data_dir).is_ok());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link_etc = share_dir.join("escape_etc");
            symlink("/etc/config", &link_etc).unwrap();
            let link_vault = share_dir.join("escape_vault");
            symlink(data_dir.join("vault.bin"), &link_vault).unwrap();
            let link_tmp = share_dir.join("escape_tmp");
            symlink("/tmp", &link_tmp).unwrap();

            let roots = vec![share_dir.to_string_lossy().to_string()];
            assert!(resolve_in_whitelist(&link_etc.to_string_lossy(), &roots, &data_dir).is_err());
            assert!(resolve_in_whitelist(&link_vault.to_string_lossy(), &roots, &data_dir).is_err());
            assert!(resolve_in_whitelist(&link_tmp.to_string_lossy(), &roots, &data_dir).is_err());

            // Safe normal file succeeds
            let ok_file = share_dir.join("notes.txt");
            std::fs::write(&ok_file, "hello").unwrap();
            assert!(resolve_in_whitelist(&ok_file.to_string_lossy(), &roots, &data_dir).is_ok());

            // Symlink root pointing to `/etc` or `data_dir` must be rejected by validate_whitelist_root,
            // while a symlink root pointing to a legal share dir (like QTS `/share/Public -> /share/CACHEDEV1_DATA/Public`) succeeds
            let root_to_etc = tmp.path().join("sneaky-etc-root");
            symlink("/etc", &root_to_etc).unwrap();
            assert!(validate_whitelist_root(&root_to_etc, &data_dir).is_err());

            let root_to_data = tmp.path().join("sneaky-data-root");
            symlink(&data_dir, &root_to_data).unwrap();
            assert!(validate_whitelist_root(&root_to_data, &data_dir).is_err());

            let legal_qts_share_link = tmp.path().join("Public");
            symlink(&share_dir, &legal_qts_share_link).unwrap();
            assert!(validate_whitelist_root(&legal_qts_share_link, &data_dir).is_ok());
        }
    }

    #[test]
    fn outbound_url_blocks_ipv6_unspecified_link_local_and_mapped_metadata() {
        assert!(validate_outbound_url("http://[::]:8080/").is_err());
        assert!(validate_outbound_url("http://[fe80::1]/").is_err());
        assert!(validate_outbound_url("http://[::ffff:169.254.169.254]/latest/meta-data/").is_err());
        assert!(validate_outbound_url("http://[::ffff:0.0.0.0]/").is_err());
        assert!(validate_outbound_url("http://169.254.169.254/latest/meta-data/").is_err());
        assert!(validate_outbound_url("file:///etc/passwd").is_err());
        // LAN & loopback remain allowed for local Ollama/Transmission/MediaHub
        assert!(validate_outbound_url("http://192.168.1.10:11434/v1").is_ok());
        assert!(validate_outbound_url("http://[::1]:8620/api").is_ok());
    }
}
