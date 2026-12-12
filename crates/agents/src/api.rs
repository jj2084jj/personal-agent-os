//! Host-mediated HTTP API adapter for `RuntimeKind::DirectApi` and `RuntimeKind::LocalApi` (`ADR-028`).
//!
//! Supports Anthropic Messages, OpenAI Chat Completions (and OpenAI-compatible Local APIs
//! such as Ollama / Raon), and Google Gemini `generateContent`, including a full multi-turn
//! tool-calling loop bridged to `pao-host mcp` (`mcp__pao__*`) and workspace tools (`Read`,
//! `Write`, `ListDir`, `Bash`) with host permission hooks (`ApprovalRequested` -> `Respond`).
//!
//! Security invariant (`POL-SEC-01`): API credentials are NEVER passed as CLI arguments;
//! `curl -K -` receives headers via stdin so secrets do not appear in process listings.

use crate::{AgentControl, AgentEvent, ChatMessage, DirectApiConfig, McpServer, ProviderKind, StartSpec};
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

const MAX_TOOL_ROUNDS: usize = 50;
const MAX_TOOL_OUTPUT_CHARS: usize = 60_000;
const BASH_TIMEOUT_SECS: u64 = 60;

static SEQ_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_seq() -> u64 {
    SEQ_COUNTER.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone)]
pub(crate) struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone)]
pub(crate) struct ToolResult {
    pub call_id: String,
    pub name: String,
    pub ok: bool,
    pub output: String,
}

pub(crate) struct ParsedApiResponse {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    /// Raw provider assistant payload preserved for exact multi-turn tool-call continuation
    /// (e.g., Gemini `thoughtSignature`, Anthropic `content` blocks, OpenAI `message`).
    pub raw_assistant_payload: Value,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

struct McpClient {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    tools: Vec<ToolDef>,
}

impl McpClient {
    async fn start(mcp: &McpServer, workspace: &Path) -> Result<Self, String> {
        let _ = std::fs::create_dir_all(workspace);
        let mut cmd = Command::new(&mcp.command);
        cmd.args(&mcp.args)
            .current_dir(workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for (k, v) in &mcp.env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().map_err(|e| format!("failed to spawn pao-host mcp: {e}"))?;
        let stdin = child.stdin.take().ok_or("mcp stdin unavailable")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("mcp stdout unavailable")?);
        let mut client = Self { _child: child, stdin, stdout, next_id: 1, tools: Vec::new() };
        let _ = client
            .rpc(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "pao-direct-api", "version": "0.1.0" }
                }),
            )
            .await;
        let listed = client.rpc("tools/list", json!({})).await?;
        if let Some(arr) = listed.get("tools").and_then(Value::as_array) {
            for item in arr {
                let Some(raw_name) = item.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let desc = item.get("description").and_then(Value::as_str).unwrap_or("").to_string();
                let schema = item
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                client.tools.push(ToolDef {
                    name: format!("mcp__pao__{raw_name}"),
                    description: desc,
                    parameters: schema,
                });
            }
        }
        Ok(client)
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let mut line = serde_json::to_string(&req).map_err(|e| format!("serialize mcp rpc: {e}"))?;
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await.map_err(|e| format!("write mcp stdin: {e}"))?;
        self.stdin.flush().await.map_err(|e| format!("flush mcp stdin: {e}"))?;

        let mut resp_line = String::new();
        let read_res = tokio::time::timeout(Duration::from_secs(120), self.stdout.read_line(&mut resp_line))
            .await
            .map_err(|_| format!("mcp `{method}` timed out after 120s"))?
            .map_err(|e| format!("read mcp stdout: {e}"))?;
        if read_res == 0 {
            return Err(format!("mcp server closed stdout during `{method}`"));
        }
        let val: Value =
            serde_json::from_str(resp_line.trim()).map_err(|e| format!("invalid mcp json response: {e}"))?;
        if let Some(err) = val.get("error") {
            let msg = err.get("message").and_then(Value::as_str).unwrap_or("mcp rpc error");
            return Err(msg.to_string());
        }
        Ok(val.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn call_tool(&mut self, raw_name: &str, arguments: Value) -> (bool, String) {
        match self.rpc("tools/call", json!({ "name": raw_name, "arguments": arguments })).await {
            Ok(res) => {
                let is_err = res.get("isError").and_then(Value::as_bool).unwrap_or(false);
                let text = res
                    .get("content")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|c| c.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_else(|| res.to_string());
                (!is_err, truncate_chars(&text, MAX_TOOL_OUTPUT_CHARS))
            }
            Err(e) => (false, truncate_chars(&e, MAX_TOOL_OUTPUT_CHARS)),
        }
    }
}

