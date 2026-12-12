//! Antigravity CLI via `agy --input-format stream-json --output-format stream-json`.
//! Enforces `--sandbox` and `--disable-slash-commands` without ever passing
//! `--dangerously-skip-permissions`.

use crate::{AgentControl, AgentEvent, McpServer, StartSpec};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn prepare_session_mcp_plugin_dir(mcp: &McpServer) -> std::io::Result<(TempDirGuard, Vec<String>)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let root = std::env::temp_dir().join(format!("pao-agy-mcp-{}-{nanos}-{seq}", std::process::id()));
    let plugin_dir = root.join(".agents").join("plugins").join("pao");
    std::fs::create_dir_all(&plugin_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
    }

    let plugin_json_path = plugin_dir.join("plugin.json");
    std::fs::write(&plugin_json_path, r#"{"name":"pao"}"#)?;

    let env_map: BTreeMap<&str, &str> = mcp.env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut servers = serde_json::Map::new();
    servers.insert(
        "pao".into(),
        json!({
            "command": mcp.command,
            "args": mcp.args,
            "env": env_map,
        }),
    );
    let mut extra_names = Vec::new();
    for extra in crate::load_extra_http_mcps(mcp) {
        let mut entry = json!({ "type": "http", "url": extra.url });
        if let Some(tok) = extra.bearer {
            entry["headers"] = json!({ "Authorization": format!("Bearer {tok}") });
        }
        extra_names.push(extra.name.clone());
        servers.insert(extra.name, entry);
    }
    let mcp_config = json!({ "mcpServers": servers });
    let mcp_config_path = plugin_dir.join("mcp_config.json");
    std::fs::write(&mcp_config_path, mcp_config.to_string())?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&plugin_json_path, std::fs::Permissions::from_mode(0o600))?;
        std::fs::set_permissions(&mcp_config_path, std::fs::Permissions::from_mode(0o600))?;
    }

    Ok((TempDirGuard(root), extra_names))
}

