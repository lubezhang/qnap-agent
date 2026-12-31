use crate::adapters::security::SandboxVault;
use crate::contracts::{PtProxyNodeRecord, PtSiteRecord};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use chrono::{NaiveDateTime, TimeZone, Utc};
use dashmap::DashMap;
use futures_util::StreamExt;
use regex::Regex;
use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, COOKIE, HeaderMap, HeaderValue, LOCATION, RETRY_AFTER,
    USER_AGENT,
};
use scraper::{ElementRef, Html, Node, Selector};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use url::Url;

pub const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_TORRENT_BYTES: usize = 5 * 1024 * 1024;
pub const PT_CLASH_SUB_URL_ALIAS: &str = "pt_clash_subscription_url";
pub const PT_PROXY_NODE_SECRETS_ALIAS: &str = "pt_proxy_node_secrets";
pub const DEFAULT_PROXY_TEST_URL: &str = "https://cp.cloudflare.com/generate_204";
const STAGED_TORRENT_TTL_SECS: u64 = 30 * 60;
const STAGED_TORRENT_MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;
const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MIN_REQUEST_INTERVAL_MS: u64 = 800;

pub fn cookie_vault_alias(site_id: &str) -> String {
    format!("pt_site_cookie_{site_id}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryOption {
    pub value: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone)]
pub struct SiteRoutes {
    pub search: &'static str,
    pub account: &'static str,
    pub detail: &'static str,
    pub files: &'static str,
    pub download: &'static str,
}

#[derive(Debug, Clone)]
pub struct SiteProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub timezone: &'static str,
    pub search_modes: &'static [&'static str],
    pub supports_search_paging: bool,
    pub supports_file_list: bool,
    pub supports_export: bool,
    pub routes: SiteRoutes,
    pub categories: HashMap<&'static str, Vec<CategoryOption>>,
}

pub fn supported_profiles() -> &'static [&'static str] {
    &["pthome", "novahd", "52pt", "nexusphp", "unit3d", "tbdev"]
}

pub fn profile_uses_api_token(profile: &str) -> bool {
    profile.eq_ignore_ascii_case("unit3d")
}

fn nexusphp_routes() -> SiteRoutes {
    SiteRoutes {
        search: "/torrents.php",
        account: "/index.php",
        detail: "/details.php",
        files: "/viewfilelist.php",
        download: "/download.php",
    }
}

pub fn get_site_profile(id: &str) -> Option<SiteProfile> {
    match id {
        "pthome" => {
            let mut categories = HashMap::new();
            categories.insert(
                "cat",
                vec![
                    CategoryOption { value: "401", label: "电影" },
                    CategoryOption { value: "402", label: "电视剧" },
                    CategoryOption { value: "404", label: "纪录片" },
                    CategoryOption { value: "405", label: "动画" },
                    CategoryOption { value: "403", label: "综艺" },
                    CategoryOption { value: "406", label: "MV" },
                    CategoryOption { value: "407", label: "体育" },
                    CategoryOption { value: "408", label: "音乐" },
                    CategoryOption { value: "410", label: "游戏" },
                    CategoryOption { value: "411", label: "学习" },
                    CategoryOption { value: "409", label: "其他" },
                ],
            );
            categories.insert(
                "medium",
                vec![
                    CategoryOption { value: "12", label: "UHD Blu-ray" },
                    CategoryOption { value: "13", label: "UHD Blu-ray/DIY" },
                    CategoryOption { value: "1", label: "Blu-ray" },
                    CategoryOption { value: "14", label: "Blu-ray/DIY" },
                    CategoryOption { value: "3", label: "REMUX" },
                    CategoryOption { value: "5", label: "HDTV" },
                    CategoryOption { value: "15", label: "encode" },
                    CategoryOption { value: "10", label: "WEB-DL" },
                    CategoryOption { value: "2", label: "DVD" },
                    CategoryOption { value: "8", label: "CD" },
                    CategoryOption { value: "9", label: "Track" },
                    CategoryOption { value: "11", label: "Other" },
                ],
            );
            categories.insert(
                "codec",
                vec![
                    CategoryOption { value: "6", label: "H.265" },
                    CategoryOption { value: "1", label: "H.264" },
                    CategoryOption { value: "2", label: "VC-1" },
                    CategoryOption { value: "4", label: "MPEG-2" },
                    CategoryOption { value: "5", label: "Other" },
                ],
            );
            categories.insert(
                "audiocodec",
                vec![
                    CategoryOption { value: "19", label: "DTS-HD MA" },
                    CategoryOption { value: "20", label: "TrueHD" },
                    CategoryOption { value: "21", label: "LPCM" },
                    CategoryOption { value: "3", label: "DTS" },
                    CategoryOption { value: "18", label: "DD/AC3" },
                    CategoryOption { value: "6", label: "AAC" },
                    CategoryOption { value: "1", label: "FLAC" },
                    CategoryOption { value: "2", label: "APE" },
                    CategoryOption { value: "22", label: "WAV" },
                    CategoryOption { value: "23", label: "MP3" },
                    CategoryOption { value: "24", label: "M4A" },
                    CategoryOption { value: "7", label: "Other" },
                ],
            );
            categories.insert(
                "standard",
                vec![
                    CategoryOption { value: "10", label: "8K" },
                    CategoryOption { value: "5", label: "4K" },
                    CategoryOption { value: "1", label: "1080p" },
                    CategoryOption { value: "2", label: "1080i" },
                    CategoryOption { value: "3", label: "720p" },
                    CategoryOption { value: "4", label: "SD" },
                    CategoryOption { value: "11", label: "None" },
                ],
            );
            categories.insert(
                "team",
                vec![
                    CategoryOption { value: "19", label: "PTHome" },
                    CategoryOption { value: "21", label: "PTH" },
                    CategoryOption { value: "20", label: "PTHweb" },
                    CategoryOption { value: "22", label: "PTHtv" },
                    CategoryOption { value: "23", label: "PTHAudio" },
                    CategoryOption { value: "24", label: "PTHeBook" },
                    CategoryOption { value: "25", label: "PTHmusic" },
                    CategoryOption { value: "5", label: "Other" },
                ],
            );
            Some(SiteProfile {
                id: "pthome",
                name: "PTHome",
                timezone: "Asia/Shanghai",
                search_modes: &["keyword", "imdb"],
                supports_search_paging: true,
                supports_file_list: true,
                supports_export: true,
                routes: nexusphp_routes(),
                categories,
            })
        }
        "novahd" => {
            let mut categories = HashMap::new();
            categories.insert(
                "cat",
                vec![
                    CategoryOption { value: "401", label: "电影" },
                    CategoryOption { value: "402", label: "电视剧" },
                    CategoryOption { value: "403", label: "综艺" },
                    CategoryOption { value: "404", label: "纪录片" },
                    CategoryOption { value: "405", label: "动画" },
                    CategoryOption { value: "406", label: "MV" },
                    CategoryOption { value: "407", label: "体育" },
                    CategoryOption { value: "409", label: "音乐" },
                    CategoryOption { value: "410", label: "其他" },
                ],
            );
            categories.insert(
                "team",
                vec![
                    CategoryOption { value: "1", label: "HDSky" },
                    CategoryOption { value: "2", label: "CHD" },
                    CategoryOption { value: "3", label: "MySiLU" },
                    CategoryOption { value: "4", label: "WiKi" },
                    CategoryOption { value: "5", label: "Other" },
                    CategoryOption { value: "6", label: "FRDS" },
                    CategoryOption { value: "8", label: "CMCT" },
                    CategoryOption { value: "9", label: "TLF" },
                    CategoryOption { value: "10", label: "M-Team" },
                    CategoryOption { value: "11", label: "BeiTai" },
                    CategoryOption { value: "12", label: "AGSV" },
                    CategoryOption { value: "13", label: "HDHome" },
                    CategoryOption { value: "14", label: "TTG" },
                    CategoryOption { value: "15", label: "NHDWeb" },
                ],
            );
            categories.insert(
                "incldead",
                vec![
                    CategoryOption { value: "0", label: "全部" },
                    CategoryOption { value: "1", label: "仅活种" },
                    CategoryOption { value: "2", label: "仅断种" },
                ],
            );
            categories.insert(
                "spstate",
                vec![
                    CategoryOption { value: "0", label: "全部" },
                    CategoryOption { value: "1", label: "普通" },
                    CategoryOption { value: "2", label: "免费" },
                    CategoryOption { value: "3", label: "2X" },
                    CategoryOption { value: "4", label: "2X免费" },
                    CategoryOption { value: "5", label: "50%" },
                    CategoryOption { value: "6", label: "2X 50%" },
                    CategoryOption { value: "7", label: "30%" },
                ],
            );
            categories.insert(
                "inclbookmarked",
                vec![
                    CategoryOption { value: "0", label: "全部" },
                    CategoryOption { value: "1", label: "仅收藏" },
                    CategoryOption { value: "2", label: "仅未收藏" },
                ],
            );
            Some(SiteProfile {
                id: "novahd",
                name: "NovaHD",
                timezone: "Asia/Shanghai",
                search_modes: &["keyword", "imdb"],
                supports_search_paging: true,
                supports_file_list: true,
                supports_export: true,
                routes: nexusphp_routes(),
                categories,
            })
        }
        "52pt" => Some(SiteProfile {
            id: "52pt",
            name: "52PT",
            timezone: "Asia/Shanghai",
            search_modes: &["keyword", "imdb"],
            supports_search_paging: true,
            supports_file_list: true,
            supports_export: true,
            routes: nexusphp_routes(),
            categories: HashMap::new(),
        }),
        "nexusphp" => Some(SiteProfile {
            id: "nexusphp",
            name: "NexusPHP",
            timezone: "Asia/Shanghai",
            search_modes: &["keyword", "imdb"],
            supports_search_paging: true,
            supports_file_list: true,
            supports_export: true,
            routes: nexusphp_routes(),
            categories: HashMap::new(),
        }),
        "unit3d" => {
            let mut categories = HashMap::new();
            categories.insert(
                "free",
                vec![
                    CategoryOption { value: "100", label: "Freeleech (100%)" },
                    CategoryOption { value: "75", label: "75% Free" },
                    CategoryOption { value: "50", label: "50% Free" },
                    CategoryOption { value: "25", label: "25% Free" },
                ],
            );
            Some(SiteProfile {
                id: "unit3d",
                name: "UNIT3D",
                timezone: "UTC",
                search_modes: &["keyword", "imdb", "tmdb"],
                supports_search_paging: true,
                supports_file_list: true,
                supports_export: true,
                routes: SiteRoutes {
                    search: "/api/torrents/filter",
                    account: "/api/user",
                    detail: "/api/torrents",
                    files: "/api/torrents",
                    download: "/torrents/download",
                },
                categories,
            })
        }
        "tbdev" => Some(SiteProfile {
            id: "tbdev",
            name: "TBDev",
            timezone: "UTC",
            search_modes: &["keyword"],
            supports_search_paging: true,
            supports_file_list: true,
            supports_export: true,
            routes: SiteRoutes {
                search: "/browse.php",
                account: "/index.php",
                detail: "/details.php",
                files: "/details.php",
                download: "/download.php",
            },
            categories: HashMap::new(),
        }),
        _ => None,
    }
}

pub fn validate_site_id(id: &str) -> Result<String> {
    let trimmed = id.trim().to_ascii_lowercase();
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9_-]{0,63}$").unwrap());
    if !re.is_match(&trimmed) {
        bail!("站点 ID 须为 1-64 位小写字母、数字、下划线或连字符，且以字母或数字开头");
    }
    Ok(trimmed)
}

pub fn normalize_origin(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let url = Url::parse(trimmed).with_context(|| format!("无效的 PT 站点地址: {trimmed}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        bail!("PT 站点地址不允许包含用户名或密码");
    }
    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("PT 站点地址缺少主机名"))?;
    let is_loopback = matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]");
    match url.scheme() {
        "https" => {}
        "http" if is_loopback => {}
        _ => bail!("PT 站点地址必须使用 https://（仅本机回环地址允许 http://）"),
    }
    let mut origin = format!("{}://{host}", url.scheme());
    if let Some(port) = url.port() {
        origin.push_str(&format!(":{port}"));
    }
    Ok(origin)
}

pub fn validate_cookie_header(raw: &str) -> Result<String> {
    // Strip BOM / zero-width chars and optional leading "Cookie:" header label
    let stripped: String = raw
        .chars()
        .filter(|&c| !matches!(c, '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'))
        .map(|c| match c {
            '\r' | '\n' | '\t' | '\u{3000}' | '\u{00A0}' => ' ',
            other => other,
        })
        .collect();
    let mut trimmed = stripped.trim();
    if let Some(rest) = trimmed
        .strip_prefix("Cookie:")
        .or_else(|| trimmed.strip_prefix("cookie:"))
        .or_else(|| trimmed.strip_prefix("COOKIE:"))
    {
        trimmed = rest.trim();
    }
    if trimmed.is_empty() {
        bail!("Cookie 不能为空");
    }
    if trimmed.len() > 16 * 1024 {
        bail!("Cookie 长度超过 16KB 上限");
    }

    let mut ordered_keys: Vec<String> = Vec::new();
    let mut kv_map: HashMap<String, String> = HashMap::new();

    for pair in trimmed.split(';') {
        let p = pair.trim();
        if p.is_empty() {
            continue;
        }
        let Some((name, val)) = p.split_once('=') else {
            bail!("Cookie 格式无效，应为 key=value; key2=value2");
        };
        let key = name.trim();
        if key.is_empty() || !key.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
            bail!("Cookie 字段名无效: {key}");
        }
        // Encode any non-ASCII bytes in value so HTTP HeaderValue always accepts it
        let mut clean_val = String::with_capacity(val.trim().len());
        for b in val.trim().bytes() {
            if (0x20..=0x7e).contains(&b) {
                clean_val.push(b as char);
            } else if b >= 0x80 {
                clean_val.push_str(&format!("%{b:02X}"));
            } else {
                bail!("Cookie 字段 {key} 包含非法控制字符");
            }
        }
        if !kv_map.contains_key(key) {
            ordered_keys.push(key.to_string());
        }
        kv_map.insert(key.to_string(), clean_val);
    }
    if ordered_keys.is_empty() {
        bail!("Cookie 至少包含一个 key=value 键值对");
    }

    let normalized = ordered_keys
        .into_iter()
        .map(|k| format!("{k}={}", kv_map.get(&k).map(String::as_str).unwrap_or("")))
        .collect::<Vec<_>>()
        .join("; ");
    if normalized.len() > 16 * 1024 {
        bail!("Cookie 长度超过 16KB 上限");
    }
    HeaderValue::from_str(&normalized).context("规范化后的 Cookie 无法作为 HTTP 请求头")?;
    Ok(normalized)
}

pub fn validate_api_token(raw: &str) -> Result<String> {
    let cleaned: String = raw
        .chars()
        .filter(|&c| !matches!(c, '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\r' | '\n' | '\t'))
        .collect();
    let mut token = cleaned.trim();
    if let Some(rest) = token
        .strip_prefix("Bearer ")
        .or_else(|| token.strip_prefix("bearer "))
    {
        token = rest.trim();
    }
    if token.len() < 8 {
        bail!("API Token 长度过短，请从 UNIT3D 站点个人设置中复制完整的 API Key");
    }
    if token.len() > 1024 {
        bail!("API Token 长度超过限制");
    }
    if !token.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        bail!("API Token 包含非法空白或非 ASCII 字符");
    }
    HeaderValue::from_str(&format!("Bearer {token}"))
        .context("API Token 无法作为 Authorization 请求头")?;
    Ok(token.to_string())
}

// ---------------------------------------------------------------------------
// Per-site rate limiter & 429 cooldown
// ---------------------------------------------------------------------------

struct SiteRateState {
    next_allowed: Instant,
    cooldown_until: Option<Instant>,
}

fn rate_limiter_map() -> &'static DashMap<String, SiteRateState> {
    static MAP: OnceLock<DashMap<String, SiteRateState>> = OnceLock::new();
    MAP.get_or_init(DashMap::new)
}