fn builtin_workspace_tools(workspace_write: bool) -> Vec<ToolDef> {
    let mut tools = vec![
        ToolDef {
            name: "Read".into(),
            description: "Read a UTF-8 text file inside the workspace (or allowed path).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path relative to workspace or absolute path" }
                },
                "required": ["file_path"]
            }),
        },
        ToolDef {
            name: "ListDir".into(),
            description: "List files and subdirectories in a directory inside the workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path (defaults to workspace root)" }
                }
            }),
        },
    ];
    if workspace_write {
        tools.push(ToolDef {
            name: "Write".into(),
            description: "Create or overwrite a UTF-8 text file inside the workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Destination file path relative to workspace or inside workspace" },
                    "content": { "type": "string", "description": "Full text content to write" }
                },
                "required": ["file_path", "content"]
            }),
        });
        tools.push(ToolDef {
            name: "Bash".into(),
            description: "Execute a shell command in the workspace directory (60s timeout).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" }
                },
                "required": ["command"]
            }),
        });
    }
    tools
}

fn resolve_workspace_path(workspace: &Path, raw: &str, deny_read: &[PathBuf]) -> Result<PathBuf, String> {
    let p = PathBuf::from(raw.trim());
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("path traversal (`..`) is not allowed".into());
    }
    let abs = if p.is_absolute() { p } else { workspace.join(&p) };
    let mut check = abs.clone();
    while !check.exists() {
        let Some(parent) = check.parent() else {
            break;
        };
        check = parent.to_path_buf();
    }
    let resolved = check.canonicalize().unwrap_or(check);
    for denied in deny_read {
        let denied_canon = denied.canonicalize().unwrap_or_else(|_| denied.clone());
        if resolved.starts_with(&denied_canon) {
            return Err(format!("access denied for protected path `{}`", abs.display()));
        }
    }
    Ok(abs)
}

async fn execute_builtin_tool(
    name: &str,
    input: &Value,
    workspace: &Path,
    workspace_write: bool,
    extra_writable_dirs: &[PathBuf],
    deny_read: &[PathBuf],
) -> (bool, String) {
    match name {
        "Read" => {
            let Some(raw) = input.get("file_path").or_else(|| input.get("path")).and_then(Value::as_str) else {
                return (false, "missing argument: file_path".into());
            };
            let path = match resolve_workspace_path(workspace, raw, deny_read) {
                Ok(p) => p,
                Err(e) => return (false, e),
            };
            match std::fs::read_to_string(&path) {
                Ok(s) => (true, truncate_chars(&s, MAX_TOOL_OUTPUT_CHARS)),
                Err(e) => (false, format!("Read failed ({}): {e}", path.display())),
            }
        }
        "ListDir" => {
            let raw = input.get("path").and_then(Value::as_str).unwrap_or(".");
            let path = match resolve_workspace_path(workspace, raw, deny_read) {
                Ok(p) => p,
                Err(e) => return (false, e),
            };
            match std::fs::read_dir(&path) {
                Ok(rd) => {
                    let mut entries = Vec::new();
                    for entry in rd.flatten().take(200) {
                        let kind = if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) { "dir" } else { "file" };
                        entries.push(format!("[{kind}] {}", entry.file_name().to_string_lossy()));
                    }
                    entries.sort();
                    (true, if entries.is_empty() { "(empty)".into() } else { entries.join("\n") })
                }
                Err(e) => (false, format!("ListDir failed ({}): {e}", path.display())),
            }
        }
        "Write" => {
            if !workspace_write {
                return (false, "workspace writes are disabled for this session".into());
            }
            let Some(raw) = input.get("file_path").or_else(|| input.get("path")).and_then(Value::as_str) else {
                return (false, "missing argument: file_path".into());
            };
            let Some(content) = input.get("content").and_then(Value::as_str) else {
                return (false, "missing argument: content".into());
            };
            let path = match resolve_workspace_path(workspace, raw, deny_read) {
                Ok(p) => p,
                Err(e) => return (false, e),
            };
            let canonical_ws = workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf());
            let mut ancestor = path.parent().unwrap_or(workspace).to_path_buf();
            while !ancestor.exists() {
                let Some(p) = ancestor.parent() else {
                    break;
                };
                ancestor = p.to_path_buf();
            }
            let resolved_ancestor = ancestor.canonicalize().unwrap_or(ancestor);
            let in_ws = resolved_ancestor.starts_with(&canonical_ws);
            let in_tmp = path.starts_with("/tmp/clipflow-uploads") || path.starts_with("/private/tmp/clipflow-uploads");
            let in_movies = std::env::var_os("HOME").is_some_and(|h| {
                let base = PathBuf::from(h).join("Movies/clipflow-uploads");
                let canon = base.canonicalize().unwrap_or(base);
                resolved_ancestor.starts_with(&canon)
            });
            let in_extra = extra_writable_dirs.iter().any(|dir| {
                let canon = dir.canonicalize().unwrap_or_else(|_| dir.clone());
                resolved_ancestor.starts_with(&canon)
            });
            if !in_ws && !in_tmp && !in_movies && !in_extra {
                return (false, format!("Write path `{}` must stay inside workspace or allowed upload directories", path.display()));
            }
            if let Some(parent) = path.parent()
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                return (false, format!("failed to create directory: {e}"));
            }
            match std::fs::write(&path, content) {
                Ok(()) => (true, format!("Wrote {} bytes to {}", content.len(), path.display())),
                Err(e) => (false, format!("Write failed ({}): {e}", path.display())),
            }
        }
        "Bash" => {
            if !workspace_write {
                return (false, "Bash execution is disabled for read-only sessions".into());
            }
            let Some(command) = input.get("command").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
            else {
                return (false, "missing argument: command".into());
            };
            let mut cmd = Command::new("/bin/bash");
            cmd.args(["-lc", command])
                .current_dir(workspace)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            crate::scrub_sensitive_env(&mut cmd);
            let fut = cmd.output();
            match tokio::time::timeout(Duration::from_secs(BASH_TIMEOUT_SECS), fut).await {
                Ok(Ok(out)) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let combined = if stderr.trim().is_empty() {
                        stdout.to_string()
                    } else if stdout.trim().is_empty() {
                        format!("[stderr]\n{stderr}")
                    } else {
                        format!("{stdout}\n[stderr]\n{stderr}")
                    };
                    (out.status.success(), truncate_chars(&combined, MAX_TOOL_OUTPUT_CHARS))
                }
                Ok(Err(e)) => (false, format!("Bash spawn failed: {e}")),
                Err(_) => (false, format!("Bash timed out after {BASH_TIMEOUT_SECS}s")),
            }
        }
        other => (false, format!("unknown built-in tool: {other}")),
    }
}

