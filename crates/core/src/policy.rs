//! Tool execution policy evaluation, hard-deny guards, and high-risk 1-time approval rules.

use crate::path_guard::{normalize_text_for_security_scan, touches_host_data_dir};
use pao_protocol::{HostPolicy, Risk};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, PartialEq)]
pub enum Decision {
    Allow(String),
    Deny(String),
    Ask(Risk),
}

pub struct PolicyCtx<'a> {
    /// Host state (event DB, auth token). Agents must never touch it.
    pub host_data_dir: &'a Path,
    /// The session's workspace (canonical). Reads inside it need no approval.
    pub workspace: &'a Path,
    /// While a skill is active: the only tools it may use (exact or `prefix*`).
    pub skill_tools: Option<&'a [String]>,
}

pub fn tool_matches(patterns: &[String], tool: &str) -> bool {
    patterns.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => tool.starts_with(prefix),
        None => p == tool,
    })
}

/// Computes the intersection of two tool-pattern lists (exact names or `prefix*`).
/// Used so dynamically loading an additional skill can only narrow, never widen, active tools.
pub fn intersect_tool_patterns(a: &[String], b: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for p in a {
        for q in b {
            let hit = match (p.strip_suffix('*'), q.strip_suffix('*')) {
                (Some(pp), Some(qp)) => {
                    if pp.starts_with(qp) {
                        Some(p.clone())
                    } else if qp.starts_with(pp) {
                        Some(q.clone())
                    } else {
                        None
                    }
                }
                (Some(pp), None) => q.starts_with(pp).then(|| q.clone()),
                (None, Some(qp)) => p.starts_with(qp).then(|| p.clone()),
                (None, None) => (p == q).then(|| p.clone()),
            };
            if let Some(pat) = hit
                && !out.contains(&pat)
            {
                out.push(pat);
            }
        }
    }
    out
}

/// Detects indirect publish clicks/key-presses on browser UI elements so `batch_approved_workflow`
/// and `session_allowed` can never bypass explicit publish approval (`ORCH-13`, `POL-PUB-04`).
pub fn looks_like_publish_action(tool: &str, input: &Value) -> bool {
    if !matches!(tool, "mcp__pao__browser_click" | "mcp__pao__browser_press") {
        return false;
    }
    ["target", "label", "text", "selector"]
        .iter()
        .filter_map(|k| input.get(*k).and_then(Value::as_str))
        .any(is_publish_text)
}

/// Whether UI text (a button label, a confirm dialog) reads like a publish step.
pub fn is_publish_text(text: &str) -> bool {
    const PUBLISH_CUES: &[&str] = &["publish", "발행", "게시", "공개하기", "submit-publish", "submit_publish"];
    let lower = text.to_lowercase();
    PUBLISH_CUES.iter().any(|cue| lower.contains(cue))
}

// Substring + path defense in depth complementing OS sandboxing (`ADR-006`, `ORCH-20`).
// Matched against lowercased, backslash-normalized, `/System/Volumes/Data`-stripped text.
const DENY_FRAGMENTS: &[&str] = &[
    "/.ssh",
    "library/keychains",
    "security find-",
    "security dump",
    "/.aws",
    "/.gnupg",
    "/.kube",
    "/.docker/config.json",
    "/.npmrc",
    "/.pypirc",
    "/.netrc",
    "/.git-credentials",
    "/.claude/.credentials",
    "/.codex/auth.json",
    "library/application support/google/chrome",
    "library/application support/arc",
    "library/application support/bravesoftware",
    "library/application support/microsoft edge",
    "library/application support/firefox",
    "library/safari",
    "library/messages",
    "library/mail",
    "library/accounts",
    "library/cookies",
    "library/containers",
    "library/group containers",
];

fn split_shell_tokens(cmd: &str) -> Vec<&str> {
    cmd.split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '\n' | '\r'))
        .filter(|tok| !tok.is_empty())
        .collect()
}

fn token_basename(tok: &str) -> &str {
    let stripped = tok.trim_matches(|c| matches!(c, '"' | '\'' | '`'));
    stripped.rsplit('/').next().unwrap_or(stripped)
}

