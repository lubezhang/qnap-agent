//! Controlled NAS Shell execution tool (`nas_shell`, Plan A):
//! - Per-bot opt-in ONLY (never granted by default, never auto-propagated by `create_bot` or team import).
//! - Three-tier security model:
//!   1. Hard-blocked (`preflight_check`): vault/DB paths, `/tmp` writes, destructive system commands,
//!      and writes to `/etc/config/*` or `/etc/passwd|shadow|sudoers` fail immediately before approval.
//!   2. Read-only whitelist (`effective_risk` -> `ToolRisk::ReadOnly`): safe diagnostic commands
//!      (and pure read-only pipelines) execute automatically without approval friction.
//!   3. All other shell commands (`effective_risk` -> `ToolRisk::PrivilegedExec`): ALWAYS gated by
//!      `ApprovalBroker` even in `Full Access` mode so the owner inspects and approves the exact command.
//! - QTS 4.3.6 host hygiene:
//!   - Augments `PATH` with QTS/Entware bin dirs (`/opt/bin`, `/sbin`, `/usr/sbin`, ...).
//!   - Forces `TMPDIR` / `TEMP` / `TMP` / `HOME` to `${DATA_DIR}/tmp` (zero `/tmp` RAM disk writes).
//!   - Isolates child into its own Unix process group (`setpgid`) so timeouts cleanly kill grandchildren.
//!   - Caps captured stdout/stderr memory, truncates safely on UTF-8 char boundaries, and redacts vault secrets.

use crate::contracts::{ToolRisk, ToolSpec};
use crate::storage::core_repo;
use crate::tools::{Tool, ToolContext, ToolOutput};
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;

pub const NAS_SHELL_TOOL_NAME: &str = "nas_shell";
const MAX_COMMAND_BYTES: usize = 4096;
const DEFAULT_TIMEOUT_SECS: u64 = 30;
const MAX_TIMEOUT_SECS: u64 = 120;
const MAX_CAPTURE_BYTES_PER_STREAM: usize = 128 * 1024;
const MAX_RETURN_CHARS_PER_STREAM: usize = 8000;

const QTS_EXTRA_PATHS: &[&str] = &[
    "/opt/bin",
    "/opt/sbin",
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandTier {
    ReadOnly,
    ApprovalRequired(String),
}

pub struct NasShellTool;

#[async_trait]
impl Tool for NasShellTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAS_SHELL_TOOL_NAME.into(),
            description: "在 QNAP NAS 本机执行受控 Shell 命令（方案 A：仅按 Bot 单独授权，默认关闭；安全只读排查命令自动执行，其余变更/写命令无论 Full/Ask 模式均强制弹审批卡确认；自动隔离 TMPDIR 并脱敏输出）。".into(),
            risk: ToolRisk::PrivilegedExec,
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "要在 NAS 本机执行的 POSIX sh 命令（兼容 QTS 4.3.6 BusyBox）"
                    },
                    "cwd": {
                        "type": "string",
                        "description": "可选工作目录（必须为绝对路径，不能指向 Agent 数据目录或 /tmp）；留空默认 /share（不存在则回退 /）"
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "default": DEFAULT_TIMEOUT_SECS,
                        "minimum": 1,
                        "maximum": MAX_TIMEOUT_SECS,
                        "description": "命令超时秒数（1-120，默认 30）"
                    },
                    "reason": {
                        "type": "string",
                        "description": "简短说明执行目的（触发审批卡时展示给主人）"
                    }
                },
                "required": ["command"]
            }),
        }
    }

    fn effective_risk(&self, args: &Value) -> ToolRisk {
        let Some(cmd) = args.get("command").and_then(Value::as_str) else {
            return ToolRisk::PrivilegedExec;
        };
        match classify_command(cmd) {
            CommandTier::ReadOnly => ToolRisk::ReadOnly,
            CommandTier::ApprovalRequired(_) => ToolRisk::PrivilegedExec,
        }
    }

    fn preflight_check(&self, ctx: &ToolContext, args: &Value) -> Result<()> {
        let command = extract_command(args)?;
        check_hard_blocked(command, &ctx.cfg.data_dir)?;
        let _cwd = resolve_cwd(args.get("cwd").and_then(Value::as_str), &ctx.cfg.data_dir)?;
        Ok(())
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let command = extract_command(&args)?.to_string();
        check_hard_blocked(&command, &ctx.cfg.data_dir)?;
        let cwd = resolve_cwd(args.get("cwd").and_then(Value::as_str), &ctx.cfg.data_dir)?;
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_SECS)
            .clamp(1, MAX_TIMEOUT_SECS);
        let tier = classify_command(&command);
        let tier_label = match &tier {
            CommandTier::ReadOnly => "read_only",
            CommandTier::ApprovalRequired(_) => "approved_exec",
        };

        let tmp_dir = ctx.cfg.tmp_dir();
        let _ = std::fs::create_dir_all(&tmp_dir);

        let started = Instant::now();
        let exec = run_shell_command(&command, &cwd, &tmp_dir, Duration::from_secs(timeout_secs)).await?;
        let elapsed_ms = started.elapsed().as_millis() as u64;

        let redacted_stdout = ctx.vault.redact_text(&exec.stdout);
        let redacted_stderr = ctx.vault.redact_text(&exec.stderr);
        let (stdout_final, stdout_char_trunc) =
            truncate_chars(&redacted_stdout, MAX_RETURN_CHARS_PER_STREAM);
        let (stderr_final, stderr_char_trunc) =
            truncate_chars(&redacted_stderr, MAX_RETURN_CHARS_PER_STREAM);
        let stdout_truncated = exec.stdout_truncated || stdout_char_trunc;
        let stderr_truncated = exec.stderr_truncated || stderr_char_trunc;

        let status_label = if exec.timed_out {
            "timeout"
        } else if exec.exit_code == Some(0) {
            "ok"
        } else {
            "nonzero"
        };

        let redacted_cmd = ctx.vault.redact_text(&command);
        let audit_summary = format!(
            "tier={} exit={:?} timed_out={} elapsed={}ms cwd={} cmd={}",
            tier_label,
            exec.exit_code,
            exec.timed_out,
            elapsed_ms,
            cwd.display(),
            truncate_chars(&redacted_cmd, 200).0
        );
        let _ = ctx.storage.with_core_write(|c| {
            core_repo::append_audit(
                c,
                &ctx.bot.id,
                "tool.nas_shell.exec",
                &ctx.thread_id,
                status_label,
                &audit_summary,
            )?;
            Ok(())
        });

        let outward_tag = if matches!(tier, CommandTier::ReadOnly) {
            None
        } else {
            Some("nas_shell".to_string())
        };

        Ok(ToolOutput {
            content: serde_json::to_string_pretty(&json!({
                "status": status_label,
                "tier": tier_label,
                "exit_code": exec.exit_code,
                "timed_out": exec.timed_out,
                "elapsed_ms": elapsed_ms,
                "cwd": cwd.display().to_string(),
                "stdout": stdout_final,
                "stderr": stderr_final,
                "stdout_truncated": stdout_truncated,
                "stderr_truncated": stderr_truncated,
            }))?,
            outward_tag,
            undo_id: None,
        })
    }
}