async fn wait_rate_limit(origin: &str) {
    // Skip artificial delay for loopback mock tests
    if origin.contains("127.0.0.1") || origin.contains("localhost") {
        return;
    }
    let wait_dur = {
        let now = Instant::now();
        let mut entry = rate_limiter_map()
            .entry(origin.to_string())
            .or_insert(SiteRateState {
                next_allowed: now,
                cooldown_until: None,
            });
        let target = entry
            .cooldown_until
            .filter(|&c| c > entry.next_allowed)
            .unwrap_or(entry.next_allowed);
        let dur = target.saturating_duration_since(now);
        let base = if target > now { target } else { now };
        entry.next_allowed = base + Duration::from_millis(MIN_REQUEST_INTERVAL_MS);
        dur
    };
    if !wait_dur.is_zero() {
        tokio::time::sleep(wait_dur).await;
    }
}

fn record_cooldown(origin: &str, retry_after_secs: u64) {
    let clamped = retry_after_secs.clamp(1, 3600);
    let until = Instant::now() + Duration::from_secs(clamped);
    let mut entry = rate_limiter_map()
        .entry(origin.to_string())
        .or_insert(SiteRateState {
            next_allowed: until,
            cooldown_until: Some(until),
        });
    entry.cooldown_until = Some(until);
}

// ---------------------------------------------------------------------------
// Safe text sanitization (never leak cookies, passkeys, or magnet links)
// ---------------------------------------------------------------------------

fn cookie_secret_values(cookie: &str) -> Vec<String> {
    static CRED_KEY_RE: OnceLock<Regex> = OnceLock::new();
    let cred_re = CRED_KEY_RE.get_or_init(|| {
        Regex::new(r"(?i)pass|secret|token|auth|session|sessid|sid$|(?:^|_)key(?:$|_)").unwrap()
    });
    let mut out = HashSet::new();
    // Handle raw API tokens (e.g. UNIT3D Bearer token) that do not contain '='
    let trimmed = cookie.trim();
    if !trimmed.is_empty() && !trimmed.contains('=') && trimmed.len() >= 8 {
        out.insert(trimmed.to_string());
        let encoded = url::form_urlencoded::byte_serialize(trimmed.as_bytes()).collect::<String>();
        if !encoded.is_empty() {
            out.insert(encoded);
        }
        return out.into_iter().collect();
    }
    for pair in cookie.split(';') {
        let Some((name, val)) = pair.split_once('=') else {
            continue;
        };
        let key = name.trim();
        let val = val.trim().trim_matches('"');
        if val.is_empty() {
            continue;
        }
        let is_cred = cred_re.is_match(key);
        let is_opaque = val.len() >= 8 && !val.chars().all(|c| c.is_ascii_digit());
        if is_cred || is_opaque {
            out.insert(val.to_string());
            let encoded = url::form_urlencoded::byte_serialize(val.as_bytes()).collect::<String>();
            if !encoded.is_empty() {
                out.insert(encoded);
            }
            out.insert(base64::engine::general_purpose::STANDARD.encode(val.as_bytes()));
            out.insert(hex::encode(val.as_bytes()));
        }
    }
    out.into_iter().collect()
}

pub fn safe_site_text(input: &str, cookie: &str, max_chars: usize) -> (String, bool) {
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    static MAGNET_RE: OnceLock<Regex> = OnceLock::new();
    static SECRET_KV_RE: OnceLock<Regex> = OnceLock::new();
    static WS_RE: OnceLock<Regex> = OnceLock::new();

    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"<[^>]*>").unwrap());
    let url_re = URL_RE.get_or_init(|| Regex::new(r"(?i)https?://\S+").unwrap());
    let magnet_re = MAGNET_RE.get_or_init(|| Regex::new(r"(?i)magnet:[^\s<>]+").unwrap());
    let secret_kv_re = SECRET_KV_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:passkey|authkey|cookie|token|apikey|api_key)\s*[=:]\s*[^\s&;]+")
            .unwrap()
    });
    let ws_re = WS_RE.get_or_init(|| Regex::new(r"\s+").unwrap());

    let mut text = input.to_string();
    for secret in cookie_secret_values(cookie) {
        if secret.len() >= 8 {
            text = text.replace(&secret, "[已隐藏]");
        } else if !secret.is_empty() {
            let pat = format!(r"\b{}\b", regex::escape(&secret));
            if let Ok(re) = Regex::new(&pat) {
                text = re.replace_all(&text, "[已隐藏]").into_owned();
            }
        }
    }
    text = magnet_re.replace_all(&text, "[来源已隐藏]").into_owned();
    text = tag_re.replace_all(&text, " ").into_owned();
    text = url_re.replace_all(&text, "[链接已隐藏]").into_owned();
    text = secret_kv_re
        .replace_all(&text, "[敏感信息已隐藏]")
        .into_owned();
    text = text
        .chars()
        .filter(|&c| c >= ' ' || c == '\n' || c == '\t')
        .collect();
    let collapsed = ws_re.replace_all(&text, " ").trim().to_string();
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() > max_chars {
        (chars[..max_chars].iter().collect(), true)
    } else {
        (collapsed, false)
    }
}

// ---------------------------------------------------------------------------
// In-memory staged torrent cache (zero passkey leak across Bot handoff)
// ---------------------------------------------------------------------------

struct StagedTorrentEntry {
    bytes: Vec<u8>,
    created_at: Instant,
    expires_at: Instant,
}

fn staged_torrents_map() -> &'static DashMap<String, StagedTorrentEntry> {
    static MAP: OnceLock<DashMap<String, StagedTorrentEntry>> = OnceLock::new();
    MAP.get_or_init(DashMap::new)
}

fn prune_staged_torrents(needed_bytes: usize) {
    let map = staged_torrents_map();
    let now = Instant::now();
    map.retain(|_, v| v.expires_at > now);

    let mut total: usize = map.iter().map(|e| e.value().bytes.len()).sum();
    if total + needed_bytes <= STAGED_TORRENT_MAX_TOTAL_BYTES {
        return;
    }
    let mut keys_by_age: Vec<(String, Instant, usize)> = map
        .iter()
        .map(|e| (e.key().clone(), e.value().created_at, e.value().bytes.len()))
        .collect();
    keys_by_age.sort_by_key(|(_, created, _)| *created);
    for (k, _, sz) in keys_by_age {
        if total + needed_bytes <= STAGED_TORRENT_MAX_TOTAL_BYTES {
            break;
        }
        if map.remove(&k).is_some() {
            total = total.saturating_sub(sz);
        }
    }
}

/// Stages validated `.torrent` bytes in memory and returns `(torrent_ref, expires_at_rfc3339)`.
pub fn store_staged_torrent(bytes: Vec<u8>) -> (String, String) {
    prune_staged_torrents(bytes.len());
    let id = uuid::Uuid::new_v4().to_string();
    let now = Instant::now();
    let expires_instant = now + Duration::from_secs(STAGED_TORRENT_TTL_SECS);
    let expires_at = (Utc::now() + chrono::Duration::seconds(STAGED_TORRENT_TTL_SECS as i64)).to_rfc3339();
    staged_torrents_map().insert(
        id.clone(),
        StagedTorrentEntry {
            bytes,
            created_at: now,
            expires_at: expires_instant,
        },
    );
    (format!("pt-export://{id}"), expires_at)
}

/// Reads staged `.torrent` bytes by `pt-export://<id>` reference for trusted backend consumers.
pub fn read_staged_torrent(torrent_ref: &str) -> Result<Vec<u8>> {
    let trimmed = torrent_ref.trim();
    let id = trimmed
        .strip_prefix("pt-export://")
        .ok_or_else(|| anyhow!("无效的 torrent_ref 格式，应以 pt-export:// 开头"))?;
    let map = staged_torrents_map();
    let now = Instant::now();
    if let Some(entry) = map.get(id) {
        if entry.expires_at > now {
            return Ok(entry.bytes.clone());
        }
        drop(entry);
        map.remove(id);
        bail!("种子暂存引用 {trimmed} 已过期（有效期 30 分钟），请重新获取种子信息");
    }
    bail!("未找到种子暂存引用 {trimmed}（可能已过期或服务已重启），请重新调用 pt_sites_torrent_info 获取")
}

// ---------------------------------------------------------------------------
// HTTP fetching with origin pinning and byte-cap protection
// ---------------------------------------------------------------------------

fn format_error_chain(err: &(dyn std::error::Error + 'static)) -> String {
    let mut chain = Vec::new();
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    for _ in 0..8 {
        let Some(e) = cur else { break };
        let s = e.to_string();
        if chain.last().is_none_or(|prev| prev != &s) {
            chain.push(s);
        }
        cur = e.source();
    }
    chain.join(" -> ")
}

fn build_http_client(timeout_secs: u64, proxy_url: Option<&str>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(timeout_secs))
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none());
    if let Some(proxy_str) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        crate::updater::validate_proxy_url(proxy_str)?;
        let proxy = reqwest::Proxy::all(proxy_str)
            .with_context(|| format!("配置 PT 站点代理失败: {proxy_str}"))?;
        builder = builder.proxy(proxy);
    }
    builder.build().context("build PT site HTTP client")
}

async fn fetch_site_bytes(
    site: &PtSiteRecord,
    cookie: &str,
    path_and_query: &str,
    max_bytes: usize,
    max_redirects: usize,
    timeout_secs: u64,
) -> Result<Vec<u8>> {
    fetch_site_bytes_inner(
        site,
        cookie,
        path_and_query,
        max_bytes,
        max_redirects,
        timeout_secs,
        false,
    )
    .await
}

async fn fetch_site_bytes_inner(
    site: &PtSiteRecord,
    cookie: &str,
    path_and_query: &str,
    max_bytes: usize,
    max_redirects: usize,
    timeout_secs: u64,
    force_identity: bool,
) -> Result<Vec<u8>> {
    let origin = normalize_origin(&site.origin)?;
    let origin_url = Url::parse(&origin)?;
    let mut current = origin_url
        .join(path_and_query)
        .with_context(|| format!("构造 PT 站点请求路径失败: {path_and_query}"))?;
    if current.origin() != origin_url.origin() {
        bail!("已阻止跨站请求: {}", current.origin().ascii_serialization());
    }

    let client = build_http_client(timeout_secs, site.proxy_url.as_deref())?;
    let ua = site
        .user_agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_USER_AGENT);

    wait_rate_limit(&origin).await;

    let mut use_identity = force_identity;
    let mut retried_stream = false;

    for hop in 0..=max_redirects {
        let mut headers = HeaderMap::new();
        if profile_uses_api_token(&site.profile) {
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {cookie}"))
                    .context("无效的 API Token 请求头")?,
            );
            headers.insert(
                ACCEPT,
                HeaderValue::from_static("application/json, */*;q=0.1"),
            );
        } else {
            headers.insert(
                COOKIE,
                HeaderValue::from_str(cookie).context("无效的 Cookie 请求头")?,
            );
            headers.insert(
                ACCEPT,
                HeaderValue::from_static("text/html,application/xhtml+xml,application/json;q=0.9,*/*;q=0.1"),
            );
        }
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(ua).unwrap_or_else(|_| HeaderValue::from_static(DEFAULT_USER_AGENT)),
        );
        if use_identity {
            headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        }

        let resp = client
            .get(current.clone())
            .headers(headers)
            .send()
            .await
            .map_err(|err| {
                let mode = if site
                    .proxy_url
                    .as_deref()
                    .is_some_and(|p| !p.trim().is_empty())
                {
                    "代理"
                } else {
                    "直连"
                };
                anyhow!("连接 PT 站点失败 ({} / {mode}): {}", site.id, format_error_chain(&err))
            })?;

        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if loc.is_empty() || hop >= max_redirects {
                bail!("站点要求重新登录或跳转次数超限（HTTP {status}）");
            }
            let next = current
                .join(loc)
                .context("站点重定向目标无效")?;
            if next.origin() != origin_url.origin()
                || next.path() != current.path()
                || next.query() != current.query()
            {
                if next.path().contains("login") {
                    bail!("站点 Cookie 已失效，已跳转至登录页");
                }
                bail!("已阻止非同路径重定向至 {}", next.path());
            }
            current = next;
            continue;
        }

        if status == 429 {
            let retry_secs = resp
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(60);
            record_cooldown(&origin, retry_secs);
            bail!("站点限流（HTTP 429），请在 {retry_secs} 秒后重试");
        }
        if status == 401 {
            bail!("站点 Cookie 已失效或无权访问（HTTP 401）");
        }
        if status == 403 {
            // Bounded stream read (<= 64 KB) to prevent 403 error-body OOM on 2GB NAS
            let mut err_buf = Vec::new();
            let mut err_stream = resp.bytes_stream();
            while let Some(Ok(c)) = err_stream.next().await {
                let remaining = (64 * 1024usize).saturating_sub(err_buf.len());
                if remaining == 0 {
                    break;
                }
                err_buf.extend_from_slice(&c[..c.len().min(remaining)]);
            }
            let snippet = String::from_utf8_lossy(&err_buf);
            let head: String = snippet.chars().take(512).collect();
            if head.to_ascii_lowercase().contains("captcha")
                || head.to_ascii_lowercase().contains("challenge")
                || head.to_ascii_lowercase().contains("cf-chl")
                || head.contains("验证")
            {
                bail!("站点触发安全验证/人机挑战（HTTP 403），请更新 Cookie 或稍后重试");
            }
            bail!("站点拒绝访问该资源（HTTP 403）");
        }
        if status >= 500 {
            bail!("站点暂时不可用（HTTP {status}）");
        }
        if !(200..300).contains(&status) {
            bail!("站点请求失败（HTTP {status}）");
        }

        if let Some(len) = resp.content_length()
            && len as usize > max_bytes
        {
            bail!("站点响应体积超过安全上限（{} bytes）", max_bytes);
        }

        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        let mut stream_err: Option<reqwest::Error> = None;
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(c) => {
                    if buf.len() + c.len() > max_bytes {
                        bail!("站点响应体积超过安全上限（{} bytes）", max_bytes);
                    }
                    buf.extend_from_slice(&c);
                }
                Err(e) => {
                    stream_err = Some(e);
                    break;
                }
            }
        }
        if let Some(err) = stream_err {
            if !retried_stream && !use_identity {
                // Retry once with uncompressed identity encoding (fixes Cloudflare/proxy chunked gzip/brotli EOF)
                retried_stream = true;
                use_identity = true;
                continue;
            }
            bail!("读取站点响应流失败 ({}): {}", site.id, format_error_chain(&err));
        }
        return Ok(buf);
    }

    bail!("站点重定向次数超限")
}

