//! Claude Code via `claude -p --input-format stream-json --output-format stream-json`.
//! Message shapes are the ones measured in docs/FEASIBILITY.md §2.

use crate::{AgentControl, AgentEvent, McpServer, StartSpec};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

struct TempMcpFileGuard(PathBuf);

impl Drop for TempMcpFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn build_mcp_config_value(mcp: &McpServer) -> Value {
    let env: serde_json::Map<String, Value> = mcp.env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let mut servers = serde_json::Map::new();
    servers.insert("pao".into(), json!({ "type": "stdio", "command": mcp.command, "args": mcp.args, "env": env }));
    for extra in crate::load_extra_http_mcps(mcp) {
        let mut entry = json!({ "type": "http", "url": extra.url });
        if let Some(tok) = extra.bearer {
            entry["headers"] = json!({ "Authorization": format!("Bearer {tok}") });
        }
        servers.insert(extra.name, entry);
    }
    json!({ "mcpServers": servers })
}

fn write_mcp_config_file(mcp: &McpServer) -> std::io::Result<TempMcpFileGuard> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let path = std::env::temp_dir().join(format!("pao-claude-mcp-{}-{nanos}-{seq}.json", std::process::id()));
    let body = build_mcp_config_value(mcp).to_string();
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        f.write_all(body.as_bytes())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, body)?;
    }
    Ok(TempMcpFileGuard(path))
}

pub(crate) fn spawn(
    spec: StartSpec,
    mut control: UnboundedReceiver<AgentControl>,
    events: UnboundedSender<AgentEvent>,
) -> std::io::Result<()> {
    let mut cmd = Command::new(&spec.claude_bin);
    cmd.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
        .arg("--include-partial-messages")
        // Every permission prompt comes to us over stdio (control_request/can_use_tool).
        .args(["--permission-prompt-tool", "stdio"])
        // No user/project/local settings: their `permissions.allow` rules would
        // auto-approve tools without asking the host. Same for hooks and MCP servers.
        .args(["--setting-sources", "", "--strict-mcp-config"])
        .args(["--settings", &sandbox_settings_with_extra(&spec.deny_read, spec.workspace_write, &spec.extra_writable_dirs).to_string()]);
    let mcp_guard = spec.mcp.as_ref().map(write_mcp_config_file).transpose()?;
    if let Some(guard) = &mcp_guard {
        cmd.arg("--mcp-config").arg(&guard.0);
    }
    if let Some(p) = &spec.append_system_prompt {
        cmd.args(["--append-system-prompt", p]);
    }
    if let Some(m) = &spec.model
        && !m.trim().is_empty()
        && !pao_protocol::is_auto_model(m)
    {
        cmd.args(["--model", m]);
    }
    if let Some(r) = &spec.resume_token {
        cmd.args(["--resume", r]);
    }
    crate::scrub_sensitive_env(&mut cmd);
    // Work around Claude Code macOS Seatbelt mismatch where CWD tracking writes to
    // `/tmp/claude-{UID}/cwd-*` while the sandbox allowlist only permits `/tmp/claude`.
    cmd.env("CLAUDE_CODE_TMPDIR", "/tmp/claude");
    let mut child = cmd
        .current_dir(&spec.workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();

    tokio::spawn(async move {
        let _mcp_guard = mcp_guard;
        loop {
            tokio::select! {
                ctrl = control.recv() => {
                    let Some(ctrl) = ctrl else { break };
                    let mut line = encode(ctrl).to_string();
                    line.push('\n');
                    if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                        break;
                    }
                }
                line = lines.next_line() => {
                    let Ok(Some(line)) = line else { break };
                    // Non-JSON lines are ignored; the CLI only prints JSON on stdout in this mode.
                    let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                    for ev in parse(&v) {
                        let _ = events.send(ev);
                    }
                }
            }
        }
        let _ = child.start_kill();
        let code = child.wait().await.ok().and_then(|s| s.code());
        let _ = events.send(AgentEvent::Exited { code });
    });
    Ok(())
}

/// Bash runs inside Claude Code's OS sandbox (Seatbelt on macOS): writes stay in
/// the workspace and `deny_read` paths are unreadable, even for approved commands.
/// Sandboxing does not auto-approve: every command still asks the host.
const ASK_TOOLS: &[&str] = &[
    "Bash",
    "Read",
    "Glob",
    "Grep",
    "LS",
    "Edit",
    "MultiEdit",
    "Write",
    "NotebookEdit",
    "WebFetch",
    "WebSearch",
    "Task",
    "Agent",
];