pub(crate) fn spawn(
    spec: StartSpec,
    mut control: UnboundedReceiver<AgentControl>,
    events: UnboundedSender<AgentEvent>,
) -> std::io::Result<()> {
    let api =
        spec.api.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing DirectApiConfig"))?;
    let model = spec
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty() && !pao_protocol::is_auto_model(m))
        .map(|m| normalize_direct_api_model(api.provider, m).to_string())
        .unwrap_or_else(|| default_model_for(api.provider, &api.endpoint).to_string());
    let system_prompt = spec.append_system_prompt;
    let workspace = spec.workspace;
    let workspace_write = spec.workspace_write;
    let extra_writable_dirs = spec.extra_writable_dirs;
    let deny_read = spec.deny_read;
    let mcp_spec = spec.mcp;
    let mut history: Vec<ChatMessage> = spec.handoff_messages;

    tokio::spawn(async move {
        let mut mcp_start_err: Option<String> = None;
        let mut mcp_client = match mcp_spec.as_ref() {
            Some(cfg) => match McpClient::start(cfg, &workspace).await {
                Ok(client) => Some(client),
                Err(err) => {
                    mcp_start_err = Some(err);
                    None
                }
            },
            None => None,
        };

        let mut all_tools = builtin_workspace_tools(workspace_write);
        if let Some(mcp) = mcp_client.as_ref() {
            all_tools.extend(mcp.tools.clone());
        }

        let effective_system_prompt = {
            let mut parts = Vec::new();
            if let Some(sys) = system_prompt.as_deref().filter(|s| !s.trim().is_empty()) {
                parts.push(sys.to_string());
            }
            if let Some(mcp) = mcp_client.as_ref() {
                let names: Vec<&str> = mcp.tools.iter().map(|t| t.name.as_str()).collect();
                parts.push(format!(
                    "[Live Runtime Tools Attached]\n\
                     The following host MCP tools are LIVE and callable RIGHT NOW via function calling: {}.\n\
                     When a step asks to open a web page, control the browser, upload images, or generate images, \
                     DO NOT claim browser or image tools are unavailable (even if earlier messages in history said so). \
                     Immediately invoke `mcp__pao__browser_goto`, `mcp__pao__browser_snapshot`, `mcp__pao__browser_click`, \
                     `mcp__pao__browser_fill`, `mcp__pao__browser_upload_file`, `mcp__pao__browser_download`, \
                     `mcp__pao__generate_image`, `mcp__pao__generate_video`, etc.",
                    names.join(", ")
                ));
            } else if let Some(err) = mcp_start_err.as_deref() {
                parts.push(format!("[Host MCP Startup Error] Failed to attach pao-host mcp: {err}"));
            }
            if parts.is_empty() { None } else { Some(parts.join("\n\n")) }
        };

        let _ = events.send(AgentEvent::Attached { resume_token: None });

        while let Some(ctrl) = control.recv().await {
            let prompt = match ctrl {
                AgentControl::Send(text) => text,
                AgentControl::Respond { .. } => continue,
            };

            history.push(ChatMessage { role: "user".into(), content: prompt });

            let mut turn_messages = initial_provider_messages(api.provider, effective_system_prompt.as_deref(), &history);
            let mut total_in = 0u64;
            let mut total_out = 0u64;
            let mut final_text = String::new();
            let mut turn_error: Option<String> = None;

            for round in 0..MAX_TOOL_ROUNDS {
                let parsed = match invoke_http_with_messages(
                    &api,
                    &model,
                    effective_system_prompt.as_deref(),
                    &turn_messages,
                    &all_tools,
                )
                .await
                {
                    Ok(p) => p,
                    Err(err) => {
                        turn_error = Some(err);
                        break;
                    }
                };

                total_in += parsed.input_tokens;
                total_out += parsed.output_tokens;

                if parsed.tool_calls.is_empty() {
                    if !parsed.text.is_empty() {
                        final_text = parsed.text.clone();
                        let _ = events.send(AgentEvent::TextDelta(parsed.text.clone()));
                        let _ = events.send(AgentEvent::Message(parsed.text));
                    }
                    break;
                }

                // If the model emitted interim prose alongside tool calls, stream it too.
                if !parsed.text.is_empty() {
                    let _ = events.send(AgentEvent::TextDelta(format!("{}\n", parsed.text)));
                }

                let mut results = Vec::with_capacity(parsed.tool_calls.len());
                for call in &parsed.tool_calls {
                    let _ = events.send(AgentEvent::ToolStarted {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        input: call.arguments.clone(),
                    });
                    let _ = events.send(AgentEvent::ApprovalRequested {
                        native_id: call.id.clone(),
                        tool: call.name.clone(),
                        input: call.arguments.clone(),
                    });

                    // Wait for host policy response for this tool call.
                    let (allow, approved_input, reason) = loop {
                        match control.recv().await {
                            Some(AgentControl::Respond { native_id, allow, input, reason })
                                if native_id == call.id =>
                            {
                                break (allow, input, reason);
                            }
                            Some(AgentControl::Respond { .. }) => continue,
                            Some(AgentControl::Send(_)) => continue,
                            None => break (false, call.arguments.clone(), "session closed".into()),
                        }
                    };

                    let (ok, output) = if !allow {
                        (false, format!("Tool call `{}` denied by host policy: {reason}", call.name))
                    } else if let Some(raw_mcp_name) = call.name.strip_prefix("mcp__pao__") {
                        if let Some(mcp) = mcp_client.as_mut() {
                            mcp.call_tool(raw_mcp_name, approved_input).await
                        } else {
                            (false, "host MCP server is not connected".into())
                        }
                    } else {
                        execute_builtin_tool(
                            &call.name,
                            &approved_input,
                            &workspace,
                            workspace_write,
                            &extra_writable_dirs,
                            &deny_read,
                        )
                        .await
                    };

                    let _ = events.send(AgentEvent::ToolFinished {
                        call_id: call.id.clone(),
                        ok,
                        output: output.clone(),
                    });

                    results.push(ToolResult { call_id: call.id.clone(), name: call.name.clone(), ok, output });
                }

                append_tool_round(api.provider, &mut turn_messages, parsed.raw_assistant_payload, &results);

                if round + 1 == MAX_TOOL_ROUNDS {
                    turn_error = Some(format!("exceeded maximum tool-calling rounds ({MAX_TOOL_ROUNDS})"));
                }
            }

            if total_in > 0 || total_out > 0 {
                let _ = events.send(AgentEvent::Usage {
                    input_tokens: total_in,
                    output_tokens: total_out,
                    cost_usd: estimate_usd(api.provider, total_in, total_out),
                });
            }

            match turn_error {
                None => {
                    if !final_text.is_empty() {
                        history.push(ChatMessage { role: "assistant".into(), content: final_text });
                    }
                    let _ = events.send(AgentEvent::TurnEnded { ok: true, error: None });
                }
                Some(err) => {
                    history.pop();
                    let _ = events.send(AgentEvent::TurnEnded { ok: false, error: Some(err) });
                }
            }
        }

        let _ = events.send(AgentEvent::Exited { code: Some(0) });
    });

    Ok(())
}