async fn fetch_site_html(
    site: &PtSiteRecord,
    cookie: &str,
    path_and_query: &str,
) -> Result<String> {
    let bytes = fetch_site_bytes(site, cookie, path_and_query, MAX_PAGE_BYTES, 2, 25).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

// ---------------------------------------------------------------------------
// Data models returned by PT site operations
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountInfo {
    pub site_id: String,
    pub account_id: String,
    pub username: Option<String>,
    pub level: Option<String>,
    pub uploaded_bytes: Option<u64>,
    pub downloaded_bytes: Option<u64>,
    pub ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio_display: Option<String>,
    pub bonus: Option<f64>,
    pub seeding_count: Option<u64>,
    pub sampled_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentSummary {
    pub site_id: String,
    pub torrent_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_human: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seeders: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leechers: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_factor: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upload_factor: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub promotion: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResultPage {
    pub items: Vec<TorrentSummary>,
    pub has_more: Option<bool>,
    pub account_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentFileEntry {
    pub index: usize,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_human: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentMetainfo {
    pub name: String,
    pub info_hash: String,
    pub content_sha256: String,
    pub private: bool,
    pub piece_length: u64,
    pub file_count: usize,
    pub total_size_bytes: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracker_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<TorrentFileEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PtSortRule {
    pub field: String,
    #[serde(default = "default_desc")]
    pub direction: String,
}

fn default_desc() -> String {
    "desc".into()
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

fn sel(expr: &str) -> Result<Selector> {
    Selector::parse(expr).map_err(|_| anyhow!("无效的 CSS 选择器: {expr}"))
}

fn local_url(href: &str, origin_url: &Url) -> Option<Url> {
    let url = origin_url.join(href.trim()).ok()?;
    if url.origin() == origin_url.origin()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
    {
        Some(url)
    } else {
        None
    }
}

fn element_text(el: ElementRef<'_>) -> String {
    el.text().collect::<Vec<_>>().join(" ")
}

fn parse_integer(raw: &str) -> Option<u64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\d+").unwrap());
    let cleaned = raw.replace(',', "");
    re.find(&cleaned)?.as_str().parse::<u64>().ok()
}

fn parse_float(raw: &str) -> Option<f64> {
    let cleaned = raw.replace(',', "").trim().to_string();
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^\d+(?:\.\d+)?$").unwrap());
    if !re.is_match(&cleaned) {
        return None;
    }
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Extract a leading finite float from a cell that may carry trailing UI badges
/// like `"12,345.6 [使用]"` or `"12,345.6 （每小时 +3.5）"`.
fn parse_leading_float(raw: &str) -> Option<f64> {
    let cleaned = raw.replace(',', "");
    let trimmed = cleaned.trim();
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^(\d+(?:\.\d+)?)(?:\s|$|[^\w.%])").unwrap());
    let caps = re.captures(trimmed)?;
    caps.get(1)?.as_str().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn is_infinite_ratio_text(raw: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:\s*[:：]?\s*)(?:inf\.?|infinity|∞|无限|無限)(?:\s|$|[()\[\]])")
            .unwrap()
    });
    re.is_match(raw.trim())
}

/// Parse a standalone non-negative count from an inline status fragment, rejecting
/// byte quantities like `"6.00 GiB"` or decimals so upload stats after `↑` are never
/// misread as seeding counts.
fn parse_count_without_unit(raw: &str) -> Option<u64> {
    let cleaned = raw.replace(',', "");
    let trimmed = cleaned.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, ':' | '：' | '[' | ']' | '(' | ')' | '↑' | '+')
    });
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"^(\d+)(?:\s*([A-Za-z.]+))?").unwrap()
    });
    let caps = re.captures(trimmed)?;
    let digits = caps.get(1)?.as_str();
    let after = &trimmed[digits.len()..];
    // Reject decimal numbers (e.g. "6.00 GiB")
    if after.starts_with('.') {
        return None;
    }
    if let Some(word) = caps.get(2).map(|m| m.as_str().to_ascii_lowercase()) {
        // Reject byte/rate units immediately following the number
        if matches!(
            word.as_str(),
            "b" | "kb"
                | "mb"
                | "gb"
                | "tb"
                | "pb"
                | "eb"
                | "kib"
                | "mib"
                | "gib"
                | "tib"
                | "pib"
                | "eib"
                | "kb/s"
                | "mb/s"
                | "gb/s"
        ) {
            return None;
        }
    }
    digits.parse::<u64>().ok()
}

fn is_leech_indicator(el: ElementRef<'_>) -> bool {
    let cls = el.value().attr("class").unwrap_or("").to_ascii_lowercase();
    let alt = el.value().attr("alt").unwrap_or("").to_ascii_lowercase();
    let title = el.value().attr("title").unwrap_or("").to_ascii_lowercase();
    let src = el.value().attr("src").unwrap_or("").to_ascii_lowercase();
    let href = el.value().attr("href").unwrap_or("").to_ascii_lowercase();
    let text = element_text(el).to_ascii_lowercase();
    cls.contains("arrowdown")
        || cls.contains("arrow-down")
        || cls.contains("leech")
        || src.contains("arrowdown")
        || alt.contains("leech")
        || alt.contains("download")
        || title.contains("leech")
        || title.contains("下载")
        || title.contains("下載")
        || href.contains("leech")
        || text.contains('↓')
}

fn extract_bonus_from_scope(root: ElementRef<'_>, origin_url: &Url) -> Option<f64> {
    if let Ok(a_sel) = Selector::parse("a[href]") {
        for a in root.select(&a_sel) {
            let Some(href) = a.value().attr("href") else {
                continue;
            };
            let Some(url) = local_url(href, origin_url) else {
                continue;
            };
            let path_lower = url.path().to_ascii_lowercase();
            let is_bonus_link = matches!(
                path_lower.as_str(),
                "/mybonus.php" | "/bonus.php" | "/seedbonus.php" | "/mybonus" | "/bonus"
            ) || path_lower.ends_with("/mybonus.php")
                || path_lower.ends_with("/bonus.php");
            if !is_bonus_link {
                continue;
            }
            // 1. Number directly inside `<a href="mybonus.php">967,800.2</a>`
            let link_txt = element_text(a);
            if let Some(v) = parse_leading_float(&link_txt) {
                return Some(v);
            }
            // 2. NexusPHP pattern: `魔力值 [<a href="mybonus.php">使用</a>]: 12,345.6`
            //    or `<a href="mybonus.php">魔力值</a>: 12,345.6`
            let mut after_buf = String::new();
            let mut sib = a.next_sibling();
            for _ in 0..4 {
                let Some(node) = sib else { break };
                if let Some(txt) = node.value().as_text() {
                    after_buf.push_str(txt);
                } else if let Some(el) = ElementRef::wrap(node) {
                    if matches!(el.value().name(), "br" | "tr" | "div" | "table") {
                        break;
                    }
                    after_buf.push(' ');
                    after_buf.push_str(&element_text(el));
                }
                let trimmed_after = after_buf.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, ']' | ')' | '】' | '）' | ':' | '：')
                });
                if let Some(v) = parse_leading_float(trimmed_after) {
                    return Some(v);
                }
                sib = node.next_sibling();
            }
            // 3. Reversed pattern: `12,345.6 [<a href="mybonus.php">使用</a>]`
            let mut before_buf = String::new();
            let mut prev = a.prev_sibling();
            for _ in 0..3 {
                let Some(node) = prev else { break };
                if let Some(txt) = node.value().as_text() {
                    before_buf = format!("{}{}", &**txt, before_buf);
                } else if let Some(el) = ElementRef::wrap(node) {
                    if matches!(el.value().name(), "br" | "tr" | "div" | "table") {
                        break;
                    }
                    before_buf = format!("{} {}", element_text(el), before_buf);
                }
                let cleaned_before = before_buf
                    .trim_end_matches(|c: char| {
                        c.is_whitespace() || matches!(c, '[' | '(' | '【' | '（' | ':' | '：')
                    })
                    .replace(',', "");
                static TRAIL_NUM_RE: OnceLock<Regex> = OnceLock::new();
                let re = TRAIL_NUM_RE.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)$").unwrap());
                if let Some(caps) = re.captures(&cleaned_before)
                    && let Ok(v) = caps[1].parse::<f64>()
                    && v.is_finite()
                {
                    return Some(v);
                }
                prev = node.prev_sibling();
            }
        }
    }

    static BONUS_INLINE_RE: OnceLock<Regex> = OnceLock::new();
    let re = BONUS_INLINE_RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:魔力值?|魔法值?|做种积分|做種積分|保种积分|保種積分|Seed\s*Bonus|Karma(?:\s+Points)?|Bonus(?:\s+Points)?)\s*(?:[\[\(【（][^\]\)】）]{0,24}[\]\)】）])?\s*[:：]?\s*([\d,]+(?:\.\d+)?)",
        )
        .unwrap()
    });
    let text = element_text(root);
    if let Some(caps) = re.captures(&text)
        && let Some(v) = parse_float(&caps[1])
    {
        return Some(v);
    }
    None
}

fn extract_seeding_from_scope(root: ElementRef<'_>, origin_url: &Url) -> Option<u64> {
    // 1. DOM icon / link indicators commonly used in NexusPHP `#info_block` and TBDev status bars:
    //    `当前活动：<img class="arrowup" alt="Torrents seeding" title="当前做种" /> 12 <img class="arrowdown" /> 0`
    let indicator_sel = Selector::parse(
        "img.arrowup, img[src*=\"arrowup\" i], img[alt*=\"seeding\" i], img[title*=\"做种\"], img[title*=\"做種\"], img[title*=\"seeding\" i], \
         i.fa-arrow-up, i[title*=\"做种\"], i[title*=\"做種\"], i[title*=\"seeding\" i], \
         span[title*=\"做种\"], span[title*=\"做種\"], span[title*=\"seeding\" i], \
         a[title*=\"做种\"], a[title*=\"做種\"], a[title*=\"seeding\" i], a[href*=\"seeding\" i]",
    )
    .ok()?;

    for el in root.select(&indicator_sel) {
        let alt = el.value().attr("alt").unwrap_or("").to_ascii_lowercase();
        let title = el.value().attr("title").unwrap_or("").to_ascii_lowercase();
        // Skip upload-volume icons (e.g. `title="Uploaded"` / `title="上传量"`)
        if alt.contains("upload")
            || title.contains("upload")
            || title.contains("上传")
            || title.contains("上傳")
        {
            continue;
        }
        // If this is a link to another user or unrelated page, verify it stays on origin
        if let Some(href) = el.value().attr("href")
            && !href.trim().starts_with('#')
            && !href.trim().to_ascii_lowercase().starts_with("javascript:")
            && local_url(href, origin_url).is_none()
        {
            continue;
        }
        // Check text inside the element itself (e.g. `<a href="...seeding">12</a>`)
        let self_txt = element_text(el);
        if let Some(n) = parse_count_without_unit(&self_txt) {
            return Some(n);
        }
        // Otherwise inspect immediate following sibling nodes before hitting a leech indicator
        let mut after_buf = String::new();
        let mut sib = el.next_sibling();
        for _ in 0..4 {
            let Some(node) = sib else { break };
            if let Some(txt) = node.value().as_text() {
                if txt.contains('↓') {
                    let before_down = txt.split('↓').next().unwrap_or("");
                    after_buf.push_str(before_down);
                    if let Some(n) = parse_count_without_unit(&after_buf) {
                        return Some(n);
                    }
                    break;
                }
                after_buf.push_str(txt);
            } else if let Some(next_el) = ElementRef::wrap(node) {
                if is_leech_indicator(next_el)
                    || matches!(next_el.value().name(), "br" | "tr" | "div" | "table")
                {
                    break;
                }
                after_buf.push(' ');
                after_buf.push_str(&element_text(next_el));
            }
            if !after_buf.trim().is_empty() {
                if let Some(n) = parse_count_without_unit(&after_buf) {
                    return Some(n);
                }
                // Encountered non-numeric text (e.g. "6.00 GiB" or label), stop scanning this icon
                break;
            }
            sib = node.next_sibling();
        }
    }

    // 2. Inline text fallbacks (guarded against byte units)
    let text = element_text(root);
    static SEED_LABEL_RE: OnceLock<Regex> = OnceLock::new();
    let seed_label_re = SEED_LABEL_RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:当前做种|當前做種|做种数|做種數|正在做种|Currently\s+Seeding|Seeding(?:\s+Torrents)?)\s*[:：]?\s*(\d+(?:\s*[A-Za-z.]+)?)",
        )
        .unwrap()
    });
    if let Some(caps) = seed_label_re.captures(&text)
        && let Some(n) = parse_count_without_unit(&caps[1])
    {
        return Some(n);
    }

    static ACTIVE_RE: OnceLock<Regex> = OnceLock::new();
    let active_re = ACTIVE_RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:当前活动|當前活動|Active(?:\s+Torrents)?)\s*[:：]?\s*(?:↑\s*)?(\d+(?:\s*[A-Za-z.]+)?)",
        )
        .unwrap()
    });
    if let Some(caps) = active_re.captures(&text)
        && let Some(n) = parse_count_without_unit(&caps[1])
    {
        return Some(n);
    }

    static ARROWS_RE: OnceLock<Regex> = OnceLock::new();
    let arrows_re = ARROWS_RE.get_or_init(|| Regex::new(r"↑\s*(\d+(?:\s*[A-Za-z.]+)?)\s*↓\s*\d+").unwrap());
    if let Some(caps) = arrows_re.captures(&text)
        && let Some(n) = parse_count_without_unit(&caps[1])
    {
        return Some(n);
    }

    None
}

pub fn parse_bytes(raw: &str) -> Option<u64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)^(\d+(?:\.\d+)?)\s*([KMGTPE]?i?B)?$").unwrap()
    });
    let cleaned = raw.replace(',', "");
    let trimmed = cleaned.trim();
    let caps = re.captures(trimmed)?;
    let num: f64 = caps.get(1)?.as_str().parse().ok()?;
    let unit = caps
        .get(2)
        .map(|m| m.as_str().to_ascii_uppercase())
        .unwrap_or_else(|| "B".into());
    let power: u32 = match unit.chars().next().unwrap_or('B') {
        'B' => 0,
        'K' => 1,
        'M' => 2,
        'G' => 3,
        'T' => 4,
        'P' => 5,
        'E' => 6,
        _ => return None,
    };
    let factor = 1024_f64.powi(power as i32);
    let bytes = (num * factor).round();
    if !bytes.is_finite() || bytes < 0.0 || bytes > u64::MAX as f64 {
        return None;
    }
    Some(bytes as u64)
}

fn parse_factor(text: &str) -> Option<f64> {
    static FREE_RE: OnceLock<Regex> = OnceLock::new();
    static PCT_RE: OnceLock<Regex> = OnceLock::new();
    let free_re = FREE_RE
        .get_or_init(|| Regex::new(r"(?i)\bfree(?:leech)?\b|免费|免費|(?:^|[^\d.])0\s*%").unwrap());
    if free_re.is_match(text) {
        return Some(0.0);
    }
    let pct_re = PCT_RE.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)\s*%").unwrap());
    if let Some(caps) = pct_re.captures(text)
        && let Ok(v) = caps[1].parse::<f64>()
        && (0.0..100.0).contains(&v)
    {
        return Some(v / 100.0);
    }
    None
}

/// Extracts download/upload promotion factors strictly from dedicated promotion badges or
/// promotion `<img>` icons — never from torrent titles, link `title` attributes, or full body text.
fn extract_promotion_from_scope(root: ElementRef<'_>) -> Result<(Option<f64>, Option<f64>)> {
    let twoup_free_sel = sel(".twoupfree, .twoup_free, .pro_free2up, img.pro_free2up")?;
    let free_sel = sel(".free, .pro_free, img.pro_free")?;
    let twoup_half_sel = sel(".pro_50pctdown2up, .twouphalfdown, img.pro_50pctdown2up")?;
    let half_sel = sel(".halfdown, .pro_50pctdown, img.pro_50pctdown")?;
    let thirty_sel = sel(".thirtypercent, .pro_30pctdown, img.pro_30pctdown")?;
    let twoup_only_sel = sel(".twoup, .pro_2up, img.pro_2up")?;
    let promo_badge_sel = sel(
        "[class*=\"promotion\"], font.free, font.twoupfree, font.halfdown, span.free, span.twoupfree, span.halfdown",
    )?;
    let img_sel = sel("img")?;

    static PROMO_ATTR_RE: OnceLock<Regex> = OnceLock::new();
    static TWOUP_RE: OnceLock<Regex> = OnceLock::new();
    let promo_attr_re = PROMO_ATTR_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:2x\s*free(?:leech)?|2x\s*50%|2x\s*30%|free\s*leech|freeleech|free|50%|30%|2x|免费|免費|双倍免费|雙倍免費|双倍上传|雙倍上傳|50%\s*下载|30%\s*下载)(?:\b|\s|下载|下載|上传|上傳|到期|剩余|剩餘|：|:|$)",
        )
        .unwrap()
    });
    let twoup_re = TWOUP_RE.get_or_init(|| Regex::new(r"(?i)\b2x\b|2x\s*free|双倍上传|雙倍上傳|双倍免费|雙倍免費|twoup").unwrap());

    let mut download_factor: Option<f64> = None;
    let mut upload_factor: Option<f64> = None;

    if root.select(&twoup_free_sel).next().is_some() {
        download_factor = Some(0.0);
        upload_factor = Some(2.0);
    } else if root.select(&twoup_half_sel).next().is_some() {
        download_factor = Some(0.5);
        upload_factor = Some(2.0);
    } else {
        if root.select(&free_sel).next().is_some() {
            download_factor = Some(0.0);
        } else if root.select(&thirty_sel).next().is_some() {
            download_factor = Some(0.3);
        } else if root.select(&half_sel).next().is_some() {
            download_factor = Some(0.5);
        }
        if root.select(&twoup_only_sel).next().is_some() {
            upload_factor = Some(2.0);
        }
    }

    // Inspect dedicated promotion badge elements
    for el in root.select(&promo_badge_sel) {
        let txt = element_text(el);
        if download_factor.is_none() {
            download_factor = parse_factor(&txt);
        }
        if upload_factor.is_none() && twoup_re.is_match(&txt) {
            upload_factor = Some(2.0);
        }
    }

    // Inspect `<img>` icons only (never `<a title="...">` torrent title tooltips)
    for img in root.select(&img_sel) {
        let cls = img.value().attr("class").unwrap_or("").to_ascii_lowercase();
        let alt = img.value().attr("alt").unwrap_or("").trim();
        let title = img.value().attr("title").unwrap_or("").trim();
        let is_promo_class = cls.contains("pro_")
            || cls.contains("free")
            || cls.contains("twoup")
            || cls.contains("halfdown")
            || cls.contains("promotion");
        let is_promo_attr = promo_attr_re.is_match(alt) || promo_attr_re.is_match(title);
        if !is_promo_class && !is_promo_attr {
            continue;
        }
        let hint = format!("{cls} {alt} {title}");
        if download_factor.is_none() {
            download_factor = parse_factor(&hint);
        }
        if upload_factor.is_none() && twoup_re.is_match(&hint) {
            upload_factor = Some(2.0);
        }
    }

    Ok((download_factor, upload_factor))
}