/// Formats a clear approval detail summary for `ApprovalBroker` cards when `nas_shell`
/// requires owner approval.
pub fn format_approval_detail(args: &Value, redact: &dyn Fn(&str) -> String) -> String {
    let cmd = args
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let cwd = args
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut lines = Vec::new();
    if let Some(r) = reason {
        lines.push(format!("目的：{}", redact(r)));
    }
    if let Some(dir) = cwd {
        lines.push(format!("工作目录：{}", redact(dir)));
    }
    if let CommandTier::ApprovalRequired(why) = classify_command(cmd) {
        lines.push(format!("审批原因：{why}"));
    }
    lines.push(format!("待执行命令：{}", redact(cmd)));
    lines.join("\n")
}

fn extract_command(args: &Value) -> Result<&str> {
    let cmd = args
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if cmd.is_empty() {
        bail!("400: `command` 不能为空");
    }
    if cmd.len() > MAX_COMMAND_BYTES {
        bail!("400: 命令过长（超过 {MAX_COMMAND_BYTES} 字节上限）");
    }
    if cmd.as_bytes().contains(&0) {
        bail!("400: 命令包含非法 NUL 字节");
    }
    Ok(cmd)
}

fn resolve_cwd(raw_cwd: Option<&str>, data_dir: &Path) -> Result<PathBuf> {
    let chosen = match raw_cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let p = PathBuf::from(raw);
            if !p.is_absolute() {
                bail!("400: `cwd` 必须是绝对路径: {raw}");
            }
            if p.components().any(|c| matches!(c, Component::ParentDir)) {
                bail!("403: `cwd` 禁止包含 `..`: {raw}");
            }
            if p == Path::new("/tmp")
                || p.starts_with("/tmp/")
                || p == Path::new("/private/tmp")
                || p.starts_with("/private/tmp/")
                || p.starts_with("/etc/config")
            {
                bail!("403: Safety Floor 禁止将工作目录设为系统受保护或 /tmp 路径: {raw}");
            }
            let norm_data = normalize_lexical(data_dir);
            let norm_p = normalize_lexical(&p);
            if norm_p == norm_data || norm_p.starts_with(&norm_data) {
                bail!("403: Safety Floor 禁止将工作目录设为 Agent 自身数据目录: {raw}");
            }
            if !p.exists() || !p.is_dir() {
                bail!("400: `cwd` 目录不存在或不是目录: {raw}");
            }
            let canon_p = std::fs::canonicalize(&p).unwrap_or(norm_p);
            let canon_data = std::fs::canonicalize(&norm_data).unwrap_or(norm_data);
            if canon_p == canon_data || canon_p.starts_with(&canon_data) {
                bail!("403: Safety Floor 禁止将工作目录指向 Agent 自身数据目录: {raw}");
            }
            if canon_p == Path::new("/tmp")
                || canon_p.starts_with("/tmp/")
                || canon_p == Path::new("/private/tmp")
                || canon_p.starts_with("/private/tmp/")
            {
                bail!("403: Safety Floor 禁止将工作目录指向 /tmp: {raw}");
            }
            canon_p
        }
        None => {
            let share = Path::new("/share");
            if share.exists() && share.is_dir() {
                share.to_path_buf()
            } else {
                PathBuf::from("/")
            }
        }
    };
    Ok(chosen)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Non-bypassable hard-block checks run BEFORE approval cards are even created.
