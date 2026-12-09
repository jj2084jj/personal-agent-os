//! On-demand provider connectivity & live CLI quota prober (`UX-06`).
//!
//! Security invariants (`T-02` / `POL-SEC-01`):
//! - Executes ONLY fixed CLI binary names with hardcoded `argv` slices (never `sh -c`).
//! - Every external process runs with `kill_on_drop(true)` and a strict 4-second timeout.
//! - `parse_claude_auth_status` extracts ONLY `loggedIn`, `subscriptionType`, and `authMethod`;
//!   PII (`email`, `orgId`, `orgName`) and credentials are never stored, returned, or logged.
//! - `DirectApi` checks only non-emptiness of provider API key env vars without ever exposing values.

use crate::providers::{ConnectionProfile, ProviderKind, RuntimeKind};
use pao_protocol::{ProviderQuotaBucketWire, ProviderQuotaStatusWire};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::Command;

const CLI_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const LOCAL_API_PROBE_TIMEOUT: Duration = Duration::from_millis(300);
const LOCAL_API_DEFAULT_ADDR: &str = "127.0.0.1:11434";

/// Result of probing a single [`ConnectionProfile`] for live connectivity and optional quota.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderProbeResult {
    pub connected: bool,
    pub reason: Option<String>,
    pub quota: Option<ProviderQuotaStatusWire>,
}