fn promotion_label(download_factor: Option<f64>, upload_factor: Option<f64>) -> Option<String> {
    let dl = match download_factor {
        Some(f) if (f - 0.0).abs() < f64::EPSILON => Some("FREE".to_string()),
        Some(f) if f > 0.0 && f < 1.0 => Some(format!("{}%", (f * 100.0).round() as u64)),
        _ => None,
    };
    let up = match upload_factor {
        Some(u) if u > 1.0 => Some(format!("{}X", u.round() as u64)),
        _ => None,
    };
    match (up, dl) {
        (Some(u), Some(d)) => Some(format!("{u} {d}")),
        (Some(u), None) => Some(u),
        (None, Some(d)) => Some(d),
        (None, None) => None,
    }
}

fn parse_nexusphp_date(raw: &str, timezone: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    static DATE_RE: OnceLock<Regex> = OnceLock::new();
    let re = DATE_RE.get_or_init(|| {
        Regex::new(r"^(\d{4})[-/](\d{1,2})[-/](\d{1,2})[\sT]+(\d{1,2}):(\d{2})(?::(\d{2}))?")
            .unwrap()
    });
    if let Some(caps) = re.captures(trimmed) {
        let year: i32 = caps[1].parse().ok()?;
        let month: u32 = caps[2].parse().ok()?;
        let day: u32 = caps[3].parse().ok()?;
        let hour: u32 = caps[4].parse().ok()?;
        let min: u32 = caps[5].parse().ok()?;
        let sec: u32 = caps
            .get(6)
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(0);
        let naive = NaiveDateTime::new(
            chrono::NaiveDate::from_ymd_opt(year, month, day)?,
            chrono::NaiveTime::from_hms_opt(hour, min, sec)?,
        );
        let dt = if timezone == "Asia/Shanghai" {
            Utc.from_utc_datetime(&(naive - chrono::Duration::hours(8)))
        } else {
            Utc.from_utc_datetime(&naive)
        };
        return Some(dt.to_rfc3339());
    }
    chrono::DateTime::parse_from_rfc3339(trimmed)
        .ok()
        .map(|d| d.with_timezone(&Utc).to_rfc3339())
}

fn strip_script_style(html: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?is)<(?:script|style|noscript)\b[^>]*>.*?</(?:script|style|noscript)>")
            .unwrap()
    });
    re.replace_all(html, "").into_owned()
}

fn parse_checked_html(html: &str) -> Result<Html> {
    let cleaned = strip_script_style(html);
    let doc = Html::parse_document(&cleaned);

    let challenge_sel = sel(
        "#challenge-form, #cf-challenge-running, .cf-turnstile, .g-recaptcha, input[name=\"captcha\"]",
    )?;
    if doc.select(&challenge_sel).next().is_some() {
        bail!("站点要求完成安全验证/人机挑战");
    }
    let title_sel = sel("title")?;
    let title_text = doc
        .select(&title_sel)
        .next()
        .map(element_text)
        .unwrap_or_default();
    let title_lower = title_text.to_ascii_lowercase();
    if title_lower.contains("just a moment")
        || title_lower.contains("attention required")
        || title_lower.contains("checking your browser")
        || title_text.contains("验证您是真人")
    {
        bail!("站点要求完成安全验证/人机挑战");
    }

    let login_sel = sel("input[type=\"password\"], form[action*=\"takelogin.php\"]")?;
    if doc.select(&login_sel).next().is_some() {
        bail!("站点 Cookie 已失效，要求重新登录");
    }
    let body_sel = sel("body")?;
    let body_text = doc
        .select(&body_sel)
        .next()
        .map(element_text)
        .unwrap_or_default();
    if body_text.contains("登录已失效")
        || body_text.contains("会话已过期")
        || body_text.to_ascii_lowercase().contains("session expired")
    {
        bail!("站点会话已过期，请更新 Cookie");
    }

    Ok(doc)
}

pub fn parse_authenticated_page(
    html: &str,
    site: &PtSiteRecord,
    cookie: &str,
) -> Result<(Html, String, Option<String>)> {
    let origin_url = Url::parse(&normalize_origin(&site.origin)?)?;
    let doc = parse_checked_html(html)?;

    let link_expr = site
        .rules
        .account_link
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(if site.profile == "tbdev" {
            "#info_block a[href*=\"userdetails.php?id=\"], #userinfo a[href*=\"userdetails.php?id=\"], a[href*=\"userdetails.php?id=\"]"
        } else {
            "#info_block a[href*=\"userdetails.php?id=\"], #userinfo a[href*=\"userdetails.php?id=\"]"
        });
    let link_sel = sel(link_expr)?;
    let link_el = doc
        .select(&link_sel)
        .next()
        .ok_or_else(|| anyhow!("未找到当前登录账号链接，Cookie 可能已失效"))?;
    let href = link_el.value().attr("href").unwrap_or("");
    let account_url = local_url(href, &origin_url)
        .filter(|u| u.path() == "/userdetails.php")
        .ok_or_else(|| anyhow!("账号链接路径异常，无法确认登录身份"))?;
    let account_id = account_url
        .query_pairs()
        .find(|(k, _)| k == "id")
        .map(|(_, v)| v.into_owned())
        .filter(|id| !id.is_empty() && id.len() <= 20 && id.chars().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| anyhow!("无法提取有效的数字账号 ID"))?;

    let logout_expr = site
        .rules
        .logged_in
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("a[href*=\"logout.php\"], form[action*=\"logout.php\"], [data-post*=\"logout.php\"]");
    let logout_sel = sel(logout_expr)?;
    let has_logout = doc.select(&logout_sel).any(|el| {
        el.value()
            .attr("href")
            .or_else(|| el.value().attr("action"))
            .or_else(|| el.value().attr("data-post"))
            .and_then(|h| local_url(h, &origin_url))
            .is_some_and(|u| u.path() == "/logout.php")
    });
    if !has_logout {
        bail!("页面缺少可信的退出登录标记，Cookie 可能已失效");
    }

    if let Some(expected) = site
        .expected_account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && expected != account_id
    {
        bail!("当前 Cookie 对应账号 ID ({account_id}) 与预期 ({expected}) 不符");
    }

    let raw_username = if let Some(u_expr) = site
        .rules
        .username
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let u_sel = sel(u_expr)?;
        doc.select(&u_sel)
            .next()
            .map(element_text)
            .unwrap_or_default()
    } else {
        element_text(link_el)
    };
    let (clean_user, _) = safe_site_text(&raw_username, cookie, 128);
    let username = if clean_user.is_empty() {
        None
    } else {
        Some(clean_user)
    };

    Ok((doc, account_id, username))
}

fn find_label_value_cell<'a>(doc: &'a Html, label_re: &Regex) -> Option<ElementRef<'a>> {
    let cell_sel = Selector::parse("td.rowhead, th, dt, tr > td:first-child").ok()?;
    for el in doc.select(&cell_sel) {
        let txt = element_text(el).trim().to_string();
        if label_re.is_match(&txt) {
            let mut sib = el.next_sibling();
            while let Some(node) = sib {
                if let Some(next_el) = ElementRef::wrap(node) {
                    return Some(next_el);
                }
                sib = node.next_sibling();
            }
        }
    }
    None
}

pub fn parse_account_html(
    home_html: &str,
    detail_html: &str,
    site: &PtSiteRecord,
    cookie: &str,
) -> Result<AccountInfo> {
    let (_home_doc, account_id, username) = parse_authenticated_page(home_html, site, cookie)?;
    let origin_url = Url::parse(&normalize_origin(&site.origin)?)?;
    let doc = parse_checked_html(detail_html)?;

    let level_re = Regex::new(r"(?i)^(?:等级|用户等级|等級|Class|User Class)\s*[:：]?$").unwrap();
    let up_re = Regex::new(r"(?i)^(?:上传量|上傳量|上传|上傳|Uploaded)\s*[:：]?$").unwrap();
    let down_re = Regex::new(r"(?i)^(?:下载量|下載量|下载|下載|Downloaded)\s*[:：]?$").unwrap();
    let ratio_re = Regex::new(r"(?i)^(?:分享率|Ratio|Share Ratio)\s*[:：]?$").unwrap();
    let bonus_re = Regex::new(
        r"(?i)^(?:魔力值?|魔力|魔法值?|做种积分|做種積分|保种积分|保種積分|积分|積分|Seed\s*Bonus|Karma(?:\s+Points)?|Bonus(?:\s+Points)?|Magic|Points)\s*[:：]?$",
    )
    .unwrap();
    let seed_re = Regex::new(
        r"(?i)^(?:当前做种|當前做種|做种数|做種數|正在做种|当前活动|當前活動|Currently\s+Seeding|Seeding(?:\s+Torrents)?|Active\s+Torrents)\s*[:：]?$",
    )
    .unwrap();

    let extract_cell = |rule: Option<&str>, re: &Regex| -> Option<ElementRef<'_>> {
        if let Some(expr) = rule.filter(|s| !s.trim().is_empty())
            && let Ok(s) = Selector::parse(expr)
        {
            return doc.select(&s).next();
        }
        find_label_value_cell(&doc, re)
    };

    let cell_raw = |cell: ElementRef<'_>| -> String {
        let txt = element_text(cell).trim().to_string();
        if !txt.is_empty() {
            return txt;
        }
        if let Ok(img_sel) = Selector::parse("img[title]")
            && let Some(img) = cell.select(&img_sel).next()
            && let Some(t) = img.value().attr("title")
        {
            return t.trim().to_string();
        }
        String::new()
    };

    let mut level = extract_cell(site.rules.level.as_deref(), &level_re)
        .map(cell_raw)
        .map(|s| safe_site_text(&s, cookie, 80).0)
        .filter(|s| !s.is_empty());
    let mut uploaded_bytes =
        extract_cell(site.rules.uploaded.as_deref(), &up_re).and_then(|c| parse_bytes(&cell_raw(c)));
    let mut downloaded_bytes = extract_cell(site.rules.downloaded.as_deref(), &down_re)
        .and_then(|c| parse_bytes(&cell_raw(c)));
    let ratio_cell_raw = extract_cell(site.rules.ratio.as_deref(), &ratio_re).map(cell_raw);
    let mut ratio = ratio_cell_raw
        .as_deref()
        .and_then(|s| parse_float(s).or_else(|| parse_leading_float(s)));
    let mut ratio_display = if ratio.is_none()
        && ratio_cell_raw
            .as_deref()
            .is_some_and(is_infinite_ratio_text)
    {
        Some("∞".to_string())
    } else {
        None
    };
    let mut bonus = extract_cell(site.rules.bonus.as_deref(), &bonus_re).and_then(|c| {
        extract_bonus_from_scope(c, &origin_url)
            .or_else(|| parse_leading_float(&cell_raw(c)))
    });
    let mut seeding_count = extract_cell(None, &seed_re).and_then(|c| {
        if let Some(n) = extract_seeding_from_scope(c, &origin_url) {
            return Some(n);
        }
        // If the cell renders an inline seeding torrent table (common on TBDev / some NexusPHP),
        // count distinct torrent detail links inside that cell.
        if let Ok(link_sel) = Selector::parse("a[href*=\"details.php?id=\"]") {
            let mut ids = HashSet::new();
            for a in c.select(&link_sel) {
                if let Some(href) = a.value().attr("href")
                    && let Some(u) = local_url(href, &origin_url)
                    && let Some((_, id)) = u.query_pairs().find(|(k, _)| k == "id")
                    && !id.is_empty()
                {
                    ids.insert(id.into_owned());
                }
            }
            if !ids.is_empty() {
                return Some(ids.len() as u64);
            }
        }
        parse_count_without_unit(&cell_raw(c))
    });

    // Fallback across detail_html and home_html status bars / combined transfer cells
    // to fill ANY missing field individually (e.g. bonus or seeding_count shown in `#info_block`).
    let status_bar_sel =
        Selector::parse("#info_block, #userinfo, #statusbar, .statusbar, header, nav").unwrap();
    let combined_sel =
        Selector::parse("td.rowfollow, #info_block, #userinfo, #statusbar, .statusbar, nav, header, table, body")
            .unwrap();
    let up_inline =
        Regex::new(r"(?i)(?:上传量|上傳量|Uploaded)\s*[:：]?\s*([\d,.]+\s*[KMGTPE]?i?B)\b").unwrap();
    let down_inline =
        Regex::new(r"(?i)(?:下载量|下載量|Downloaded)\s*[:：]?\s*([\d,.]+\s*[KMGTPE]?i?B)\b")
            .unwrap();
    let ratio_inline =
        Regex::new(r"(?i)(?:分享率|Share Ratio|Ratio)\s*[:：]?\s*([\d,.]+)").unwrap();
    let ratio_inf_inline =
        Regex::new(r"(?i)(?:分享率|Share Ratio|Ratio)\s*[:：]?\s*(inf\.?|infinity|∞|无限|無限)")
            .unwrap();

    let scan_doc_fallbacks = |target_doc: &Html,
                              uploaded_bytes: &mut Option<u64>,
                              downloaded_bytes: &mut Option<u64>,
                              ratio: &mut Option<f64>,
                              ratio_display: &mut Option<String>,
                              bonus: &mut Option<f64>,
                              seeding_count: &mut Option<u64>| {
        // First scan focused status bars for bonus & seeding_count to avoid noisy page body matches
        for bar in target_doc.select(&status_bar_sel) {
            if bonus.is_none() {
                *bonus = extract_bonus_from_scope(bar, &origin_url);
            }
            if seeding_count.is_none() {
                *seeding_count = extract_seeding_from_scope(bar, &origin_url);
            }
        }
        for node in target_doc.select(&combined_sel) {
            let text = element_text(node);
            if uploaded_bytes.is_none()
                && let Some(caps) = up_inline.captures(&text)
            {
                *uploaded_bytes = parse_bytes(&caps[1]);
            }
            if downloaded_bytes.is_none()
                && let Some(caps) = down_inline.captures(&text)
            {
                *downloaded_bytes = parse_bytes(&caps[1]);
            }
            if ratio.is_none() {
                if let Some(caps) = ratio_inline.captures(&text) {
                    *ratio = parse_float(&caps[1]);
                } else if ratio_display.is_none() && ratio_inf_inline.is_match(&text) {
                    *ratio_display = Some("∞".to_string());
                }
            }
            if bonus.is_none() {
                *bonus = extract_bonus_from_scope(node, &origin_url);
            }
            if seeding_count.is_none() {
                *seeding_count = extract_seeding_from_scope(node, &origin_url);
            }
        }
    };

    scan_doc_fallbacks(
        &doc,
        &mut uploaded_bytes,
        &mut downloaded_bytes,
        &mut ratio,
        &mut ratio_display,
        &mut bonus,
        &mut seeding_count,
    );

    if uploaded_bytes.is_none()
        || downloaded_bytes.is_none()
        || (ratio.is_none() && ratio_display.is_none())
        || bonus.is_none()
        || seeding_count.is_none()
    {
        if let Ok(home_doc) = parse_checked_html(home_html) {
            scan_doc_fallbacks(
                &home_doc,
                &mut uploaded_bytes,
                &mut downloaded_bytes,
                &mut ratio,
                &mut ratio_display,
                &mut bonus,
                &mut seeding_count,
            );
        }
    }

    // If downloaded is 0 B while uploaded > 0 B and ratio was non-numeric (e.g. "Inf." / "---"),
    // expose semantic infinite ratio display instead of looking like a missing field.
    if ratio.is_none()
        && ratio_display.is_none()
        && downloaded_bytes == Some(0)
        && uploaded_bytes.is_some_and(|u| u > 0)
    {
        ratio_display = Some("∞".to_string());
    }

    if level.is_none()
        && uploaded_bytes.is_none()
        && downloaded_bytes.is_none()
        && ratio.is_none()
        && ratio_display.is_none()
        && bonus.is_none()
    {
        bail!("账号详情页面布局无法识别，请检查站点规则配置");
    }

    let _ = (&mut level, &mut bonus);

    Ok(AccountInfo {
        site_id: site.id.clone(),
        account_id,
        username,
        level,
        uploaded_bytes,
        downloaded_bytes,
        ratio,
        ratio_display,
        bonus,
        seeding_count,
        sampled_at: Utc::now().to_rfc3339(),
    })
}