pub fn check_hard_blocked(command: &str, data_dir: &Path) -> Result<()> {
    let lower = command.to_ascii_lowercase();

    // 1. Fork bomb signature
    if command.contains(":(){") || command.contains(":() {") {
        bail!("403: Safety Floor 拦截疑似 Fork 炸弹命令");
    }

    // 2. Never allow touching Agent's own secret vault / DB / journal / shadow files
    let forbidden_literals = [
        "vault.bin",
        ".vault.key",
        "memory-journal",
        "core.db",
        "messages.db",
        "/etc/shadow",
    ];
    for needle in forbidden_literals {
        if lower.contains(needle) {
            bail!("403: Safety Floor 硬拦截：禁止 Shell 访问核心凭据、数据库或影子口令文件 ({needle})");
        }
    }

    let norm_data = normalize_lexical(data_dir);
    let data_str = norm_data.to_string_lossy().to_string();
    let canon_data_str = std::fs::canonicalize(&norm_data)
        .ok()
        .map(|p| p.to_string_lossy().to_string());
    if data_str.len() > 1 && command.contains(&data_str) {
        bail!("403: Safety Floor 硬拦截：禁止 Shell 直接访问 Agent 自身数据目录");
    }
    if let Some(ref cd) = canon_data_str
        && cd.len() > 1
        && command.contains(cd)
    {
        bail!("403: Safety Floor 硬拦截：禁止 Shell 直接访问 Agent 自身数据目录");
    }

    // 3. Block writes to /tmp or /private/tmp RAM disk (guide callers to $TMPDIR)
    if writes_to_tmp(command) {
        bail!("403: Safety Floor 硬拦截：禁止向 /tmp RAM Disk 写入文件，请使用已配置的 $TMPDIR 目录");
    }

    // 4. Block writes to QTS /etc/config/*, /etc/passwd, /etc/sudoers
    if writes_to_protected_etc(command) {
        bail!("403: Safety Floor 硬拦截：禁止通过 Shell 修改 /etc/config/* 或系统账号权限配置");
    }

    // 5. Inspect command segments for catastrophic system / disk destruction commands
    for seg in split_rough_segments(command) {
        let tokens = tokenize_loose(&seg);
        let cmd_tokens = strip_leading_env_assignments(&tokens);
        let Some(first) = cmd_tokens.first() else {
            continue;
        };
        let bin = command_basename(first).to_ascii_lowercase();

        // System power / halt / reboot
        if matches!(
            bin.as_str(),
            "reboot" | "poweroff" | "shutdown" | "halt" | "telinit"
        ) {
            bail!("403: Safety Floor 硬拦截：禁止通过 Agent Shell 执行关机或重启命令 ({bin})");
        }
        if bin == "init"
            && cmd_tokens
                .get(1)
                .is_some_and(|a| matches!(a.as_str(), "0" | "6"))
        {
            bail!("403: Safety Floor 硬拦截：禁止执行 `init 0/6` 关机或重启");
        }

        // Disk partitioning / formatting / raw block device overwrite
        if bin == "mkfs"
            || bin.starts_with("mkfs.")
            || matches!(
                bin.as_str(),
                "mke2fs" | "fdisk" | "gdisk" | "parted" | "wipefs" | "sfdisk" | "cfdisk"
            )
        {
            bail!("403: Safety Floor 硬拦截：禁止通过 Shell 执行磁盘分区或格式化命令 ({bin})");
        }
        if bin == "dd"
            && cmd_tokens
                .iter()
                .any(|t| t.to_ascii_lowercase().starts_with("of=/dev/"))
        {
            bail!("403: Safety Floor 硬拦截：禁止使用 `dd` 直接写入块设备 `/dev/*`");
        }

        // Catastrophic `rm` targeting root or top-level system / share roots
        if bin == "rm" {
            for arg in cmd_tokens.iter().skip(1) {
                if arg == "--" || arg.starts_with('-') {
                    continue;
                }
                let cleaned = arg.trim_end_matches('/');
                let cleaned = if cleaned.is_empty() && arg.starts_with('/') {
                    "/"
                } else {
                    cleaned
                };
                if matches!(
                    cleaned,
                    "/" | "/*"
                        | "/etc"
                        | "/etc/*"
                        | "/bin"
                        | "/bin/*"
                        | "/sbin"
                        | "/sbin/*"
                        | "/usr"
                        | "/usr/*"
                        | "/lib"
                        | "/lib/*"
                        | "/lib64"
                        | "/var"
                        | "/share"
                        | "/share/*"
                ) {
                    bail!("403: Safety Floor 硬拦截：禁止删除系统根目录或顶层共享根目录 ({arg})");
                }
            }
        }

        // QTS config mutators
        if matches!(bin.as_str(), "setcfg" | "addcfg" | "rmcfg") {
            bail!("403: Safety Floor 硬拦截：禁止通过 Shell 修改 QTS 系统配置 ({bin})");
        }
    }

    Ok(())
}