pub(crate) fn spawn(
    spec: StartSpec,
    mut control: UnboundedReceiver<AgentControl>,
    events: UnboundedSender<AgentEvent>,
) -> std::io::Result<()> {
    let bin = if spec.agy_bin.as_os_str().is_empty() { Path::new("agy") } else { spec.agy_bin.as_path() };
    let mcp_prepared = spec.mcp.as_ref().map(prepare_session_mcp_plugin_dir).transpose()?;
    let (mcp_guard, extra_mcp_names) = match mcp_prepared {
        Some((guard, names)) => (Some(guard), names),
        None => (None, Vec::new()),
    };
    let mut cmd = Command::new(bin);
    cmd.args(build_args(&spec, mcp_guard.as_ref().map(|g| g.0.as_path()), &extra_mcp_names));
    crate::scrub_sensitive_env(&mut cmd);

    let mut child = cmd
        .current_dir(&spec.workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
    let mut pending_prefix = spec.append_system_prompt.filter(|s| !s.trim().is_empty());

    tokio::spawn(async move {
        let _mcp_guard = mcp_guard;
        loop {
            tokio::select! {
                ctrl = control.recv() => {
                    let Some(ctrl) = ctrl else { break };
                    let ctrl = match ctrl {
                        AgentControl::Send(text) => {
                            let merged = match pending_prefix.take() {
                                Some(prefix) => format!("{prefix}\n\n{text}"),
                                None => text,
                            };
                            AgentControl::Send(merged)
                        }
                        other => other,
                    };
                    let mut line = encode(ctrl).to_string();
                    line.push('\n');
                    if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                        break;
                    }
                }
                line = lines.next_line() => {
                    let Ok(Some(line)) = line else { break };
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

fn normalize_agy_model(model: &str) -> &str {
    match model.trim() {
        "gemini-2.5-pro" => "gemini-4-neon-high",
        "gemini-2.5-flash" => "gemini-4-carbon-low",
        other => other,
    }
}

fn mcp_permissions_settings_json(extra_names: &[String]) -> String {
    let mut allow = vec!["mcp(pao_pao/*)".to_string()];
    for name in extra_names {
        let trimmed = name.trim();
        if !trimmed.is_empty() && trimmed != "pao" {
            allow.push(format!("mcp(pao_{trimmed}/*)"));
        }
    }
    json!({
        "permissions": {
            "allow": allow,
            "deny": ["mcp(pao_pao/blog_publish)"]
        }
    })
    .to_string()
}

/// Constructs CLI arguments for `agy`.
///
/// Security invariant: NEVER passes `--dangerously-skip-permissions`.
/// Note: `agy` treats `-p` as taking a prompt value, so `--input-format stream-json`
/// must NOT be preceded by `-p` (and `--settings` rejects Claude-specific `sandbox` keys).
fn build_args(spec: &StartSpec, mcp_plugin_dir: Option<&Path>, extra_mcp_names: &[String]) -> Vec<String> {
    let mut args = vec![
        "--input-format".into(),
        "stream-json".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--sandbox".into(),
        "--disable-slash-commands".into(),
    ];
    if spec.workspace_write {
        args.push("--mode".into());
        args.push("auto".into());
    }
    if let Some(dir) = mcp_plugin_dir {
        args.push("--add-dir".into());
        args.push(dir.to_string_lossy().into_owned());
        args.push("--settings".into());
        args.push(mcp_permissions_settings_json(extra_mcp_names));
    }
    if spec.workspace_write {
        for dir in &spec.extra_writable_dirs {
            if dir.is_dir() {
                args.push("--add-dir".into());
                args.push(dir.to_string_lossy().into_owned());
            }
        }
        let clipflow_tmp = Path::new("/tmp/clipflow-uploads");
        if clipflow_tmp.is_dir() {
            args.push("--add-dir".into());
            args.push(clipflow_tmp.to_string_lossy().into_owned());
        }
    }
    if let Some(m) = &spec.model
        && !m.trim().is_empty()
        && !pao_protocol::is_auto_model(m)
    {
        args.push("--model".into());
        args.push(normalize_agy_model(m).to_string());
    }
    if let Some(r) = &spec.resume_token {
        args.push("--resume".into());
        args.push(r.clone());
    }
    args
}

fn encode(ctrl: AgentControl) -> Value {
    match ctrl {
        AgentControl::Send(text) => {
            json!({ "event": "user", "message": { "role": "user", "content": text } })
        }
        AgentControl::Respond { native_id, allow, input, reason } => {
            let response = if allow {
                json!({ "behavior": "allow", "updatedInput": input })
            } else {
                json!({ "behavior": "deny", "message": reason })
            };
            json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": native_id,
                    "response": response
                }
            })
        }
    }
}

pub(crate) fn parse(v: &Value) -> Vec<AgentEvent> {
    let s = |p: &str| v.pointer(p).and_then(Value::as_str);
    let n = |p: &str| v.pointer(p).and_then(Value::as_u64).unwrap_or(0);

    // Native `agy --output-format stream-json` envelope (`{"event": ...}`).
    if let Some(event) = s("/event") {
        return match event {
            "init" => {
                let resume_token = s("/conversation_id").filter(|id| !id.is_empty()).map(String::from);
                vec![AgentEvent::Attached { resume_token }]
            }
            "step_update" => {
                if s("/step_update/step_type") == Some("agent_response")
                    && let Some(delta) = s("/step_update/text_delta")
                    && !delta.is_empty()
                {
                    vec![AgentEvent::TextDelta(delta.into())]
                } else {
                    vec![]
                }
            }
            "result" => {
                let mut out = Vec::new();
                let status = s("/result/status");
                let err_msg = s("/result/error").filter(|e| !e.is_empty());
                let is_error = status != Some("SUCCESS") || err_msg.is_some();
                if !is_error
                    && let Some(resp) = s("/result/response")
                    && !resp.is_empty()
                {
                    out.push(AgentEvent::Message(resp.into()));
                }
                if v.pointer("/result/usage").is_some_and(Value::is_object) {
                    out.push(AgentEvent::Usage {
                        input_tokens: n("/result/usage/input_tokens") + n("/result/usage/cache_read_tokens"),
                        output_tokens: n("/result/usage/output_tokens"),
                        cost_usd: v.pointer("/result/total_cost_usd").and_then(Value::as_f64),
                    });
                }
                out.push(AgentEvent::TurnEnded {
                    ok: !is_error,
                    error: is_error.then(|| {
                        err_msg
                            .or_else(|| s("/result/response").filter(|r| !r.is_empty()))
                            .unwrap_or("agy turn failed")
                            .to_string()
                    }),
                });
                out
            }
            _ => vec![],
        };
    }

    match s("/type") {
        Some("system") if s("/subtype") == Some("init") => {
            let resume_token = s("/session_id").or_else(|| s("/conversation_id")).map(String::from);
            vec![AgentEvent::Attached { resume_token }]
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
            let mut out = Vec::new();
            if v.get("usage").is_some_and(Value::is_object) {
                let n = |p: &str| v.pointer(p).and_then(Value::as_u64).unwrap_or(0);
                out.push(AgentEvent::Usage {
                    input_tokens: n("/usage/input_tokens")
                        + n("/usage/cache_creation_input_tokens")
                        + n("/usage/cache_read_input_tokens"),
                    output_tokens: n("/usage/output_tokens"),
                    cost_usd: v["total_cost_usd"].as_f64(),
                });
            }
            let is_error = v["is_error"].as_bool().unwrap_or(false);
            out.push(AgentEvent::TurnEnded { ok: !is_error, error: is_error.then(|| text_of(&v["result"])) });
            out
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
    use pao_protocol::AgentKind;
    use std::path::PathBuf;

    fn sample_spec() -> StartSpec {
        StartSpec {
            kind: AgentKind::Mock,
            model: Some("gemini-2.5-pro".into()),
            workspace: PathBuf::from("/tmp/ws"),
            resume_token: Some("conv-123".into()),
            claude_bin: PathBuf::from("claude"),
            agy_bin: PathBuf::from("agy"),
            codex_bin: PathBuf::from("codex"),
            deny_read: vec![PathBuf::from("/var/lib/pao")],
            mcp: None,
            append_system_prompt: None,
            api: None,
            handoff_messages: vec![],
            workspace_write: false,
            extra_writable_dirs: vec![],
        }
    }

    #[test]
    fn build_args_enforces_security_invariants() {
        let args = build_args(&sample_spec(), None, &[]);
        assert!(
            !args.iter().any(|a| a == "--dangerously-skip-permissions"),
            "must never pass --dangerously-skip-permissions"
        );
        assert!(!args.iter().any(|a| a == "-p"), "must not pass -p before --input-format in agy stream-json mode");
        assert!(args.iter().any(|a| a == "--sandbox"));
        assert!(args.iter().any(|a| a == "--disable-slash-commands"));
        assert!(!args.iter().any(|a| a == "--mode"), "read-only agy spec must not pass --mode");
        assert!(!args.iter().any(|a| a == "--settings"), "must not pass --settings when MCP dir is absent");

        let mut write_spec = sample_spec();
        write_spec.workspace_write = true;
        let write_args = build_args(&write_spec, None, &[]);
        assert!(
            !write_args.iter().any(|a| a == "--dangerously-skip-permissions"),
            "must never pass --dangerously-skip-permissions even with workspace_write"
        );
        assert!(write_args.iter().any(|a| a == "--sandbox"));
        assert!(write_args.iter().any(|a| a == "--disable-slash-commands"));
        let mode_idx = write_args.iter().position(|a| a == "--mode").expect("--mode flag");
        assert_eq!(write_args[mode_idx + 1], "auto");

        let in_idx = args.iter().position(|a| a == "--input-format").expect("--input-format flag");
        assert_eq!(args[in_idx + 1], "stream-json");
        let out_idx = args.iter().position(|a| a == "--output-format").expect("--output-format flag");
        assert_eq!(args[out_idx + 1], "stream-json");

        let model_idx = args.iter().position(|a| a == "--model").expect("--model flag");
        assert_eq!(args[model_idx + 1], "gemini-4-neon-high", "legacy gemini-2.5-pro should map to live agy model");

        let mut flash_spec = sample_spec();
        flash_spec.model = Some("gemini-2.5-flash".into());
        let flash_args = build_args(&flash_spec, None, &[]);
        let flash_idx = flash_args.iter().position(|a| a == "--model").expect("--model flag");
        assert_eq!(flash_args[flash_idx + 1], "gemini-4-carbon-low");

        let mut native_spec = sample_spec();
        native_spec.model = Some("gemini-4-carbon-medium".into());
        let native_args = build_args(&native_spec, None, &[]);
        let native_idx = native_args.iter().position(|a| a == "--model").expect("--model flag");
        assert_eq!(native_args[native_idx + 1], "gemini-4-carbon-medium");

        let resume_idx = args.iter().position(|a| a == "--resume").expect("--resume flag");
        assert_eq!(args[resume_idx + 1], "conv-123");
    }

    #[test]
    fn prepare_session_mcp_plugin_dir_writes_valid_plugin_and_cleans_up_on_drop() {
        let mcp = McpServer {
            command: PathBuf::from("/opt/pao-host"),
            args: vec!["mcp".into(), "--session".into(), "sess-1".into()],
            env: vec![("PAO_HOME".into(), "/tmp/pao-home".into()), ("PAO_MCP_BLOCK_ALWAYS_ASK".into(), "1".into())],
        };
        let (guard, _extra_names) = prepare_session_mcp_plugin_dir(&mcp).expect("prepare agy mcp plugin dir");
        let root = guard.0.clone();
        let plugin_dir = root.join(".agents").join("plugins").join("pao");
        assert!(plugin_dir.join("plugin.json").is_file());
        assert!(plugin_dir.join("mcp_config.json").is_file());

        let plugin_json: Value =
            serde_json::from_str(&std::fs::read_to_string(plugin_dir.join("plugin.json")).unwrap()).unwrap();
        assert_eq!(plugin_json["name"], "pao");

        let mcp_json: Value =
            serde_json::from_str(&std::fs::read_to_string(plugin_dir.join("mcp_config.json")).unwrap()).unwrap();
        assert_eq!(mcp_json["mcpServers"]["pao"]["command"], "/opt/pao-host");
        assert_eq!(mcp_json["mcpServers"]["pao"]["args"], json!(["mcp", "--session", "sess-1"]));
        assert_eq!(mcp_json["mcpServers"]["pao"]["env"]["PAO_HOME"], "/tmp/pao-home");
        assert_eq!(mcp_json["mcpServers"]["pao"]["env"]["PAO_MCP_BLOCK_ALWAYS_ASK"], "1");

        let args = build_args(&sample_spec(), Some(&root), &["clipflow".into()]);
        let add_idx = args.iter().position(|a| a == "--add-dir").expect("--add-dir flag");
        assert_eq!(args[add_idx + 1], root.to_string_lossy());
        let settings_idx = args.iter().position(|a| a == "--settings").expect("--settings flag");
        let settings_json: Value =
            serde_json::from_str(&args[settings_idx + 1]).expect("parse --settings permissions JSON");
        assert_eq!(settings_json["permissions"]["allow"], json!(["mcp(pao_pao/*)", "mcp(pao_clipflow/*)"]));
        assert_eq!(settings_json["permissions"]["deny"], json!(["mcp(pao_pao/blog_publish)"]));
        assert!(args.iter().any(|a| a == "--sandbox"));
        assert!(args.iter().any(|a| a == "--disable-slash-commands"));
        assert!(!args.iter().any(|a| a == "--dangerously-skip-permissions"));

        drop(guard);
        assert!(!root.exists(), "ephemeral agy MCP plugin directory must be removed on drop");
    }

    #[test]
    fn encodes_send_and_respond() {
        let send = encode(AgentControl::Send("hello".into()));
        assert_eq!(send, json!({ "event": "user", "message": { "role": "user", "content": "hello" } }));

        let allow = encode(AgentControl::Respond {
            native_id: "req-1".into(),
            allow: true,
            input: json!({ "command": "ls" }),
            reason: String::new(),
        });
        assert_eq!(allow["type"], "control_response");
        assert_eq!(allow["response"]["request_id"], "req-1");
        assert_eq!(allow["response"]["response"], json!({ "behavior": "allow", "updatedInput": { "command": "ls" } }));

        let deny = encode(AgentControl::Respond {
            native_id: "req-2".into(),
            allow: false,
            input: json!({}),
            reason: "denied by policy".into(),
        });
        assert_eq!(deny["response"]["request_id"], "req-2");
        assert_eq!(deny["response"]["response"], json!({ "behavior": "deny", "message": "denied by policy" }));
    }

    #[test]
    fn parses_stream_events() {
        let init_session = json!({ "type": "system", "subtype": "init", "session_id": "sess-1" });
        assert_eq!(parse(&init_session), vec![AgentEvent::Attached { resume_token: Some("sess-1".into()) }]);

        let init_conv = json!({ "type": "system", "subtype": "init", "conversation_id": "conv-2" });
        assert_eq!(parse(&init_conv), vec![AgentEvent::Attached { resume_token: Some("conv-2".into()) }]);

        let delta = json!({
            "type": "stream_event",
            "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": "hi" } }
        });
        assert_eq!(parse(&delta), vec![AgentEvent::TextDelta("hi".into())]);

        let assistant = json!({
            "type": "assistant",
            "message": {
                "content": [
                    { "type": "text", "text": "Running ls" },
                    { "type": "tool_use", "id": "call-1", "name": "Bash", "input": { "command": "ls" } }
                ]
            }
        });
        assert_eq!(
            parse(&assistant),
            vec![
                AgentEvent::Message("Running ls".into()),
                AgentEvent::ToolStarted {
                    call_id: "call-1".into(),
                    name: "Bash".into(),
                    input: json!({ "command": "ls" })
                }
            ]
        );

        let tool_result = json!({
            "type": "user",
            "message": {
                "content": [
                    { "type": "tool_result", "tool_use_id": "call-1", "content": "ok", "is_error": false }
                ]
            }
        });
        assert_eq!(
            parse(&tool_result),
            vec![AgentEvent::ToolFinished { call_id: "call-1".into(), ok: true, output: "ok".into() }]
        );

        let ask = json!({
            "type": "control_request",
            "request_id": "req-9",
            "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "pwd" } }
        });
        assert_eq!(
            parse(&ask),
            vec![AgentEvent::ApprovalRequested {
                native_id: "req-9".into(),
                tool: "Bash".into(),
                input: json!({ "command": "pwd" })
            }]
        );

        let result_with_usage = json!({
            "type": "result",
            "is_error": false,
            "result": "done",
            "total_cost_usd": 0.01,
            "usage": {
                "input_tokens": 10,
                "cache_creation_input_tokens": 20,
                "cache_read_input_tokens": 30,
                "output_tokens": 5
            }
        });
        assert_eq!(
            parse(&result_with_usage),
            vec![
                AgentEvent::Usage { input_tokens: 60, output_tokens: 5, cost_usd: Some(0.01) },
                AgentEvent::TurnEnded { ok: true, error: None }
            ]
        );

        let result_err_no_usage = json!({
            "type": "result",
            "is_error": true,
            "result": "failed"
        });
        assert_eq!(
            parse(&result_err_no_usage),
            vec![AgentEvent::TurnEnded { ok: false, error: Some("failed".into()) }]
        );

        // Live `agy --output-format stream-json` envelope (`{"event": ...}`).
        let agy_init = json!({
            "event": "init",
            "conversation_id": "4897ba2b-4817-47ba-a455-38bfd1a338fe",
            "init": { "model": "gemini-4-carbon-low" }
        });
        assert_eq!(
            parse(&agy_init),
            vec![AgentEvent::Attached { resume_token: Some("4897ba2b-4817-47ba-a455-38bfd1a338fe".into()) }]
        );

        let agy_delta = json!({
            "event": "step_update",
            "step_update": { "step_type": "agent_response", "state": "ACTIVE", "text_delta": "OK" }
        });
        assert_eq!(parse(&agy_delta), vec![AgentEvent::TextDelta("OK".into())]);

        let agy_result_ok = json!({
            "event": "result",
            "result": {
                "conversation_id": "4897ba2b-4817-47ba-a455-38bfd1a338fe",
                "status": "SUCCESS",
                "response": "OK\n",
                "usage": { "input_tokens": 100, "output_tokens": 5, "cache_read_tokens": 20 }
            }
        });
        assert_eq!(
            parse(&agy_result_ok),
            vec![
                AgentEvent::Message("OK\n".into()),
                AgentEvent::Usage { input_tokens: 120, output_tokens: 5, cost_usd: None },
                AgentEvent::TurnEnded { ok: true, error: None }
            ]
        );

        let agy_result_err = json!({
            "event": "result",
            "result": {
                "conversation_id": "",
                "status": "ERROR",
                "response": "",
                "error": "invalid model selection"
            }
        });
        assert_eq!(
            parse(&agy_result_err),
            vec![AgentEvent::TurnEnded { ok: false, error: Some("invalid model selection".into()) }]
        );
    }
}
