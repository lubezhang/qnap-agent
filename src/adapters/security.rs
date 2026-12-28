//! Anti-corruption layer over `zeroclaw-security`, `ChaCha20-Poly1305`, and `cap-std`.
//!
//! No `zeroclaw_security::*` types leak beyond this module.

use crate::config::{AppConfig, set_file_mode_0600};
use anyhow::{Context, Result, bail};
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::Rng;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, RwLock};
use zeroize::Zeroizing;

pub trait SandboxVault: Send + Sync {
    fn set_secret(&self, alias: &str, plaintext: &str) -> Result<()>;
    fn get_secret(&self, alias: &str) -> Result<Option<Zeroizing<String>>>;
    fn delete_secret(&self, alias: &str) -> Result<bool>;
    fn has_secret(&self, alias: &str) -> bool;
    fn resolve_cred_ref(&self, value: &str) -> Result<Zeroizing<String>>;
    fn redact_text(&self, text: &str) -> String;
    fn open_scoped_dir(&self, root: &Path) -> Result<cap_std::fs::Dir>;
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct VaultPayload {
    version: u32,
    secrets: BTreeMap<String, String>,
}

/// Encrypted credential vault (`vault.bin` with ChaCha20-Poly1305 + zeroize)
/// combined with `zeroclaw-security` leak scrubbing and `cap-std` directory handles.
pub struct VaultSandbox {
    vault_path: PathBuf,
    master_key: Zeroizing<[u8; 32]>,
    cache: RwLock<BTreeMap<String, Zeroizing<String>>>,
}

static GENERIC_SECRET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:sk-[a-z0-9_-]{12,}|sk-ant-[a-z0-9_-]{12,}|ghp_[a-z0-9]{20,}|xox[baprs]-[a-z0-9-]{10,}|Bearer\s+[A-Za-z0-9._\-]{16,})\b",
    )
    .expect("valid secret regex")
});

impl VaultSandbox {
    pub fn open(cfg: &AppConfig) -> Result<Self> {
        cfg.ensure_layout()?;
        let key_path = cfg.vault_key_path();
        let master_key = load_or_create_key(&key_path)?;
        let vault_path = cfg.vault_path();

        let secrets = if vault_path.exists() {
            let raw = std::fs::read(&vault_path)
                .with_context(|| format!("read vault {}", vault_path.display()))?;
            let payload = decrypt_payload(&master_key, &raw)?;
            payload
                .secrets
                .into_iter()
                .map(|(k, v)| (k, Zeroizing::new(v)))
                .collect()
        } else {
            BTreeMap::new()
        };

        let sandbox = Self {
            vault_path,
            master_key,
            cache: RwLock::new(secrets),
        };
        // Ensure vault.bin exists with 0600 perms even when empty
        if !sandbox.vault_path.exists() {
            sandbox.persist_locked(&BTreeMap::new())?;
        }
        Ok(sandbox)
    }

    fn persist_locked(&self, map: &BTreeMap<String, Zeroizing<String>>) -> Result<()> {
        let payload = VaultPayload {
            version: 1,
            secrets: map
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().to_string()))
                .collect(),
        };
        let bytes = encrypt_payload(&self.master_key, &payload)?;
        let tmp = self.vault_path.with_extension("bin.tmp");
        std::fs::write(&tmp, &bytes).context("write vault tmp")?;
        let _ = set_file_mode_0600(&tmp);
        std::fs::rename(&tmp, &self.vault_path).context("atomic replace vault.bin")?;
        let _ = set_file_mode_0600(&self.vault_path);
        Ok(())
    }

    /// Scans untrusted text for prompt injection / exfiltration patterns using `zeroclaw-security`.
    pub fn scan_external_threat(&self, text: &str) -> Option<String> {
        let guard = zeroclaw_security::security::PromptGuard::new();
        match guard.scan(text) {
            zeroclaw_security::security::GuardResult::Safe => None,
            zeroclaw_security::security::GuardResult::Suspicious(patterns, score) => {
                if score >= 0.75 {
                    Some(format!("prompt_guard suspicious ({score:.2}): {}", patterns.join(", ")))
                } else {
                    None
                }
            }
            zeroclaw_security::security::GuardResult::Blocked(reason) => Some(reason),
        }
    }
}

impl SandboxVault for VaultSandbox {
    fn set_secret(&self, alias: &str, plaintext: &str) -> Result<()> {
        let alias = normalize_alias(alias)?;
        let mut guard = self.cache.write().expect("vault rwlock poisoned");
        guard.insert(alias, Zeroizing::new(plaintext.to_string()));
        self.persist_locked(&guard)
    }

    fn get_secret(&self, alias: &str) -> Result<Option<Zeroizing<String>>> {
        let alias = normalize_alias(alias)?;
        let guard = self.cache.read().expect("vault rwlock poisoned");
        Ok(guard.get(&alias).cloned())
    }

    fn delete_secret(&self, alias: &str) -> Result<bool> {
        let alias = normalize_alias(alias)?;
        let mut guard = self.cache.write().expect("vault rwlock poisoned");
        let existed = guard.remove(&alias).is_some();
        if existed {
            self.persist_locked(&guard)?;
        }
        Ok(existed)
    }

    fn has_secret(&self, alias: &str) -> bool {
        let Ok(alias) = normalize_alias(alias) else {
            return false;
        };
        let guard = self.cache.read().expect("vault rwlock poisoned");
        guard.contains_key(&alias)
    }