fn writes_to_tmp(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    if !lower.contains("/tmp") {
        return false;
    }
    // Redirections targeting /tmp or /private/tmp
    let bytes = command.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'>' {
            let rest = command[i + 1..].trim_start_matches(['>', ' ', '\t']);
            if rest.starts_with("/tmp") || rest.starts_with("/private/tmp") {
                return true;
            }
        }
    }
    // Common write commands targeting /tmp/...
    for seg in split_rough_segments(command) {
        let tokens = tokenize_loose(&seg);
        let cmd_tokens = strip_leading_env_assignments(&tokens);
        let Some(first) = cmd_tokens.first() else {
            continue;
        };
        let bin = command_basename(first).to_ascii_lowercase();
        let is_writer = matches!(
            bin.as_str(),
            "tee" | "touch" | "mkdir" | "cp" | "mv" | "install" | "truncate" | "dd" | "mktemp"
        );
        if is_writer
            && cmd_tokens.iter().skip(1).any(|a| {
                a == "/tmp"
                    || a.starts_with("/tmp/")
                    || a == "/private/tmp"
                    || a.starts_with("/private/tmp/")
                    || a.starts_with("of=/tmp/")
                    || a.starts_with("of=/private/tmp/")
            })
        {
            return true;
        }
    }
    false
}

fn writes_to_protected_etc(command: &str) -> bool {
    let protected = ["/etc/config", "/etc/passwd", "/etc/sudoers", "/etc/group"];
    let mentions_protected = protected.iter().any(|p| command.contains(p));
    if !mentions_protected {
        return false;
    }
    // Any redirection into protected paths
    for (i, b) in command.bytes().enumerate() {
        if b == b'>' {
            let rest = command[i + 1..].trim_start_matches(['>', ' ', '\t']);
            if protected.iter().any(|p| rest.starts_with(p)) {
                return true;
            }
        }
    }
    // Any mutating command mentioning protected paths
    for seg in split_rough_segments(command) {
        if !protected.iter().any(|p| seg.contains(p)) {
            continue;
        }
        let tokens = tokenize_loose(&seg);
        let cmd_tokens = strip_leading_env_assignments(&tokens);
        let Some(first) = cmd_tokens.first() else {
            continue;
        };
        let bin = command_basename(first).to_ascii_lowercase();
        if matches!(
            bin.as_str(),
            "rm" | "mv" | "cp" | "tee" | "chmod" | "chown" | "truncate" | "dd" | "touch" | "ln"
        ) {
            return true;
        }
        if bin == "sed"
            && cmd_tokens
                .iter()
                .skip(1)
                .any(|a| a == "-i" || a.starts_with("-i") || a.starts_with("--in-place"))
        {
            return true;
        }
    }
    false
}

/// Conservatively classifies a shell command into `ReadOnly` (auto-run) or `ApprovalRequired`
/// (always requires ApprovalBroker confirmation). When in doubt, ALWAYS escalates to ApprovalRequired.
pub fn classify_command(command: &str) -> CommandTier {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return CommandTier::ApprovalRequired("空命令".into());
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return CommandTier::ApprovalRequired("包含多行脚本，需主人审批确认".into());
    }

    let segments = match parse_readonly_segments(trimmed) {
        Ok(segs) => segs,
        Err(reason) => return CommandTier::ApprovalRequired(reason),
    };
    if segments.is_empty() {
        return CommandTier::ApprovalRequired("未解析到可执行命令".into());
    }

    for tokens in &segments {
        if let Err(reason) = validate_readonly_segment(tokens) {
            return CommandTier::ApprovalRequired(reason);
        }
    }

    CommandTier::ReadOnly
}

