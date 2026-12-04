//! Antigravity CLI via `agy -p --input-format stream-json --output-format stream-json`.
//! Enforces `--sandbox`, `--disable-slash-commands`, and host-controlled `--settings`
//! without ever passing `--dangerously-skip-permissions`.

use crate::{AgentControl, AgentEvent, StartSpec};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub(crate) fn spawn(
    spec: StartSpec,
    mut control: UnboundedReceiver<AgentControl>,
    events: UnboundedSender<AgentEvent>,
) -> std::io::Result<()> {
    let bin = if spec.agy_bin.as_os_str().is_empty() { Path::new("agy") } else { spec.agy_bin.as_path() };
    let mut cmd = Command::new(bin);
    cmd.args(build_args(&spec));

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

/// Constructs CLI arguments for `agy`.
///
/// Security invariant: NEVER passes `--dangerously-skip-permissions`.
fn build_args(spec: &StartSpec) -> Vec<String> {
    let mut args = vec![
        "-p".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--sandbox".into(),
        "--disable-slash-commands".into(),
        "--settings".into(),
        sandbox_settings(&spec.deny_read).to_string(),
    ];
    if let Some(m) = &spec.model {
        args.push("--model".into());
        args.push(m.clone());
    }
    if let Some(r) = &spec.resume_token {
        args.push("--resume".into());
        args.push(r.clone());
    }
    args
}

fn sandbox_settings(deny_read: &[std::path::PathBuf]) -> Value {
    let mut deny: Vec<String> =
        ["~/.ssh", "~/.aws", "~/.gnupg", "~/Library/Keychains", "~/.claude", "~/.codex"].map(String::from).into();
    deny.extend(deny_read.iter().map(|p| p.display().to_string()));
    json!({
        "sandbox": {
            "enabled": true,
            "autoAllowBashIfSandboxed": false,
            "allowUnsandboxedCommands": false,
            "filesystem": { "denyRead": deny }
        }
    })
}

fn encode(ctrl: AgentControl) -> Value {
    match ctrl {
        AgentControl::Send(text) => {
            json!({ "type": "user", "message": { "role": "user", "content": text } })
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
        }
    }

    #[test]
    fn build_args_enforces_security_invariants() {
        let args = build_args(&sample_spec());
        assert!(
            !args.iter().any(|a| a == "--dangerously-skip-permissions"),
            "must never pass --dangerously-skip-permissions"
        );
        assert!(args.iter().any(|a| a == "--sandbox"));
        assert!(args.iter().any(|a| a == "--disable-slash-commands"));

        let settings_idx = args.iter().position(|a| a == "--settings").expect("--settings flag");
        let settings: Value = serde_json::from_str(&args[settings_idx + 1]).expect("valid settings json");
        let deny = settings["sandbox"]["filesystem"]["denyRead"].as_array().expect("denyRead array");
        for required in ["~/.ssh", "~/.aws", "~/.gnupg", "~/Library/Keychains", "~/.claude", "~/.codex", "/var/lib/pao"]
        {
            assert!(deny.iter().any(|v| v == required), "missing denyRead entry: {required}");
        }

        let model_idx = args.iter().position(|a| a == "--model").expect("--model flag");
        assert_eq!(args[model_idx + 1], "gemini-2.5-pro");

        let resume_idx = args.iter().position(|a| a == "--resume").expect("--resume flag");
        assert_eq!(args[resume_idx + 1], "conv-123");
    }

    #[test]
    fn encodes_send_and_respond() {
        let send = encode(AgentControl::Send("hello".into()));
        assert_eq!(send, json!({ "type": "user", "message": { "role": "user", "content": "hello" } }));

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
    }
}
