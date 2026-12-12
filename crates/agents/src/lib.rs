//! AI CLI & Direct/Local API adapters. Each normalizes its stream into
//! `AgentEvent`s. The host answers every tool permission request.

mod agy;
pub mod api;
mod claude;
mod codex;
mod mock;
pub mod probe;
pub mod providers;

pub use probe::ProviderProbeResult;
pub use providers::{
    AuthorQuotaState, BillingMode, CapabilityFlags, ConnectionProfile, DataEgressPolicy, ModelCatalogEntry,
    ModelVerificationState, ProviderError, ProviderKind, ProviderRegistry, ProviderRejectionReason,
    ProviderSelectionRequest, RolloutStage, RuntimeKind, SelectedProvider,
};

use pao_protocol::AgentKind;
use serde_json::Value;
use std::path::PathBuf;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    Attached {
        resume_token: Option<String>,
    },
    TextDelta(String),
    Message(String),
    ToolStarted {
        call_id: String,
        name: String,
        input: Value,
    },
    ToolFinished {
        call_id: String,
        ok: bool,
        output: String,
    },
    /// The agent is blocked until the host sends `AgentControl::Respond` with this `native_id`.
    ApprovalRequested {
        native_id: String,
        tool: String,
        input: Value,
    },
    Usage {
        input_tokens: u64,
        output_tokens: u64,
        cost_usd: Option<f64>,
    },
    TurnEnded {
        ok: bool,
        error: Option<String>,
    },
    Exited {
        code: Option<i32>,
    },
}

#[derive(Debug)]
pub enum AgentControl {
    Send(String),
    Respond { native_id: String, allow: bool, input: Value, reason: String },
}

/// Role/content pair used for cross-provider context handoff (`ADR-028`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// Configuration for `RuntimeKind::DirectApi` / `RuntimeKind::LocalApi` sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectApiConfig {
    pub provider: ProviderKind,
    pub endpoint: String,
    pub api_key: Option<String>,
}

pub struct StartSpec {
    pub kind: AgentKind,
    pub model: Option<String>,
    pub workspace: PathBuf,
    pub resume_token: Option<String>,
    /// Path to the `claude` binary.
    pub claude_bin: PathBuf,
    /// Path to the `agy` (Antigravity CLI) binary.
    pub agy_bin: PathBuf,
    /// Path to the `codex` binary.
    pub codex_bin: PathBuf,
    /// Extra paths the agent's shell must not read (e.g. the host data dir).
    pub deny_read: Vec<PathBuf>,
    /// The host's MCP server (browser/account/skill tools), if enabled.
    pub mcp: Option<McpServer>,
    /// Appended to the agent's system prompt (the skill index + optional handoff context).
    pub append_system_prompt: Option<String>,
    /// When set, executes through the Host-mediated Direct/Local HTTP API adapter (`ADR-028`).
    pub api: Option<DirectApiConfig>,
    /// Recent conversation history handed off when switching across providers (`ADR-028`).
    pub handoff_messages: Vec<ChatMessage>,
    /// Allow sandboxed writes inside the session workspace (Owner desktop sessions with write-capable roles).
    pub workspace_write: bool,
    /// Extra host directories outside the workspace where sandboxed writes/cleanup are permitted
    /// (configured by the user in `AI 관리 → 기기` HostPolicy).
    pub extra_writable_dirs: Vec<PathBuf>,
}

#[derive(Clone)]
pub struct McpServer {
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// External HTTP MCP server loaded from `<PAO_HOME>/mcp_servers.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtraHttpMcp {
    pub name: String,
    pub url: String,
    pub bearer: Option<String>,
}

/// Reads optional `<PAO_HOME>/mcp_servers.json` (`{ "clipflow": { "url": "...", "bearer": "cf_live_..." } }`)
/// so Claude, Agy, and Codex sessions automatically receive user-registered HTTP MCP servers.
pub(crate) fn load_extra_http_mcps(mcp: &McpServer) -> Vec<ExtraHttpMcp> {
    let Some((_, pao_home)) = mcp.env.iter().find(|(k, _)| k == "PAO_HOME") else {
        return Vec::new();
    };
    let path = PathBuf::from(pao_home).join("mcp_servers.json");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, cfg) in map {
        if name == "pao"
            || name.is_empty()
            || name.len() > 64
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            continue;
        }
        let Some(url) = cfg.get("url").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            continue;
        }
        let bearer =
            cfg.get("bearer").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        out.push(ExtraHttpMcp { name, url: url.to_string(), bearer });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Dropping the handle kills the agent process; `Exited` follows.
