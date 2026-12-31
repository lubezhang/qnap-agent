use anyhow::{Context, Result, bail};
use clap::Parser;
use std::path::{Path, PathBuf};

/// Validates a bot identifier so it can never escape `workspaces/<bot_id>`.
pub fn is_valid_bot_id(bot_id: &str) -> bool {
    !bot_id.is_empty()
        && bot_id.len() <= 128
        && bot_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn validate_bot_id(bot_id: &str) -> Result<()> {
    if !is_valid_bot_id(bot_id) {
        bail!("非法的角色 ID `{bot_id}`：仅允许 1-128 位字母、数字、下划线或连字符");
    }
    Ok(())
}

#[derive(Debug, Clone, Parser)]
#[command(name = "qnap-agent", version = crate::APP_VERSION, about = "QnapAgent multi-role AI hub for QNAP ARM64 NAS")]
pub struct CliArgs {
    /// Persistent data directory (MUST NOT be / or /tmp)
    #[arg(long, env = "QNAP_AGENT_DATA_DIR", default_value = "./data")]
    pub data_dir: PathBuf,

    /// Main Web / API listen address
    #[arg(long, env = "QNAP_AGENT_BIND", default_value = "0.0.0.0")]
    pub bind: String,

    /// Main Web / API port
    #[arg(long, env = "QNAP_AGENT_PORT", default_value_t = 8630)]
    pub port: u16,
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub data_dir: PathBuf,
    pub bind: String,
    pub port: u16,
}

impl AppConfig {
    pub fn from_args(args: CliArgs) -> Result<Self> {
        Self::new(args.data_dir, args.bind, args.port)
    }

    pub fn new(data_dir: PathBuf, bind: String, port: u16) -> Result<Self> {
        validate_data_dir(&data_dir)?;
        let abs = if data_dir.is_absolute() {
            data_dir
        } else {
            std::env::current_dir()
                .context("resolve current working directory")?
                .join(data_dir)
        };
        validate_data_dir(&abs)?;
        Ok(Self {
            data_dir: abs,
            bind,
            port,
        })
    }

    /// Initialize directory hierarchy under DATA_DIR with 0700 permissions on Unix.
    pub fn ensure_layout(&self) -> Result<()> {
        let subdirs = [
            self.data_dir.clone(),
            self.db_dir(),
            self.shared_memory_dir(),
            self.workspaces_dir(),
            self.memory_journal_dir(),
            self.events_dir(),
            self.prompt_split_dir(),
            self.logs_dir(),
            self.tmp_dir(),
            self.updates_dir(),
            self.uploads_dir(),
        ];
        for dir in &subdirs {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("create directory {}", dir.display()))?;
        }
        set_dir_mode_0700(&self.data_dir)?;
        Ok(())
    }

    pub fn db_dir(&self) -> PathBuf {
        self.data_dir.join("db")
    }

    pub fn core_db_path(&self) -> PathBuf {
        self.db_dir().join("core.db")
    }

    pub fn messages_db_path(&self) -> PathBuf {
        self.db_dir().join("messages.db")
    }

    pub fn vault_path(&self) -> PathBuf {
        self.data_dir.join("vault.bin")
    }

    pub fn vault_key_path(&self) -> PathBuf {
        self.data_dir.join(".vault.key")
    }

    pub fn shared_memory_dir(&self) -> PathBuf {
        self.data_dir.join("shared_memory")
    }

    pub fn workspaces_dir(&self) -> PathBuf {
        self.data_dir.join("workspaces")
    }

    pub fn try_bot_workspace_dir(&self, bot_id: &str) -> Result<PathBuf> {
        validate_bot_id(bot_id)?;
        Ok(self.workspaces_dir().join(bot_id))
    }

    pub fn bot_workspace_dir(&self, bot_id: &str) -> PathBuf {
        if is_valid_bot_id(bot_id) {
            self.workspaces_dir().join(bot_id)
        } else {
            let safe: String = bot_id
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .take(64)
                .collect();
            self.workspaces_dir()
                .join(format!("_invalid_{safe}"))
        }
    }

    pub fn memory_journal_dir(&self) -> PathBuf {
        self.data_dir.join("memory-journal")
    }

    pub fn events_dir(&self) -> PathBuf {
        self.data_dir.join("events")
    }

    pub fn prompt_split_dir(&self) -> PathBuf {
        self.data_dir.join("prompt-split")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.data_dir.join("tmp")
    }

    pub fn updates_dir(&self) -> PathBuf {
        self.data_dir.join("updates")
    }

    pub fn uploads_dir(&self) -> PathBuf {
        self.data_dir.join("uploads")
    }
}

/// Rejects root `/` and RAM-disk `/tmp` paths for production data persistence.
/// Note: in unit tests (`cfg(test)`), `tempfile::TempDir` under `/tmp` or `/var/folders`
/// is permitted unless explicitly checking `validate_data_dir_strict`.
pub fn validate_data_dir(path: &Path) -> Result<()> {
    #[cfg(not(test))]
    {
        validate_data_dir_strict(path)
    }
    #[cfg(test)]
    {
        if path == Path::new("/") {
            bail!("DATA_DIR must not be '/'");
        }
        Ok(())
    }
}

pub fn validate_data_dir_strict(path: &Path) -> Result<()> {
    let s = path.to_string_lossy();
    if path == Path::new("/") || s == "/" {
        bail!("DATA_DIR must not be root '/'");
    }
    if path == Path::new("/tmp")
        || path.starts_with("/tmp/")
        || path == Path::new("/private/tmp")
        || path.starts_with("/private/tmp/")
    {
        bail!(
            "DATA_DIR must not be located under /tmp (RAM disk protection on QNAP QTS): {}",
            path.display()
        );
    }
    Ok(())
}

#[cfg(unix)]
pub fn set_dir_mode_0700(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("chmod 0700 {}", path.display()))?;
    Ok(())
}

#[cfg(not(unix))]
pub fn set_dir_mode_0700(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
pub fn set_file_mode_0600(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("chmod 0600 {}", path.display()))?;
    Ok(())
}

#[cfg(not(unix))]
pub fn set_file_mode_0600(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_rejects_root_and_tmp() {
        assert!(validate_data_dir_strict(Path::new("/")).is_err());
        assert!(validate_data_dir_strict(Path::new("/tmp")).is_err());
        assert!(validate_data_dir_strict(Path::new("/tmp/qnap-agent")).is_err());
        assert!(validate_data_dir_strict(Path::new("/share/CACHEDEV1_DATA/.qpkg/QnapAgent/data")).is_ok());
    }
}
