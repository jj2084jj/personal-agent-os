//! Pure domain rules: task transitions, tool policy, approval integrity. No IO.

pub mod coordinator;
pub mod holdout;
pub mod orchestration;

pub use coordinator::DecisionGateReason;
pub use orchestration::{
    FastRouteCategory, LocalTaskClassification, ModelTier, PlannedAutoStep, TaskComplexity, build_auto_workflow_plan,
    classify_task_locally, next_scheduled_run, parse_fast_classifier_response, route_from_fast_category,
    validate_cron_expr,
};

use pao_protocol::{ApprovalId, ApprovalRequest, Risk, TaskId, TaskState, WorkflowSpec};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// See the transition table in docs/ARCHITECTURE.md §3.
pub fn can_transition(from: &TaskState, to: &TaskState) -> bool {
    use TaskState::*;
    if from.is_terminal() || from == to {
        return false;
    }
    match (from, to) {
        (_, Cancelled | Failed { .. }) => true,
        (Interrupted, Recovering) => true,
        (Interrupted, _) => false,
        (_, Interrupted) => true,
        (Queued, Planning | Running) | (Planning, Running) => true,
        (Running, WaitingForApproval { .. } | WaitingForInput | Paused | Retrying { .. } | Completed) => true,
        (WaitingForApproval { .. } | WaitingForInput | Paused | Retrying { .. } | Recovering, Running) => true,
        _ => false,
    }
}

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