/// Parses a single-line command into pipeline/list segments ONLY if it contains no shell
/// metacharacters that can cause writes, command substitution, subshells, or background execution.
fn parse_readonly_segments(input: &str) -> std::result::Result<Vec<Vec<String>>, String> {
    let chars: Vec<char> = input.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut segments: Vec<Vec<String>> = Vec::new();
    let mut cur_seg: Vec<String> = Vec::new();
    let mut cur_tok = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_token = false;

    while i < n {
        let ch = chars[i];

        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur_tok.push(ch);
            }
            i += 1;
            continue;
        }

        if in_double {
            if ch == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if ch == '\\' && i + 1 < n {
                cur_tok.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if ch == '`' || (ch == '$' && i + 1 < n && chars[i + 1] == '(') {
                return Err("包含命令替换语法 (`$(...)` 或反引号)，需主人审批确认".into());
            }
            cur_tok.push(ch);
            i += 1;
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                has_token = true;
                i += 1;
            }
            '"' => {
                in_double = true;
                has_token = true;
                i += 1;
            }
            '\\' => {
                if i + 1 >= n {
                    return Err("命令结尾存在未闭合转义符".into());
                }
                cur_tok.push(chars[i + 1]);
                has_token = true;
                i += 2;
            }
            ' ' | '\t' => {
                if has_token {
                    cur_seg.push(std::mem::take(&mut cur_tok));
                    has_token = false;
                }
                i += 1;
            }
            '`' => return Err("包含反引号命令替换，需主人审批确认".into()),
            '$' if i + 1 < n && chars[i + 1] == '(' => {
                return Err("包含 `$(...)` 命令替换，需主人审批确认".into());
            }
            '(' | ')' | '{' | '}' => {
                return Err("包含子 Shell 或代码块语法，需主人审批确认".into());
            }
            '<' => {
                return Err("包含输入/Here-Doc 重定向，需主人审批确认".into());
            }
            '>' => {
                // Allow harmless `2>&1` stderr-to-stdout merge or `2>/dev/null` stderr discard only
                let is_stderr_merge = cur_tok == "2"
                    && i + 2 < n
                    && chars[i + 1] == '&'
                    && chars[i + 2] == '1'
                    && (i + 3 == n
                        || chars[i + 3].is_ascii_whitespace()
                        || matches!(chars[i + 3], '|' | ';' | '&'));
                if is_stderr_merge {
                    cur_tok.clear();
                    has_token = false;
                    i += 3;
                    continue;
                }
                if cur_tok == "2" {
                    let mut j = i + 1;
                    while j < n && matches!(chars[j], ' ' | '\t') {
                        j += 1;
                    }
                    let dev_null: &[char] = &['/', 'd', 'e', 'v', '/', 'n', 'u', 'l', 'l'];
                    if j + dev_null.len() <= n
                        && chars[j..j + dev_null.len()] == *dev_null
                        && (j + dev_null.len() == n
                            || chars[j + dev_null.len()].is_ascii_whitespace()
                            || matches!(chars[j + dev_null.len()], '|' | ';' | '&'))
                    {
                        cur_tok.clear();
                        has_token = false;
                        i = j + dev_null.len();
                        continue;
                    }
                }
                return Err("包含输出重定向 (`>` / `>>`)，需主人审批确认".into());
            }
            '|' => {
                if has_token {
                    cur_seg.push(std::mem::take(&mut cur_tok));
                    has_token = false;
                }
                if cur_seg.is_empty() {
                    return Err("管道语法不完整，需主人审批确认".into());
                }
                segments.push(std::mem::take(&mut cur_seg));
                if i + 1 < n && chars[i + 1] == '|' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            ';' => {
                if has_token {
                    cur_seg.push(std::mem::take(&mut cur_tok));
                    has_token = false;
                }
                if !cur_seg.is_empty() {
                    segments.push(std::mem::take(&mut cur_seg));
                }
                i += 1;
            }
            '&' => {
                if i + 1 < n && chars[i + 1] == '&' {
                    if has_token {
                        cur_seg.push(std::mem::take(&mut cur_tok));
                        has_token = false;
                    }
                    if cur_seg.is_empty() {
                        return Err("`&&` 语法不完整，需主人审批确认".into());
                    }
                    segments.push(std::mem::take(&mut cur_seg));
                    i += 2;
                } else {
                    return Err("包含后台执行符 (`&`)，需主人审批确认".into());
                }
            }
            _ => {
                cur_tok.push(ch);
                has_token = true;
                i += 1;
            }
        }
    }

    if in_single || in_double {
        return Err("存在未闭合引号，需主人审批确认".into());
    }
    if has_token {
        cur_seg.push(cur_tok);
    }
    if !cur_seg.is_empty() {
        segments.push(cur_seg);
    }
    Ok(segments)
}