fn default_model_for(provider: ProviderKind, endpoint: &str) -> &'static str {
    if endpoint.to_ascii_lowercase().contains("raon-api.krafton.ai") {
        return "raon-1-mini";
    }
    match provider {
        ProviderKind::Anthropic => "claude-sonnet-5-5",
        ProviderKind::OpenAI => "gpt-4.1",
        ProviderKind::Google => "gemini-3.5-flash-lite",
        ProviderKind::Local => "qwen2.5-coder:14b",
    }
}

/// Upgrades retired/legacy Anthropic model IDs (e.g. `claude-opus-4-1`, `claude-sonnet-4-5`,
/// `claude-haiku-3-5`) and short CLI aliases to live Anthropic Direct API model IDs so saved
/// sessions and preferences do not fail with `404 not_found_error`.
fn normalize_direct_api_model(provider: ProviderKind, model: &str) -> &str {
    let trimmed = model.trim();
    if provider != ProviderKind::Anthropic {
        return trimmed;
    }
    match trimmed {
        "opus"
        | "claude-opus-4"
        | "claude-opus-4-20250514"
        | "claude-opus-4-1"
        | "claude-opus-4-1-20250805"
        | "claude-opus-4-5"
        | "claude-opus-4-5-20251101" => "claude-opus-5-5",
        "sonnet"
        | "claude-3-7-sonnet-20250219"
        | "claude-sonnet-4"
        | "claude-sonnet-4-20250514"
        | "claude-sonnet-4-5"
        | "claude-sonnet-4-5-20250929" => "claude-sonnet-5-5",
        "haiku"
        | "claude-3-haiku-20240307"
        | "claude-3-5-haiku-20241022"
        | "claude-haiku-3-5"
        | "claude-haiku-4-5"
        | "claude-haiku-4-5-20251001" => "claude-haiku-5-5",
        other => other,
    }
}