/// Blocks local clipboard / screenshot CLI binaries inside agent shells (`ORCH-20`).
pub fn contains_blocked_shell_command(tool: &str, input: &Value) -> Option<&'static str> {
    if tool != "Bash" {
        return None;
    }
    let cmd = input.get("command").and_then(Value::as_str)?;
    for tok in split_shell_tokens(cmd) {
        let base = token_basename(tok).to_ascii_lowercase();
        if base == "pbpaste" {
            return Some("clipboard read (pbpaste) is blocked");
        }
        if base == "screencapture" {
            return Some("screen capture (screencapture) is blocked");
        }
    }
    None
}

/// Blocks writes to shell startup profiles, git global config, SSH config, or LaunchAgents/Daemons (`ORCH-19`).
pub fn touches_forbidden_shell_or_autostart_write(tool: &str, input: &Value) -> Option<&'static str> {
    const PROTECTED_PATHS: &[&str] = &[
        "/.zshrc",
        "/.zprofile",
        "/.zshenv",
        "/.bashrc",
        "/.bash_profile",
        "/.profile",
        "/.gitconfig",
        "/library/launchagents",
        "/library/launchdaemons",
        "/.ssh/authorized_keys",
        "/.ssh/config",
    ];
    if matches!(tool, "Write" | "Edit" | "MultiEdit" | "NotebookEdit") {
        let joined = ["file_path", "path", "notebook_path", "target"]
            .iter()
            .filter_map(|k| input.get(*k).and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        let norm = normalize_text_for_security_scan(&joined);
        if PROTECTED_PATHS.iter().any(|p| norm.contains(p)) {
            return Some("modifying shell startup, autostart LaunchAgents, or ssh/git global config is forbidden");
        }
        return None;
    }
    if tool == "Bash"
        && let Some(cmd) = input.get("command").and_then(Value::as_str)
    {
        let norm = normalize_text_for_security_scan(cmd);
        let touches_protected = PROTECTED_PATHS.iter().any(|p| {
            let trimmed = p.trim_start_matches('/');
            norm.contains(p) || norm.contains(&format!("~/{trimmed}"))
        });
        if touches_protected {
            let write_cue = [
                ">",
                "tee ",
                "cp ",
                "mv ",
                "ln ",
                "install ",
                "sed ",
                "chmod ",
                "chown ",
                "touch ",
                "cat ",
                "defaults write",
                "launchctl ",
                "python",
                "ruby",
                "perl",
            ]
            .iter()
            .any(|cue| norm.contains(cue));
            if write_cue {
                return Some("modifying shell startup, autostart LaunchAgents, or ssh/git global config is forbidden");
            }
        }
    }
    None
}

/// Returns a clear Korean warning when an edit targets PAO security-core source files (`ORCH-20`).
pub fn security_core_file_warning(tool: &str, input: &Value) -> Option<&'static str> {
    if !matches!(tool, "Write" | "Edit" | "MultiEdit" | "NotebookEdit") {
        return None;
    }
    const SECURITY_CORE_SUFFIXES: &[&str] = &[
        "crates/core/src/lib.rs",
        "crates/agents/src/claude.rs",
        "crates/agents/src/codex.rs",
        "crates/agents/src/agy.rs",
        "crates/agents/src/lib.rs",
        "apps/host/src/server.rs",
        "apps/host/src/engine.rs",
        "apps/host/src/devices.rs",
        "apps/host/src/mcp.rs",
    ];
    for k in ["file_path", "path", "notebook_path", "target"] {
        if let Some(p) = input.get(k).and_then(Value::as_str) {
            let norm = normalize_text_for_security_scan(p);
            if SECURITY_CORE_SUFFIXES.iter().any(|suf| norm.ends_with(suf)) {
                return Some("보안 핵심 파일 수정 경고: 정책·샌드박스·호스트 권한 경계 파일이 변경됩니다.");
            }
        }
    }
    None
}