fn validate_readonly_segment(tokens: &[String]) -> std::result::Result<(), String> {
    let mut idx = 0;
    while idx < tokens.len() && is_env_assignment(&tokens[idx]) {
        let key = tokens[idx].split('=').next().unwrap_or("");
        if !matches!(key, "LC_ALL" | "LANG" | "TZ" | "COLUMNS" | "LINES") {
            return Err(format!("设置环境变量 `{key}` 的命令需主人审批确认"));
        }
        idx += 1;
    }

    let Some(first) = tokens.get(idx) else {
        return Err("仅包含环境变量赋值，需主人审批确认".into());
    };
    let args = &tokens[idx + 1..];

    // Special case: `/etc/init.d/<service>.sh status` is read-only; start/stop/restart need approval
    if first.starts_with("/etc/init.d/") {
        if args.len() == 1 && args[0] == "status" {
            return Ok(());
        }
        return Err(format!("服务控制脚本 `{first}` 非只读 status 查询，需主人审批确认"));
    }

    let bin = command_basename(first);

    // Pure read-only diagnostic commands with no write flags
    const PURE_READONLY: &[&str] = &[
        "pwd",
        "whoami",
        "id",
        "uname",
        "hostname",
        "uptime",
        "date",
        "cal",
        "df",
        "free",
        "ps",
        "ls",
        "ll",
        "dir",
        "stat",
        "file",
        "wc",
        "head",
        "tail",
        "cat",
        "nl",
        "tr",
        "cut",
        "uniq",
        "grep",
        "egrep",
        "fgrep",
        "rg",
        "which",
        "type",
        "basename",
        "dirname",
        "realpath",
        "readlink",
        "du",
        "lscpu",
        "lsblk",
        "lsusb",
        "lspci",
        "netstat",
        "ss",
        "arp",
        "smbstatus",
        "last",
        "who",
        "w",
        "md5sum",
        "sha1sum",
        "sha256sum",
        "cksum",
        "echo",
        "printf",
        "getcfg",
        "hal_app",
        "vmstat",
        "iostat",
        "mpstat",
        "lsof",
        "pidof",
        "pgrep",
        "pstree",
        "blkid",
        "seq",
        "true",
        "false",
        "test",
        "[",
        "strings",
        "hexdump",
        "od",
        "lsmod",
    ];

    if PURE_READONLY.contains(&bin) {
        return Ok(());
    }

    match bin {
        "sort" => {
            if args
                .iter()
                .any(|a| a == "-o" || a.starts_with("-o") || a == "--output" || a.starts_with("--output="))
            {
                return Err("`sort -o` 会写入目标文件，需主人审批确认".into());
            }
            Ok(())
        }
        "dmesg" => {
            if args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-c" | "-C" | "--clear" | "--read-clear" | "-D" | "-E" | "-n" | "--console-level"
                )
            }) {
                return Err("`dmesg` 带有清空或修改内核日志级别参数，需主人审批确认".into());
            }
            Ok(())
        }
        "mount" => {
            // Only read-only listing (`mount` or `mount -l`)
            if args.is_empty() || (args.len() == 1 && args[0] == "-l") {
                Ok(())
            } else {
                Err("带参数的 `mount` 可能执行挂载操作，需主人审批确认".into())
            }
        }
        "route" => {
            if args.iter().any(|a| matches!(a.as_str(), "add" | "del" | "flush" | "change")) {
                return Err("修改路由表的 `route` 命令需主人审批确认".into());
            }
            Ok(())
        }
        "ifconfig" => {
            if args.len() <= 1 && !args.iter().any(|a| matches!(a.as_str(), "up" | "down")) {
                Ok(())
            } else {
                Err("带配置参数的 `ifconfig` 需主人审批确认".into())
            }
        }
        "ip" => {
            let mut non_flags = args.iter().filter(|a| !a.starts_with('-'));
            let obj = non_flags.next().map(String::as_str).unwrap_or("");
            let action = non_flags.next().map(String::as_str).unwrap_or("show");
            let ok_obj = matches!(
                obj,
                "addr" | "address" | "a" | "route" | "r" | "link" | "l" | "neigh" | "n" | "rule"
            );
            let ok_act = matches!(action, "show" | "list" | "lst" | "get");
            if ok_obj && ok_act {
                Ok(())
            } else {
                Err("`ip` 非只读查询子命令，需主人审批确认".into())
            }
        }
        "swapon" => {
            if args.iter().any(|a| matches!(a.as_str(), "-s" | "--show" | "--summary")) {
                Ok(())
            } else {
                Err("`swapon` 非只读查看参数，需主人审批确认".into())
            }
        }
        "sysctl" => {
            if args.iter().any(|a| a == "-w" || a == "-p" || a.contains('=')) {
                return Err("`sysctl` 写入内核参数需主人审批确认".into());
            }
            Ok(())
        }
        "mdadm" => {
            let has_ro = args
                .iter()
                .any(|a| matches!(a.as_str(), "-D" | "--detail" | "-Q" | "--query" | "-E" | "--examine"));
            let has_mut = args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-C" | "--create"
                        | "-A"
                        | "--assemble"
                        | "-S"
                        | "--stop"
                        | "-r"
                        | "--remove"
                        | "-f"
                        | "--fail"
                        | "-a"
                        | "--add"
                        | "--zero-superblock"
                )
            });
            if has_ro && !has_mut {
                Ok(())
            } else {
                Err("`mdadm` 非只读状态查询，需主人审批确认".into())
            }
        }
        "smartctl" => {
            let has_mut = args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-s" | "--set" | "-t" | "--test" | "-X" | "--abort" | "-S" | "--saveauto" | "-o" | "--offlineauto"
                ) || a.starts_with("--set=")
                    || a.starts_with("--test=")
            });
            if has_mut {
                Err("`smartctl` 带有修改或自检触发参数，需主人审批确认".into())
            } else {
                Ok(())
            }
        }
        "top" => {
            if args.iter().any(|a| a == "-b" || a.starts_with("-bn") || a == "-n") {
                Ok(())
            } else {
                Err("`top` 未指定批处理模式（如 `-b -n 1`），需主人审批确认".into())
            }
        }
        "find" => {
            if args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-delete"
                        | "-exec"
                        | "-execdir"
                        | "-ok"
                        | "-okdir"
                        | "-fprint"
                        | "-fprint0"
                        | "-fprintf"
                        | "-fls"
                )
            }) {
                return Err("`find` 包含 `-delete`/`-exec`/文件输出参数，需主人审批确认".into());
            }
            Ok(())
        }
        "tar" => {
            let lists_only = args.iter().any(|a| {
                a == "--list"
                    || (a.starts_with('-')
                        && !a.starts_with("--")
                        && a.contains('t')
                        && !a.contains('x')
                        && !a.contains('c')
                        && !a.contains('r')
                        && !a.contains('u'))
            });
            if lists_only && !args.iter().any(|a| matches!(a.as_str(), "--extract" | "--create" | "--delete")) {
                Ok(())
            } else {
                Err("`tar` 非只读列表查看（可能创建或解压文件），需主人审批确认".into())
            }
        }
        "unzip" => {
            if args.iter().any(|a| matches!(a.as_str(), "-l" | "-Z")) {
                Ok(())
            } else {
                Err("`unzip` 解压操作需主人审批确认".into())
            }
        }
        "command" => {
            // POSIX `command -v <name>` / `command -V <name>` are pure read-only lookups
            if args
                .first()
                .is_some_and(|a| matches!(a.as_str(), "-v" | "-V"))
            {
                Ok(())
            } else {
                Err("`command` 非只读 `-v/-V` 查询，需主人审批确认".into())
            }
        }
        "nginx" => {
            // Allow read-only version / compile flags / config syntax test (`-v`, `-V`, `-t`, `-T`)
            let has_ro = args
                .iter()
                .any(|a| matches!(a.as_str(), "-v" | "-V" | "-t" | "-T"));
            let has_mut = args
                .iter()
                .any(|a| matches!(a.as_str(), "-s" | "-g"));
            if has_ro && !has_mut {
                Ok(())
            } else {
                Err("`nginx` 非只读版本/配置检查，需主人审批确认".into())
            }
        }
        _ => Err(format!("命令 `{bin}` 不在只读白名单中，需主人审批确认")),
    }
}

