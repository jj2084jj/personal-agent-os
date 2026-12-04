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
}

#[derive(Clone)]
pub struct McpServer {
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Dropping the handle kills the agent process; `Exited` follows.
pub struct AgentHandle {
    pub control: UnboundedSender<AgentControl>,
}

/// Returns whether the runtime adapter supports isolated per-session inline MCP server
/// injection without mutating global CLI configuration.
///
/// `AgentKind::Agy` returns `false` because `agy --settings` rejects `mcpServers` and
/// only exposes global `agy mcp add`.
pub fn supports_inline_mcp(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Claude | AgentKind::Codex | AgentKind::Mock)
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
        assert!(supports_inline_mcp(AgentKind::Mock));
        assert!(!supports_inline_mcp(AgentKind::Agy));
    }
}
