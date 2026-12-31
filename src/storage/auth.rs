use anyhow::{Result, bail};
use chrono::{DateTime, Duration, Utc};
use pbkdf2::pbkdf2_hmac;
use rand::Rng;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const PBKDF2_ITERS: u32 = 120_000;
const SESSION_DAYS: i64 = 30;

#[derive(Debug, Clone)]
pub struct AuthStatus {
    pub initialized: bool,
    pub locked_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub enum LoginError {
    NotInitialized,
    Locked { retry_after_secs: i64 },
    InvalidCredentials,
    Internal(String),
}

pub fn sha256_hex(input: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hex::encode(hasher.finalize())
}

pub fn generate_random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn hash_password(password: &str) -> String {
    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let mut dk = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, PBKDF2_ITERS, &mut dk);
    format!(
        "pbkdf2_sha256${}${}${}",
        PBKDF2_ITERS,
        hex::encode(salt),
        hex::encode(dk)
    )
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2_sha256" {
        return false;
    }
    let Ok(iters) = parts[1].parse::<u32>() else {
        return false;
    };
    let (Ok(salt), Ok(expected)) = (hex::decode(parts[2]), hex::decode(parts[3])) else {
        return false;
    };
    let mut dk = vec![0u8; expected.len()];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, iters, &mut dk);
    bool::from(dk.ct_eq(&expected))
}

/// Ensures `admin_auth` row exists. If not initialized, generates and stores a one-time pairing code
/// (returning the plaintext code so `main.rs` can print it to startup log once).
pub fn ensure_pairing_code(conn: &Connection) -> Result<Option<String>> {
    let existing: Option<(i64, String)> = conn
        .query_row(
            "SELECT initialized, pairing_code_hash FROM admin_auth WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    if let Some((initialized, _)) = existing
        && initialized != 0
    {
        return Ok(None);
    }

    // Generate human-readable high-entropy pairing code: e.g. QNAP-XXXX-XXXX-XXXX
    let raw = generate_random_hex(6).to_ascii_uppercase();
    let code = format!("QNAP-{}-{}-{}", &raw[0..4], &raw[4..8], &raw[8..12]);
    let code_hash = sha256_hex(code.as_bytes());
    let now = Utc::now().to_rfc3339();

    conn.execute(
        "INSERT INTO admin_auth (id, password_hash, pairing_code_hash, initialized, failed_attempts, locked_until, updated_at)
         VALUES (1, '', ?1, 0, 0, NULL, ?2)
         ON CONFLICT(id) DO UPDATE SET pairing_code_hash = excluded.pairing_code_hash, updated_at = excluded.updated_at",
        params![code_hash, now],
    )?;

    Ok(Some(code))
}

pub fn get_auth_status(conn: &Connection) -> Result<AuthStatus> {
    let row: Option<(i64, Option<String>)> = conn
        .query_row(
            "SELECT initialized, locked_until FROM admin_auth WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    match row {
        Some((init, locked)) => {
            let locked_until = locked.and_then(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|dt| dt.with_timezone(&Utc));
            Ok(AuthStatus {
                initialized: init != 0,
                locked_until,
            })
        }
        None => Ok(AuthStatus {
            initialized: false,
            locked_until: None,
        }),
    }
}

pub fn complete_pairing(conn: &Connection, pairing_code: &str, new_password: &str) -> Result<String> {
    if new_password.len() < 8 {
        bail!("密码长度至少需要 8 位");
    }
    let pw_hash = hash_password(new_password);
    complete_pairing_with_hash(conn, pairing_code, &pw_hash)
}

/// Finalizes pairing using a precomputed PBKDF2 password hash so the expensive KDF never runs
/// while holding the SQLite write lock or a tokio worker thread.
pub fn complete_pairing_with_hash(
    conn: &Connection,
    pairing_code: &str,
    pw_hash: &str,
) -> Result<String> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT initialized, pairing_code_hash FROM admin_auth WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let Some((initialized, stored_hash)) = row else {
        bail!("配对状态异常，请重启服务");
    };
    if initialized != 0 {
        bail!("系统已完成初始化，配对码已失效");
    }

    let candidate_hash = sha256_hex(pairing_code.trim().as_bytes());
    if !bool::from(candidate_hash.as_bytes().ct_eq(stored_hash.as_bytes())) {
        bail!("配对码不正确");
    }

    let now = Utc::now().to_rfc3339();
    // Invalidate pairing code immediately upon verification
    conn.execute(
        "UPDATE admin_auth SET password_hash = ?1, pairing_code_hash = '', initialized = 1, failed_attempts = 0, locked_until = NULL, updated_at = ?2 WHERE id = 1",
        params![pw_hash, now],
    )?;

    create_session(conn, "admin-initial")
}