/// Checks whether `binary` exists as an executable file on `PATH` without spawning `which`.
pub fn binary_exists_in_path(binary: &str) -> bool {
    if binary.is_empty() || binary.contains("..") || binary.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let path = Path::new(binary);
    if binary.contains('/') || binary.contains(std::path::MAIN_SEPARATOR) {
        return is_executable_file(path);
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| !dir.as_os_str().is_empty() && is_executable_file(&dir.join(binary)))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[derive(Deserialize)]
struct ClaudeAuthMinimal {
    #[serde(rename = "loggedIn", default)]
    logged_in: bool,
    #[serde(rename = "subscriptionType", default)]
    subscription_type: Option<String>,
    #[serde(rename = "authMethod", default)]
    auth_method: Option<String>,
}

fn sanitize_auth_tag(raw: Option<String>) -> Option<String> {
    let s = raw?;
    let trimmed = s.trim();
    if trimmed.is_empty()
        || trimmed.len() > 32
        || trimmed.contains('@')
        || !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/'))
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Parses `claude auth status` JSON output using a strict allowlist (`loggedIn`,
/// `subscriptionType`, `authMethod`). Never extracts or echoes `email`, `orgId`,
/// `orgName`, or credential fields.
pub fn parse_claude_auth_status(raw: &str) -> (bool, Option<String>) {
    let Ok(parsed) = serde_json::from_str::<ClaudeAuthMinimal>(raw.trim()) else {
        return (false, Some("Claude CLI 인증 상태를 확인할 수 없습니다.".into()));
    };
    if !parsed.logged_in {
        return (false, Some("Claude CLI 로그인이 필요합니다.".into()));
    }
    let sub = sanitize_auth_tag(parsed.subscription_type);
    let method = sanitize_auth_tag(parsed.auth_method);
    let detail = match (sub, method) {
        (Some(s), Some(m)) => format!("로그인됨 ({s} · {m})"),
        (Some(s), None) => format!("로그인됨 ({s})"),
        (None, Some(m)) => format!("로그인됨 ({m})"),
        (None, None) => "로그인됨".into(),
    };
    (true, Some(detail))
}

/// Strips ANSI CSI/OSC escape sequences from terminal output.
fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for ch in chars.by_ref() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(ch) = chars.next() {
                        if ch == '\x07' || (ch == '\x1b' && chars.peek() == Some(&'\\')) {
                            if ch == '\x1b' {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Normalizes `\r` spinner frames and ANSI sequences into clean logical lines.
fn normalize_terminal_lines(raw: &str) -> Vec<String> {
    raw.split('\n')
        .map(|line| {
            let trimmed_cr = line.trim_end_matches('\r');
            let final_frame = trimmed_cr.rsplit('\r').next().unwrap_or(trimmed_cr);
            strip_ansi(final_frame)
        })
        .collect()
}

/// Extracts a percentage value (`0..=100`) immediately preceding `%` in `line`,
/// returning `(percent, byte_start_of_number, byte_end_after_percent)`.
fn extract_percent(line: &str) -> Option<(u8, usize, usize)> {
    let bytes = line.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b != b'%' {
            continue;
        }
        let mut start = idx;
        while start > 0 && (bytes[start - 1].is_ascii_digit() || bytes[start - 1] == b'.') {
            start -= 1;
        }
        if start < idx {
            let num_str = &line[start..idx];
            if let Ok(val) = num_str.parse::<f64>()
                && val.is_finite()
                && val >= 0.0
            {
                let clamped = val.round().clamp(0.0, 100.0) as u8;
                return Some((clamped, start, idx + 1));
            }
        }
    }
    None
}

fn is_epoch_placeholder(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.is_empty()
        || trimmed.contains("1970-01-01")
        || trimmed.contains("1969-12-31")
        || trimmed.eq_ignore_ascii_case("n/a")
        || trimmed == "-"
}

/// Extracts a reset timestamp such as `2026-12-09 21:48 KST`, filtering out epoch placeholders.
fn extract_reset_at(line: &str) -> Option<String> {
    // 1. Prefer explicit `YYYY-MM-DD HH:MM[:SS] [TZ]` pattern anywhere in the line.
    let bytes = line.as_bytes();
    if bytes.len() >= 16 {
        for i in 0..=bytes.len().saturating_sub(16) {
            if bytes[i..i + 4].iter().all(|b| b.is_ascii_digit())
                && bytes[i + 4] == b'-'
                && bytes[i + 5..i + 7].iter().all(|b| b.is_ascii_digit())
                && bytes[i + 7] == b'-'
                && bytes[i + 8..i + 10].iter().all(|b| b.is_ascii_digit())
                && (bytes[i + 10] == b' ' || bytes[i + 10] == b'T')
                && bytes[i + 11..i + 13].iter().all(|b| b.is_ascii_digit())
                && bytes[i + 13] == b':'
                && bytes[i + 14..i + 16].iter().all(|b| b.is_ascii_digit())
            {
                let mut end = i + 16;
                // Optional `:SS`
                if end + 3 <= bytes.len()
                    && bytes[end] == b':'
                    && bytes[end + 1..end + 3].iter().all(|b| b.is_ascii_digit())
                {
                    end += 3;
                }
                // Optional trailing timezone token (` KST`, ` UTC`, `Z`, `+09:00`)
                let rest = &line[end..];
                if rest.starts_with('Z') {
                    end += 1;
                } else if let Some(after_space) = rest.strip_prefix(' ') {
                    let tz_len = after_space
                        .bytes()
                        .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b':'))
                        .count();
                    if (2..=8).contains(&tz_len) {
                        end += 1 + tz_len;
                    }
                }
                let candidate = line[i..end].trim();
                return if is_epoch_placeholder(candidate) { None } else { Some(candidate.to_string()) };
            }
        }
    }

    // 2. Fallback: extract text after `resets` / `reset` keyword.
    let lower = line.to_ascii_lowercase();
    for marker in ["resets at ", "resets:", "resets ", "reset at ", "reset:", "reset "] {
        if let Some(pos) = lower.find(marker) {
            let tail = &line[pos + marker.len()..];
            let end = tail.find([')', ']', '|', '·']).unwrap_or(tail.len());
            let candidate = tail[..end].trim().trim_start_matches(':').trim();
            if !is_epoch_placeholder(candidate) {
                return Some(candidate.to_string());
            }
        }
    }
    None
}

const KNOWN_WINDOWS: &[&str] = &[
    "Weekly Limit Remaining",
    "Five Hour Limit Remaining",
    "5 Hour Limit Remaining",
    "5-Hour Limit Remaining",
    "Daily Limit Remaining",
    "Monthly Limit Remaining",
    "Hourly Limit Remaining",
    "Weekly Limit",
    "Five Hour Limit",
    "Daily Limit",
    "Monthly Limit",
];

fn find_known_window(text: &str) -> Option<(&'static str, usize, usize)> {
    let lower = text.to_ascii_lowercase();
    for &win in KNOWN_WINDOWS {
        let win_lower = win.to_ascii_lowercase();
        if let Some(pos) = lower.find(&win_lower) {
            return Some((win, pos, pos + win.len()));
        }
    }
    None
}

fn clean_label(s: &str) -> String {
    s.trim()
        .trim_start_matches(['-', '*', '•', '·', '|', ':', '('])
        .trim_end_matches(['-', '*', '•', '·', '|', ':', '(', '[', ','])
        .trim()
        .to_string()
}

fn short_window_label(window: &str) -> &str {
    let lower = window.to_ascii_lowercase();
    if lower.contains("weekly") {
        "Weekly"
    } else if lower.contains("five hour") || lower.contains("5 hour") || lower.contains("5-hour") || lower == "5h" {
        "5h"
    } else if lower.contains("daily") {
        "Daily"
    } else if lower.contains("monthly") {
        "Monthly"
    } else {
        window
    }
}

fn is_separator_line(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| matches!(c, '-' | '=' | '_' | '─' | '━' | ' ' | '|'))
}

fn is_unrelated_section_header(raw_line: &str, trimmed: &str) -> bool {
    if raw_line.starts_with(' ') || raw_line.starts_with('\t') || !trimmed.ends_with(':') {
        return false;
    }
    let header = trimmed.trim_end_matches(':').to_ascii_lowercase();
    matches!(header.as_str(), "usage" | "billing" | "account" | "session" | "summary" | "plan" | "models")
}

/// Parses `agy usage` CLI stdout/stderr into a structured [`ProviderQuotaStatusWire`].
///
/// Strips `\r` spinner frames and ANSI codes, locates the `Quota:` section, and extracts
/// per-bucket `label`, `window`, `remaining_percent`, and `reset_at` (dropping `1970-01-01`
/// epoch placeholders).
pub fn parse_agy_usage_output(raw: &str) -> Option<ProviderQuotaStatusWire> {
    let lines = normalize_terminal_lines(raw);
    let quota_idx = lines.iter().position(|line| {
        let t = line.trim();
        t.eq_ignore_ascii_case("quota:")
            || t.eq_ignore_ascii_case("quota")
            || t.to_ascii_lowercase().starts_with("quota:")
    })?;

    let mut buckets: Vec<ProviderQuotaBucketWire> = Vec::new();
    let mut current_group: Option<String> = None;

    // Include any inline text right after `Quota:` if present.
    let mut tail_lines: Vec<String> = Vec::new();
    let header_trimmed = lines[quota_idx].trim();
    if let Some((_, after)) = header_trimmed.split_once(':') {
        let after = after.trim();
        if !after.is_empty() {
            tail_lines.push(after.to_string());
        }
    }
    tail_lines.extend(lines[quota_idx + 1..].iter().cloned());

    for raw_line in tail_lines {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || is_separator_line(trimmed) {
            continue;
        }
        if !buckets.is_empty() && is_unrelated_section_header(&raw_line, trimmed) {
            break;
        }

        let stripped_bullet = trimmed.trim_start_matches(['-', '*', '•']).trim();

        if let Some((pct, pct_start, _pct_end)) = extract_percent(stripped_bullet) {
            let reset_at = extract_reset_at(stripped_bullet);
            let before_pct = &stripped_bullet[..pct_start];
            // Strip any ASCII/Unicode bar characters like `[███░░░]` before `%`.
            let before_bar = before_pct.split('[').next().unwrap_or(before_pct);

            let (label, window) = if let Some((win, win_start, _win_end)) = find_known_window(stripped_bullet) {
                let prefix_before_win = clean_label(&stripped_bullet[..win_start]);
                let label = if !prefix_before_win.is_empty() {
                    // Strip trailing percent/colon if window appeared in parens after `Label: 28% (...)`.
                    prefix_before_win
                        .split(':')
                        .next()
                        .map(clean_label)
                        .filter(|s| !s.is_empty() && !s.ends_with('%'))
                        .unwrap_or(prefix_before_win)
                } else if let Some(group) = &current_group {
                    group.clone()
                } else {
                    win.to_string()
                };
                (label, win.to_string())
            } else {
                let before_clean = clean_label(before_bar);
                let (label, window) = if let Some((left, right)) = before_clean.split_once(':') {
                    let l = clean_label(left);
                    let r = clean_label(right);
                    if r.is_empty() {
                        (
                            current_group.clone().unwrap_or_else(|| l.clone()),
                            if l.is_empty() { "Quota".into() } else { l },
                        )
                    } else {
                        (l, r)
                    }
                } else if !before_clean.is_empty() {
                    if let Some(group) = &current_group {
                        (group.clone(), before_clean)
                    } else {
                        (before_clean, "Quota".into())
                    }
                } else {
                    (current_group.clone().unwrap_or_else(|| "Quota".into()), "Quota".into())
                };
                (label, window)
            };

            buckets.push(ProviderQuotaBucketWire { label, window, remaining_percent: Some(pct), reset_at });
        } else if stripped_bullet.to_ascii_lowercase().starts_with("reset") {
            if let Some(last) = buckets.last_mut()
                && last.reset_at.is_none()
            {
                last.reset_at = extract_reset_at(stripped_bullet);
            }
        } else {
            let group_name = clean_label(stripped_bullet);
            if !group_name.is_empty() {
                current_group = Some(group_name);
            }
        }
    }

    if buckets.is_empty() {
        return None;
    }

    let summary = buckets
        .iter()
        .take(4)
        .map(|b| {
            let pct = b.remaining_percent.map(|p| format!("{p}%")).unwrap_or_else(|| "?".into());
            if b.label.eq_ignore_ascii_case(&b.window) || b.window.is_empty() || b.window == "Quota" {
                format!("{} {pct}", b.label)
            } else {
                format!("{} ({}) {pct}", b.label, short_window_label(&b.window))
            }
        })
        .collect::<Vec<_>>()
        .join(" · ");

    Some(ProviderQuotaStatusWire {
        supported: true,
        summary,
        buckets,
        pao_input_tokens: 0,
        pao_output_tokens: 0,
        pao_cost_micros: 0,
        note: None,
    })
}

fn value_to_percent(v: &Value) -> Option<u8> {
    if let Some(n) = v.as_u64() {
        return Some(n.min(100) as u8);
    }
    if let Some(f) = v.as_f64()
        && f.is_finite()
        && f >= 0.0
    {
        return Some(f.round().clamp(0.0, 100.0) as u8);
    }
    None
}

/// Converts Unix epoch seconds (> 0) into `YYYY-MM-DD HH:MM UTC` without external date crates.
fn format_unix_utc(secs: i64) -> Option<String> {
    if secs <= 86_400 {
        return None;
    }
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;

    // Howard Hinnant's civil-from-days algorithm (UTC proleptic Gregorian).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    if y <= 1970 {
        return None;
    }
    Some(format!("{y:04}-{m:02}-{d:02} {hour:02}:{minute:02} UTC"))
}

fn parse_reset_value(v: Option<&Value>) -> Option<String> {
    let v = v?;
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        return if is_epoch_placeholder(trimmed) { None } else { Some(trimmed.to_string()) };
    }
    if let Some(n) = v.as_i64() {
        // Distinguish milliseconds vs seconds.
        let secs = if n > 10_000_000_000 { n / 1000 } else { n };
        return format_unix_utc(secs);
    }
    None
}