fn direct_table_rows<'a>(table: ElementRef<'a>) -> Vec<ElementRef<'a>> {
    let mut rows = Vec::new();
    for child in table.children() {
        let Some(el) = ElementRef::wrap(child) else {
            continue;
        };
        let tag = el.value().name();
        if tag == "tr" {
            rows.push(el);
        } else if matches!(tag, "thead" | "tbody" | "tfoot") {
            for sub in el.children() {
                if let Some(tr) = ElementRef::wrap(sub)
                    && tr.value().name() == "tr"
                {
                    rows.push(tr);
                }
            }
        }
    }
    rows
}

fn direct_cells<'a>(row: ElementRef<'a>) -> Vec<ElementRef<'a>> {
    row.children()
        .filter_map(ElementRef::wrap)
        .filter(|el| matches!(el.value().name(), "td" | "th"))
        .collect()
}

pub fn parse_search_html(
    html: &str,
    site: &PtSiteRecord,
    profile: &SiteProfile,
    cookie: &str,
    page: usize,
) -> Result<SearchResultPage> {
    let (doc, account_id, _) = parse_authenticated_page(html, site, cookie)?;
    let origin_url = Url::parse(&normalize_origin(&site.origin)?)?;

    let table_expr = site
        .rules
        .search_table
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("table.torrents, table#torrent_table");
    let table_sel = sel(table_expr)?;
    let mut table = doc.select(&table_sel).last();
    if table.is_none() && site.profile == "tbdev" {
        let any_table_sel = sel("table")?;
        let detail_a_sel = sel("a[href*=\"details.php?id=\"]")?;
        table = doc
            .select(&any_table_sel)
            .filter(|t| t.select(&detail_a_sel).next().is_some())
            .last();
    }

    let body_sel = sel("body")?;
    let body_text = doc
        .select(&body_sel)
        .next()
        .map(element_text)
        .unwrap_or_default();
    let empty_re =
        Regex::new(r"(?i)没有种子|沒有種子|没有找到|沒有找到|无匹配|nothing found|no torrents|no results")
            .unwrap();
    let is_empty = empty_re.is_match(&body_text);

    let Some(table) = table else {
        if is_empty {
            return Ok(SearchResultPage {
                items: vec![],
                has_more: Some(false),
                account_id,
            });
        }
        bail!("站点搜索页面结构无法识别，未找到种子列表表格");
    };

    let outer_rows = direct_table_rows(table);
    let headers = outer_rows
        .first()
        .map(|r| direct_cells(*r))
        .unwrap_or_default();

    let attr_hint_sel = sel("img[alt], img[title], [title]")?;
    let find_col = |pattern: &str, sort_val: &str, icon_cls: &str| -> Option<usize> {
        let re = Regex::new(pattern).ok()?;
        let a_sel = Selector::parse(&format!("a[href*=\"sort={sort_val}\"], img.{icon_cls}")).ok()?;
        headers.iter().position(|cell| {
            let txt = element_text(*cell).trim().to_string();
            if re.is_match(&txt) || cell.select(&a_sel).next().is_some() {
                return true;
            }
            if let Some(t) = cell.value().attr("title")
                && re.is_match(t.trim())
            {
                return true;
            }
            cell.select(&attr_hint_sel).any(|el| {
                el.value()
                    .attr("alt")
                    .is_some_and(|v| re.is_match(v.trim()))
                    || el
                        .value()
                        .attr("title")
                        .is_some_and(|v| re.is_match(v.trim()))
            })
        })
    };

    let size_col = find_col(r"(?i)^(?:size|大小)$", "5", "size");
    let seed_col = find_col(r"(?i)^(?:seeders?|seeds?|s|ul|种子|種子|做种|做種)$", "7", "seeders");
    let leech_col = find_col(r"(?i)^(?:leechers?|leech|l|dl|下载|下載)$", "8", "leechers");
    let date_col = find_col(
        r"(?i)^(?:date|time|added|uploaded|发布|發佈|发布于|添加|时间|時間)$",
        "4",
        "time",
    );

    let data_rows = if outer_rows.len() > 1 {
        &outer_rows[1..]
    } else {
        &[]
    };
    let header_title_re = Regex::new(r"(?i)^(?:标题|標題|名称|名稱|name|title)$").unwrap();
    let header_only = data_rows.is_empty()
        && headers
            .iter()
            .any(|h| header_title_re.is_match(element_text(*h).trim()));

    let a_sel = sel("a[href]")?;
    let b_sel = sel("b")?;
    let tag_sel = sel("[class*=\"free\"], [class*=\"promotion\"], .tag, .label")?;
    let title_attr_sel = sel("[title]")?;
    let tid_re = Regex::new(r"^[A-Za-z0-9_-]{1,40}$").unwrap();

    let mut items = Vec::new();
    let mut seen = HashSet::new();

    for row in data_rows {
        if items.len() >= 200 {
            break;
        }
        let detail_link = row.select(&a_sel).find(|a| {
            a.value()
                .attr("href")
                .and_then(|h| local_url(h, &origin_url))
                .is_some_and(|u| u.path() == "/details.php")
        });
        let Some(detail) = detail_link else {
            continue;
        };
        let Some(id) = detail
            .value()
            .attr("href")
            .and_then(|h| local_url(h, &origin_url))
            .and_then(|u| {
                u.query_pairs()
                    .find(|(k, _)| k == "id")
                    .map(|(_, v)| v.into_owned())
            })
            .filter(|id| tid_re.is_match(id))
        else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }

        let raw_title = detail
            .select(&b_sel)
            .next()
            .map(element_text)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| detail.value().attr("title").map(str::to_string))
            .unwrap_or_else(|| element_text(detail));
        let (title, _) = safe_site_text(&raw_title, cookie, 512);

        // Extract subtitle after the last <br> in the title cell
        let title_cell = detail
            .ancestors()
            .filter_map(ElementRef::wrap)
            .find(|el| el.value().name() == "td")
            .unwrap_or(*row);
        let br_sel = sel("br")?;
        let sub_title = title_cell.select(&br_sel).last().and_then(|br| {
            let mut text_parts = Vec::new();
            let mut fallback_parts = Vec::new();
            let mut sib = br.next_sibling();
            while let Some(node) = sib {
                match node.value() {
                    Node::Text(t) => {
                        let s = t.text.trim();
                        if !s.is_empty() {
                            text_parts.push(s.to_string());
                            fallback_parts.push(s.to_string());
                        }
                    }
                    Node::Element(_) => {
                        if let Some(el) = ElementRef::wrap(node) {
                            let s = element_text(el).trim().to_string();
                            if !s.is_empty() {
                                fallback_parts.push(s);
                            }
                        }
                    }
                    _ => {}
                }
                sib = node.next_sibling();
            }
            let raw_sub = text_parts
                .last()
                .cloned()
                .unwrap_or_else(|| fallback_parts.join(" "));
            let trimmed = raw_sub.trim();
            if trimmed.is_empty() {
                None
            } else {
                let (clean, _) = safe_site_text(trimmed, cookie, 512);
                if clean.is_empty() { None } else { Some(clean) }
            }
        });

        let cells = direct_cells(*row);
        let size_bytes = size_col
            .and_then(|idx| cells.get(idx))
            .and_then(|c| parse_bytes(&element_text(*c)));
        let seeders = seed_col
            .and_then(|idx| cells.get(idx))
            .and_then(|c| parse_integer(&element_text(*c)));
        let leechers = leech_col
            .and_then(|idx| cells.get(idx))
            .and_then(|c| parse_integer(&element_text(*c)));
        let published_at = date_col.and_then(|idx| cells.get(idx)).and_then(|c| {
            let raw = c
                .select(&title_attr_sel)
                .next()
                .and_then(|el| el.value().attr("title"))
                .map(str::to_string)
                .unwrap_or_else(|| element_text(*c));
            parse_nexusphp_date(&raw, profile.timezone)
        });

        let mut tags = Vec::new();
        let mut tag_seen = HashSet::new();
        for t_el in row.select(&tag_sel) {
            let (clean_t, _) = safe_site_text(&element_text(t_el), cookie, 64);
            for tok in clean_t.split(|c: char| c.is_whitespace() || c == ',' || c == '|') {
                let tok = tok.trim();
                if !tok.is_empty() && tag_seen.insert(tok.to_string()) && tags.len() < 12 {
                    tags.push(tok.to_string());
                }
            }
        }

        let (download_factor, upload_factor) = extract_promotion_from_scope(*row)?;
        let promotion = promotion_label(download_factor, upload_factor);

        items.push(TorrentSummary {
            site_id: site.id.clone(),
            torrent_id: id,
            title,
            sub_title,
            size_bytes,
            size_human: size_bytes.map(format_bytes),
            seeders,
            leechers,
            published_at,
            tags,
            download_factor,
            upload_factor,
            promotion,
        });
    }

    if items.is_empty() && !is_empty && !header_only {
        bail!("搜索页面没有可核验的资源条目");
    }

    let next_nexus_page = page.max(1).to_string();
    let page_a_sel = sel("a[href*=\"page=\"]")?;
    let has_next = doc.select(&page_a_sel).any(|a| {
        a.value()
            .attr("href")
            .and_then(|h| local_url(h, &origin_url))
            .is_some_and(|u| {
                (u.path() == "/torrents.php" || u.path() == "/browse.php")
                    && u.query_pairs()
                        .any(|(k, v)| k == "page" && v == next_nexus_page)
            })
    });

    Ok(SearchResultPage {
        has_more: if has_next {
            Some(true)
        } else if items.is_empty() {
            Some(false)
        } else {
            None
        },
        items,
        account_id,
    })
}

pub fn sort_torrents(items: &mut [TorrentSummary], rules: &[PtSortRule]) {
    if rules.is_empty() {
        return;
    }
    items.sort_by(|a, b| {
        for rule in rules {
            let asc = rule.direction.eq_ignore_ascii_case("asc");
            let ord = match rule.field.as_str() {
                "promotion" => {
                    let va = a.download_factor.map(|f| if f == 0.0 { 0u8 } else { 1u8 });
                    let vb = b.download_factor.map(|f| if f == 0.0 { 0u8 } else { 1u8 });
                    compare_opt(va, vb, asc)
                }
                "seeders" => compare_opt(a.seeders, b.seeders, asc),
                "leechers" => compare_opt(a.leechers, b.leechers, asc),
                "size_bytes" | "sizeBytes" => compare_opt(a.size_bytes, b.size_bytes, asc),
                "published_at" | "publishedAt" => {
                    compare_opt(a.published_at.as_deref(), b.published_at.as_deref(), asc)
                }
                _ => std::cmp::Ordering::Equal,
            };
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        std::cmp::Ordering::Equal
    });
}

fn compare_opt<T: Ord>(a: Option<T>, b: Option<T>, asc: bool) -> std::cmp::Ordering {
    match (a, b) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater, // unknown values always last
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(va), Some(vb)) => {
            if asc {
                va.cmp(&vb)
            } else {
                vb.cmp(&va)
            }
        }
    }
}

pub fn parse_torrent_detail_html(
    html: &str,
    site: &PtSiteRecord,
    torrent_id: &str,
    cookie: &str,
) -> Result<TorrentSummary> {
    let doc = parse_checked_html(html)?;
    let title_sel = sel("h1, #top, .torrent-title")?;
    let raw_title = doc
        .select(&title_sel)
        .next()
        .map(element_text)
        .unwrap_or_default();
    let (title, _) = safe_site_text(&raw_title, cookie, 512);
    if title.is_empty() {
        bail!("目标资源不存在或不可访问（id={torrent_id}）");
    }

    let body_sel = sel("body")?;
    let text = doc
        .select(&body_sel)
        .next()
        .map(element_text)
        .unwrap_or_default();
    let size_re = Regex::new(r"(?i)(?:大小|size)\s*[:：]?\s*([\d,.]+\s*(?:[KMGT]?i?B))").unwrap();
    let seed_re = Regex::new(r"(?i)(?:做种|seeders?)\s*[:：]?\s*(\d[\d,]*)").unwrap();
    let leech_re = Regex::new(r"(?i)(?:下载|leechers?)\s*[:：]?\s*(\d[\d,]*)").unwrap();

    let size_bytes = size_re.captures(&text).and_then(|c| parse_bytes(&c[1]));
    let seeders = seed_re.captures(&text).and_then(|c| parse_integer(&c[1]));
    let leechers = leech_re.captures(&text).and_then(|c| parse_integer(&c[1]));

    let tag_sel = sel(".tag, [class*=\"promotion\"]")?;
    let mut tags = Vec::new();
    let mut tag_seen = HashSet::new();
    for t_el in doc.select(&tag_sel) {
        let (clean, _) = safe_site_text(&element_text(t_el), cookie, 64);
        for tok in clean.split(|c: char| c.is_whitespace() || c == ',' || c == '|') {
            let tok = tok.trim();
            if !tok.is_empty() && tag_seen.insert(tok.to_string()) && tags.len() < 12 {
                tags.push(tok.to_string());
            }
        }
    }

    let (download_factor, upload_factor) = match doc.select(&body_sel).next() {
        Some(body) => extract_promotion_from_scope(body)?,
        None => (None, None),
    };

    Ok(TorrentSummary {
        site_id: site.id.clone(),
        torrent_id: torrent_id.to_string(),
        title,
        sub_title: None,
        size_bytes,
        size_human: size_bytes.map(format_bytes),
        seeders,
        leechers,
        published_at: None,
        tags,
        download_factor,
        upload_factor,
        promotion: promotion_label(download_factor, upload_factor),
    })
}