/// Fast read-only pre-check returning the stored password hash so PBKDF2 verification can run
/// in `spawn_blocking` outside the SQLite lock.
pub fn prepare_password_login(conn: &Connection) -> std::result::Result<String, LoginError> {
    let row: Option<(i64, String, Option<String>)> = conn
        .query_row(
            "SELECT initialized, password_hash, locked_until FROM admin_auth WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| LoginError::Internal(e.to_string()))?;

    let Some((initialized, pw_hash, locked_until_str)) = row else {
        return Err(LoginError::NotInitialized);
    };
    if initialized == 0 {
        return Err(LoginError::NotInitialized);
    }

    let now = Utc::now();
    if let Some(locked_str) = locked_until_str
        && let Ok(locked_dt) = DateTime::parse_from_rfc3339(&locked_str)
    {
        let locked_utc = locked_dt.with_timezone(&Utc);
        if locked_utc > now {
            let secs = (locked_utc - now).num_seconds().max(1);
            return Err(LoginError::Locked { retry_after_secs: secs });
        }
    }

    Ok(pw_hash)
}

/// Records login verification outcome under the SQLite write lock (updates backoff or issues session).
pub fn finalize_password_login(
    conn: &Connection,
    verified: bool,
    label: &str,
) -> std::result::Result<String, LoginError> {
    let row: Option<(i64, i64, Option<String>)> = conn
        .query_row(
            "SELECT initialized, failed_attempts, locked_until FROM admin_auth WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| LoginError::Internal(e.to_string()))?;

    let Some((initialized, failed_attempts, locked_until_str)) = row else {
        return Err(LoginError::NotInitialized);
    };
    if initialized == 0 {
        return Err(LoginError::NotInitialized);
    }

    let now = Utc::now();
    if let Some(locked_str) = locked_until_str
        && let Ok(locked_dt) = DateTime::parse_from_rfc3339(&locked_str)
    {
        let locked_utc = locked_dt.with_timezone(&Utc);
        if locked_utc > now {
            let secs = (locked_utc - now).num_seconds().max(1);
            return Err(LoginError::Locked { retry_after_secs: secs });
        }
    }

    if !verified {
        let next_attempts = failed_attempts + 1;
        // Exponential backoff starting at 3rd failure: 15s, 30s, 60s, 120s, max 900s
        let locked_until = if next_attempts >= 3 {
            let shift = (next_attempts - 3).min(6) as u32;
            let secs = (15i64 * (1i64 << shift)).min(900);
            Some((now + Duration::seconds(secs)).to_rfc3339())
        } else {
            None
        };
        let _ = conn.execute(
            "UPDATE admin_auth SET failed_attempts = ?1, locked_until = ?2, updated_at = ?3 WHERE id = 1",
            params![next_attempts, locked_until, now.to_rfc3339()],
        );
        if let Some(lu) = locked_until
            && let Ok(dt) = DateTime::parse_from_rfc3339(&lu)
        {
            let secs = (dt.with_timezone(&Utc) - now).num_seconds().max(1);
            return Err(LoginError::Locked { retry_after_secs: secs });
        }
        return Err(LoginError::InvalidCredentials);
    }

    let _ = conn.execute(
        "UPDATE admin_auth SET failed_attempts = 0, locked_until = NULL, updated_at = ?1 WHERE id = 1",
        params![now.to_rfc3339()],
    );

    create_session(conn, label).map_err(|e| LoginError::Internal(e.to_string()))
}

pub fn login_with_password(conn: &Connection, password: &str, label: &str) -> std::result::Result<String, LoginError> {
    let pw_hash = prepare_password_login(conn)?;
    let matched = verify_password(password, &pw_hash);
    finalize_password_login(conn, matched, label)
}

pub fn create_session(conn: &Connection, label: &str) -> Result<String> {
    let token = generate_random_hex(32);
    let token_hash = sha256_hex(token.as_bytes());
    let now = Utc::now();
    let expires = now + Duration::days(SESSION_DAYS);
    conn.execute(
        "INSERT INTO auth_sessions (token_hash, label, created_at, expires_at, last_seen_at)
         VALUES (?1, ?2, ?3, ?4, ?3)",
        params![token_hash, label, now.to_rfc3339(), expires.to_rfc3339()],
    )?;
    Ok(token)
}

pub fn verify_session(conn: &Connection, token: &str) -> Result<bool> {
    let token_hash = sha256_hex(token.as_bytes());
    let expires_str: Option<String> = conn
        .query_row(
            "SELECT expires_at FROM auth_sessions WHERE token_hash = ?1",
            params![token_hash],
            |r| r.get(0),
        )
        .optional()?;

    let Some(exp) = expires_str else {
        return Ok(false);
    };
    let Ok(dt) = DateTime::parse_from_rfc3339(&exp) else {
        return Ok(false);
    };
    if dt.with_timezone(&Utc) <= Utc::now() {
        let _ = conn.execute(
            "DELETE FROM auth_sessions WHERE token_hash = ?1",
            params![token_hash],
        );
        return Ok(false);
    }
    Ok(true)
}

pub fn revoke_session(conn: &Connection, token: &str) -> Result<()> {
    let token_hash = sha256_hex(token.as_bytes());
    conn.execute(
        "DELETE FROM auth_sessions WHERE token_hash = ?1",
        params![token_hash],
    )?;
    Ok(())
}