fn window_from_duration_mins(mins: u64) -> String {
    match mins {
        10_080 => "Weekly".into(),
        1_440 => "Daily".into(),
        m if m > 0 && m.is_multiple_of(60) => format!("{}h", m / 60),
        m => format!("{m}m"),
    }
}

fn parse_codex_bucket(obj: &Value, default_label: &str) -> Option<ProviderQuotaBucketWire> {
    let used = obj.get("usedPercent").or_else(|| obj.get("used_percent")).and_then(value_to_percent)?;
    let remaining = 100u8.saturating_sub(used);
    let window = obj
        .get("windowDurationMins")
        .or_else(|| obj.get("window_duration_mins"))
        .and_then(Value::as_u64)
        .filter(|&m| m > 0)
        .map(window_from_duration_mins)
        .unwrap_or_else(|| default_label.to_string());
    let reset_val = obj
        .get("resetsAt")
        .or_else(|| obj.get("resets_at"))
        .or_else(|| obj.get("resetAt"))
        .or_else(|| obj.get("reset_at"));
    let reset_at = parse_reset_value(reset_val);
    Some(ProviderQuotaBucketWire {
        label: default_label.to_string(),
        window,
        remaining_percent: Some(remaining),
        reset_at,
    })
}

fn parse_codex_rate_limits_value(val: &Value) -> Option<ProviderQuotaStatusWire> {
    let limits = val
        .pointer("/result/rateLimits")
        .or_else(|| val.pointer("/result/rate_limits"))
        .or_else(|| val.get("rateLimits"))
        .or_else(|| val.get("rate_limits"))?;

    let mut buckets = Vec::new();
    if let Some(primary) = limits.get("primary")
        && let Some(bucket) = parse_codex_bucket(primary, "Primary")
    {
        buckets.push(bucket);
    }
    if let Some(secondary) = limits.get("secondary")
        && let Some(bucket) = parse_codex_bucket(secondary, "Secondary")
    {
        buckets.push(bucket);
    }

    let plan_type = limits
        .get("planType")
        .or_else(|| limits.get("plan_type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 32)
        .map(String::from);

    let credits_note = limits.get("credits").and_then(|c| {
        if c.get("unlimited").and_then(Value::as_bool) == Some(true) {
            return Some("크레딧 무제한".to_string());
        }
        if let Some(bal) = c.get("balance") {
            if let Some(s) = bal.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                return Some(format!("크레딧 잔액 {s}"));
            }
            if let Some(n) = bal.as_f64().filter(|f| f.is_finite()) {
                return Some(format!("크레딧 잔액 {n:.2}"));
            }
        }
        None
    });

    if buckets.is_empty() && plan_type.is_none() && credits_note.is_none() {
        return None;
    }

    let mut summary_parts: Vec<String> = buckets
        .iter()
        .map(|b| {
            let pct = b.remaining_percent.map(|p| format!("{p}%")).unwrap_or_else(|| "?".into());
            format!("{} {pct}", b.window)
        })
        .collect();
    if let Some(plan) = &plan_type {
        summary_parts.push(format!("plan: {plan}"));
    }
    if summary_parts.is_empty()
        && let Some(credits) = &credits_note
    {
        summary_parts.push(credits.clone());
    }

    let mut note_parts = Vec::new();
    if let Some(plan) = plan_type {
        note_parts.push(format!("요금제: {plan}"));
    }
    if let Some(credits) = credits_note {
        note_parts.push(credits);
    }
    let note = (!note_parts.is_empty()).then(|| note_parts.join(" · "));

    Some(ProviderQuotaStatusWire {
        supported: true,
        summary: summary_parts.join(" · "),
        buckets,
        pao_input_tokens: 0,
        pao_output_tokens: 0,
        pao_cost_micros: 0,
        note,
    })
}

/// Parses Codex `app-server` JSON-RPC `account/rateLimits/read` output (single JSON or JSONL).
pub fn parse_codex_rate_limits_json(raw: &str) -> Option<ProviderQuotaStatusWire> {
    if let Ok(val) = serde_json::from_str::<Value>(raw.trim())
        && let Some(parsed) = parse_codex_rate_limits_value(&val)
    {
        return Some(parsed);
    }
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed)
            && let Some(parsed) = parse_codex_rate_limits_value(&val)
        {
            return Some(parsed);
        }
    }
    None
}

