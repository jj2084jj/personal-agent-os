//! OpenAI Codex CLI via `codex exec --json --sandbox read-only`.
//!
//! Each `AgentControl::Send(prompt)` spawns a `codex exec` (or `codex exec resume`)
//! child process, streams its JSONL stdout into `AgentEvent`s, and preserves the
//! thread ID across turns.

use crate::{AgentControl, AgentEvent, StartSpec};
use serde_json::{Value, json};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub(crate) fn spawn(
    spec: StartSpec,
    mut control: UnboundedReceiver<AgentControl>,
    events: UnboundedSender<AgentEvent>,
) -> std::io::Result<()> {
    tokio::spawn(async move {
        let mut resume_token = spec.resume_token.clone();

        while let Some(ctrl) = control.recv().await {
            let prompt = match ctrl {
                AgentControl::Send(prompt) => prompt,
                AgentControl::Respond { .. } => continue,
            };

            let args = build_exec_args(resume_token.as_deref(), spec.model.as_deref(), &prompt);
            let mut child = match Command::new(&spec.codex_bin)
                .args(&args)
                .current_dir(&spec.workspace)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .spawn()
            {
                Ok(child) => child,
                Err(err) => {
                    let _ = events.send(AgentEvent::TurnEnded {
                        ok: false,
                        error: Some(format!("failed to spawn codex: {err}")),
                    });
                    continue;
                }
            };

            let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
            let mut turn_ended = false;

            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                for ev in parse(&v, &mut resume_token) {
                    if matches!(ev, AgentEvent::TurnEnded { .. }) {
                        turn_ended = true;
                    }
                    let _ = events.send(ev);
                }
            }

            let status = child.wait().await;
            if !turn_ended {
                match status {
                    Ok(s) if s.success() => {}
                    Ok(s) => {
                        let _ = events.send(AgentEvent::TurnEnded {
                            ok: false,
                            error: Some(format!("codex exited with status {s}")),
                        });
                    }
                    Err(err) => {
                        let _ = events.send(AgentEvent::TurnEnded {
                            ok: false,
                            error: Some(format!("codex wait failed: {err}")),
                        });
                    }
                }
            }
        }

        let _ = events.send(AgentEvent::Exited { code: Some(0) });
    });
    Ok(())
}

/// Builds the argument vector for `codex exec` or `codex exec resume`.
///
/// Security invariant: NEVER passes `--dangerously-bypass-approvals-and-sandbox`,
/// `--yolo`, or `--full-auto`. Always enforces `--sandbox read-only` on initial exec.
pub(crate) fn build_exec_args(thread_id: Option<&str>, model: Option<&str>, prompt: &str) -> Vec<String> {
    let mut args = match thread_id {
        None => vec!["exec".into(), "--json".into(), "--sandbox".into(), "read-only".into()],
        Some(_) => vec!["exec".into(), "resume".into(), "--json".into()],
    };
    if let Some(m) = model {
        args.push("--model".into());
        args.push(m.into());
    }
    if let Some(tid) = thread_id {
        args.push(tid.into());
    }
    args.push(prompt.into());
    args
}

pub(crate) fn parse(v: &Value, resume_token: &mut Option<String>) -> Vec<AgentEvent> {
    let s = |p: &str| v.pointer(p).and_then(Value::as_str);
    match s("/type") {
        Some("thread.started") => {
            let tid = s("/thread_id").map(String::from);
            if tid.is_some() {
                *resume_token = tid.clone();
            }
            vec![AgentEvent::Attached { resume_token: tid }]
        }
        Some("item.started") => {
            let Some(item) = v.get("item") else { return vec![] };
            let call_id = item["id"].as_str().unwrap_or_default().into();
            match item["type"].as_str() {
                Some("command_execution") => vec![AgentEvent::ToolStarted {
                    call_id,
                    name: "command_execution".into(),
                    input: json!({ "command": item["command"].as_str().unwrap_or_default() }),
                }],
                Some("mcp_tool_call") => vec![AgentEvent::ToolStarted {
                    call_id,
                    name: item["tool"].as_str().or_else(|| item["name"].as_str()).unwrap_or("mcp_tool_call").into(),
                    input: item.get("arguments").or_else(|| item.get("input")).cloned().unwrap_or(Value::Null),
                }],
                _ => vec![],
            }
        }
        Some("item.completed") => {
            let Some(item) = v.get("item") else { return vec![] };
            let call_id = item["id"].as_str().unwrap_or_default().into();
            match item["type"].as_str() {
                Some("agent_message") => {
                    item["text"].as_str().map(|t| vec![AgentEvent::Message(t.into())]).unwrap_or_default()
                }
                Some("command_execution") => {
                    let ok = item["exit_code"]
                        .as_i64()
                        .map(|c| c == 0)
                        .unwrap_or_else(|| item["status"].as_str() != Some("failed"));
                    let output = item["aggregated_output"]
                        .as_str()
                        .or_else(|| item["output"].as_str())
                        .unwrap_or_default()
                        .into();
                    vec![AgentEvent::ToolFinished { call_id, ok, output }]
                }
                Some("mcp_tool_call") => {
                    let ok = item["error"].is_null() && item["status"].as_str() != Some("failed");
                    let output = item
                        .get("result")
                        .or_else(|| item.get("output"))
                        .filter(|val| !val.is_null())
                        .or_else(|| item.get("error").filter(|val| !val.is_null()))
                        .map(text_of)
                        .unwrap_or_default();
                    vec![AgentEvent::ToolFinished { call_id, ok, output }]
                }
                _ => vec![],
            }
        }
        Some("turn.completed") => {
            let mut out = Vec::new();
            if let Some(usage) = v.get("usage").filter(|u| u.is_object()) {
                out.push(AgentEvent::Usage {
                    input_tokens: usage["input_tokens"].as_u64().unwrap_or(0),
                    output_tokens: usage["output_tokens"].as_u64().unwrap_or(0),
                    cost_usd: None,
                });
            }
            out.push(AgentEvent::TurnEnded { ok: true, error: None });
            out
        }
        Some("turn.failed") | Some("error") => {
            let msg = s("/error/message").or_else(|| s("/message")).unwrap_or("codex turn failed").into();
            vec![AgentEvent::TurnEnded { ok: false, error: Some(msg) }]
        }
        _ => vec![],
    }
}