fn contains_git_force_flag(tokens: &[&str]) -> bool {
    tokens.iter().any(|t| {
        let lower = t.trim_matches(|c| matches!(c, '"' | '\'')).to_ascii_lowercase();
        lower == "-f" || lower == "--force" || lower.starts_with("--force-with-lease") || lower == "--force-if-includes"
    })
}

fn contains_rm_recursive_force(tokens: &[&str]) -> bool {
    for (i, tok) in tokens.iter().enumerate() {
        if token_basename(tok).eq_ignore_ascii_case("rm") {
            let mut has_r = false;
            let mut has_f = false;
            for arg in &tokens[i + 1..] {
                let s = arg.trim_matches(|c| matches!(c, '"' | '\''));
                if matches!(s, ";" | "|" | "&&" | "||") {
                    break;
                }
                if s == "--recursive" {
                    has_r = true;
                } else if s == "--force" {
                    has_f = true;
                } else if s.starts_with('-') && !s.starts_with("--") {
                    if s.contains('r') || s.contains('R') {
                        has_r = true;
                    }
                    if s.contains('f') {
                        has_f = true;
                    }
                }
            }
            if has_r && has_f {
                return true;
            }
        }
    }
    false
}

fn is_non_official_pkg_spec(spec: &str) -> bool {
    let lower = spec.trim().to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("git+")
        || lower.starts_with("file:")
        || lower.starts_with("github:")
        || lower.starts_with("ssh://")
}