fn is_env_assignment(token: &str) -> bool {
    let Some((k, _)) = token.split_once('=') else {
        return false;
    };
    !k.is_empty()
        && k.bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
}

fn strip_leading_env_assignments(tokens: &[String]) -> &[String] {
    let mut i = 0;
    while i < tokens.len() && is_env_assignment(&tokens[i]) {
        i += 1;
    }
    &tokens[i..]
}

fn command_basename(raw: &str) -> &str {
    raw.rsplit('/').next().unwrap_or(raw)
}

fn split_rough_segments(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let chars: Vec<char> = command.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            cur.push(ch);
            i += 1;
            continue;
        }
        if in_double {
            if ch == '"' {
                in_double = false;
            } else if ch == '\\' && i + 1 < chars.len() {
                cur.push(ch);
                cur.push(chars[i + 1]);
                i += 2;
                continue;
            }
            cur.push(ch);
            i += 1;
            continue;
        }
        match ch {
            '\'' => {
                in_single = true;
                cur.push(ch);
                i += 1;
            }
            '"' => {
                in_double = true;
                cur.push(ch);
                i += 1;
            }
            ';' | '\n' | '|' => {
                if !cur.trim().is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                if ch == '|' && i + 1 < chars.len() && chars[i + 1] == '|' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '&' if i + 1 < chars.len() && chars[i + 1] == '&' => {
                if !cur.trim().is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                i += 2;
            }
            _ => {
                cur.push(ch);
                i += 1;
            }
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn tokenize_loose(segment: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let chars: Vec<char> = segment.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '"' {
                in_double = false;
            } else if ch == '\\' && i + 1 < chars.len() {
                cur.push(chars[i + 1]);
                i += 2;
                continue;
            } else {
                cur.push(ch);
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            ' ' | '\t' => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
        i += 1;
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

struct ShellExecResult {
    exit_code: Option<i32>,
    timed_out: bool,
    stdout: String,
    stderr: String,
    stdout_truncated: bool,
    stderr_truncated: bool,
}

fn build_augmented_path() -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Ok(existing) = std::env::var("PATH") {
        for p in existing.split(':').filter(|s| !s.is_empty()) {
            if !parts.iter().any(|x| x == p) {
                parts.push(p.to_string());
            }
        }
    }
    for extra in QTS_EXTRA_PATHS {
        if !parts.iter().any(|x| x == extra) {
            parts.push((*extra).to_string());
        }
    }
    parts.join(":")
}

async fn read_capped_stream<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    cap: usize,
) -> (String, bool) {
    let mut buf = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() < cap {
                    let take = (cap - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (String::from_utf8_lossy(&buf).into_owned(), truncated)
}

async fn run_shell_command(
    command: &str,
    cwd: &Path,
    tmp_dir: &Path,
    timeout: Duration,
) -> Result<ShellExecResult> {
    let mut cmd = tokio::process::Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("PATH", build_augmented_path())
        .env("TMPDIR", tmp_dir)
        .env("TEMP", tmp_dir)
        .env("TMP", tmp_dir)
        .env("HOME", tmp_dir);

    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            // Put shell & grandchildren in their own process group so timeouts kill the whole tree.
            libc::setpgid(0, 0);
            Ok(())
        });
    }

    let mut child = cmd
        .spawn()
        .context("启动 /bin/sh 子进程失败")?;
    let child_pid = child.id();

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        match stdout_pipe {
            Some(r) => read_capped_stream(r, MAX_CAPTURE_BYTES_PER_STREAM).await,
            None => (String::new(), false),
        }
    });
    let stderr_task = tokio::spawn(async move {
        match stderr_pipe {
            Some(r) => read_capped_stream(r, MAX_CAPTURE_BYTES_PER_STREAM).await,
            None => (String::new(), false),
        }
    });

    let wait_res = tokio::time::timeout(timeout, child.wait()).await;

    let (exit_code, timed_out) = match wait_res {
        Ok(Ok(status)) => (status.code(), false),
        Ok(Err(e)) => return Err(e).context("等待 Shell 子进程结束失败"),
        Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = child_pid {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            (None, true)
        }
    };

    // Wait briefly for stdout/stderr tasks to finish draining after process exit/kill.
    let (stdout, stdout_truncated) =
        match tokio::time::timeout(Duration::from_secs(2), stdout_task).await {
            Ok(Ok(v)) => v,
            _ => (String::new(), false),
        };
    let (stderr, stderr_truncated) =
        match tokio::time::timeout(Duration::from_secs(2), stderr_task).await {
            Ok(Ok(v)) => v,
            _ => (String::new(), false),
        };

    Ok(ShellExecResult {
        exit_code,
        timed_out,
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
    })
}