fn initial_provider_messages(
    provider: ProviderKind,
    system_prompt: Option<&str>,
    history: &[ChatMessage],
) -> Vec<Value> {
    match provider {
        ProviderKind::Anthropic => {
            history.iter().map(|m| json!({ "role": m.role, "content": m.content })).collect()
        }
        ProviderKind::OpenAI | ProviderKind::Local => {
            let mut messages: Vec<Value> = Vec::with_capacity(history.len() + 1);
            if let Some(sys) = system_prompt.filter(|s| !s.trim().is_empty()) {
                messages.push(json!({ "role": "system", "content": sys }));
            }
            for m in history {
                messages.push(json!({ "role": m.role, "content": m.content }));
            }
            messages
        }
        ProviderKind::Google => history
            .iter()
            .map(|m| {
                let role = if m.role == "assistant" { "model" } else { "user" };
                json!({ "role": role, "parts": [{ "text": m.content }] })
            })
            .collect(),
    }
}

fn append_tool_round(
    provider: ProviderKind,
    messages: &mut Vec<Value>,
    raw_assistant_payload: Value,
    results: &[ToolResult],
) {
    match provider {
        ProviderKind::Anthropic => {
            messages.push(json!({ "role": "assistant", "content": raw_assistant_payload }));
            let tool_results: Vec<Value> = results
                .iter()
                .map(|r| {
                    json!({
                        "type": "tool_result",
                        "tool_use_id": r.call_id,
                        "content": r.output,
                        "is_error": !r.ok,
                    })
                })
                .collect();
            messages.push(json!({ "role": "user", "content": tool_results }));
        }
        ProviderKind::OpenAI | ProviderKind::Local => {
            messages.push(raw_assistant_payload);
            for r in results {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": r.call_id,
                    "content": r.output,
                }));
            }
        }
        ProviderKind::Google => {
            messages.push(raw_assistant_payload);
            let parts: Vec<Value> = results
                .iter()
                .map(|r| {
                    json!({
                        "functionResponse": {
                            "name": r.name,
                            "response": {
                                "ok": r.ok,
                                "output": r.output,
                            }
                        }
                    })
                })
                .collect();
            messages.push(json!({ "role": "user", "parts": parts }));
        }
    }
}

fn sanitize_gemini_schema_node(schema: &Value, is_root: bool) -> Value {
    match schema {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if matches!(k.as_str(), "$schema" | "additionalProperties" | "default" | "title") {
                    continue;
                }
                if k == "properties" {
                    // Keys inside `properties` are parameter names (e.g. `title`, `default`) — NEVER strip them!
                    if let Some(props_map) = v.as_object() {
                        let mut clean_props = serde_json::Map::new();
                        for (prop_name, prop_schema) in props_map {
                            clean_props.insert(prop_name.clone(), sanitize_gemini_schema_node(prop_schema, false));
                        }
                        out.insert("properties".into(), Value::Object(clean_props));
                    }
                    continue;
                }
                if k == "required" && v.as_array().is_some_and(|a| a.is_empty()) {
                    continue;
                }
                out.insert(k.clone(), sanitize_gemini_schema_node(v, false));
            }
            if out.contains_key("enum") && !out.contains_key("type") {
                out.insert("type".into(), json!("string"));
            }
            if out.get("type").and_then(Value::as_str) == Some("object") {
                let has_props = out
                    .get("properties")
                    .and_then(Value::as_object)
                    .is_some_and(|p| !p.is_empty());
                if !has_props && !is_root {
                    // Gemini v1beta rejects nested OBJECT schemas with empty properties.
                    return json!({ "type": "string", "description": "JSON object" });
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(|v| sanitize_gemini_schema_node(v, false)).collect()),
        other => other.clone(),
    }
}

fn sanitize_gemini_parameters(schema: &Value) -> Option<Value> {
    let cleaned = sanitize_gemini_schema_node(schema, true);
    let has_props = cleaned
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|p| !p.is_empty());
    if has_props { Some(cleaned) } else { None }
}