fn text_of(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORBIDDEN_FLAGS: &[&str] = &["--dangerously-bypass-approvals-and-sandbox", "--yolo", "--full-auto"];

    #[test]
    fn build_exec_args_fresh_and_resume_enforce_security_invariants() {
        let fresh = build_exec_args(None, Some("o3"), "list files");
        assert_eq!(fresh, vec!["exec", "--json", "--sandbox", "read-only", "--model", "o3", "list files"]);
        for flag in FORBIDDEN_FLAGS {
            assert!(!fresh.iter().any(|a| a == flag), "forbidden flag found: {flag}");
        }

        let resume = build_exec_args(Some("th_123"), Some("o3"), "continue");
        assert_eq!(resume, vec!["exec", "resume", "--json", "--model", "o3", "th_123", "continue"]);
        for flag in FORBIDDEN_FLAGS {
            assert!(!resume.iter().any(|a| a == flag), "forbidden flag found: {flag}");
        }

        let fresh_no_model = build_exec_args(None, None, "hello");
        assert_eq!(fresh_no_model, vec!["exec", "--json", "--sandbox", "read-only", "hello"]);
        for flag in FORBIDDEN_FLAGS {
            assert!(!fresh_no_model.iter().any(|a| a == flag), "forbidden flag found: {flag}");
        }
    }

    #[test]
    fn parses_codex_jsonl_events() {
        let mut token = None;

        let started = json!({ "type": "thread.started", "thread_id": "th_abc" });
        assert_eq!(parse(&started, &mut token), vec![AgentEvent::Attached { resume_token: Some("th_abc".into()) }]);
        assert_eq!(token.as_deref(), Some("th_abc"));

        let cmd_start = json!({
            "type": "item.started",
            "item": { "id": "item_1", "type": "command_execution", "command": "ls -la", "status": "in_progress" }
        });
        assert_eq!(
            parse(&cmd_start, &mut token),
            vec![AgentEvent::ToolStarted {
                call_id: "item_1".into(),
                name: "command_execution".into(),
                input: json!({ "command": "ls -la" }),
            }]
        );

        let cmd_done = json!({
            "type": "item.completed",
            "item": {
                "id": "item_1",
                "type": "command_execution",
                "command": "ls -la",
                "aggregated_output": "README.md\n",
                "exit_code": 0,
                "status": "completed"
            }
        });
        assert_eq!(
            parse(&cmd_done, &mut token),
            vec![AgentEvent::ToolFinished { call_id: "item_1".into(), ok: true, output: "README.md\n".into() }]
        );

        let msg = json!({
            "type": "item.completed",
            "item": { "id": "item_2", "type": "agent_message", "text": "Done." }
        });
        assert_eq!(parse(&msg, &mut token), vec![AgentEvent::Message("Done.".into())]);

        let completed = json!({
            "type": "turn.completed",
            "usage": { "input_tokens": 120, "output_tokens": 45 }
        });
        assert_eq!(
            parse(&completed, &mut token),
            vec![
                AgentEvent::Usage { input_tokens: 120, output_tokens: 45, cost_usd: None },
                AgentEvent::TurnEnded { ok: true, error: None },
            ]
        );

        let failed = json!({
            "type": "turn.failed",
            "error": { "message": "rate limit exceeded" }
        });
        assert_eq!(
            parse(&failed, &mut token),
            vec![AgentEvent::TurnEnded { ok: false, error: Some("rate limit exceeded".into()) }]
        );
    }
}