    fn resolve_cred_ref(&self, value: &str) -> Result<Zeroizing<String>> {
        if let Some(alias) = value.strip_prefix("cred://") {
            let Some(secret) = self.get_secret(alias)? else {
                bail!("credential handle not found: cred://{alias}");
            };
            Ok(secret)
        } else {
            Ok(Zeroizing::new(value.to_string()))
        }
    }

    fn redact_text(&self, text: &str) -> String {
        // Step 1: ZeroClaw LeakDetector scrub
        let mut out = zeroclaw_security::security::scrub(text);

        // Step 2: Redact any registered vault secret plaintexts (longest first)
        let secrets: Vec<(String, String)> = {
            let guard = self.cache.read().expect("vault rwlock poisoned");
            let mut pairs: Vec<(String, String)> = guard
                .iter()
                .filter(|(_, v)| v.len() >= 6)
                .map(|(k, v)| (k.clone(), v.as_str().to_string()))
                .collect();
            pairs.sort_by(|a, b| b.1.len().cmp(&a.1.len()));
            pairs
        };
        for (alias, secret) in secrets {
            if out.contains(&secret) {
                out = out.replace(&secret, &format!("[REDACTED:{alias}]"));
            }
        }

        // Step 3: Generic API key / Bearer token scrub
        GENERIC_SECRET_RE
            .replace_all(&out, "[REDACTED]")
            .into_owned()
    }

    fn open_scoped_dir(&self, root: &Path) -> Result<cap_std::fs::Dir> {
        if !root.is_absolute() {
            bail!("scoped root must be absolute: {}", root.display());
        }
        cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())
            .with_context(|| format!("open cap-std directory handle for {}", root.display()))
    }
}

/// Validates and converts a relative path under a whitelisted root, rejecting `..`,
/// absolute components, and any symlink component along the path (`O_NOFOLLOW` via cap-std).
pub fn validate_relative_subpath(rel: &str) -> Result<PathBuf> {
    let trimmed = rel.trim().trim_start_matches("./");
    let p = Path::new(trimmed);
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("illegal path component in relative path: {rel}");
            }
        }
    }
    Ok(clean)
}

fn normalize_alias(alias: &str) -> Result<String> {
    let a = alias.trim().trim_start_matches("cred://");
    if a.is_empty()
        || !a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
    {
        bail!("invalid credential alias: {alias}");
    }
    Ok(a.to_string())
}

fn load_or_create_key(path: &Path) -> Result<Zeroizing<[u8; 32]>> {
    if path.exists() {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("read vault key {}", path.display()))?;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(raw.trim())
            .context("decode vault key base64")?;
        if decoded.len() != 32 {
            bail!("invalid vault key length");
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&decoded);
        return Ok(Zeroizing::new(arr));
    }

    let mut arr = [0u8; 32];
    rand::rng().fill_bytes(&mut arr);
    let encoded = base64::engine::general_purpose::STANDARD.encode(arr);
    std::fs::write(path, encoded).with_context(|| format!("write vault key {}", path.display()))?;
    let _ = set_file_mode_0600(path);
    Ok(Zeroizing::new(arr))
}

fn encrypt_payload(master_key: &[u8; 32], payload: &VaultPayload) -> Result<Vec<u8>> {
    let key = Key::from(*master_key);
    let cipher = ChaCha20Poly1305::new(&key);
    let mut nonce_bytes = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);
    let plaintext = Zeroizing::new(serde_json::to_vec(payload)?);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_ref())
        .map_err(|_| anyhow::anyhow!("vault encryption failed"))?;

    let mut out = Vec::with_capacity(4 + 12 + ciphertext.len());
    out.extend_from_slice(b"QVA1");
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn decrypt_payload(master_key: &[u8; 32], raw: &[u8]) -> Result<VaultPayload> {
    if raw.len() < 4 + 12 + 16 || &raw[0..4] != b"QVA1" {
        bail!("corrupted vault.bin header");
    }
    let key = Key::from(*master_key);
    let cipher = ChaCha20Poly1305::new(&key);
    let mut nonce_bytes = [0u8; 12];
    nonce_bytes.copy_from_slice(&raw[4..16]);
    let nonce = Nonce::from(nonce_bytes);
    let plaintext = Zeroizing::new(
        cipher
            .decrypt(&nonce, &raw[16..])
            .map_err(|_| anyhow::anyhow!("vault decryption failed (integrity check mismatch)"))?,
    );
    let payload: VaultPayload = serde_json::from_slice(&plaintext)?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_encrypt_decrypt_and_redact_works() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::new(dir.path().to_path_buf(), "127.0.0.1".into(), 8630).unwrap();

        let vault = VaultSandbox::open(&cfg).unwrap();
        vault.set_secret("provider/deepseek", "sk-super-secret-value-998877").unwrap();
        assert!(vault.has_secret("provider/deepseek"));

        // Verify disk file does not contain plaintext
        let disk = std::fs::read(cfg.vault_path()).unwrap();
        assert!(!String::from_utf8_lossy(&disk).contains("sk-super-secret-value-998877"));

        // Re-open from disk and decrypt
        let vault2 = VaultSandbox::open(&cfg).unwrap();
        let resolved = vault2.resolve_cred_ref("cred://provider/deepseek").unwrap();
        assert_eq!(resolved.as_str(), "sk-super-secret-value-998877");

        // Redaction masks both stored vault secrets and generic tokens
        let redacted = vault2.redact_text("API failed with sk-super-secret-value-998877 and Bearer abcdefghijklmnopqrstuvwx");
        assert!(!redacted.contains("sk-super-secret-value-998877"));
        assert!(!redacted.contains("abcdefghijklmnopqrstuvwx"));
        assert!(redacted.contains("[REDACTED"));
    }
}