pub fn parse_files_html(html: &str, cookie: &str) -> Result<Vec<TorrentFileEntry>> {
    let doc = parse_checked_html(html)?;
    let list_sel = sel("#filelist, .filelist, table.filelist")?;
    let table_sel = sel("table")?;
    let img_sel = sel("img")?;

    let name_hdr_re =
        Regex::new(r"(?i)^(?:文件名(?:称)?|檔案名(?:稱)?|文件路径|路[径徑]|File\s*name|File|Path)\s*[:：]?$")
            .unwrap();
    let size_hdr_re =
        Regex::new(r"(?i)^(?:大小|文件大小|檔案大小|Size|File\s*size)\s*[:：]?$").unwrap();

    let mut target_table = doc.select(&list_sel).next();
    let mut name_idx = 0usize;
    let mut size_idx = 1usize;
    let mut skip_header = false;

    for table in doc.select(&table_sel) {
        let rows = direct_table_rows(table);
        let Some(first_row) = rows.first() else {
            continue;
        };
        let headers: Vec<String> = direct_cells(*first_row)
            .into_iter()
            .map(|cell| {
                let txt = element_text(cell).trim().to_string();
                if !txt.is_empty() {
                    return txt;
                }
                let is_size_img = cell.select(&img_sel).any(|img| {
                    let alt = img.value().attr("alt").unwrap_or("");
                    let cls = img.value().attr("class").unwrap_or("");
                    alt.eq_ignore_ascii_case("size")
                        || alt == "大小"
                        || cls.split_whitespace().any(|c| c.eq_ignore_ascii_case("size"))
                });
                if is_size_img {
                    "Size".to_string()
                } else {
                    String::new()
                }
            })
            .collect();
        let found_name = headers.iter().position(|h| name_hdr_re.is_match(h));
        let found_size = headers.iter().position(|h| size_hdr_re.is_match(h));
        if let (Some(ni), Some(si)) = (found_name, found_size) {
            target_table = Some(table);
            name_idx = ni;
            size_idx = si;
            skip_header = true;
            break;
        }
    }

    let Some(table) = target_table else {
        bail!("站点未提供可识别的只读文件列表");
    };

    let rows = direct_table_rows(table);
    let data_rows = if skip_header && !rows.is_empty() {
        &rows[1..]
    } else {
        &rows[..]
    };

    let mut files = Vec::new();
    for row in data_rows {
        if files.len() >= 10_000 {
            bail!("文件列表超过 10,000 条安全上限");
        }
        let cells = direct_cells(*row);
        if cells.len() <= name_idx.max(size_idx) {
            continue;
        }
        let (path, truncated) = safe_site_text(&element_text(cells[name_idx]), cookie, 1024);
        if path.is_empty() || truncated {
            continue;
        }
        let size_bytes = parse_bytes(&element_text(cells[size_idx]));
        files.push(TorrentFileEntry {
            index: files.len(),
            path,
            size_bytes,
            size_human: size_bytes.map(format_bytes),
        });
    }

    if files.is_empty() {
        let txt = element_text(table);
        if !(txt.contains("0 files") || txt.contains("没有文件")) {
            bail!("文件列表页面格式无法识别");
        }
    }
    Ok(files)
}

// ---------------------------------------------------------------------------
// Bounded BitTorrent v1 bencode validator & metainfo extractor
// ---------------------------------------------------------------------------

enum BVal<'a> {
    Bytes(&'a [u8]),
    Int(i64),
    List(Vec<BVal<'a>>),
    Dict(HashMap<&'a [u8], BVal<'a>>),
}

pub fn parse_torrent_metainfo(bytes: &[u8]) -> Result<TorrentMetainfo> {
    if bytes.is_empty() || bytes.len() > MAX_TORRENT_BYTES {
        bail!("种子文件为空或超过 5MB 上限");
    }
    let mut offset = 0usize;
    let mut nodes = 0usize;
    let mut info_span: Option<(usize, usize)> = None;

    fn parse<'a>(
        data: &'a [u8],
        offset: &mut usize,
        nodes: &mut usize,
        depth: usize,
        info_span: &mut Option<(usize, usize)>,
    ) -> Result<BVal<'a>> {
        if depth > 32 || *nodes >= 100_000 || *offset >= data.len() {
            bail!("种子元数据超出解析深度或节点限制");
        }
        *nodes += 1;
        match data[*offset] {
            b'i' => {
                *offset += 1;
                let end = data[*offset..]
                    .iter()
                    .position(|&b| b == b'e')
                    .map(|p| *offset + p)
                    .ok_or_else(|| anyhow!("种子整数缺少结束符"))?;
                let s = std::str::from_utf8(&data[*offset..end])
                    .context("种子整数编码无效")?;
                let v = s.parse::<i64>().context("种子整数解析失败")?;
                *offset = end + 1;
                Ok(BVal::Int(v))
            }
            b'l' => {
                *offset += 1;
                let mut list = Vec::new();
                while *offset < data.len() && data[*offset] != b'e' {
                    list.push(parse(data, offset, nodes, depth + 1, info_span)?);
                }
                if *offset >= data.len() {
                    bail!("种子列表未闭合");
                }
                *offset += 1;
                Ok(BVal::List(list))
            }
            b'd' => {
                *offset += 1;
                let mut dict = HashMap::new();
                while *offset < data.len() && data[*offset] != b'e' {
                    let key = match parse(data, offset, nodes, depth + 1, info_span)? {
                        BVal::Bytes(b) => b,
                        _ => bail!("种子字典键必须为字节串"),
                    };
                    if dict.contains_key(key) {
                        bail!("种子字典存在重复键");
                    }
                    let val_start = *offset;
                    let val = parse(data, offset, nodes, depth + 1, info_span)?;
                    if depth == 0 && key == b"info" {
                        *info_span = Some((val_start, *offset));
                    }
                    dict.insert(key, val);
                }
                if *offset >= data.len() {
                    bail!("种子字典未闭合");
                }
                *offset += 1;
                Ok(BVal::Dict(dict))
            }
            b'0'..=b'9' => {
                let colon = data[*offset..]
                    .iter()
                    .position(|&b| b == b':')
                    .map(|p| *offset + p)
                    .ok_or_else(|| anyhow!("种子字节串缺少冒号"))?;
                let len_str = std::str::from_utf8(&data[*offset..colon])
                    .context("种子字节串长度无效")?;
                let len: usize = len_str.parse().context("种子字节串长度解析失败")?;
                *offset = colon + 1;
                let end = offset
                    .checked_add(len)
                    .filter(|&e| e <= data.len())
                    .ok_or_else(|| anyhow!("种子字节串越界"))?;
                let slice = &data[*offset..end];
                *offset = end;
                Ok(BVal::Bytes(slice))
            }
            _ => bail!("种子文件不是有效的 Bencode 格式"),
        }
    }

    let root = parse(bytes, &mut offset, &mut nodes, 0, &mut info_span)?;
    if offset != bytes.len() {
        bail!("种子文件尾部存在非法多余字节");
    }
    let (info_start, info_end) = info_span.ok_or_else(|| anyhow!("种子缺少 info 字典"))?;
    let BVal::Dict(root_dict) = root else {
        bail!("种子根节点必须为字典");
    };
    let Some(BVal::Dict(info)) = root_dict.get(b"info".as_slice()) else {
        bail!("种子 info 字段必须为字典");
    };

    let check_component = |b: &[u8]| -> Result<String> {
        if b.is_empty() || b.len() > 1024 {
            bail!("种子路径组件长度异常");
        }
        let s = std::str::from_utf8(b).context("种子路径组件非有效 UTF-8")?;
        if s == "." || s == ".." || s.chars().any(|c| c < ' ' || matches!(c, '/' | '\\' | ':')) {
            bail!("种子包含不安全的路径组件");
        }
        Ok(s.to_string())
    };

    let name = match info.get(b"name".as_slice()) {
        Some(BVal::Bytes(b)) => check_component(b)?,
        _ => bail!("种子缺少有效的 name 字段"),
    };

    let piece_length = match info.get(b"piece length".as_slice()) {
        Some(BVal::Int(v)) if *v > 0 => *v as u64,
        _ => bail!("种子缺少有效的 piece length"),
    };
    let pieces = match info.get(b"pieces".as_slice()) {
        Some(BVal::Bytes(b)) if b.len() % 20 == 0 => b,
        _ => bail!("种子 pieces 长度无效"),
    };

    let (file_count, total_size_bytes, files_preview) =
        if let Some(BVal::List(files)) = info.get(b"files".as_slice()) {
            if files.is_empty() || files.len() > 10_000 {
                bail!("多文件种子文件数量异常");
            }
            let mut total = 0u64;
            let mut preview = Vec::new();
            for f in files {
                let BVal::Dict(fd) = f else {
                    bail!("种子 files 条目无效");
                };
                if fd.contains_key(b"symlink path".as_slice()) {
                    bail!("拒绝包含符号链接的种子文件");
                }
                let Some(BVal::List(parts)) = fd.get(b"path".as_slice()) else {
                    bail!("种子文件缺少 path 字段");
                };
                if parts.is_empty() || parts.len() > 32 {
                    bail!("种子文件路径层级异常");
                }
                let mut rel_parts = Vec::with_capacity(parts.len());
                for p in parts {
                    let BVal::Bytes(pb) = p else {
                        bail!("种子路径组件类型无效");
                    };
                    rel_parts.push(check_component(pb)?);
                }
                let len_u64 = match fd.get(b"length".as_slice()) {
                    Some(BVal::Int(v)) if *v >= 0 => {
                        let u = *v as u64;
                        total = total
                            .checked_add(u)
                            .ok_or_else(|| anyhow!("种子总大小溢出"))?;
                        u
                    }
                    _ => bail!("种子文件缺少有效的 length"),
                };
                if preview.len() < 50 {
                    preview.push(TorrentFileEntry {
                        index: preview.len(),
                        path: rel_parts.join("/"),
                        size_bytes: Some(len_u64),
                        size_human: Some(format_bytes(len_u64)),
                    });
                }
            }
            (files.len(), total, preview)
        } else {
            match info.get(b"length".as_slice()) {
                Some(BVal::Int(v)) if *v >= 0 => {
                    let u = *v as u64;
                    let preview = vec![TorrentFileEntry {
                        index: 0,
                        path: name.clone(),
                        size_bytes: Some(u),
                        size_human: Some(format_bytes(u)),
                    }];
                    (1usize, u, preview)
                }
                _ => bail!("单文件种子缺少有效的 length"),
            }
        };

    let expected_pieces = if total_size_bytes == 0 {
        0
    } else {
        total_size_bytes.div_ceil(piece_length)
    };
    if (pieces.len() / 20) as u64 != expected_pieces {
        bail!("种子 pieces 数量与文件总大小不匹配");
    }

    let private = matches!(info.get(b"private".as_slice()), Some(BVal::Int(1)));

    // Extract tracker hostnames only (never expose announce path/passkey)
    let mut tracker_hosts = Vec::new();
    let mut host_seen = HashSet::new();
    let mut push_tracker = |raw_bytes: &[u8]| {
        if let Ok(s) = std::str::from_utf8(raw_bytes)
            && let Ok(u) = Url::parse(s.trim())
            && let Some(h) = u.host_str()
            && host_seen.insert(h.to_ascii_lowercase())
        {
            tracker_hosts.push(h.to_string());
        }
    };
    if let Some(BVal::Bytes(b)) = root_dict.get(b"announce".as_slice()) {
        push_tracker(b);
    }
    if let Some(BVal::List(tiers)) = root_dict.get(b"announce-list".as_slice()) {
        for tier in tiers {
            if let BVal::List(urls) = tier {
                for u in urls {
                    if let BVal::Bytes(b) = u {
                        push_tracker(b);
                    }
                }
            }
        }
    }

    let info_hash = hex::encode(Sha1::digest(&bytes[info_start..info_end]));
    let content_sha256 = hex::encode(Sha256::digest(bytes));

    Ok(TorrentMetainfo {
        name,
        info_hash,
        content_sha256,
        private,
        piece_length,
        file_count,
        total_size_bytes,
        tracker_hosts,
        files: files_preview,
    })
}

// ---------------------------------------------------------------------------
// UNIT3D JSON API helpers (DarkPeers, BLU, Aither, LST, etc.)
// ---------------------------------------------------------------------------

async fn fetch_unit3d_json(
    site: &PtSiteRecord,
    token: &str,
    path_and_query: &str,
) -> Result<serde_json::Value> {
    let bytes = fetch_site_bytes(site, token, path_and_query, MAX_PAGE_BYTES, 2, 25).await?;
    serde_json::from_slice(&bytes).context("解析 UNIT3D JSON 响应失败，请确认 API Token 有效")
}

fn unit3d_parse_freeleech(val: &serde_json::Value) -> Option<f64> {
    if let Some(b) = val.as_bool() {
        return Some(if b { 0.0 } else { 1.0 });
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim().trim_end_matches('%');
        if trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("free") {
            return Some(0.0);
        }
        if let Ok(pct) = trimmed.parse::<f64>() {
            let dl = ((100.0 - pct).max(0.0) / 100.0 * 100.0).round() / 100.0;
            return Some(dl);
        }
    } else if let Some(n) = val.as_f64() {
        let pct = if n <= 1.0 && n > 0.0 { n * 100.0 } else { n };
        let dl = ((100.0 - pct).max(0.0) / 100.0 * 100.0).round() / 100.0;
        return Some(dl);
    }
    None
}

fn unit3d_parse_torrent_item(
    site: &PtSiteRecord,
    token: &str,
    item: &serde_json::Value,
) -> Option<TorrentSummary> {
    let attrs = item.get("attributes").unwrap_or(item);
    let id = item
        .get("id")
        .or_else(|| attrs.get("id"))
        .and_then(|v| {
            v.as_i64()
                .map(|n| n.to_string())
                .or_else(|| v.as_str().map(str::to_string))
        })?;
    let raw_name = attrs
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let (title, _) = safe_site_text(raw_name, token, 512);
    if title.is_empty() {
        return None;
    }

    let size_bytes = attrs.get("size").and_then(|v| v.as_u64());
    let seeders = attrs.get("seeders").and_then(|v| v.as_u64());
    let leechers = attrs.get("leechers").and_then(|v| v.as_u64());
    let published_at = attrs
        .get("created_at")
        .and_then(|v| v.as_str())
        .and_then(|s| parse_nexusphp_date(s, "UTC"));

    let mut tags = Vec::new();
    for field in ["category", "type", "resolution", "media_info"] {
        if let Some(s) = attrs.get(field).and_then(|v| v.as_str()) {
            let (clean, _) = safe_site_text(s, token, 48);
            if !clean.is_empty() && field != "media_info" {
                tags.push(clean);
            }
        }
    }

    let download_factor = attrs
        .get("freeleech")
        .and_then(unit3d_parse_freeleech);
    let upload_factor = if attrs
        .get("double_upload")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        Some(2.0)
    } else {
        None
    };

    Some(TorrentSummary {
        site_id: site.id.clone(),
        torrent_id: id,
        title,
        sub_title: None,
        size_bytes,
        size_human: size_bytes.map(format_bytes),
        seeders,
        leechers,
        published_at,
        tags,
        download_factor,
        upload_factor,
        promotion: promotion_label(download_factor, upload_factor),
    })
}