async fn run_fixed_cli(binary: &'static str, args: &'static [&'static str]) -> Option<std::process::Output> {
    let mut cmd = Command::new(binary);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let child = cmd.spawn().ok()?;
    tokio::time::timeout(CLI_PROBE_TIMEOUT, child.wait_with_output()).await.ok()?.ok()
}

async fn probe_codex_rate_limits() -> Option<ProviderQuotaStatusWire> {
    let mut cmd = Command::new("codex");
    cmd.args(["app-server"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let mut child = cmd.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;

    let probe_future = async {
        let requests = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"pao","version":"0.1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"account/rateLimits/read","params":{}}"#,
            "\n"
        );
        if stdin.write_all(requests.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
            return None;
        }
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(quota) = parse_codex_rate_limits_json(&line) {
                return Some(quota);
            }
        }
        None
    };

    let result = tokio::time::timeout(CLI_PROBE_TIMEOUT, probe_future).await.ok().flatten();
    let _ = child.start_kill();
    let _ = child.wait().await;
    result
}

fn unsupported_quota(summary: &str, note: &str) -> ProviderQuotaStatusWire {
    ProviderQuotaStatusWire {
        supported: false,
        summary: summary.into(),
        buckets: Vec::new(),
        pao_input_tokens: 0,
        pao_output_tokens: 0,
        pao_cost_micros: 0,
        note: Some(note.into()),
    }
}

fn direct_api_env_var(profile: &ConnectionProfile) -> Option<&'static str> {
    if profile.id == "raon-direct" {
        return Some("RAON_API_KEY");
    }
    match profile.provider {
        ProviderKind::Anthropic => Some("ANTHROPIC_API_KEY"),
        ProviderKind::OpenAI => Some("OPENAI_API_KEY"),
        ProviderKind::Google => Some("GOOGLE_API_KEY"),
        ProviderKind::Local => None,
    }
}