/// Classifies operations that trigger an explicit 1-time confirmation (`ORCH-20`),
/// respecting user-configured `HostPolicy` toggles.
pub fn high_risk_one_time_reason_with_policy(
    tool: &str,
    input: &Value,
    policy: &HostPolicy,
) -> Option<&'static str> {
    if !policy.allow_external_publish && (is_always_ask(tool) || looks_like_publish_action(tool, input)) {
        return Some("외부 공개 발행은 매번 1회 확인이 필요합니다.");
    }
    if tool == "mcp__pao__git_run" {
        if policy.allow_git_destructive {
            return None;
        }
        let action = input.get("action").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
        let args: Vec<&str> = input
            .get("args")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if action == "push" {
            if contains_git_force_flag(&args) {
                return Some("git push --force 는 원격 히스토리를 덮어쓰므로 1회 확인이 필요합니다.");
            }
            if args.iter().any(|a| a.contains("://") || a.contains('@')) {
                return Some("임의 URL 또는 새 원격 주소로의 git push 는 1회 확인이 필요합니다.");
            }
        }
        if action == "reset" && args.contains(&"--hard") {
            return Some("git reset --hard 는 작업 변경 사항을 영구 삭제하므로 1회 확인이 필요합니다.");
        }
        if action == "clean"
            && args.iter().any(|a| {
                let l = a.to_ascii_lowercase();
                (l.contains('f') && l.contains('d')) || l == "--force"
            })
        {
            return Some("git clean -fd 는 추적되지 않은 파일을 삭제하므로 1회 확인이 필요합니다.");
        }
        if action == "remote" && args.iter().any(|a| matches!(a.to_ascii_lowercase().as_str(), "set-url" | "add")) {
            return Some("git 원격 저장소 추가 또는 URL 변경은 1회 확인이 필요합니다.");
        }
        return None;
    }
    if tool == "mcp__pao__pkg_install" {
        if policy.allow_pkg_install_and_scripts {
            return None;
        }
        if input.get("allow_scripts").and_then(Value::as_bool).unwrap_or(false) {
            return Some("npm/패키지 install 스크립트 실행 허용은 1회 확인이 필요합니다.");
        }
        let manager = input.get("manager").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
        if manager == "brew" {
            return Some("Homebrew 전역 패키지 설치는 1회 확인이 필요합니다.");
        }
        let has_non_official = input
            .get("packages")
            .and_then(Value::as_array)
            .is_some_and(|pkgs| pkgs.iter().filter_map(Value::as_str).any(is_non_official_pkg_spec));
        if has_non_official {
            return Some("공식 레지스트리 외 URL·git+·file: 패키지 설치는 1회 확인이 필요합니다.");
        }
        return None;
    }
    if tool == "Bash"
        && let Some(cmd) = input.get("command").and_then(Value::as_str)
    {
        let tokens = split_shell_tokens(cmd);
        let lower_cmd = cmd.to_ascii_lowercase();
        if !policy.allow_sudo && tokens.iter().any(|t| token_basename(t).eq_ignore_ascii_case("sudo")) {
            return Some("sudo 관리자 권한 명령은 1회 확인이 필요합니다.");
        }
        if !policy.allow_rm_rf && contains_rm_recursive_force(&tokens) {
            return Some("대량 강제 삭제(rm -rf)는 1회 확인이 필요합니다.");
        }
        if (lower_cmd.contains("pao-host") || lower_cmd.contains("pao-relay"))
            && ["kill", "pkill", "killall", "launchctl", "restart", "stop"].iter().any(|cue| lower_cmd.contains(cue))
        {
            return Some("실행 중인 pao-host/pao-relay 중지 또는 재시작은 1회 확인이 필요합니다.");
        }
        if !policy.allow_git_destructive {
            if tokens
                .windows(2)
                .any(|w| token_basename(w[0]).eq_ignore_ascii_case("git") && w[1].eq_ignore_ascii_case("push"))
                && (contains_git_force_flag(&tokens) || tokens.iter().any(|t| t.contains("://")))
            {
                return Some("git force push 또는 새 URL 푸시는 1회 확인이 필요합니다.");
            }
            if tokens
                .windows(2)
                .any(|w| token_basename(w[0]).eq_ignore_ascii_case("git") && w[1].eq_ignore_ascii_case("reset"))
                && tokens.contains(&"--hard")
            {
                return Some("git reset --hard 는 1회 확인이 필요합니다.");
            }
            if tokens
                .windows(2)
                .any(|w| token_basename(w[0]).eq_ignore_ascii_case("git") && w[1].eq_ignore_ascii_case("clean"))
                && tokens.iter().any(|t| {
                    let l = t.to_ascii_lowercase();
                    l.starts_with('-') && l.contains('f') && l.contains('d')
                })
            {
                return Some("git clean -fd 는 1회 확인이 필요합니다.");
            }
            if tokens
                .windows(2)
                .any(|w| token_basename(w[0]).eq_ignore_ascii_case("git") && w[1].eq_ignore_ascii_case("remote"))
                && tokens.iter().any(|t| matches!(t.to_ascii_lowercase().as_str(), "set-url" | "add"))
            {
                return Some("git remote 추가/URL 변경은 1회 확인이 필요합니다.");
            }
        }
        if !policy.allow_pkg_install_and_scripts {
            if tokens.windows(2).any(|w| {
                token_basename(w[0]).eq_ignore_ascii_case("brew")
                    && matches!(w[1].to_ascii_lowercase().as_str(), "install" | "upgrade" | "uninstall" | "reinstall")
            }) {
                return Some("brew 전역 패키지 설치/변경은 1회 확인이 필요합니다.");
            }
            if tokens.iter().any(|t| is_non_official_pkg_spec(t))
                && ["npm", "pnpm", "yarn", "pip", "pip3", "cargo"]
                    .iter()
                    .any(|mgr| tokens.iter().any(|t| token_basename(t).eq_ignore_ascii_case(mgr)))
            {
                return Some("임의 URL·git+·file: 패키지 설치는 1회 확인이 필요합니다.");
            }
            if ["npm", "pnpm", "yarn"].iter().any(|mgr| tokens.iter().any(|t| token_basename(t).eq_ignore_ascii_case(mgr)))
                && (tokens.iter().any(|t| t.eq_ignore_ascii_case("run") || t.eq_ignore_ascii_case("postinstall"))
                    || lower_cmd.contains("--ignore-scripts=false"))
            {
                return Some("npm/pnpm/yarn 스크립트 실행은 1회 확인이 필요합니다.");
            }
        }
    }
    None
}

/// Classifies operations that MUST trigger an explicit 1-time confirmation (`ORCH-20`) under default policy.
pub fn high_risk_one_time_reason(tool: &str, input: &Value) -> Option<&'static str> {
    high_risk_one_time_reason_with_policy(tool, input, &HostPolicy::default())
}