pub(crate) fn build_request_spec_with_tools(
    api: &DirectApiConfig,
    model: &str,
    system_prompt: Option<&str>,
    messages: &[Value],
    tools: &[ToolDef],
) -> (String, Vec<(String, String)>, Value) {
    let base = api.endpoint.trim_end_matches('/');
    match api.provider {
        ProviderKind::Anthropic => {
            let url = format!("{base}/v1/messages");
            let mut headers = vec![
                ("content-type".into(), "application/json".into()),
                ("anthropic-version".into(), "2023-06-01".into()),
            ];
            if let Some(key) = api.api_key.as_deref().filter(|k| !k.is_empty()) {
                headers.push(("x-api-key".into(), key.to_string()));
            }
            let mut body = json!({
                "model": model,
                "max_tokens": 4096,
                "messages": messages,
            });
            if let Some(sys) = system_prompt.filter(|s| !s.trim().is_empty()) {
                body["system"] = json!(sys);
            }
            if !tools.is_empty() {
                let decls: Vec<Value> = tools
                    .iter()
                    .map(|t| {
                        json!({
                            "name": t.name,
                            "description": t.description,
                            "input_schema": t.parameters,
                        })
                    })
                    .collect();
                body["tools"] = Value::Array(decls);
            }
            (url, headers, body)
        }
        ProviderKind::OpenAI | ProviderKind::Local => {
            let url = format!("{base}/v1/chat/completions");
            let mut headers = vec![("content-type".into(), "application/json".into())];
            if let Some(key) = api.api_key.as_deref().filter(|k| !k.is_empty()) {
                headers.push(("authorization".into(), format!("Bearer {key}")));
            }
            let mut body = json!({
                "model": model,
                "messages": messages,
            });
            if !tools.is_empty() {
                let decls: Vec<Value> = tools
                    .iter()
                    .map(|t| {
                        json!({
                            "type": "function",
                            "function": {
                                "name": t.name,
                                "description": t.description,
                                "parameters": t.parameters,
                            }
                        })
                    })
                    .collect();
                body["tools"] = Value::Array(decls);
            }
            (url, headers, body)
        }
        ProviderKind::Google => {
            let url = format!("{base}/v1beta/models/{model}:generateContent");
            let mut headers = vec![("content-type".into(), "application/json".into())];
            if let Some(key) = api.api_key.as_deref().filter(|k| !k.is_empty()) {
                headers.push(("x-goog-api-key".into(), key.to_string()));
            }
            let mut body = json!({ "contents": messages });
            if let Some(sys) = system_prompt.filter(|s| !s.trim().is_empty()) {
                body["systemInstruction"] = json!({ "parts": [{ "text": sys }] });
            }
            if !tools.is_empty() {
                let decls: Vec<Value> = tools
                    .iter()
                    .map(|t| {
                        let mut decl = json!({
                            "name": t.name,
                            "description": t.description,
                        });
                        if let Some(params) = sanitize_gemini_parameters(&t.parameters) {
                            decl["parameters"] = params;
                        }
                        decl
                    })
                    .collect();
                body["tools"] = json!([{ "functionDeclarations": decls }]);
            }
            (url, headers, body)
        }
    }
}

#[cfg(test)]
pub(crate) fn build_request_spec(
    api: &DirectApiConfig,
    model: &str,
    system_prompt: Option<&str>,
    history: &[ChatMessage],
) -> (String, Vec<(String, String)>, Value) {
    let messages = initial_provider_messages(api.provider, system_prompt, history);
    build_request_spec_with_tools(api, model, system_prompt, &messages, &[])
}