/// Probes a [`ConnectionProfile`] on demand for live connectivity and (when requested) quota.
pub async fn probe_provider(profile: &ConnectionProfile, include_live_quota: bool) -> ProviderProbeResult {
    match profile.runtime {
        RuntimeKind::ClaudeCli => {
            if !binary_exists_in_path("claude") {
                return ProviderProbeResult { connected: false, reason: Some("CLI 미설치".into()), quota: None };
            }
            let claude_quota = || {
                Some(unsupported_quota(
                    "공식 잔여량 미지원 (PAO 누적 표시)",
                    "Claude CLI는 공식 잔여량 조회를 지원하지 않습니다. PAO 누적 사용량을 표시합니다.",
                ))
            };
            if let Some(out) = run_fixed_cli("claude", &["auth", "status"]).await {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if serde_json::from_str::<ClaudeAuthMinimal>(stdout.trim()).is_ok() {
                    let (logged_in, reason) = parse_claude_auth_status(&stdout);
                    return if logged_in {
                        ProviderProbeResult { connected: true, reason, quota: claude_quota() }
                    } else {
                        ProviderProbeResult { connected: false, reason, quota: None }
                    };
                }
            }
            // Fallback for older Claude Code CLI builds (e.g. v2.1.x) that do not implement
            // `claude auth status` and instead treat `auth` as an interactive prompt until timeout.
            if let Some(ver) = run_fixed_cli("claude", &["--version"]).await
                && ver.status.success()
            {
                return ProviderProbeResult {
                    connected: true,
                    reason: Some("CLI 설치 확인 (구버전 auth status 미지원)".into()),
                    quota: claude_quota(),
                };
            }
            ProviderProbeResult {
                connected: false,
                reason: Some("Claude CLI 인증 상태 확인 실패".into()),
                quota: None,
            }
        }
        RuntimeKind::AgyCli => {
            if !binary_exists_in_path("agy") {
                return ProviderProbeResult { connected: false, reason: Some("CLI 미설치".into()), quota: None };
            }
            if !include_live_quota {
                return ProviderProbeResult { connected: true, reason: Some("CLI 설치 확인".into()), quota: None };
            }
            match run_fixed_cli("agy", &["usage"]).await {
                Some(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let parsed = parse_agy_usage_output(&stdout).or_else(|| parse_agy_usage_output(&stderr));
                    if let Some(quota) = parsed {
                        ProviderProbeResult { connected: true, reason: Some("연결됨".into()), quota: Some(quota) }
                    } else {
                        ProviderProbeResult {
                            connected: true,
                            reason: Some("연결됨 (쿼터 조회 실패)".into()),
                            quota: Some(unsupported_quota(
                                "쿼터 조회 실패 (PAO 누적 표시)",
                                "agy usage 출력에서 잔여량을 읽지 못했습니다. PAO 누적 사용량을 표시합니다.",
                            )),
                        }
                    }
                }
                None => ProviderProbeResult {
                    connected: true,
                    reason: Some("연결됨 (쿼터 조회 시간 초과)".into()),
                    quota: Some(unsupported_quota(
                        "쿼터 조회 실패 (PAO 누적 표시)",
                        "agy usage 조회 시간이 초과되었습니다. PAO 누적 사용량을 표시합니다.",
                    )),
                },
            }
        }
        RuntimeKind::CodexCli => {
            if !binary_exists_in_path("codex") {
                return ProviderProbeResult { connected: false, reason: Some("CLI 미설치".into()), quota: None };
            }
            let Some(out) = run_fixed_cli("codex", &["login", "status"]).await else {
                return ProviderProbeResult {
                    connected: false,
                    reason: Some("Codex CLI 로그인 상태 확인 실패".into()),
                    quota: None,
                };
            };
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = format!("{stdout}\n{stderr}").to_ascii_lowercase();
            let logged_in = out.status.success() && !combined.contains("not logged in");
            if !logged_in {
                return ProviderProbeResult {
                    connected: false,
                    reason: Some("Codex CLI 로그인이 필요합니다.".into()),
                    quota: None,
                };
            }
            let quota = if include_live_quota {
                Some(probe_codex_rate_limits().await.unwrap_or_else(|| {
                    unsupported_quota(
                        "잔여량 조회 불가 (PAO 누적 표시)",
                        "Codex CLI 잔여량을 조회하지 못해 PAO 누적 사용량을 표시합니다.",
                    )
                }))
            } else {
                None
            };
            ProviderProbeResult { connected: true, reason: Some("로그인됨".into()), quota }
        }
        RuntimeKind::GeminiCli => {
            if binary_exists_in_path("gemini") {
                ProviderProbeResult { connected: true, reason: Some("CLI 설치 확인".into()), quota: None }
            } else {
                ProviderProbeResult { connected: false, reason: Some("CLI 미설치".into()), quota: None }
            }
        }
        RuntimeKind::OpenCodeCli => {
            if binary_exists_in_path("opencode") {
                ProviderProbeResult { connected: true, reason: Some("CLI 설치 확인".into()), quota: None }
            } else {
                ProviderProbeResult { connected: false, reason: Some("CLI 미설치".into()), quota: None }
            }
        }
        RuntimeKind::DirectApi => {
            let Some(env_name) = direct_api_env_var(profile) else {
                return ProviderProbeResult {
                    connected: false,
                    reason: Some("API 키 환경변수 미정의".into()),
                    quota: None,
                };
            };
            let has_key = std::env::var(env_name).is_ok_and(|v| !v.trim().is_empty());
            if has_key {
                let quota = include_live_quota.then(|| {
                    unsupported_quota(
                        "종량제 API (PAO 누적 표시)",
                        "Direct API는 잔여 구독 쿼터 대신 PAO 누적 사용량을 표시합니다.",
                    )
                });
                ProviderProbeResult { connected: true, reason: Some(format!("{env_name} 설정됨")), quota }
            } else {
                ProviderProbeResult { connected: false, reason: Some(format!("{env_name} 미설정")), quota: None }
            }
        }
        RuntimeKind::LocalApi => {
            let reachable = tokio::time::timeout(LOCAL_API_PROBE_TIMEOUT, TcpStream::connect(LOCAL_API_DEFAULT_ADDR))
                .await
                .is_ok_and(|r| r.is_ok());
            if reachable {
                ProviderProbeResult {
                    connected: true,
                    reason: Some(format!("로컬 서버 연결됨 ({LOCAL_API_DEFAULT_ADDR})")),
                    quota: None,
                }
            } else {
                ProviderProbeResult {
                    connected: false,
                    reason: Some(format!("로컬 서버 미응답 ({LOCAL_API_DEFAULT_ADDR})")),
                    quota: None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_agy_usage_output_strips_spinner_parses_buckets_and_drops_epoch_reset() {
        let fixture = concat!(
            "⠋ Fetching usage...\r⠙ Fetching usage...\r\x1b[2K\x1b[1mUsage\x1b[0m\n",
            "Plan: Pro\n",
            "\n",
            "Quota:\n",
            "  Gemini 4 Neon\n",
            "    Weekly Limit Remaining: 28% (resets 2026-12-09 21:48 KST)\n",
            "    Five Hour Limit Remaining: 100% (resets 1970-01-01 09:00 KST)\n",
            "  Claude 5.5\n",
            "    Five Hour Limit Remaining: 74% (resets 2026-12-04 23:15 KST)\n",
        );

        let parsed = parse_agy_usage_output(fixture).expect("should parse agy usage quota");
        assert!(parsed.supported);
        assert_eq!(parsed.buckets.len(), 3);

        assert_eq!(parsed.buckets[0].label, "Gemini 4 Neon");
        assert_eq!(parsed.buckets[0].window, "Weekly Limit Remaining");
        assert_eq!(parsed.buckets[0].remaining_percent, Some(28));
        assert_eq!(parsed.buckets[0].reset_at.as_deref(), Some("2026-12-09 21:48 KST"));

        assert_eq!(parsed.buckets[1].label, "Gemini 4 Neon");
        assert_eq!(parsed.buckets[1].window, "Five Hour Limit Remaining");
        assert_eq!(parsed.buckets[1].remaining_percent, Some(100));
        assert_eq!(parsed.buckets[1].reset_at, None, "1970-01-01 epoch placeholder must become None");

        assert_eq!(parsed.buckets[2].label, "Claude 5.5");
        assert_eq!(parsed.buckets[2].window, "Five Hour Limit Remaining");
        assert_eq!(parsed.buckets[2].remaining_percent, Some(74));
        assert_eq!(parsed.buckets[2].reset_at.as_deref(), Some("2026-12-04 23:15 KST"));

        assert!(parsed.summary.contains("28%"));
        assert!(parsed.summary.contains("74%"));

        // Single-line compact format without group headers also works.
        let compact = "⠋ Loading...\rQuota:\n  Weekly Limit Remaining: 42% (resets 2026-12-10 09:00 KST)\n";
        let parsed_compact = parse_agy_usage_output(compact).expect("compact format");
        assert_eq!(parsed_compact.buckets.len(), 1);
        assert_eq!(parsed_compact.buckets[0].remaining_percent, Some(42));
        assert_eq!(parsed_compact.buckets[0].reset_at.as_deref(), Some("2026-12-10 09:00 KST"));

        // Missing Quota section returns None.
        assert_eq!(parse_agy_usage_output("No quota info available"), None);
    }

    #[test]
    fn parse_claude_auth_status_extracts_minimal_fields_and_redacts_all_pii() {
        let raw = r#"{
            "loggedIn": true,
            "authMethod": "claude.ai",
            "apiProvider": "firstParty",
            "email": "secret.owner@example.com",
            "orgId": "org_999999999",
            "orgName": "Confidential Corp",
            "subscriptionType": "max",
            "accessToken": "sk-ant-oat01-supersecret"
        }"#;

        let (logged_in, reason) = parse_claude_auth_status(raw);
        assert!(logged_in);
        let msg = reason.expect("reason text");
        assert!(msg.contains("max"));
        assert!(msg.contains("claude.ai"));
        for forbidden in ["secret.owner@example.com", "org_999999999", "Confidential Corp", "sk-ant-oat01"] {
            assert!(!msg.contains(forbidden), "PII/secret `{forbidden}` leaked into `{msg}`");
        }

        let logged_out = r#"{"loggedIn": false, "email": "nobody@example.com"}"#;
        let (ok, reason) = parse_claude_auth_status(logged_out);
        assert!(!ok);
        assert!(!reason.unwrap_or_default().contains("nobody@example.com"));

        // Malformed output must not echo raw content (which could contain secrets).
        let (ok, reason) = parse_claude_auth_status("error: token=sk-ant-leak");
        assert!(!ok);
        assert!(!reason.unwrap_or_default().contains("sk-ant-leak"));
    }

    #[test]
    fn parse_codex_rate_limits_json_computes_remaining_percent_and_metadata() {
        let jsonl = concat!(
            r#"{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"codex"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"result":{"rateLimits":{"primary":{"usedPercent":35,"windowDurationMins":300,"resetsAt":1796852880},"secondary":{"usedPercent":12,"windowDurationMins":10080,"resetsAt":"2026-12-09 21:48 KST"},"planType":"pro","credits":{"hasCredits":true,"unlimited":false,"balance":"14.25"}}}}"#,
            "\n"
        );

        let parsed = parse_codex_rate_limits_json(jsonl).expect("codex rate limits");
        assert!(parsed.supported);
        assert_eq!(parsed.buckets.len(), 2);

        assert_eq!(parsed.buckets[0].label, "Primary");
        assert_eq!(parsed.buckets[0].window, "5h");
        assert_eq!(parsed.buckets[0].remaining_percent, Some(65));
        assert!(parsed.buckets[0].reset_at.as_deref().is_some_and(|s| s.ends_with("UTC")));

        assert_eq!(parsed.buckets[1].label, "Secondary");
        assert_eq!(parsed.buckets[1].window, "Weekly");
        assert_eq!(parsed.buckets[1].remaining_percent, Some(88));
        assert_eq!(parsed.buckets[1].reset_at.as_deref(), Some("2026-12-09 21:48 KST"));

        assert!(parsed.summary.contains("5h 65%"));
        assert!(parsed.summary.contains("Weekly 88%"));
        assert!(parsed.summary.contains("pro"));
        let note = parsed.note.expect("plan/credits note");
        assert!(note.contains("pro"));
        assert!(note.contains("14.25"));

        // Used percent > 100 saturates cleanly at 0% remaining.
        let saturated = r#"{"result":{"rateLimits":{"primary":{"usedPercent":120}}}}"#;
        let parsed_sat = parse_codex_rate_limits_json(saturated).expect("saturated");
        assert_eq!(parsed_sat.buckets[0].remaining_percent, Some(0));

        assert_eq!(parse_codex_rate_limits_json(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#), None);
    }

    #[test]
    fn binary_exists_in_path_rejects_empty_and_traversal() {
        assert!(!binary_exists_in_path(""));
        assert!(!binary_exists_in_path("../bin/sh"));
        assert!(!binary_exists_in_path("definitely-nonexistent-pao-binary-xyz"));
    }
}