/// Never covered by "approve for session": each use needs its own one-time approval.
pub const ALWAYS_ASK: &[&str] = &["mcp__pao__blog_publish"];

/// Single source of truth for tools that MUST NEVER be granted via `ApproveForSession`.
pub fn is_always_ask(tool: &str) -> bool {
    ALWAYS_ASK.contains(&tool)
}

/// Returns `true` when `tool` + `input` MUST be approved one action at a time (`ORCH-20`).
pub fn requires_one_time_approval(tool: &str, input: &Value) -> bool {
    is_always_ask(tool) || high_risk_one_time_reason(tool, input).is_some()
}

/// Policy-aware variant of [`requires_one_time_approval`].
pub fn requires_one_time_approval_with_policy(tool: &str, input: &Value, policy: &HostPolicy) -> bool {
    (!policy.allow_external_publish && is_always_ask(tool))
        || high_risk_one_time_reason_with_policy(tool, input, policy).is_some()
}

/// Prefix for external HTTP MCP tools proxied through `pao-host mcp` (`ADR-033`).
pub const EXTERNAL_MCP_PREFIX: &str = "mcp__pao__ext__";

/// Parses an external MCP tool name (`mcp__pao__ext__<server_id>__<tool_name>` or `ext__<server_id>__<tool_name>`).
pub fn parse_external_mcp_tool(tool: &str) -> Option<(&str, &str)> {
    let rest = tool.strip_prefix(EXTERNAL_MCP_PREFIX).or_else(|| tool.strip_prefix("ext__"))?;
    let (server_id, remote_tool) = rest.split_once("__")?;
    if server_id.is_empty() || remote_tool.is_empty() {
        return None;
    }
    Some((server_id, remote_tool))
}

/// Heuristic for whether an external MCP tool name is read-only when `readOnlyHint` is absent.
pub fn is_external_mcp_read_only_name(tool_name: &str) -> bool {
    let lower = tool_name.trim().to_ascii_lowercase();
    const READ_PREFIXES: &[&str] = &[
        "get_",
        "list_",
        "search_",
        "read_",
        "fetch_",
        "describe_",
        "find_",
        "show_",
        "view_",
        "query_",
        "inspect_",
        "check_",
        "whoami",
    ];
    READ_PREFIXES.iter().any(|p| lower.starts_with(p)) || matches!(lower.as_str(), "me" | "status" | "ping")
}

pub fn evaluate(tool: &str, input: &Value, ctx: &PolicyCtx) -> Decision {
    evaluate_with_host_policy(tool, input, ctx, &HostPolicy::default())
}

pub fn evaluate_with_host_policy(tool: &str, input: &Value, ctx: &PolicyCtx, policy: &HostPolicy) -> Decision {
    let raw = input.to_string();
    let norm_scan = normalize_text_for_security_scan(&raw);
    if touches_host_data_dir(&raw, ctx.host_data_dir, ctx.workspace) {
        return Decision::Deny("touches host data dir".into());
    }
    if let Some(f) = DENY_FRAGMENTS.iter().find(|f| norm_scan.contains(*f)) {
        return Decision::Deny(format!("blocked path or command: {f}"));
    }
    if let Some(reason) = contains_blocked_shell_command(tool, input) {
        return Decision::Deny(reason.into());
    }
    if let Some(reason) = touches_forbidden_shell_or_autostart_write(tool, input) {
        return Decision::Deny(reason.into());
    }
    if let Some(allowed) = ctx.skill_tools
        && !tool.starts_with("mcp__pao__skill_")
        && tool != "mcp__pao__generate_image"
        && !tool.starts_with(EXTERNAL_MCP_PREFIX)
        && !tool_matches(allowed, tool)
    {
        return Decision::Deny(format!("{tool} is outside the active skill's allowed_tools"));
    }
    if requires_one_time_approval_with_policy(tool, input, policy) {
        return Decision::Ask(Risk::High);
    }
    Decision::Allow("auto-approved".into())
}