fn truncate_chars(s: &str, max_chars: usize) -> (String, bool) {
    let mut iter = s.char_indices();
    if let Some((byte_idx, _)) = iter.nth(max_chars) {
        (format!("{}…(已截断)", &s[..byte_idx]), true)
    } else {
        (s.to_string(), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_readonly_commands_and_pipelines() {
        assert_eq!(classify_command("df -h"), CommandTier::ReadOnly);
        assert_eq!(
            classify_command("ps aux | grep qnap | head -n 20"),
            CommandTier::ReadOnly
        );
        assert_eq!(
            classify_command("cat /proc/mdstat && uptime"),
            CommandTier::ReadOnly
        );
        assert_eq!(
            classify_command("/sbin/getcfg QnapAgent Install_Path -f /etc/config/qpkg.conf"),
            CommandTier::ReadOnly
        );
        assert_eq!(
            classify_command("smartctl -n standby -H -A /dev/sda 2>&1 | head -n 30"),
            CommandTier::ReadOnly
        );
        assert_eq!(
            classify_command("find /share/Photos -maxdepth 2 -name '*.jpg'"),
            CommandTier::ReadOnly
        );
        assert_eq!(
            classify_command("/etc/init.d/Transmission.sh status"),
            CommandTier::ReadOnly
        );
        assert_eq!(
            classify_command("LC_ALL=C df -h /share"),
            CommandTier::ReadOnly
        );
        assert_eq!(
            classify_command(
                "ps | grep '[n]ginx'; command -v nginx; ls -ld /etc/nginx /etc/config/nginx /usr/local/nginx/conf 2>/dev/null"
            ),
            CommandTier::ReadOnly
        );
        assert_eq!(
            classify_command("/opt/sbin/nginx -V 2>&1; ls -l /opt/etc/nginx 2>/dev/null"),
            CommandTier::ReadOnly
        );
    }

    #[test]
    fn escalates_non_readonly_and_complex_shell_to_approval() {
        let must_approve = [
            "mkdir -p /share/Photos/2026",
            "mv /share/a /share/b",
            "rm /share/Photos/old.jpg",
            "echo hi > /share/test.txt",
            "df -h | tee /share/df.log",
            "echo $(whoami)",
            "echo `id`",
            "find /share/Photos -delete",
            "find /share/Photos -exec rm {} +",
            "/etc/init.d/Transmission.sh restart",
            "smartctl -t short /dev/sda",
            "sort -o /share/out.txt /share/in.txt",
            "dmesg -c",
            "tar -xf archive.tar",
            "LD_PRELOAD=/evil.so ls",
            "sleep 1 &",
            "echo a\necho b",
            "nginx -s reload",
            "command rm -rf /share/tmp_x",
        ];
        for cmd in must_approve {
            assert!(
                matches!(classify_command(cmd), CommandTier::ApprovalRequired(_)),
                "expected ApprovalRequired for: {cmd}"
            );
        }
    }

    #[test]
    fn hard_blocks_forbidden_targets_and_destructive_commands() {
        let fake_data_dir = Path::new("/share/CACHEDEV1_DATA/.qpkg/QnapAgent/data");
        let blocked = [
            "cat /share/CACHEDEV1_DATA/.qpkg/QnapAgent/data/vault.bin",
            "ls -la .vault.key",
            "sqlite3 core.db 'select * from bots'",
            "cat /etc/shadow",
            "echo test > /tmp/leak.txt",
            "touch /tmp/foo",
            "echo x >> /etc/config/qpkg.conf",
            "sed -i 's/a/b/' /etc/config/uLinux.conf",
            "setcfg QnapAgent Enable FALSE",
            "reboot",
            "shutdown -h now",
            "mkfs.ext4 /dev/sdb1",
            "dd if=/dev/zero of=/dev/sda bs=1M count=1",
            "rm -rf /",
            "rm -rf /*",
            "rm -rf /share",
            ":(){ :|:& };:",
        ];
        for cmd in blocked {
            assert!(
                check_hard_blocked(cmd, fake_data_dir).is_err(),
                "expected hard block for: {cmd}"
            );
        }
        // Safe read-only qpkg.conf query must NOT be hard-blocked
        assert!(
            check_hard_blocked(
                "/sbin/getcfg QnapAgent Version -f /etc/config/qpkg.conf",
                fake_data_dir
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn executes_readonly_command_with_isolated_tmpdir_and_timeout_cleanup() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-tmp");
        std::fs::create_dir_all(&base).unwrap();
        let td = tempfile::tempdir_in(&base).unwrap();
        let tmp_dir = td.path().join("tmp");
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let res = run_shell_command("printf 'hello-nas:%s' \"$TMPDIR\"", td.path(), &tmp_dir, Duration::from_secs(5))
            .await
            .unwrap();
        assert!(!res.timed_out);
        assert_eq!(res.exit_code, Some(0));
        assert!(res.stdout.contains(&tmp_dir.display().to_string()));

        // Verify timeout cleanly terminates subshell + child sleep
        let t0 = Instant::now();
        let res_to = run_shell_command("sleep 10", td.path(), &tmp_dir, Duration::from_secs(1))
            .await
            .unwrap();
        assert!(res_to.timed_out);
        assert!(t0.elapsed() < Duration::from_secs(5));
    }
}