pub(crate) fn parse_response(provider: ProviderKind, body: &Value) -> Result<ParsedApiResponse, String> {
    if let Some(err_msg) = body.pointer("/error/message").or_else(|| body.pointer("/error")).and_then(Value::as_str) {
        return Err(err_msg.to_string());
    }
    match provider {
        ProviderKind::Anthropic => {
            let blocks = body.pointer("/content").and_then(Value::as_array).cloned().unwrap_or_default();
            let text = blocks
                .iter()
                .filter_map(|b| (b["type"] == "text").then(|| b["text"].as_str()).flatten())
                .collect::<Vec<_>>()
                .join("\n");
            let tool_calls: Vec<ToolCall> = blocks
                .iter()
                .filter(|b| b["type"] == "tool_use")
                .filter_map(|b| {
                    let name = b["name"].as_str()?.to_string();
                    let id = b["id"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("anth-call-{}", next_seq()));
                    let arguments = b.get("input").cloned().unwrap_or_else(|| json!({}));
                    Some(ToolCall { id, name, arguments })
                })
                .collect();
            let input_tokens = body.pointer("/usage/input_tokens").and_then(Value::as_u64).unwrap_or(0);
            let output_tokens = body.pointer("/usage/output_tokens").and_then(Value::as_u64).unwrap_or(0);
            Ok(ParsedApiResponse {
                text,
                tool_calls,
                raw_assistant_payload: Value::Array(blocks),
                input_tokens,
                output_tokens,
            })
        }
        ProviderKind::OpenAI | ProviderKind::Local => {
            let msg = body.pointer("/choices/0/message").cloned().unwrap_or_else(|| json!({ "role": "assistant" }));
            let text = msg.get("content").and_then(Value::as_str).unwrap_or_default().to_string();
            let tool_calls: Vec<ToolCall> = msg
                .get("tool_calls")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|tc| {
                            let name = tc.pointer("/function/name")?.as_str()?.to_string();
                            let id = tc["id"]
                                .as_str()
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("oai-call-{}", next_seq()));
                            let raw_args = tc.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("{}");
                            let arguments = serde_json::from_str(raw_args).unwrap_or_else(|_| json!({}));
                            Some(ToolCall { id, name, arguments })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let input_tokens = body.pointer("/usage/prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
            let output_tokens = body.pointer("/usage/completion_tokens").and_then(Value::as_u64).unwrap_or(0);
            Ok(ParsedApiResponse { text, tool_calls, raw_assistant_payload: msg, input_tokens, output_tokens })
        }
        ProviderKind::Google => {
            let content = body
                .pointer("/candidates/0/content")
                .cloned()
                .unwrap_or_else(|| json!({ "role": "model", "parts": [] }));
            let parts = content.get("parts").and_then(Value::as_array).cloned().unwrap_or_default();
            let text = parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n");
            let tool_calls: Vec<ToolCall> = parts
                .iter()
                .filter_map(|p| {
                    let fc = p.get("functionCall").or_else(|| p.get("function_call"))?;
                    let name = fc.get("name")?.as_str()?.to_string();
                    let arguments = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                    Some(ToolCall { id: format!("gem-call-{}", next_seq()), name, arguments })
                })
                .collect();
            if text.is_empty() && tool_calls.is_empty() {
                if let Some(reason) = body.pointer("/candidates/0/finishReason").and_then(Value::as_str)
                    && reason != "STOP"
                {
                    return Err(format!("Gemini returned no content (finishReason: {reason})"));
                }
            }
            let input_tokens = body.pointer("/usageMetadata/promptTokenCount").and_then(Value::as_u64).unwrap_or(0);
            let output_tokens =
                body.pointer("/usageMetadata/candidatesTokenCount").and_then(Value::as_u64).unwrap_or(0);
            Ok(ParsedApiResponse { text, tool_calls, raw_assistant_payload: content, input_tokens, output_tokens })
        }
    }
}

fn estimate_usd(provider: ProviderKind, input_tokens: u64, output_tokens: u64) -> Option<f64> {
    if provider == ProviderKind::Local {
        return Some(0.0);
    }
    let (in_per_m, out_per_m) = match provider {
        ProviderKind::Anthropic => (3.0, 15.0),
        ProviderKind::OpenAI => (2.5, 10.0),
        ProviderKind::Google => (1.25, 5.0),
        ProviderKind::Local => (0.0, 0.0),
    };
    Some((input_tokens as f64 / 1_000_000.0) * in_per_m + (output_tokens as f64 / 1_000_000.0) * out_per_m)
}

fn escape_curl_config_value(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace(['\r', '\n'], " ")
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() { format!("{collected}\n... [truncated]") } else { collected }
}

async fn invoke_http_with_messages(
    api: &DirectApiConfig,
    model: &str,
    system_prompt: Option<&str>,
    messages: &[Value],
    tools: &[ToolDef],
) -> Result<ParsedApiResponse, String> {
    let (url, headers, body) = build_request_spec_with_tools(api, model, system_prompt, messages, tools);
    let body_bytes = serde_json::to_vec(&body).map_err(|e| format!("serialize api body: {e}"))?;

    let req_path = std::env::temp_dir().join(format!("pao-api-req-{}-{}.json", std::process::id(), next_seq()));
    std::fs::write(&req_path, &body_bytes).map_err(|e| format!("stage api payload: {e}"))?;

    // Feed headers & payload path via stdin (`curl -K -`) so credentials never appear in argv.
    let mut cfg = String::new();
    cfg.push_str(&format!("url = \"{}\"\n", escape_curl_config_value(&url)));
    cfg.push_str("request = \"POST\"\n");
    for (k, v) in &headers {
        cfg.push_str(&format!("header = \"{}: {}\"\n", escape_curl_config_value(k), escape_curl_config_value(v)));
    }
    cfg.push_str(&format!("data-binary = \"@{}\"\n", escape_curl_config_value(&req_path.to_string_lossy())));

    let spawn_res = Command::new("curl")
        .args(["-sS", "--max-time", "120", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();

    let mut child = match spawn_res {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_file(&req_path);
            return Err(format!("failed to spawn curl for direct api: {e}"));
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(cfg.as_bytes()).await {
            let _ = std::fs::remove_file(&req_path);
            return Err(format!("write curl config: {e}"));
        }
        let _ = stdin.shutdown().await;
    }

    let out = child.wait_with_output().await;
    let _ = std::fs::remove_file(&req_path);

    let out = out.map_err(|e| format!("curl wait failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("api request failed ({}): {stderr}", out.status));
    }
    let val: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid api json response: {e}"))?;
    parse_response(api.provider, &val)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_history() -> Vec<ChatMessage> {
        vec![
            ChatMessage { role: "user".into(), content: "안녕".into() },
            ChatMessage { role: "assistant".into(), content: "안녕하세요!".into() },
            ChatMessage { role: "user".into(), content: "요약해줘".into() },
        ]
    }

    #[test]
    fn builds_provider_specific_requests_for_anthropic_openai_google_and_local() {
        let hist = sample_history();

        let (url, headers, body) = build_request_spec(
            &DirectApiConfig {
                provider: ProviderKind::Anthropic,
                endpoint: "https://api.anthropic.com".into(),
                api_key: Some("test-anth-key".into()),
            },
            "claude-sonnet-4-5",
            Some("be concise"),
            &hist,
        );
        assert_eq!(url, "https://api.anthropic.com/v1/messages");
        assert!(headers.iter().any(|(k, v)| k == "x-api-key" && v == "test-anth-key"));
        assert_eq!(body["model"], "claude-sonnet-4-5");
        assert_eq!(body["system"], "be concise");
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);

        let (url, headers, body) = build_request_spec(
            &DirectApiConfig {
                provider: ProviderKind::OpenAI,
                endpoint: "https://api.openai.com".into(),
                api_key: Some("test-oai-key".into()),
            },
            "gpt-4.1",
            Some("sys"),
            &hist,
        );
        assert_eq!(url, "https://api.openai.com/v1/chat/completions");
        assert!(headers.iter().any(|(k, v)| k == "authorization" && v == "Bearer test-oai-key"));
        assert_eq!(body["messages"].as_array().unwrap().len(), 4);
        assert_eq!(body["messages"][0]["role"], "system");

        let (url, headers, body) = build_request_spec(
            &DirectApiConfig {
                provider: ProviderKind::Google,
                endpoint: "https://generativelanguage.googleapis.com".into(),
                api_key: Some("test-google-key".into()),
            },
            "gemini-2.5-pro",
            Some("sys"),
            &hist,
        );
        assert_eq!(url, "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro:generateContent");
        assert!(headers.iter().any(|(k, v)| k == "x-goog-api-key" && v == "test-google-key"));
        assert_eq!(body["contents"][1]["role"], "model");
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "sys");
    }

    #[test]
    fn parses_responses_and_usage_across_all_providers() {
        let anth = json!({
            "content": [{"type": "text", "text": "hello from claude"}],
            "usage": {"input_tokens": 100, "output_tokens": 50}
        });
        let p = parse_response(ProviderKind::Anthropic, &anth).unwrap();
        assert_eq!(p.text, "hello from claude");
        assert!(p.tool_calls.is_empty());
        assert_eq!((p.input_tokens, p.output_tokens), (100, 50));

        let oai = json!({
            "choices": [{"message": {"content": "hello from gpt"}}],
            "usage": {"prompt_tokens": 80, "completion_tokens": 20}
        });
        let p = parse_response(ProviderKind::OpenAI, &oai).unwrap();
        assert_eq!(p.text, "hello from gpt");
        assert!(p.tool_calls.is_empty());
        assert_eq!((p.input_tokens, p.output_tokens), (80, 20));

        let gem = json!({
            "candidates": [{"content": {"parts": [{"text": "hello from gemini"}]}}],
            "usageMetadata": {"promptTokenCount": 60, "candidatesTokenCount": 30}
        });
        let p = parse_response(ProviderKind::Google, &gem).unwrap();
        assert_eq!(p.text, "hello from gemini");
        assert!(p.tool_calls.is_empty());
        assert_eq!((p.input_tokens, p.output_tokens), (60, 30));

        let err_json = json!({"error": {"message": "model_not_in_accessible_catalog"}});
        assert_eq!(
            parse_response(ProviderKind::OpenAI, &err_json).err().as_deref(),
            Some("model_not_in_accessible_catalog")
        );
    }

    #[test]
    fn parses_tool_calls_across_google_anthropic_and_openai() {
        let gem = json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{
                        "functionCall": {
                            "name": "mcp__pao__generate_image",
                            "args": { "prompt": "factory", "output_path": "images/thumb.png" }
                        }
                    }]
                }
            }]
        });
        let p = parse_response(ProviderKind::Google, &gem).unwrap();
        assert_eq!(p.tool_calls.len(), 1);
        assert_eq!(p.tool_calls[0].name, "mcp__pao__generate_image");
        assert_eq!(p.tool_calls[0].arguments["output_path"], "images/thumb.png");

        let anth = json!({
            "content": [{
                "type": "tool_use",
                "id": "toolu_123",
                "name": "mcp__pao__browser_goto",
                "input": { "url": "https://example.com" }
            }]
        });
        let p = parse_response(ProviderKind::Anthropic, &anth).unwrap();
        assert_eq!(p.tool_calls.len(), 1);
        assert_eq!(p.tool_calls[0].id, "toolu_123");
        assert_eq!(p.tool_calls[0].name, "mcp__pao__browser_goto");

        let oai = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_abc",
                        "type": "function",
                        "function": {
                            "name": "Read",
                            "arguments": "{\"file_path\":\"README.md\"}"
                        }
                    }]
                }
            }]
        });
        let p = parse_response(ProviderKind::OpenAI, &oai).unwrap();
        assert_eq!(p.tool_calls.len(), 1);
        assert_eq!(p.tool_calls[0].id, "call_abc");
        assert_eq!(p.tool_calls[0].arguments["file_path"], "README.md");
    }

    #[test]
    fn sanitizes_gemini_tool_schema() {
        let empty = json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "type": "object",
            "properties": {},
            "required": []
        });
        assert!(sanitize_gemini_parameters(&empty).is_none());

        let with_props = json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "title": { "type": "string" },
                "field": { "enum": ["username", "password"] },
                "query": { "type": "object" }
            },
            "required": ["title", "field"]
        });
        let clean = sanitize_gemini_parameters(&with_props).expect("non-empty props");
        assert!(clean.get("$schema").is_none());
        assert!(clean.get("additionalProperties").is_none());
        assert_eq!(clean["properties"]["title"]["type"], "string");
        assert_eq!(clean["properties"]["field"]["type"], "string");
        assert_eq!(clean["properties"]["query"]["type"], "string");
    }
}