async fn fetch_unit3d_account(site: &PtSiteRecord, token: &str) -> Result<AccountInfo> {
    if let Ok(json) = fetch_unit3d_json(site, token, "/api/user").await {
        let root = json.get("data").unwrap_or(&json);
        let username = root
            .get("username")
            .and_then(|v| v.as_str())
            .map(|s| safe_site_text(s, token, 128).0)
            .filter(|s| !s.is_empty());
        let level = root
            .get("group")
            .or_else(|| root.get("level"))
            .and_then(|v| v.as_str())
            .map(|s| safe_site_text(s, token, 80).0)
            .filter(|s| !s.is_empty());
        let uploaded_bytes = root.get("uploaded").and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(parse_bytes))
        });
        let downloaded_bytes = root.get("downloaded").and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(parse_bytes))
        });
        let ratio = root.get("ratio").and_then(|v| {
            v.as_f64()
                .filter(|f| f.is_finite())
                .or_else(|| v.as_str().and_then(parse_float))
        });
        let mut ratio_display = if ratio.is_none()
            && root
                .get("ratio")
                .and_then(|v| v.as_str())
                .is_some_and(is_infinite_ratio_text)
        {
            Some("∞".to_string())
        } else {
            None
        };
        if ratio.is_none()
            && ratio_display.is_none()
            && downloaded_bytes == Some(0)
            && uploaded_bytes.is_some_and(|u| u > 0)
        {
            ratio_display = Some("∞".to_string());
        }
        let bonus = root
            .get("seedbonus")
            .or_else(|| root.get("bonus"))
            .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(parse_float)));
        let seeding_count = root.get("seeding").and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(parse_count_without_unit))
        });
        let account_id = root
            .get("id")
            .and_then(|v| {
                v.as_i64()
                    .map(|n| n.to_string())
                    .or_else(|| v.as_str().map(str::to_string))
            })
            .unwrap_or_else(|| "api".into());

        return Ok(AccountInfo {
            site_id: site.id.clone(),
            account_id,
            username,
            level,
            uploaded_bytes,
            downloaded_bytes,
            ratio,
            ratio_display,
            bonus,
            seeding_count,
            sampled_at: Utc::now().to_rfc3339(),
        });
    }

    // Fallback: verify token via filter endpoint (some UNIT3D instances disable /api/user)
    let _ = fetch_unit3d_json(site, token, "/api/torrents/filter?perPage=1").await?;
    Ok(AccountInfo {
        site_id: site.id.clone(),
        account_id: "api".into(),
        username: Some("UNIT3D API".into()),
        level: None,
        uploaded_bytes: None,
        downloaded_bytes: None,
        ratio: None,
        ratio_display: None,
        bonus: None,
        seeding_count: None,
        sampled_at: Utc::now().to_rfc3339(),
    })
}

async fn search_unit3d_site(
    site: &PtSiteRecord,
    token: &str,
    query_kind: &str,
    query_value: &str,
    filters: &HashMap<String, String>,
    page: usize,
) -> Result<SearchResultPage> {
    let path = {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        if query_kind == "imdb" {
            let digits = query_value.trim().trim_start_matches("tt").trim_start_matches("TT");
            serializer.append_pair("imdbId", digits);
        } else if query_kind == "tmdb" {
            serializer.append_pair("tmdbId", query_value.trim());
        } else {
            serializer.append_pair("name", query_value);
        }
        serializer.append_pair("page", &page.max(1).to_string());
        serializer.append_pair("perPage", "25");
        for (k, v) in filters {
            let array_key = match k.as_str() {
                "free" => "free[]",
                "categories" | "cat" => "categories[]",
                "types" | "medium" => "types[]",
                "resolutions" | "standard" => "resolutions[]",
                other => other,
            };
            serializer.append_pair(array_key, v);
        }
        format!("/api/torrents/filter?{}", serializer.finish())
    };

    let json = fetch_unit3d_json(site, token, &path).await?;
    let items: Vec<TorrentSummary> = json
        .get("data")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| unit3d_parse_torrent_item(site, token, item))
                .collect()
        })
        .unwrap_or_default();

    let has_more = if json
        .get("links")
        .and_then(|l| l.get("next"))
        .is_some_and(|n| n.is_string())
    {
        Some(true)
    } else if let (Some(cur), Some(last)) = (
        json.get("meta").and_then(|m| m.get("current_page")).and_then(|v| v.as_u64()),
        json.get("meta").and_then(|m| m.get("last_page")).and_then(|v| v.as_u64()),
    ) {
        Some(cur < last)
    } else {
        Some(false)
    };

    Ok(SearchResultPage {
        items,
        has_more,
        account_id: "api".into(),
    })
}

// ---------------------------------------------------------------------------
// Clash VPN subscription parser, vault secret store & concurrent latency test
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ParsedClashSubscription {
    pub source_host: String,
    pub total_in_feed: usize,
    pub skipped_unsupported: usize,
    pub nodes: Vec<PtProxyNodeRecord>,
    pub node_secrets: HashMap<String, String>,
}

pub fn validate_subscription_url(raw: &str) -> Result<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Clash 订阅链接不能为空");
    }
    crate::orchestrator::safety_floor::validate_outbound_url(trimmed)?;
    let parsed = Url::parse(trimmed).with_context(|| "无效的 Clash 订阅链接格式")?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("订阅链接缺少主机名"))?
        .to_string();
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]");
    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback => {}
        _ => bail!("Clash 订阅链接必须使用 https://（仅本机回环地址允许 http://）"),
    }
    Ok((trimmed.to_string(), host))
}

pub fn load_proxy_node_secrets(vault: &dyn SandboxVault) -> HashMap<String, String> {
    vault
        .get_secret(PT_PROXY_NODE_SECRETS_ALIAS)
        .ok()
        .flatten()
        .and_then(|z| serde_json::from_str::<HashMap<String, String>>(&z).ok())
        .unwrap_or_default()
}

pub fn save_proxy_node_secrets(
    vault: &dyn SandboxVault,
    secrets: &HashMap<String, String>,
) -> Result<()> {
    let json = serde_json::to_string(secrets)?;
    vault
        .set_secret(PT_PROXY_NODE_SECRETS_ALIAS, &json)
        .context("加密保存代理节点凭据失败")
}

/// Returns a clone of `site` whose `proxy_url` is resolved from `proxy_node_id` (if selected).
pub fn with_resolved_proxy(site: &PtSiteRecord, vault: &dyn SandboxVault) -> PtSiteRecord {
    let mut resolved = site.clone();
    if let Some(node_id) = site
        .proxy_node_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let secrets = load_proxy_node_secrets(vault);
        if let Some(url) = secrets.get(node_id) {
            resolved.proxy_url = Some(url.clone());
        }
    }
    resolved
}

fn yaml_str(val: Option<&serde_yaml_ng::Value>) -> Option<String> {
    match val? {
        serde_yaml_ng::Value::String(s) => {
            let t = s.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        }
        serde_yaml_ng::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn yaml_bool(val: Option<&serde_yaml_ng::Value>) -> bool {
    match val {
        Some(serde_yaml_ng::Value::Bool(b)) => *b,
        Some(serde_yaml_ng::Value::String(s)) => s.trim().eq_ignore_ascii_case("true"),
        _ => false,
    }
}

pub fn parse_clash_subscription_yaml(
    raw_bytes: &[u8],
    source_host: &str,
) -> Result<ParsedClashSubscription> {
    let raw_text = String::from_utf8_lossy(raw_bytes);
    let parsed_doc = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&raw_text).or_else(|_| {
        // Fallback: some subscriptions wrap Clash YAML in Base64
        let compact: String = raw_text.chars().filter(|c| !c.is_whitespace()).collect();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(compact.as_bytes())
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(compact.as_bytes()))
            .context("订阅内容既不是有效 Clash YAML 也不是有效 Base64")?;
        let text = String::from_utf8_lossy(&decoded);
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&text)
            .context("解析 Clash 订阅 YAML 失败")
    })?;

    let proxies = parsed_doc
        .get("proxies")
        .and_then(|v| v.as_sequence())
        .ok_or_else(|| anyhow!("订阅中未找到 proxies 节点列表（请确认该订阅支持 Clash YAML 格式）"))?;

    let total_in_feed = proxies.len();
    let mut skipped_unsupported = 0usize;
    let mut nodes = Vec::new();
    let mut node_secrets = HashMap::new();
    let mut seen_ids = HashSet::new();

    for entry in proxies {
        let Some(map) = entry.as_mapping() else {
            skipped_unsupported += 1;
            continue;
        };
        let get_k = |k: &str| map.get(serde_yaml_ng::Value::String(k.to_string()));
        let ptype = yaml_str(get_k("type"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let tls = yaml_bool(get_k("tls"));
        let skip_cert = yaml_bool(get_k("skip-cert-verify"));
        let has_dialer = yaml_str(get_k("dialer-proxy")).is_some();

        // Only keep protocols that reqwest can dial directly without a local Clash daemon
        let scheme = match (ptype.as_str(), tls, skip_cert, has_dialer) {
            ("http", true, false, false) => "https",
            ("http", false, _, false) => "http",
            ("socks5", false, _, false) => "socks5h",
            _ => {
                skipped_unsupported += 1;
                continue;
            }
        };

        let Some(server) = yaml_str(get_k("server")) else {
            skipped_unsupported += 1;
            continue;
        };
        let Some(port) = get_k("port")
            .and_then(|v| v.as_u64())
            .and_then(|p| u16::try_from(p).ok())
            .filter(|&p| p > 0)
        else {
            skipped_unsupported += 1;
            continue;
        };

        let name = yaml_str(get_k("name")).unwrap_or_else(|| format!("{server}:{port}"));
        let username = yaml_str(get_k("username")).unwrap_or_default();
        let password = yaml_str(get_k("password")).unwrap_or_default();
        let has_auth = !username.is_empty() || !password.is_empty();

        let auth_part = if has_auth {
            let pct_encode = |s: &str| -> String {
                let mut out = String::with_capacity(s.len());
                for &b in s.as_bytes() {
                    if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                        out.push(b as char);
                    } else {
                        out.push_str(&format!("%{:02X}", b));
                    }
                }
                out
            };
            format!("{}:{}@", pct_encode(&username), pct_encode(&password))
        } else {
            String::new()
        };
        let host_part = if server.contains(':') && !server.starts_with('[') {
            format!("[{server}]")
        } else {
            server.clone()
        };
        let full_url = format!("{scheme}://{auth_part}{host_part}:{port}");
        if crate::updater::validate_proxy_url(&full_url).is_err() {
            skipped_unsupported += 1;
            continue;
        }

        let digest = hex::encode(Sha256::digest(
            format!("{name}|{scheme}|{server}|{port}").as_bytes(),
        ));
        let id = format!("node-{}", &digest[..12]);
        if !seen_ids.insert(id.clone()) {
            continue;
        }

        node_secrets.insert(id.clone(), full_url);
        nodes.push(PtProxyNodeRecord {
            id,
            name,
            scheme: scheme.to_string(),
            server,
            port,
            has_auth,
            latency_ms: None,
            last_error: None,
            last_tested_at: None,
        });
    }

    Ok(ParsedClashSubscription {
        source_host: source_host.to_string(),
        total_in_feed,
        skipped_unsupported,
        nodes,
        node_secrets,
    })
}

pub async fn fetch_clash_subscription(sub_url: &str) -> Result<ParsedClashSubscription> {
    let (clean_url, host) = validate_subscription_url(sub_url)?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("build subscription HTTP client")?;

    let resp = client
        .get(&clean_url)
        .header(USER_AGENT, HeaderValue::from_static("clash-verge/v2.2.3"))
        .header(ACCEPT, HeaderValue::from_static("*/*"))
        .send()
        .await
        .map_err(|e| anyhow!("拉取 Clash 订阅失败: {}", format_error_chain(&e)))?;

    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        bail!("拉取 Clash 订阅失败（HTTP {status}）");
    }
    if let Some(len) = resp.content_length()
        && len as usize > MAX_PAGE_BYTES
    {
        bail!("订阅响应体积超过 4MB 上限");
    }

    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| anyhow!("读取订阅响应流失败: {}", format_error_chain(&e)))?;
        if buf.len() + chunk.len() > MAX_PAGE_BYTES {
            bail!("订阅响应体积超过 4MB 上限");
        }
        buf.extend_from_slice(&chunk);
    }

    parse_clash_subscription_yaml(&buf, &host)
}

async fn probe_single_proxy_node(
    proxy_url: &str,
    test_url: &str,
) -> std::result::Result<u64, String> {
    let proxy = reqwest::Proxy::all(proxy_url).map_err(|e| format!("代理配置无效: {e}"))?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(6))
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none())
        .proxy(proxy)
        .build()
        .map_err(|e| format!("构建测速客户端失败: {e}"))?;

    let start = Instant::now();
    let resp = client
        .get(test_url)
        .header(USER_AGENT, HeaderValue::from_static(DEFAULT_USER_AGENT))
        .send()
        .await
        .map_err(|e| format_error_chain(&e))?;
    let elapsed_ms = start.elapsed().as_millis() as u64;
    let status = resp.status().as_u16();
    if (200..400).contains(&status) {
        Ok(elapsed_ms.max(1))
    } else {
        Err(format!("HTTP {status}"))
    }
}

/// Concurrently measures latency (max 8 in-flight, capped at 100 nodes) and sorts fastest-first.
pub async fn test_proxy_nodes_latency(
    nodes: &mut Vec<PtProxyNodeRecord>,
    secrets: &HashMap<String, String>,
    test_url: Option<&str>,
) {
    let candidate = test_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_PROXY_TEST_URL);
    let target = if crate::orchestrator::safety_floor::validate_outbound_url(candidate).is_ok() {
        candidate.to_string()
    } else {
        DEFAULT_PROXY_TEST_URL.to_string()
    };

    const MAX_TESTED_NODES: usize = 100;
    let jobs: Vec<(usize, Option<String>)> = nodes
        .iter()
        .enumerate()
        .take(MAX_TESTED_NODES)
        .map(|(idx, n)| (idx, secrets.get(&n.id).cloned()))
        .collect();

    let results: Vec<(usize, std::result::Result<u64, String>)> = futures_util::stream::iter(jobs)
        .map(|(idx, proxy_opt)| {
            let t = target.clone();
            async move {
                let res = match proxy_opt {
                    Some(url) => probe_single_proxy_node(&url, &t).await,
                    None => Err("缺少代理节点凭据，请重新同步订阅".into()),
                };
                (idx, res)
            }
        })
        .buffer_unordered(8)
        .collect()
        .await;

    let now = Utc::now();
    for (idx, res) in results {
        if let Some(node) = nodes.get_mut(idx) {
            node.last_tested_at = Some(now);
            match res {
                Ok(ms) => {
                    node.latency_ms = Some(ms);
                    node.last_error = None;
                }
                Err(err) => {
                    node.latency_ms = None;
                    let short: String = err.chars().take(160).collect();
                    node.last_error = Some(short);
                }
            }
        }
    }

    // Sort: reachable nodes fastest-first, unreachable/untested at the end
    nodes.sort_by(|a, b| match (a.latency_ms, b.latency_ms) {
        (Some(la), Some(lb)) => la.cmp(&lb).then_with(|| a.name.cmp(&b.name)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.name.cmp(&b.name),
    });
}

// ---------------------------------------------------------------------------
// High-level async operations against configured PT sites
// ---------------------------------------------------------------------------

pub async fn fetch_account(site: &PtSiteRecord, cookie: &str) -> Result<AccountInfo> {
    if profile_uses_api_token(&site.profile) {
        return fetch_unit3d_account(site, cookie).await;
    }
    let profile = get_site_profile(&site.profile)
        .ok_or_else(|| anyhow!("不支持的 PT 站点 Profile: {}", site.profile))?;
    let home_html = fetch_site_html(site, cookie, profile.routes.account).await?;
    let account_id = {
        let (_doc, account_id, _) = parse_authenticated_page(&home_html, site, cookie)?;
        account_id
    };
    let detail_path = format!("/userdetails.php?id={account_id}");
    let detail_html = fetch_site_html(site, cookie, &detail_path).await?;
    parse_account_html(&home_html, &detail_html, site, cookie)
}

pub async fn search_site(
    site: &PtSiteRecord,
    cookie: &str,
    query_kind: &str,
    query_value: &str,
    filters: &HashMap<String, String>,
    page: usize,
) -> Result<SearchResultPage> {
    if profile_uses_api_token(&site.profile) {
        return search_unit3d_site(site, cookie, query_kind, query_value, filters, page).await;
    }
    let profile = get_site_profile(&site.profile)
        .ok_or_else(|| anyhow!("不支持的 PT 站点 Profile: {}", site.profile))?;
    if !profile.search_modes.contains(&query_kind) {
        bail!("站点 {} 不支持 {query_kind} 搜索模式", site.id);
    }

    let path = {
        let nexus_page = page.saturating_sub(1);
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer.append_pair("search", query_value);
        if site.profile == "tbdev" {
            serializer.append_pair("incldead", "1");
            serializer.append_pair("page", &nexus_page.to_string());
        } else {
            serializer.append_pair(
                "search_area",
                if query_kind == "imdb" { "4" } else { "0" },
            );
            serializer.append_pair("search_mode", "0");
            serializer.append_pair("page", &nexus_page.to_string());
        }

        for (k, v) in filters {
            if let Some(opts) = profile.categories.get(k.as_str()) {
                if !opts.iter().any(|o| o.value == v) {
                    bail!("站点 {} 不支持筛选项 {k}={v}", site.id);
                }
            }
            serializer.append_pair(k, v);
        }

        format!("{}?{}", profile.routes.search, serializer.finish())
    };
    let html = fetch_site_html(site, cookie, &path).await?;
    parse_search_html(&html, site, &profile, cookie, page.max(1))
}