pub struct AgentHandle {
    pub control: UnboundedSender<AgentControl>,
}

/// Environment variables stripped from spawned CLI agent processes (`ORCH-20`).
pub const SENSITIVE_ENV_VARS: &[&str] = &[
    "SSH_AUTH_SOCK",
    "GPG_AGENT_INFO",
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "NPM_TOKEN",
    "PAO_TOKEN",
    "CARGO_REGISTRY_TOKEN",
    "PYPI_TOKEN",
    "TWINE_PASSWORD",
    "DOCKER_AUTH_CONFIG",
];

/// Environment variable prefixes stripped from spawned CLI agent processes (`ORCH-20`).
pub const SENSITIVE_ENV_PREFIXES: &[&str] = &["AWS_"];

/// Removes sensitive credentials/agent-socket variables before spawning child CLI processes (`ORCH-20`).
pub fn scrub_sensitive_env(cmd: &mut tokio::process::Command) {
    for key in SENSITIVE_ENV_VARS {
        cmd.env_remove(key);
    }
    for (k, _) in std::env::vars_os() {
        if let Some(s) = k.to_str()
            && SENSITIVE_ENV_PREFIXES.iter().any(|pref| s.starts_with(pref))
        {
            cmd.env_remove(s);
        }
    }
}

/// Default macOS sensitive paths passed into OS sandbox `denyRead` (`ORCH-20`).
pub fn default_sandbox_deny_read() -> Vec<String> {
    [
        "~/.ssh",
        "~/.aws",
        "~/.gnupg",
        "~/.kube",
        "~/.docker/config.json",
        "~/.npmrc",
        "~/.pypirc",
        "~/.netrc",
        "~/.git-credentials",
        "~/.claude",
        "~/.codex",
        "~/.pao/profiles",
        "~/Library/Keychains",
        "~/Library/Messages",
        "~/Library/Mail",
        "~/Library/Accounts",
        "~/Library/Cookies",
        "~/Library/Containers",
        "~/Library/Group Containers",
        "~/Library/Safari",
        "~/Library/Application Support/Google/Chrome",
        "~/Library/Application Support/Arc",
        "~/Library/Application Support/BraveSoftware",
        "~/Library/Application Support/Microsoft Edge",
        "~/Library/Application Support/Firefox",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// Returns whether the runtime adapter supports isolated per-session inline MCP server
/// injection without mutating global CLI configuration.
///
/// `AgentKind::Agy` injects an isolated per-session plugin directory via `--add-dir`.
pub fn supports_inline_mcp(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Claude | AgentKind::Codex | AgentKind::Agy | AgentKind::Mock)
}

/// Must be called inside a Tokio runtime.
pub fn start(spec: StartSpec, events: UnboundedSender<AgentEvent>) -> std::io::Result<AgentHandle> {
    let (tx, rx) = unbounded_channel();
    if spec.api.is_some() {
        api::spawn(spec, rx, events)?;
    } else {
        match spec.kind {
            AgentKind::Claude => claude::spawn(spec, rx, events)?,
            AgentKind::Agy => agy::spawn(spec, rx, events)?,
            AgentKind::Codex => codex::spawn(spec, rx, events)?,
            AgentKind::Mock => mock::spawn(spec, rx, events),
        }
    }
    Ok(AgentHandle { control: tx })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_inline_mcp_matches_runtime_capabilities() {
        assert!(supports_inline_mcp(AgentKind::Claude));
        assert!(supports_inline_mcp(AgentKind::Codex));
        assert!(supports_inline_mcp(AgentKind::Agy));
        assert!(supports_inline_mcp(AgentKind::Mock));
    }

    #[test]
    fn default_sandbox_deny_read_and_env_scrub_cover_orch20_secrets() {
        let deny = default_sandbox_deny_read();
        for required in [
            "~/.ssh",
            "~/Library/Keychains",
            "~/Library/Messages",
            "~/Library/Safari",
            "~/Library/Application Support/Google/Chrome",
            "~/Library/Application Support/Arc",
            "~/.pao/profiles",
            "~/.kube",
            "~/.docker/config.json",
            "~/.npmrc",
            "~/.git-credentials",
        ] {
            assert!(deny.iter().any(|p| p == required), "missing denyRead path {required}");
        }

        let mut cmd = tokio::process::Command::new("echo");
        scrub_sensitive_env(&mut cmd);
        let removed: Vec<String> = cmd
            .as_std()
            .get_envs()
            .filter(|&(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for var in SENSITIVE_ENV_VARS {
            assert!(removed.iter().any(|k| k == var), "missing scrubbed env var {var}");
        }
    }
}