fn clipflow_upload_write_paths() -> Vec<String> {
    let mut paths = vec!["/tmp/clipflow-uploads".to_string(), "/private/tmp/clipflow-uploads".to_string()];
    if let Ok(canon) = std::fs::canonicalize("/tmp/clipflow-uploads") {
        let s = canon.display().to_string();
        if !paths.contains(&s) {
            paths.push(s);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let movies_uploads = PathBuf::from(home).join("Movies/clipflow-uploads");
        if movies_uploads.exists() {
            let s = movies_uploads.display().to_string();
            if !paths.contains(&s) {
                paths.push(s);
            }
            if let Ok(canon) = std::fs::canonicalize(&movies_uploads) {
                let cs = canon.display().to_string();
                if !paths.contains(&cs) {
                    paths.push(cs);
                }
            }
        }
    }
    paths
}

#[cfg(test)]
fn sandbox_settings(deny_read: &[std::path::PathBuf], allow_clipflow_write: bool) -> Value {
    sandbox_settings_with_extra(deny_read, allow_clipflow_write, &[])
}

fn sandbox_settings_with_extra(
    deny_read: &[std::path::PathBuf],
    allow_clipflow_write: bool,
    extra_writable_dirs: &[std::path::PathBuf],
) -> Value {
    let mut deny = crate::default_sandbox_deny_read();
    deny.extend(deny_read.iter().map(|p| p.display().to_string()));
    let mut filesystem = json!({ "denyRead": deny });
    if allow_clipflow_write {
        let mut write_paths = clipflow_upload_write_paths();
        for p in extra_writable_dirs {
            let s = p.display().to_string();
            if !s.is_empty() && !write_paths.contains(&s) {
                write_paths.push(s);
            }
        }
        filesystem["allowWrite"] = json!(write_paths);
    }
    json!({
        "sandbox": {
            "enabled": true,
            "autoAllowBashIfSandboxed": false,
            "allowUnsandboxedCommands": false,
            "filesystem": filesystem,
            "network": {
                "allowLocalBinding": true,
                "allowAllUnixSockets": false
            }
        },
        // Without explicit ask rules Claude Code auto-allows "read-only" commands
        // (`ls`, Read in cwd) and the host never sees them (measured). With these,
        // every call reaches the host policy, which decides what is auto-allowed.
        "permissions": { "ask": ASK_TOOLS }
    })
}

fn encode(ctrl: AgentControl) -> Value {
    match ctrl {
        AgentControl::Send(text) => json!({ "type": "user", "message": { "role": "user", "content": text } }),
        AgentControl::Respond { native_id, allow, input, reason } => {
            let response = if allow {
                json!({ "behavior": "allow", "updatedInput": input })
            } else {
                json!({ "behavior": "deny", "message": reason })
            };
            json!({ "type": "control_response", "response": { "subtype": "success", "request_id": native_id, "response": response } })
        }
    }
}

pub(crate) fn parse(v: &Value) -> Vec<AgentEvent> {
    let s = |p: &str| v.pointer(p).and_then(Value::as_str);
    match s("/type") {
        Some("system") if s("/subtype") == Some("init") => {
            vec![AgentEvent::Attached { resume_token: s("/session_id").map(String::from) }]
        }
        Some("stream_event") if s("/event/delta/type") == Some("text_delta") => {
            s("/event/delta/text").map(|t| vec![AgentEvent::TextDelta(t.into())]).unwrap_or_default()
        }
        Some("assistant") => blocks(v)
            .filter_map(|b| match b["type"].as_str()? {
                "text" => Some(AgentEvent::Message(b["text"].as_str()?.into())),
                "tool_use" => Some(AgentEvent::ToolStarted {
                    call_id: b["id"].as_str()?.into(),
                    name: b["name"].as_str()?.into(),
                    input: b["input"].clone(),
                }),
                _ => None,
            })
            .collect(),
        Some("user") => blocks(v)
            .filter(|b| b["type"] == "tool_result")
            .map(|b| AgentEvent::ToolFinished {
                call_id: b["tool_use_id"].as_str().unwrap_or_default().into(),
                ok: !b["is_error"].as_bool().unwrap_or(false),
                output: text_of(&b["content"]),
            })
            .collect(),
        Some("control_request") if s("/request/subtype") == Some("can_use_tool") => {
            vec![AgentEvent::ApprovalRequested {
                native_id: s("/request_id").unwrap_or_default().into(),
                tool: s("/request/tool_name").unwrap_or_default().into(),
                input: v.pointer("/request/input").cloned().unwrap_or(Value::Null),
            }]
        }
        Some("result") => {
            let n = |p: &str| v.pointer(p).and_then(Value::as_u64).unwrap_or(0);
            let is_error = v["is_error"].as_bool().unwrap_or(false);
            vec![
                AgentEvent::Usage {
                    input_tokens: n("/usage/input_tokens")
                        + n("/usage/cache_creation_input_tokens")
                        + n("/usage/cache_read_input_tokens"),
                    output_tokens: n("/usage/output_tokens"),
                    cost_usd: v["total_cost_usd"].as_f64(),
                },
                AgentEvent::TurnEnded { ok: !is_error, error: is_error.then(|| text_of(&v["result"])) },
            ]
        }
        _ => vec![],
    }
}

fn blocks(v: &Value) -> impl Iterator<Item = &Value> {
    v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten()
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Trimmed from real `claude` 2.1.283 output captured during Phase 0.
    #[test]
    fn parses_measured_messages() {
        let init = json!({"type":"system","subtype":"init","session_id":"2038d8be","tools":["Bash"]});
        assert_eq!(parse(&init), vec![AgentEvent::Attached { resume_token: Some("2038d8be".into()) }]);

        let delta = json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"DO"}}});
        assert_eq!(parse(&delta), vec![AgentEvent::TextDelta("DO".into())]);

        let ask = json!({"type":"control_request","request_id":"40361c3e","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch probe.txt"}}});
        assert_eq!(
            parse(&ask),
            vec![AgentEvent::ApprovalRequested {
                native_id: "40361c3e".into(),
                tool: "Bash".into(),
                input: json!({"command":"touch probe.txt"})
            }]
        );

        let tool_use = json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"ls"}}]}});
        assert!(matches!(&parse(&tool_use)[0], AgentEvent::ToolStarted { name, .. } if name == "Bash"));

        let result = json!({"type":"user","message":{"content":[{"tool_use_id":"toolu_1","type":"tool_result","content":"(Bash completed with no output)","is_error":false}]}});
        assert_eq!(
            parse(&result),
            vec![AgentEvent::ToolFinished {
                call_id: "toolu_1".into(),
                ok: true,
                output: "(Bash completed with no output)".into()
            }]
        );

        let end = json!({"type":"result","subtype":"success","is_error":false,"result":"DONE","total_cost_usd":0.0198,
            "usage":{"input_tokens":18,"cache_creation_input_tokens":7509,"cache_read_input_tokens":36736,"output_tokens":231}});
        assert_eq!(
            parse(&end),
            vec![
                AgentEvent::Usage { input_tokens: 44263, output_tokens: 231, cost_usd: Some(0.0198) },
                AgentEvent::TurnEnded { ok: true, error: None }
            ]
        );
    }

    #[test]
    fn deny_and_allow_encoding() {
        let deny = encode(AgentControl::Respond {
            native_id: "r1".into(),
            allow: false,
            input: json!({}),
            reason: "policy".into(),
        });
        assert_eq!(deny["response"]["response"], json!({"behavior":"deny","message":"policy"}));
        let allow = encode(AgentControl::Respond {
            native_id: "r1".into(),
            allow: true,
            input: json!({"command":"ls"}),
            reason: String::new(),
        });
        assert_eq!(allow["response"]["response"]["updatedInput"], json!({"command":"ls"}));
        assert_eq!(allow["response"]["request_id"], "r1");
    }

    #[test]
    fn sandbox_settings_blocks_unix_sockets_and_protects_browser_and_keychain_paths() {
        let s = sandbox_settings(&[std::path::PathBuf::from("/Users/me/.pao")], true);
        assert_eq!(s["sandbox"]["enabled"], true);
        assert_eq!(s["sandbox"]["allowUnsandboxedCommands"], false);
        assert_eq!(s["sandbox"]["network"]["allowAllUnixSockets"], false);
        let deny = s["sandbox"]["filesystem"]["denyRead"].as_array().unwrap();
        assert!(deny.iter().any(|v| v == "/Users/me/.pao"));
        assert!(deny.iter().any(|v| v == "~/Library/Keychains"));
        assert!(deny.iter().any(|v| v == "~/Library/Messages"));
        assert!(deny.iter().any(|v| v == "~/Library/Application Support/Google/Chrome"));
        let allow_write = s["sandbox"]["filesystem"]["allowWrite"].as_array().unwrap();
        assert!(allow_write.iter().any(|v| v == "/tmp/clipflow-uploads"));
        assert!(allow_write.iter().any(|v| v == "/private/tmp/clipflow-uploads"));

        let ro = sandbox_settings(&[std::path::PathBuf::from("/Users/me/.pao")], false);
        assert!(ro["sandbox"]["filesystem"].get("allowWrite").is_none());
    }

    #[test]
    fn mcp_config_file_keeps_bearer_token_out_of_argv_with_0600_mode() {
        let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let home = std::env::temp_dir().join(format!("pao_claude_home_{uniq}"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("mcp_servers.json"),
            r#"{"clipflow":{"url":"http://127.0.0.1:4100/api/mcp","bearer":"cf_live_secret_xyz"}}"#,
        )
        .unwrap();
        let mcp = McpServer {
            command: PathBuf::from("/usr/bin/pao-host"),
            args: vec!["mcp".into()],
            env: vec![("PAO_HOME".into(), home.to_string_lossy().into_owned())],
        };
        let guard = write_mcp_config_file(&mcp).expect("write temp mcp config");
        let path = guard.0.clone();
        assert!(!path.to_string_lossy().contains("cf_live_secret_xyz"));
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.contains("Bearer cf_live_secret_xyz"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        drop(guard);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&home);
    }
}