pub async fn fetch_torrent_detail(
    site: &PtSiteRecord,
    cookie: &str,
    torrent_id: &str,
) -> Result<TorrentSummary> {
    if profile_uses_api_token(&site.profile) {
        let path = format!("/api/torrents/{torrent_id}");
        let json = fetch_unit3d_json(site, cookie, &path).await?;
        let data = json.get("data").unwrap_or(&json);
        return unit3d_parse_torrent_item(site, cookie, data)
            .ok_or_else(|| anyhow!("UNIT3D 种子详情不存在或格式异常（id={torrent_id}）"));
    }
    let profile = get_site_profile(&site.profile)
        .ok_or_else(|| anyhow!("不支持的 PT 站点 Profile: {}", site.profile))?;
    let path = format!("{}?id={}", profile.routes.detail, torrent_id);
    let html = fetch_site_html(site, cookie, &path).await?;
    parse_torrent_detail_html(&html, site, torrent_id, cookie)
}

pub async fn fetch_torrent_files(
    site: &PtSiteRecord,
    cookie: &str,
    torrent_id: &str,
) -> Result<Vec<TorrentFileEntry>> {
    if profile_uses_api_token(&site.profile) {
        let path = format!("/api/torrents/{torrent_id}");
        let json = fetch_unit3d_json(site, cookie, &path).await?;
        let attrs = json
            .get("data")
            .and_then(|d| d.get("attributes"))
            .or_else(|| json.get("attributes"))
            .unwrap_or(&json);
        let Some(arr) = attrs.get("files").and_then(|v| v.as_array()) else {
            bail!("该 UNIT3D 站点 API 未返回文件列表字段");
        };
        let mut files = Vec::new();
        for f in arr.iter().take(10_000) {
            let raw_name = f
                .get("name")
                .or_else(|| f.get("path"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let (clean, _) = safe_site_text(raw_name, cookie, 1024);
            if clean.is_empty() {
                continue;
            }
            let size_bytes = f.get("size").and_then(|v| v.as_u64());
            files.push(TorrentFileEntry {
                index: files.len(),
                path: clean,
                size_bytes,
                size_human: size_bytes.map(format_bytes),
            });
        }
        return Ok(files);
    }
    let profile = get_site_profile(&site.profile)
        .ok_or_else(|| anyhow!("不支持的 PT 站点 Profile: {}", site.profile))?;
    if !profile.supports_file_list {
        bail!("站点 {} 不支持只读文件列表", site.id);
    }
    let path = if site.profile == "tbdev" {
        format!("{}?id={}&filelist=1", profile.routes.detail, torrent_id)
    } else {
        format!("{}?id={}", profile.routes.files, torrent_id)
    };
    let html = fetch_site_html(site, cookie, &path).await?;
    parse_files_html(&html, cookie)
}

pub async fn download_torrent_bytes(
    site: &PtSiteRecord,
    cookie: &str,
    torrent_id: &str,
) -> Result<(Vec<u8>, TorrentMetainfo)> {
    if !site.allow_export {
        bail!("站点 {} 未开启种子元数据拉取权限，请在应用中心开启后再查询", site.id);
    }
    if profile_uses_api_token(&site.profile) {
        let detail_path = format!("/api/torrents/{torrent_id}");
        let json = fetch_unit3d_json(site, cookie, &detail_path).await?;
        let attrs = json
            .get("data")
            .and_then(|d| d.get("attributes"))
            .or_else(|| json.get("attributes"))
            .unwrap_or(&json);
        let download_path = if let Some(dl_url_str) = attrs.get("download_link").and_then(|v| v.as_str()) {
            let origin_url = Url::parse(&normalize_origin(&site.origin)?)?;
            let parsed = Url::parse(dl_url_str)
                .or_else(|_| origin_url.join(dl_url_str))
                .context("UNIT3D 返回的种子下载链接无效")?;
            if parsed.origin() != origin_url.origin() {
                bail!("已阻止跨站种子下载链接");
            }
            let mut p = parsed.path().to_string();
            if let Some(q) = parsed.query() {
                p.push('?');
                p.push_str(q);
            }
            p
        } else {
            format!("/torrents/download/{torrent_id}")
        };
        let bytes = fetch_site_bytes_inner(site, cookie, &download_path, MAX_TORRENT_BYTES, 2, 25, true).await?;
        let meta = parse_torrent_metainfo(&bytes)
            .context("UNIT3D 站点返回的响应不是有效的 BitTorrent v1 种子文件")?;
        return Ok((bytes, meta));
    }
    let profile = get_site_profile(&site.profile)
        .ok_or_else(|| anyhow!("不支持的 PT 站点 Profile: {}", site.profile))?;
    if !profile.supports_export {
        bail!("站点 {} 的 Profile 不支持种子导出", site.id);
    }
    let path = format!("{}?id={}", profile.routes.download, torrent_id);
    let bytes = fetch_site_bytes_inner(site, cookie, &path, MAX_TORRENT_BYTES, 0, 25, true).await?;
    let meta = parse_torrent_metainfo(&bytes)
        .context("站点返回的响应不是有效的 BitTorrent v1 种子文件")?;
    Ok((bytes, meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_cookie_normalizes_multiline_prefix_and_unicode() {
        let raw = "\u{FEFF}Cookie: c_secure_uid=12345;\n\tc_secure_pass=abc123; Hm_lvt_1=1794221947;\r\n theme=暗黑; c_secure_uid=67890;";
        let cleaned = validate_cookie_header(raw).expect("should normalize cookie");
        assert!(!cleaned.contains('\n'));
        assert!(!cleaned.contains('\r'));
        assert!(cleaned.contains("c_secure_uid=67890"));
        assert!(cleaned.contains("c_secure_pass=abc123"));
        assert!(cleaned.contains("theme=%E6%9A%97%E9%BB%91"));
        assert!(cleaned.bytes().all(|b| (0x20..=0x7e).contains(&b)));
    }

    #[test]
    fn sanitize_hides_cookie_and_passkey() {
        let cookie = "uid=12345; c_secure_pass=abcDEF1234567890; session_id=xyz987654321";
        let raw = "Movie <b>Title</b> passkey=deadbeef1234 abcDEF1234567890 https://pt.example.com/a magnet:?xt=urn:btih:123";
        let (clean, _) = safe_site_text(raw, cookie, 512);
        assert!(!clean.contains("abcDEF1234567890"));
        assert!(!clean.contains("deadbeef1234"));
        assert!(!clean.contains("magnet:"));
        assert!(!clean.contains("https://pt.example.com"));
        assert!(clean.contains("Movie Title"));
    }

    #[test]
    fn parse_bytes_and_bencode_metainfo() {
        assert_eq!(parse_bytes("12.5 GiB"), Some(13_421_772_800));
        assert_eq!(parse_bytes("512 MB"), Some(536_870_912));

        // Construct minimal valid single-file torrent
        let pieces = vec![0xABu8; 20];
        let mut info = Vec::new();
        info.extend_from_slice(b"d6:lengthi1024e4:name9:movie.mkv12:piece lengthi16384e6:pieces20:");
        info.extend_from_slice(&pieces);
        info.push(b'e');

        let mut torrent = Vec::new();
        torrent.extend_from_slice(b"d8:announce28:https://pt.example.com/a?p=14:info");
        torrent.extend_from_slice(&info);
        torrent.push(b'e');

        let meta = parse_torrent_metainfo(&torrent).expect("valid torrent");
        assert_eq!(meta.name, "movie.mkv");
        assert_eq!(meta.file_count, 1);
        assert_eq!(meta.total_size_bytes, 1024);
        assert_eq!(meta.info_hash.len(), 40);
    }

    #[test]
    fn bencode_length_overflow_returns_err_without_panic() {
        let overflow_len = format!("{}:x", usize::MAX);
        assert!(parse_torrent_metainfo(overflow_len.as_bytes()).is_err());

        let near_max = format!("d4:info{}:abce", usize::MAX - 2);
        assert!(parse_torrent_metainfo(near_max.as_bytes()).is_err());
    }

    #[test]
    fn promotion_parser_ignores_title_and_body_free_mentions() {
        let site = PtSiteRecord {
            id: "pt-demo".into(),
            name: "DemoPT".into(),
            profile: "nexusphp".into(),
            origin: "https://pt.example.com".into(),
            expected_account_id: Some("1001".into()),
            user_agent: None,
            proxy_url: None,
            proxy_node_id: None,
            rules: Default::default(),
            enabled: true,
            allow_export: false,
            status: "connected".into(),
            last_account_id: Some("1001".into()),
            last_username: Some("alice".into()),
            last_error: None,
            last_checked_at: None,
        };
        let profile = get_site_profile("nexusphp").expect("nexusphp profile");
        let search_html = r#"
        <html><body>
          <div id="info_block"><a href="/userdetails.php?id=1001">alice</a><a href="/logout.php">Logout</a></div>
          <table class="torrents">
            <tr><th>类型</th><th>标题</th><th>大小</th><th>做种</th><th>下载</th></tr>
            <tr>
              <td>Movie</td>
              <td>
                <a href="details.php?id=101" title="Free Guy (2021) 2160p BluRay"><b>Free Guy (2021) 2160p</b></a>
                <br/>失控玩家 50% 精彩花絮 2x 音轨
              </td>
              <td>45.2 GiB</td><td>120</td><td>10</td>
            </tr>
            <tr>
              <td>Movie</td>
              <td>
                <a href="details.php?id=102" title="Dune (2021)"><b>Dune (2021)</b></a>
                <img class="pro_free2up" alt="2X Free" title="免费+双倍上传" />
              </td>
              <td>60.0 GiB</td><td>300</td><td>20</td>
            </tr>
          </table>
        </body></html>"#;
        let res = parse_search_html(search_html, &site, &profile, "uid=1001", 1).unwrap();
        assert_eq!(res.items.len(), 2);
        // "Free Guy" with "50%" / "2x" in subtitle must NOT be misclassified as FREE or 2X
        assert_eq!(res.items[0].torrent_id, "101");
        assert_eq!(res.items[0].download_factor, None);
        assert_eq!(res.items[0].upload_factor, None);
        assert_eq!(res.items[0].promotion, None);
        // Real promotion badge must still be detected accurately
        assert_eq!(res.items[1].torrent_id, "102");
        assert_eq!(res.items[1].download_factor, Some(0.0));
        assert_eq!(res.items[1].upload_factor, Some(2.0));
        assert_eq!(res.items[1].promotion.as_deref(), Some("2X FREE"));

        let detail_html = r#"
        <html><body>
          <h1>Free Guy (2021) 2160p</h1>
          <div>大小: 45.2 GiB 做种: 120 下载: 10</div>
          <p>简介：本作 100% 原盘，讲述 Free City 的故事，画质提升 50% 且 2x 帧率。</p>
        </body></html>"#;
        let detail = parse_torrent_detail_html(detail_html, &site, "101", "uid=1001").unwrap();
        assert_eq!(detail.download_factor, None);
        assert_eq!(detail.upload_factor, None);
        assert_eq!(detail.promotion, None);
    }

    #[test]
    fn parse_account_extracts_nexusphp_info_block_bonus_and_seeding() {
        let site = PtSiteRecord {
            id: "novahd".into(),
            name: "NovaHD".into(),
            profile: "novahd".into(),
            origin: "https://pt.novahd.top".into(),
            expected_account_id: None,
            user_agent: None,
            proxy_url: None,
            proxy_node_id: None,
            rules: Default::default(),
            enabled: true,
            allow_export: true,
            status: "connected".into(),
            last_account_id: None,
            last_username: None,
            last_error: None,
            last_checked_at: None,
        };
        let home_html = r#"
        <html><body>
          <div id="info_block">
            欢迎回来, <a href="userdetails.php?id=14543">lubezhang</a>
            [<a href="logout.php">退出</a>]
            魔力值 [<a href="mybonus.php">使用</a>]: 12,345.6
            分享率: 2.374 上传量: 330.32 GiB 下载量: 139.13 GiB
            当前活动：<img class="arrowup" alt="Torrents seeding" title="当前做种" src="pic/trans.gif" /> 18
            <img class="arrowdown" alt="Torrents leeching" title="当前下载" src="pic/trans.gif" /> 2
          </div>
        </body></html>"#;
        // Simulate NexusPHP userdetails where seeding cell is an AJAX toggle without count
        // and bonus is omitted from the table (only present in #info_block)
        let detail_html = r#"
        <html><body>
          <table>
            <tr><td class="rowhead">等级</td><td class="rowfollow">Elite User</td></tr>
            <tr><td class="rowhead">传输</td><td class="rowfollow">分享率: 2.374 上传量: 330.32 GiB 下载量: 139.13 GiB</td></tr>
            <tr><td class="rowhead">当前做种</td><td class="rowfollow"><a href="javascript:klappe_news('a1')">查看当前做种</a></td></tr>
          </table>
        </body></html>"#;

        let acc = parse_account_html(home_html, detail_html, &site, "c_secure_pass=demo").unwrap();
        assert_eq!(acc.account_id, "14543");
        assert_eq!(acc.username.as_deref(), Some("lubezhang"));
        assert_eq!(acc.level.as_deref(), Some("Elite User"));
        assert_eq!(acc.ratio, Some(2.374));
        assert_eq!(acc.ratio_display, None);
        assert_eq!(acc.bonus, Some(12345.6));
        assert_eq!(acc.seeding_count, Some(18));
    }

    #[test]
    fn parse_account_handles_tbdev_infinite_ratio_and_seeding_without_unit_confusion() {
        let site = PtSiteRecord {
            id: "retrotoon".into(),
            name: "RetroToon".into(),
            profile: "tbdev".into(),
            origin: "https://retrotoon.world".into(),
            expected_account_id: None,
            user_agent: None,
            proxy_url: None,
            proxy_node_id: None,
            rules: Default::default(),
            enabled: true,
            allow_export: true,
            status: "connected".into(),
            last_account_id: None,
            last_username: None,
            last_error: None,
            last_checked_at: None,
        };
        let home_html = r#"
        <html><body>
          <div class="statusbar">
            Welcome <a href="/userdetails.php?id=88">lubezhang</a>
            <a data-post="/logout.php">Logout</a>
            <span>Ratio: Inf.</span>
            <span>↑ 6.00 GiB ↓ 0 B</span>
            <span>Bonus: 36.4</span>
            <span>Active Torrents: <a href="/userdetails.php?id=88&amp;seeding=1" title="Seeding">3</a> / 0</span>
          </div>
        </body></html>"#;
        let detail_html = r#"
        <html><body>
          <table>
            <tr><td>Class</td><td>Toon</td></tr>
            <tr><td>Uploaded</td><td>6.00 GiB</td></tr>
            <tr><td>Downloaded</td><td>0 B</td></tr>
            <tr><td>Share Ratio</td><td>Inf.</td></tr>
            <tr><td>Bonus Points</td><td>36.4 [Spend]</td></tr>
          </table>
        </body></html>"#;

        let acc = parse_account_html(home_html, detail_html, &site, "uid=88").unwrap();
        assert_eq!(acc.level.as_deref(), Some("Toon"));
        assert_eq!(acc.downloaded_bytes, Some(0));
        assert_eq!(acc.ratio, None);
        assert_eq!(acc.ratio_display.as_deref(), Some("∞"));
        assert_eq!(acc.bonus, Some(36.4));
        assert_eq!(acc.seeding_count, Some(3));
    }
}