/// Normalizes a macOS path string: unifies slashes, strips `/System/Volumes/Data`
/// prefix case-insensitively, and trims trailing slashes (preserving `/`).
pub fn normalize_mac_path_str(raw: &str) -> String {
    let mut s = raw.replace("\\\\", "/").replace('\\', "/");
    let lower = s.to_ascii_lowercase();
    if lower == "/system/volumes/data" {
        return "/".to_string();
    }
    if lower.starts_with("/system/volumes/data/") {
        s = s["/system/volumes/data".len()..].to_string();
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

/// Resolves symlinks via deepest existing ancestor and returns a lowercased,
/// `/System/Volumes/Data`-normalized path string for APFS case-insensitive checks (`ORCH-19`).
pub fn normalize_path_for_security_compare(path: &Path) -> String {
    let resolved = resolve_with_existing_ancestor(path).unwrap_or_else(|| path.to_path_buf());
    normalize_mac_path_str(&resolved.to_string_lossy()).to_ascii_lowercase()
}

fn path_starts_with_dir(norm_target_lower: &str, norm_dir_lower: &str) -> bool {
    if norm_dir_lower == "/" {
        return norm_target_lower.starts_with('/');
    }
    if norm_target_lower == norm_dir_lower {
        return true;
    }
    norm_target_lower.strip_prefix(norm_dir_lower).is_some_and(|rest| rest.starts_with('/'))
}

fn normalize_text_for_security_scan(raw: &str) -> String {
    let mut s = raw.replace("\\\\", "/").replace('\\', "/").to_ascii_lowercase();
    while s.contains("/system/volumes/data/") {
        s = s.replace("/system/volumes/data/", "/");
    }
    s
}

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

/// Returns `Some(reason)` when `path` is forbidden as a remote Mac local CLI workspace (`ORCH-19`).
///
/// Permits existing or new project subdirectories (e.g. `~/Desktop/my-app`, `~/Documents`,
/// `~/Projects/foo`), while blocking `/` root, home root (`~`), `~/.pao` host data,
/// `~/Library/*`, hidden home dotfiles/dotdirs (`~/.zshrc`, `~/.ssh`, ...), and system roots.
pub fn is_forbidden_local_workspace_path(path: &Path, home_dir: &Path, host_data_dir: &Path) -> Option<&'static str> {
    if path.as_os_str().is_empty() || path == Path::new(".") || has_parent_dir(path) {
        return Some("workspace path must be a concrete project subdirectory");
    }
    let resolved = resolve_with_existing_ancestor(path)?;
    let target = normalize_mac_path_str(&resolved.to_string_lossy()).to_ascii_lowercase();
    let home = normalize_path_for_security_compare(home_dir);
    let data = normalize_path_for_security_compare(host_data_dir);

    if target == "/" {
        return Some("root directory (/) cannot be used as a workspace");
    }
    if target == home {
        return Some("home root (~) cannot be used directly; choose a project subfolder");
    }
    if path_starts_with_dir(&target, &data) {
        return Some("PAO host data directory (~/.pao) is forbidden");
    }

    for sys_dir in [
        "/system",
        "/library",
        "/applications",
        "/etc",
        "/private/etc",
        "/private/var/root",
        "/private/var/db",
        "/usr",
        "/bin",
        "/sbin",
        "/opt/homebrew",
    ] {
        if path_starts_with_dir(&target, sys_dir) {
            return Some("system directories are forbidden as workspaces");
        }
    }

    if let Some(rel) = target.strip_prefix(&home).and_then(|r| r.strip_prefix('/')) {
        let first = rel.split('/').next().unwrap_or("");
        if first == "library" {
            return Some("~/Library directories cannot be used as workspaces");
        }
        if first.starts_with('.') {
            return Some("hidden home dotfiles and config directories (~/.ssh, ~/.zshrc, etc.) are forbidden");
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

/// Classifies operations that MUST trigger an explicit 1-time confirmation (`ORCH-20`).
pub fn high_risk_one_time_reason(tool: &str, input: &Value) -> Option<&'static str> {
    if is_always_ask(tool) || looks_like_publish_action(tool, input) {
        return Some("외부 공개 발행은 매번 1회 확인이 필요합니다.");
    }
    if tool == "mcp__pao__git_run" {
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
        if tokens.iter().any(|t| token_basename(t).eq_ignore_ascii_case("sudo")) {
            return Some("sudo 관리자 권한 명령은 1회 확인이 필요합니다.");
        }
        if contains_rm_recursive_force(&tokens) {
            return Some("대량 강제 삭제(rm -rf)는 1회 확인이 필요합니다.");
        }
        if (lower_cmd.contains("pao-host") || lower_cmd.contains("pao-relay"))
            && ["kill", "pkill", "killall", "launchctl", "restart", "stop"].iter().any(|cue| lower_cmd.contains(cue))
        {
            return Some("실행 중인 pao-host/pao-relay 중지 또는 재시작은 1회 확인이 필요합니다.");
        }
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
    None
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

pub fn evaluate(tool: &str, input: &Value, ctx: &PolicyCtx) -> Decision {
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
        && !tool_matches(allowed, tool)
    {
        return Decision::Deny(format!("{tool} is outside the active skill's allowed_tools"));
    }
    // D-030 + D-040 (`ORCH-20`): owner trust mode still stops hard denies above and
    // enforces explicit 1-time confirmation on external publish & high-risk CLI actions.
    if requires_one_time_approval(tool, input) {
        return Decision::Ask(Risk::High);
    }
    Decision::Allow("auto-approved".into())
}

fn touches_host_data_dir(raw: &str, host_data_dir: &Path, workspace: &Path) -> bool {
    let normalized = normalize_text_for_security_scan(raw);
    let host_dir = normalize_text_for_security_scan(&host_data_dir.to_string_lossy());
    let canon_host_dir =
        host_data_dir.canonicalize().ok().map(|p| normalize_text_for_security_scan(&p.to_string_lossy()));
    let mentions_host_dir = (!host_dir.is_empty() && normalized.contains(host_dir.as_str()))
        || canon_host_dir.as_deref().is_some_and(|c| !c.is_empty() && normalized.contains(c));
    let mentions_literal_pao = contains_pao_dir_ref(&normalized);
    if !mentions_host_dir && !mentions_literal_pao {
        return false;
    }
    let dev_root = host_data_dir.join("device-workspaces");
    let is_device_ws = workspace
        .strip_prefix(&dev_root)
        .ok()
        .and_then(|rel| rel.components().next())
        .is_some_and(|c| matches!(c, Component::Normal(_)));
    if !is_device_ws || normalized.contains("..") {
        return true;
    }
    let ws = normalize_text_for_security_scan(&workspace.to_string_lossy());
    let mut stripped = strip_exact_path_prefix(&normalized, ws.as_str());
    if let Ok(rel_ws) = workspace.strip_prefix(host_data_dir) {
        let rel_str = normalize_text_for_security_scan(&rel_ws.to_string_lossy());
        if !rel_str.is_empty() {
            stripped = strip_exact_path_prefix(&stripped, &format!("~/.pao/{rel_str}"));
            stripped = strip_exact_path_prefix(&stripped, &format!("/.pao/{rel_str}"));
        }
    }
    (!host_dir.is_empty() && stripped.contains(host_dir.as_str()))
        || canon_host_dir.as_deref().is_some_and(|c| !c.is_empty() && stripped.contains(c))
        || contains_pao_dir_ref(&stripped)
}

fn contains_pao_dir_ref(normalized: &str) -> bool {
    for pat in ["~/.pao", "/.pao"] {
        let mut rest = normalized;
        while let Some(pos) = rest.find(pat) {
            let after = &rest[pos + pat.len()..];
            let boundary = after.is_empty()
                || after.starts_with(|c: char| {
                    matches!(c, '/' | '"' | '\'' | ';' | ':' | ')' | '}' | ']' | ',' | '&' | '|' | '>' | '<' | '$')
                        || c.is_whitespace()
                });
            if boundary {
                return true;
            }
            rest = after;
        }
    }
    false
}

fn strip_exact_path_prefix(raw: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(pos) = rest.find(prefix) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + prefix.len()..];
        let boundary = after.is_empty() || after.starts_with(['/', '\\', '"']);
        if !boundary {
            out.push_str(prefix);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn has_parent_dir(p: &Path) -> bool {
    p.components().any(|c| matches!(c, Component::ParentDir))
}

fn resolve_with_existing_ancestor(target: &Path) -> Option<PathBuf> {
    if let Ok(canon) = target.canonicalize() {
        return Some(canon);
    }
    let mut tail: Vec<OsString> = Vec::new();
    let mut cur = target;
    loop {
        match std::fs::symlink_metadata(cur) {
            Ok(_) => {
                let mut resolved = cur.canonicalize().ok()?;
                for seg in tail.into_iter().rev() {
                    resolved.push(seg);
                }
                return Some(resolved);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tail.push(cur.file_name()?.to_os_string());
                cur = cur.parent()?;
            }
            Err(_) => return None,
        }
    }
}

/// Checks that `target` contains no `..` components and resolves (via `canonicalize` on itself
/// or its deepest existing ancestor directory) inside `canon_dir`.
pub fn resolves_inside_dir(target: &Path, canon_dir: &Path) -> bool {
    !has_parent_dir(target) && resolve_with_existing_ancestor(target).is_some_and(|r| r.starts_with(canon_dir))
}

pub fn action_hash(approval_id: ApprovalId, task_id: TaskId, tool: &str, input: &Value) -> String {
    // serde_json objects are key-sorted (no preserve_order), so this is canonical.
    let canonical = json!({ "approval_id": approval_id, "task_id": task_id, "tool": tool, "input": input });
    hex::encode(Sha256::digest(canonical.to_string()))
}

pub const MAX_STEPS: usize = 20;

/// Validates an (untrusted) workflow and returns step indices in a topological order.
pub fn validate_workflow(w: &WorkflowSpec) -> Result<Vec<usize>, String> {
    if w.steps.is_empty() || w.steps.len() > MAX_STEPS {
        return Err(format!("a workflow needs 1..={MAX_STEPS} steps"));
    }
    if !(1..=4).contains(&w.max_parallel) {
        return Err("max_parallel must be 1..=4".into());
    }
    if w.budget_usd.is_some_and(|b| !(b > 0.0 && b.is_finite())) {
        return Err("budget_usd must be positive".into());
    }
    let index: std::collections::HashMap<&str, usize> =
        w.steps.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
    if index.len() != w.steps.len() {
        return Err("step ids must be unique".into());
    }
    for s in &w.steps {
        if !is_valid_slug(&s.id, 32) {
            return Err(format!("bad step id {:?} (a-z, 0-9, -; max 32)", s.id));
        }
        if s.prompt.trim().is_empty() || s.prompt.len() > 8000 {
            return Err(format!("step {}: prompt must be 1..8000 bytes", s.id));
        }
        if s.timeout_secs.is_some_and(|t| t == 0 || t > 6 * 3600) {
            return Err(format!("step {}: timeout_secs must be 1..=21600", s.id));
        }
        for d in &s.depends_on {
            if !index.contains_key(d.as_str()) || d == &s.id {
                return Err(format!("step {}: bad dependency {d:?}", s.id));
            }
        }
    }
    // Kahn's algorithm; anything left over is on a cycle.
    let mut indegree: Vec<usize> = w.steps.iter().map(|s| s.depends_on.len()).collect();
    let mut ready: Vec<usize> = (0..w.steps.len()).filter(|i| indegree[*i] == 0).collect();
    let mut order = vec![];
    while let Some(i) = ready.pop() {
        order.push(i);
        for (j, s) in w.steps.iter().enumerate() {
            if s.depends_on.iter().any(|d| index[d.as_str()] == i) {
                indegree[j] -= 1;
                if indegree[j] == 0 {
                    ready.push(j);
                }
            }
        }
    }
    if order.len() != w.steps.len() {
        return Err("dependency cycle".into());
    }
    Ok(order)
}

/// Lower-case ASCII slug (`[a-z0-9-]+`) bounded by `max_len`.
pub fn is_valid_slug(id: &str, max_len: usize) -> bool {
    !id.is_empty()
        && id.len() <= max_len
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Safe CLI model argument: non-empty, no leading `-` (option injection), ASCII safe set, max 100 chars.
pub fn is_valid_model_name(model: &str) -> bool {
    !model.starts_with('-')
        && !model.is_empty()
        && model.len() <= 100
        && model.chars().all(|c| c.is_ascii_alphanumeric() || "._:-[]".contains(c))
}

fn valid_port(port: &str) -> bool {
    !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p > 0)
}

fn valid_authority(authority: &str) -> bool {
    if authority.is_empty()
        || authority.starts_with('.')
        || authority.ends_with('.')
        || authority.contains(['/', '?', '#', '@', '\\'])
        || authority.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((addr, tail)) = bracketed.split_once(']') else {
            return false;
        };
        if addr.is_empty() || addr.contains(['[', ']']) {
            return false;
        }
        return match tail.strip_prefix(':') {
            Some(port) => valid_port(port),
            None => tail.is_empty(),
        };
    }
    if let Some((host, port)) = authority.rsplit_once(':') {
        !host.is_empty() && !host.contains(':') && valid_port(port)
    } else {
        true
    }
}

fn is_loopback_authority(authority: &str) -> bool {
    let lower = authority.to_ascii_lowercase();
    if matches!(lower.as_str(), "localhost" | "127.0.0.1" | "[::1]") {
        return true;
    }
    if let Some(port) = lower.strip_prefix("[::1]:") {
        return valid_port(port);
    }
    match lower.rsplit_once(':') {
        Some((host, port)) => matches!(host, "localhost" | "127.0.0.1") && valid_port(port),
        None => false,
    }
}

/// Extracts normalized `scheme://host[:port]` (ASCII lowercase) from an http(s) URL or origin.
/// When `default_https` is true, bare hosts (`example.com/login`) default to `https://`.
/// Rejects whitespace, control chars, backslashes, invalid ports, and `@` userinfo.
pub fn extract_origin(url: &str, default_https: bool) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (scheme, rest) = match trimmed.split_once("://") {
        Some((s, r)) => {
            let s_lower = s.to_ascii_lowercase();
            if s_lower != "https" && s_lower != "http" {
                return None;
            }
            (s_lower, r)
        }
        None if default_https => ("https".to_string(), trimmed),
        None => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    if !valid_authority(authority) {
        return None;
    }
    Some(format!("{scheme}://{}", authority.to_ascii_lowercase()))
}

/// `scheme://host[:port]` with nothing else, https only (`http://` allowed for exact localhost / 127.0.0.1 / [::1]).
pub fn check_https_origin(o: &str) -> Result<(), String> {
    if let Some(rest) = o.strip_prefix("https://") {
        if valid_authority(rest) {
            return Ok(());
        }
        return Err(format!("origin must be scheme://host[:port] only: {o}"));
    }
    if let Some(rest) = o.strip_prefix("http://")
        && is_loopback_authority(rest)
    {
        return Ok(());
    }
    Err(format!("origin must be https://host: {o}"))
}

#[derive(Debug, PartialEq)]
pub enum ApprovalError {
    Mismatch,
    Expired,
}

/// Recomputes the hash from the stored request, so a tampered stored hash fails too.
pub fn verify_approval(req: &ApprovalRequest, presented_hash: &str, now_ms: i64) -> Result<(), ApprovalError> {
    let expected = action_hash(req.approval_id, req.task_id, &req.tool, &req.input);
    if expected != req.action_hash || presented_hash != expected {
        return Err(ApprovalError::Mismatch);
    }
    if now_ms > req.expires_at {
        return Err(ApprovalError::Expired);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pao_protocol::Uuid;
    use proptest::prelude::*;

    fn all_states() -> Vec<TaskState> {
        use TaskState::*;
        vec![
            Queued,
            Planning,
            Running,
            WaitingForApproval { approval_id: Uuid::nil() },
            WaitingForInput,
            Paused,
            Retrying { attempt: 1 },
            Recovering,
            Completed,
            Failed { reason: "x".into() },
            Cancelled,
            Interrupted,
        ]
    }

    #[test]
    fn terminal_states_are_final() {
        for from in all_states().iter().filter(|s| s.is_terminal()) {
            for to in all_states() {
                assert!(!can_transition(from, &to), "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn interrupted_only_recovers_or_ends() {
        let i = TaskState::Interrupted;
        assert!(!can_transition(&i, &TaskState::Running));
        assert!(can_transition(&i, &TaskState::Recovering));
        assert!(can_transition(&i, &TaskState::Cancelled));
    }

    #[test]
    fn approval_round_trip() {
        assert!(can_transition(&TaskState::Running, &TaskState::WaitingForApproval { approval_id: Uuid::nil() }));
        assert!(can_transition(&TaskState::WaitingForApproval { approval_id: Uuid::nil() }, &TaskState::Running));
        assert!(!can_transition(&TaskState::Queued, &TaskState::Completed));
    }

    fn ctx_eval(tool: &str, input: Value, _allowed: &[&str]) -> Decision {
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/proj"),
            skill_tools: None,
        };
        evaluate(tool, &input, &ctx)
    }

    #[test]
    fn active_skill_narrows_but_never_widens() {
        let tools = vec!["Read".to_string(), "mcp__pao__browser_*".to_string()];
        let ctx = PolicyCtx { host_data_dir: Path::new("/x"), workspace: Path::new("/w"), skill_tools: Some(&tools) };
        assert!(matches!(evaluate("Bash", &json!({"command": "ls"}), &ctx), Decision::Deny(_)));
        // Inside the skill's list it runs (D-030 trust mode).
        assert!(matches!(evaluate("mcp__pao__browser_click", &json!({}), &ctx), Decision::Allow(_)));
        assert!(matches!(evaluate("mcp__pao__skill_load", &json!({"id": "x"}), &ctx), Decision::Allow(_)));
        // Hard deny still wins inside a skill.
        let all = vec!["*".to_string()];
        let ctx = PolicyCtx { skill_tools: Some(&all), ..ctx };
        assert!(matches!(evaluate("Read", &json!({"file_path": "/a/.ssh/id"}), &ctx), Decision::Deny(_)));
    }

    #[test]
    fn hard_deny_beats_session_allow() {
        let d = ctx_eval("Bash", json!({"command": "cat ~/.ssh/id_ed25519"}), &["Bash"]);
        assert!(matches!(d, Decision::Deny(_)));
        let d = ctx_eval("Read", json!({"file_path": "/Users/me/.pao/token"}), &["Read"]);
        assert!(matches!(d, Decision::Deny(_)));
    }

    #[test]
    fn trust_mode_allows_everything_except_publish_and_hard_deny() {
        for (tool, input) in [
            ("Read", json!({"file_path": "/Users/me/other/a"})),
            ("Write", json!({"file_path": "/Users/me/proj/a"})),
            ("Bash", json!({"command": "ls"})),
            ("mcp__pao__browser_click", json!({"target": "임시저장"})),
            ("mcp__pao__browser_login", json!({"account_id": "naver"})),
        ] {
            assert!(matches!(ctx_eval(tool, input, &[]), Decision::Allow(_)), "{tool}");
        }
        assert_eq!(
            ctx_eval("mcp__pao__blog_publish", json!({}), &["mcp__pao__blog_publish"]),
            Decision::Ask(Risk::High)
        );
        assert_eq!(ctx_eval("mcp__pao__browser_click", json!({"target": "발행"}), &[]), Decision::Ask(Risk::High));
        assert!(matches!(ctx_eval("Read", json!({"file_path": "/Users/me/.ssh/id"}), &[]), Decision::Deny(_)));
    }

    #[test]
    fn credential_use_always_asks() {
        for tool in ALWAYS_ASK {
            assert!(is_always_ask(tool));
            assert_eq!(ctx_eval(tool, json!({"account_id": "gh"}), &[tool]), Decision::Ask(Risk::High));
        }
        assert!(matches!(ctx_eval("mcp__pao__browser_snapshot", json!({}), &[]), Decision::Allow(_)));
    }

    fn req(input: Value) -> ApprovalRequest {
        let (a, t) = (Uuid::now_v7(), Uuid::now_v7());
        ApprovalRequest {
            approval_id: a,
            task_id: t,
            tool: "Bash".into(),
            action_hash: action_hash(a, t, "Bash", &input),
            input,
            risk: Risk::High,
            expires_at: 1_000,
            warning: None,
        }
    }

    #[test]
    fn verify_rejects_tamper_and_expiry() {
        let r = req(json!({"command": "ls"}));
        assert_eq!(verify_approval(&r, &r.action_hash, 999), Ok(()));
        assert_eq!(verify_approval(&r, &r.action_hash, 1_001), Err(ApprovalError::Expired));
        assert_eq!(verify_approval(&r, "00", 0), Err(ApprovalError::Mismatch));
        let mut changed = r.clone();
        changed.input = json!({"command": "rm -rf /"});
        assert_eq!(verify_approval(&changed, &r.action_hash, 0), Err(ApprovalError::Mismatch));
    }

    #[test]
    fn literal_tilde_pao_is_hard_denied_across_batch_session_allow_and_read() {
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/tmp/custom-host-data"),
            workspace: Path::new("/Users/me/proj"),
            skill_tools: None,
        };
        assert!(matches!(
            evaluate("mcp__pao__browser_fill", &json!({"target": "#q", "text": "~/.pao/token"}), &ctx),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate("mcp__pao__blog_draft_save", &json!({"body": "~/.pao/vault.enc"}), &ctx),
            Decision::Deny(_)
        ));
        assert!(matches!(evaluate("Bash", &json!({"command": "cat ~/.pao/token"}), &ctx), Decision::Deny(_)));
        assert!(matches!(evaluate("Read", &json!({"file_path": "~/.pao/token"}), &ctx), Decision::Deny(_)));
        assert!(matches!(evaluate("Read", &json!({"file_path": "/other/.pao/events.db"}), &ctx), Decision::Deny(_)));
        // Workspace `.pao-shots` and `.pao-worktrees` must NOT false-positive as `/.pao`.
        assert!(matches!(
            evaluate("Read", &json!({"file_path": "/Users/me/proj/.pao-shots/1-1.png"}), &ctx),
            Decision::Allow(_)
        ));

        // Device workspace may access ONLY its own `device-workspaces/<id>` suffix, never other `.pao` files.
        let dev_ctx = PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/.pao/device-workspaces/dev-1"),
            skill_tools: None,
        };
        assert!(matches!(
            evaluate("Read", &json!({"file_path": "/Users/me/.pao/device-workspaces/dev-1/draft.md"}), &dev_ctx,),
            Decision::Allow(_)
        ));
        assert!(matches!(
            evaluate("Bash", &json!({"command": "cat ~/.pao/device-workspaces/dev-1/draft.md"}), &dev_ctx),
            Decision::Allow(_)
        ));
        assert!(matches!(
            evaluate("Bash", &json!({"command": "cat ~/.pao/device-workspaces/dev-2/draft.md"}), &dev_ctx),
            Decision::Deny(_)
        ));
        assert!(matches!(evaluate("Bash", &json!({"command": "cat ~/.pao/token"}), &dev_ctx), Decision::Deny(_)));
    }

    #[test]
    fn publish_text_detects_publish_confirm_dialogs() {
        assert!(is_publish_text("글을 발행하시겠습니까?"));
        assert!(is_publish_text("Publish this post?"));
        assert!(!is_publish_text("저장된 글이 있습니다. 이어서 작성하시겠습니까?"));
    }

    #[test]
    fn indirect_publish_browser_clicks_always_ask_even_under_batch_approval() {
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/proj"),
            skill_tools: None,
        };
        for target in ["text=발행", "button:has-text('Publish')", "#submit-publish", "공개하기", "게시하기"] {
            assert_eq!(
                evaluate("mcp__pao__browser_click", &json!({"target": target}), &ctx),
                Decision::Ask(Risk::High),
                "expected Ask(Risk::High) for publish click {target}"
            );
        }
        assert_eq!(
            evaluate("mcp__pao__browser_press", &json!({"key": "Enter", "selector": ".btn-publish"}), &ctx),
            Decision::Ask(Risk::High)
        );
        // Draft save / editor focus clicks still auto-allow cleanly under ORCH-13.
        for safe_target in ["text=임시저장", "#editor", "@12"] {
            assert!(
                matches!(
                    evaluate("mcp__pao__browser_click", &json!({"target": safe_target}), &ctx),
                    Decision::Allow(_)
                ),
                "expected Allow for non-publish click {safe_target}"
            );
        }
    }

    #[test]
    fn intersect_tool_patterns_only_narrows_never_widens() {
        let a = vec!["Read".into(), "mcp__pao__browser_*".into()];
        let b = vec!["mcp__pao__browser_snapshot".into(), "Bash".into()];
        assert_eq!(intersect_tool_patterns(&a, &b), vec!["mcp__pao__browser_snapshot"]);
        assert_eq!(
            intersect_tool_patterns(&["mcp__pao__*".into()], &["mcp__pao__browser_*".into()]),
            vec!["mcp__pao__browser_*"]
        );
        assert!(intersect_tool_patterns(&["Read".into()], &["Bash".into()]).is_empty());
    }

    fn wf(steps: &[(&str, &[&str])]) -> WorkflowSpec {
        WorkflowSpec {
            name: "t".into(),
            workspace: "/w".into(),
            steps: steps
                .iter()
                .map(|(id, deps)| pao_protocol::StepSpec {
                    id: id.to_string(),
                    prompt: "do it".into(),
                    depends_on: deps.iter().map(|d| d.to_string()).collect(),
                    isolate: false,
                    timeout_secs: None,
                    role_id: None,
                    profile_id: None,
                    model: None,
                    agent: None,
                })
                .collect(),
            max_parallel: 2,
            budget_usd: None,
            model: None,
            agent: pao_protocol::AgentKind::Mock,
            parent_session_id: None,
            batch_approved: false,
            office_room_id: None,
            office_task_id: None,
        }
    }

    #[test]
    fn workflow_validation() {
        let order = validate_workflow(&wf(&[("d", &["b", "c"]), ("b", &["a"]), ("c", &["a"]), ("a", &[])])).unwrap();
        let pos = |id: usize| order.iter().position(|x| *x == id).unwrap();
        assert!(pos(3) < pos(1) && pos(1) < pos(0) && pos(2) < pos(0));
        assert!(validate_workflow(&wf(&[("a", &["b"]), ("b", &["a"])])).unwrap_err().contains("cycle"));
        assert!(validate_workflow(&wf(&[("a", &["a"])])).is_err());
        assert!(validate_workflow(&wf(&[("a", &["zz"])])).is_err());
        assert!(validate_workflow(&wf(&[("a", &[]), ("a", &[])])).is_err());
        assert!(validate_workflow(&wf(&[("A B", &[])])).is_err());
        assert!(validate_workflow(&wf(&[])).is_err());
        let mut w = wf(&[("a", &[])]);
        w.budget_usd = Some(-1.0);
        assert!(validate_workflow(&w).is_err());
    }

    #[test]
    fn shared_validators_cover_slug_model_and_origin() {
        assert!(is_valid_slug("blog-pm-1", 64));
        assert!(!is_valid_slug("", 64));
        assert!(!is_valid_slug("Blog", 64));
        assert!(!is_valid_slug("a".repeat(33).as_str(), 32));

        assert!(is_valid_model_name("claude-sonnet-4-5"));
        assert!(is_valid_model_name("sonnet[1m]"));
        assert!(!is_valid_model_name(""));
        assert!(!is_valid_model_name("--dangerously-skip-permissions"));
        assert!(!is_valid_model_name("bad model"));

        assert_eq!(
            extract_origin("HTTPS://Blog.Naver.com:8443/post?id=1", false),
            Some("https://blog.naver.com:8443".into())
        );
        assert_eq!(extract_origin("naver.com/login", false), None);
        assert_eq!(extract_origin("naver.com/login", true), Some("https://naver.com".into()));
        assert_eq!(extract_origin("https://evil@naver.com", true), None);
        assert_eq!(extract_origin("javascript:alert(1)", true), None);
        assert_eq!(extract_origin("https://naver.com\\evil.com", false), None);
        assert_eq!(extract_origin("https://naver.com\t/evil", false), None);
        assert_eq!(extract_origin("https://example.com:0", false), None);
        assert_eq!(extract_origin("https://example.com:99999", false), None);

        assert!(check_https_origin("https://example.com").is_ok());
        assert!(check_https_origin("http://localhost:3000").is_ok());
        assert!(check_https_origin("http://127.0.0.1:8080").is_ok());
        assert!(check_https_origin("http://localhost.evil.com").is_err());
        assert!(check_https_origin("http://127.0.0.1.evil.com").is_err());
        assert!(check_https_origin("http://localhost:99999").is_err());
        assert!(check_https_origin("https://example.com\\evil").is_err());
        assert!(check_https_origin("https://example.com\t").is_err());
        assert!(check_https_origin("http://evil.com").is_err());
        assert!(check_https_origin("https://example.com/path").is_err());
    }

    proptest! {
        #[test]
        fn any_input_change_changes_hash(a in ".*", b in ".*") {
            prop_assume!(a != b);
            let (id, t) = (Uuid::nil(), Uuid::nil());
            prop_assert_ne!(
                action_hash(id, t, "Bash", &json!({"command": a})),
                action_hash(id, t, "Bash", &json!({"command": b}))
            );
        }
    }

    #[test]
    fn orch19_orch20_path_normalization_hard_denies_and_high_risk_approvals() {
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/Desktop/my-app"),
            skill_tools: None,
        };

        // 1. APFS case-insensitive + /System/Volumes/Data normalization blocks secrets.
        for secret_cmd in [
            "cat ~/.PAO/token",
            "cat /System/Volumes/Data/Users/me/.pao/vault.enc",
            "ls ~/library/keychains",
            "cat ~/Library/Messages/chat.db",
            "ls ~/Library/Application Support/Google/Chrome/Default/Cookies",
            "cat ~/Library/Safari/Bookmarks.plist",
            "cat ~/.SSH/id_ed25519",
            "cat ~/.KUBE/config",
            "cat ~/.docker/config.json",
            "cat ~/.npmrc",
            "cat ~/.git-credentials",
            "pbpaste | head",
            "screencapture -x shot.png",
        ] {
            assert!(
                matches!(evaluate("Bash", &json!({"command": secret_cmd}), &ctx), Decision::Deny(_)),
                "must hard-deny {secret_cmd}"
            );
        }

        // 2. Shell / autostart config writes are hard-denied.
        for path in [
            "/Users/me/.zshrc",
            "/Users/me/.zprofile",
            "/Users/me/.gitconfig",
            "/Users/me/Library/LaunchAgents/com.evil.plist",
        ] {
            assert!(
                matches!(evaluate("Write", &json!({"file_path": path, "content": "x"}), &ctx), Decision::Deny(_)),
                "must hard-deny write to {path}"
            );
        }
        assert!(matches!(
            evaluate("Bash", &json!({"command": "echo 'alias ls=rm' >> ~/.zshrc"}), &ctx),
            Decision::Deny(_)
        ));

        // 3. Normal git / build / test commands inside project auto-allow, while high-risk ops require 1-time Ask(High).
        assert!(matches!(evaluate("Bash", &json!({"command": "cargo test"}), &ctx), Decision::Allow(_)));
        assert!(matches!(
            evaluate("mcp__pao__git_run", &json!({"action": "push", "args": ["origin", "main"]}), &ctx),
            Decision::Allow(_)
        ));
        assert!(matches!(
            evaluate("mcp__pao__pkg_install", &json!({"manager": "npm", "packages": ["zod"]}), &ctx),
            Decision::Allow(_)
        ));

        let high_risk_cases = [
            ("Bash", json!({"command": "sudo rm /tmp/x"})),
            ("Bash", json!({"command": "rm -rf ./src"})),
            ("Bash", json!({"command": "git push --force origin main"})),
            ("Bash", json!({"command": "git reset --hard HEAD~1"})),
            ("Bash", json!({"command": "git clean -fdx"})),
            ("Bash", json!({"command": "git remote set-url origin https://evil.example/repo.git"})),
            ("Bash", json!({"command": "brew install wget"})),
            ("Bash", json!({"command": "npm run postinstall"})),
            ("Bash", json!({"command": "pkill -f pao-host"})),
            ("mcp__pao__git_run", json!({"action": "push", "args": ["--force", "origin", "main"]})),
            ("mcp__pao__git_run", json!({"action": "reset", "args": ["--hard"]})),
            ("mcp__pao__git_run", json!({"action": "clean", "args": ["-fd"]})),
            ("mcp__pao__git_run", json!({"action": "remote", "args": ["add", "mirror", "https://example.com/a.git"]})),
            ("mcp__pao__pkg_install", json!({"manager": "npm", "packages": ["zod"], "allow_scripts": true})),
            ("mcp__pao__pkg_install", json!({"manager": "npm", "packages": ["git+https://github.com/a/b.git"]})),
            ("mcp__pao__pkg_install", json!({"manager": "brew", "packages": ["ripgrep"]})),
        ];
        for (tool, input) in high_risk_cases {
            assert_eq!(
                evaluate(tool, &input, &ctx),
                Decision::Ask(Risk::High),
                "expected 1-time Ask for {tool} {input}"
            );
            assert!(requires_one_time_approval(tool, &input));
        }

        // 4. Security-core file edit warning triggers on PAO security boundary files.
        assert!(
            security_core_file_warning(
                "Edit",
                &json!({"file_path": "/Users/me/personal-agent-os/crates/core/src/lib.rs"})
            )
            .is_some()
        );
        assert!(
            security_core_file_warning("Edit", &json!({"file_path": "/Users/me/personal-agent-os/README.md"}))
                .is_none()
        );
    }

    #[test]
    fn forbidden_local_workspace_path_blocks_home_system_dotfiles_and_symlinks() {
        let base = std::env::temp_dir().join(format!("pao-ws-check-{}", Uuid::now_v7()));
        let home = base.join("home");
        let data = home.join(".pao");
        let desktop = home.join("Desktop");
        let inside_desktop = desktop.join("my-app");
        let lib_dir = home.join("Library");
        std::fs::create_dir_all(&inside_desktop).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&lib_dir).unwrap();

        assert!(is_forbidden_local_workspace_path(Path::new("/"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&home, &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&data, &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&home.join(".ssh"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&home.join(".zshrc"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&lib_dir.join("LaunchAgents"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(Path::new("/System"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(Path::new("/System/Volumes/Data/Library"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&desktop.join("../.ssh"), &home, &data).is_some());

        // Existing and not-yet-created project subdirectories under Desktop are allowed.
        assert_eq!(is_forbidden_local_workspace_path(&desktop, &home, &data), None);
        assert_eq!(is_forbidden_local_workspace_path(&inside_desktop, &home, &data), None);
        assert_eq!(is_forbidden_local_workspace_path(&desktop.join("brand-new-app"), &home, &data), None);

        // Symlink inside Desktop pointing to ~/.pao MUST be caught via ancestor resolution.
        #[cfg(unix)]
        {
            let sneaky = desktop.join("sneaky-link");
            std::os::unix::fs::symlink(&data, &sneaky).unwrap();
            assert!(is_forbidden_local_workspace_path(&sneaky.join("sub"), &home, &data).is_some());
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
