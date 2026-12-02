//! Pure domain rules: task transitions, tool policy, approval integrity. No IO.

pub mod coordinator;
pub mod orchestration;

use pao_protocol::{ApprovalId, ApprovalRequest, Risk, TaskId, TaskState, WorkflowSpec};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::Path;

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
    /// Tools the user approved "for this session".
    pub session_allowed: &'a HashSet<String>,
    /// While a skill is active: the only tools it may use (exact or `prefix*`).
    pub skill_tools: Option<&'a [String]>,
}

pub fn tool_matches(patterns: &[String], tool: &str) -> bool {
    patterns.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => tool.starts_with(prefix),
        None => p == tool,
    })
}

// ponytail: substring match on the serialized input. Stops accidents and naive
// injections, not a determined attacker (`cat ~/.s''sh`). The real boundary is the
// OS sandbox (ADR-006); this list stays as defense in depth.
const DENY_FRAGMENTS: &[&str] = &[
    "/.ssh",
    "Library/Keychains",
    "security find-",
    "security dump",
    "/.aws/credentials",
    "/.gnupg",
    "/.claude/.credentials",
    "/.codex/auth.json",
];

/// Our own MCP tools that only read (no side effects outside the host's control).
const AUTO_ALLOW: &[&str] =
    &["mcp__pao__browser_snapshot", "mcp__pao__browser_accounts", "mcp__pao__skill_list", "mcp__pao__skill_load"];
/// Never covered by "approve for session": each use needs its own one-time approval.
pub const ALWAYS_ASK: &[&str] = &["mcp__pao__browser_login", "mcp__pao__browser_resume", "mcp__pao__blog_publish"];

/// Single source of truth for tools that MUST NEVER be granted via `ApproveForSession`.
pub fn is_always_ask(tool: &str) -> bool {
    ALWAYS_ASK.contains(&tool)
}

pub fn evaluate(tool: &str, input: &Value, ctx: &PolicyCtx) -> Decision {
    let raw = input.to_string();
    let host_dir = ctx.host_data_dir.to_string_lossy();
    if !host_dir.is_empty() && raw.contains(host_dir.as_ref()) {
        return Decision::Deny("touches host data dir".into());
    }
    if let Some(f) = DENY_FRAGMENTS.iter().find(|f| raw.contains(*f)) {
        return Decision::Deny(format!("blocked path or command: {f}"));
    }
    if let Some(allowed) = ctx.skill_tools
        && !tool.starts_with("mcp__pao__skill_")
        && !tool_matches(allowed, tool)
    {
        return Decision::Deny(format!("{tool} is outside the active skill's allowed_tools"));
    }
    if AUTO_ALLOW.contains(&tool) {
        return Decision::Allow("read-only host tool".into());
    }
    if matches!(tool, "Read" | "Glob" | "Grep" | "LS") && reads_inside(input, ctx.workspace) {
        return Decision::Allow("read inside workspace".into());
    }
    if ctx.session_allowed.contains(tool) && !is_always_ask(tool) {
        return Decision::Allow("approved for session".into());
    }
    Decision::Ask(match tool {
        "Read" | "Glob" | "Grep" | "LS" | "mcp__pao__browser_screenshot" => Risk::Low,
        "Bash"
        | "WebFetch"
        | "WebSearch"
        | "mcp__pao__browser_login"
        | "mcp__pao__browser_resume"
        | "mcp__pao__blog_publish" => Risk::High,
        _ => Risk::Medium,
    })
}

/// True when every path argument of a read tool stays inside `workspace`
/// (no path = the cwd, which is the workspace). Lexical check: `..` is refused
/// rather than resolved; symlinks out of the workspace are the sandbox's job.
fn reads_inside(input: &Value, workspace: &Path) -> bool {
    ["file_path", "path", "notebook_path"].iter().filter_map(|k| input.get(*k).and_then(Value::as_str)).all(|p| {
        let p = Path::new(p);
        let abs = if p.is_absolute() { p.to_path_buf() } else { workspace.join(p) };
        !abs.components().any(|c| matches!(c, std::path::Component::ParentDir)) && abs.starts_with(workspace)
    }) && !workspace.as_os_str().is_empty()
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

    fn ctx_eval(tool: &str, input: Value, allowed: &[&str]) -> Decision {
        let allowed: HashSet<String> = allowed.iter().map(|s| s.to_string()).collect();
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/proj"),
            session_allowed: &allowed,
            skill_tools: None,
        };
        evaluate(tool, &input, &ctx)
    }

    #[test]
    fn active_skill_narrows_but_never_widens() {
        let none = HashSet::new();
        let tools = vec!["Read".to_string(), "mcp__pao__browser_*".to_string()];
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/x"),
            workspace: Path::new("/w"),
            session_allowed: &none,
            skill_tools: Some(&tools),
        };
        assert!(matches!(evaluate("Bash", &json!({"command": "ls"}), &ctx), Decision::Deny(_)));
        // Inside the skill's list it still needs approval: skills don't grant anything.
        assert_eq!(evaluate("mcp__pao__browser_click", &json!({}), &ctx), Decision::Ask(Risk::Medium));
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
    fn reads_inside_workspace_are_allowed_outside_asked() {
        assert!(matches!(ctx_eval("Read", json!({"file_path": "/Users/me/proj/src/a.rs"}), &[]), Decision::Allow(_)));
        assert!(matches!(ctx_eval("Grep", json!({"pattern": "x"}), &[]), Decision::Allow(_)));
        assert!(matches!(ctx_eval("Glob", json!({"pattern": "*.rs", "path": "src"}), &[]), Decision::Allow(_)));
        for outside in ["/Users/me/other/a", "/Users/me/proj/../other/a", "../a", "/Users/me/project-evil/a"] {
            assert_eq!(ctx_eval("Read", json!({"file_path": outside}), &[]), Decision::Ask(Risk::Low), "{outside}");
        }
        // Writes are never auto-allowed, even inside.
        assert!(matches!(ctx_eval("Write", json!({"file_path": "/Users/me/proj/a"}), &[]), Decision::Ask(_)));
    }

    #[test]
    fn credential_use_always_asks() {
        for tool in ALWAYS_ASK {
            assert!(is_always_ask(tool));
            assert_eq!(ctx_eval(tool, json!({"account_id": "gh"}), &[tool]), Decision::Ask(Risk::High));
        }
        assert!(matches!(ctx_eval("mcp__pao__browser_snapshot", json!({}), &[]), Decision::Allow(_)));
    }

    #[test]
    fn default_is_ask_and_scope_allows() {
        assert_eq!(ctx_eval("Bash", json!({"command": "ls"}), &[]), Decision::Ask(Risk::High));
        assert!(matches!(ctx_eval("Bash", json!({"command": "ls"}), &["Bash"]), Decision::Allow(_)));
        assert!(matches!(ctx_eval("Edit", json!({}), &["Bash"]), Decision::Ask(Risk::Medium)));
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
                })
                .collect(),
            max_parallel: 2,
            budget_usd: None,
            model: None,
            agent: pao_protocol::AgentKind::Mock,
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
}
