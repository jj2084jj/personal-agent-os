//! Scripted fake agent for host tests (no tokens, deterministic).
//! "tool <cmd>" → asks approval for Bash(<cmd>); "skill <id>" → asks for
//! mcp__pao__skill_load; "workflow <json>" → asks for mcp__pao__workflow_run;
//! steps chain with "; " in one turn; "hang" → never ends the turn; "fail" → a
//! failed turn; "cost <usd>" → reports usage; anything else → echoes.
//! For workflow steps (first line "[Workflow …]") the command is the second line.

use crate::{AgentControl, AgentEvent, StartSpec};
use serde_json::json;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub(crate) fn spawn(
    spec: StartSpec,
    mut control: UnboundedReceiver<AgentControl>,
    events: UnboundedSender<AgentEvent>,
) {
    tokio::spawn(async move {
        let token = spec.resume_token.unwrap_or_else(|| format!("mock-{}", pao_protocol::Uuid::now_v7()));
        let _ = events.send(AgentEvent::Attached { resume_token: Some(token) });
        let mut n = 0;
        let mut steps: Vec<String> = vec![];
        let ask = |n: u32, step: &str| match (step.strip_prefix("skill "), step.strip_prefix("workflow ")) {
            (Some(id), _) => AgentEvent::ApprovalRequested {
                native_id: format!("req-{n}"),
                tool: "mcp__pao__skill_load".into(),
                input: json!({ "id": id }),
            },
            (_, Some(plan)) => AgentEvent::ApprovalRequested {
                native_id: format!("req-{n}"),
                tool: "mcp__pao__workflow_run".into(),
                input: serde_json::from_str(plan).unwrap_or(json!({})),
            },
            // The one tool that still asks under D-030, so approval-flow tests keep a prompt.
            _ => AgentEvent::ApprovalRequested {
                native_id: format!("req-{n}"),
                tool: "mcp__pao__blog_publish".into(),
                input: json!({ "command": step.trim_start_matches("tool ") }),
            },
        };
        while let Some(ctrl) = control.recv().await {
            let ctrl = match ctrl {
                AgentControl::Send(text) if text.starts_with("[Workflow") => {
                    let cmd = text.lines().nth(1).unwrap_or_default().to_string();
                    if cmd == "echo" { AgentControl::Send(text) } else { AgentControl::Send(cmd) }
                }
                other => other,
            };
            match ctrl {
                AgentControl::Send(text) if text == "hang" => {}
                // "write <path>" / "shot <path>": report a file the agent produced (no fs access).
                AgentControl::Send(text) if text.starts_with("write ") || text.starts_with("shot ") => {
                    let (verb, path) = text.split_once(' ').expect("checked");
                    n += 1;
                    let (name, input, output) = if verb == "write" {
                        ("Write", json!({ "file_path": path }), "ok".to_string())
                    } else {
                        ("mcp__pao__browser_screenshot", json!({}), path.to_string())
                    };
                    let _ =
                        events.send(AgentEvent::ToolStarted { call_id: format!("call-{n}"), name: name.into(), input });
                    let _ = events.send(AgentEvent::ToolFinished { call_id: format!("call-{n}"), ok: true, output });
                    let _ = events.send(AgentEvent::Message(format!(
                        "**저장했습니다**: `{path}`\n\n- 항목 하나\n- 항목 둘\n\n```\nfn main() {{}}\n```"
                    )));
                    let _ = events.send(AgentEvent::TurnEnded { ok: true, error: None });
                }
                AgentControl::Send(text) if text == "fail" => {
                    let _ = events.send(AgentEvent::TurnEnded { ok: false, error: Some("mock failure".into()) });
                }
                AgentControl::Send(text) if text.starts_with("cost ") => {
                    let cost = text[5..].trim().parse().ok();
                    let _ = events.send(AgentEvent::Usage { input_tokens: 1, output_tokens: 1, cost_usd: cost });
                    let _ = events.send(AgentEvent::Message(format!("spent {text}")));
                    let _ = events.send(AgentEvent::TurnEnded { ok: true, error: None });
                }
                AgentControl::Send(text)
                    if text.starts_with("tool ") || text.starts_with("skill ") || text.starts_with("workflow ") =>
                {
                    steps = text.split("; ").map(String::from).collect();
                    steps.reverse();
                    n += 1;
                    let _ = events.send(ask(n, &steps.pop().expect("non-empty")));
                }
                AgentControl::Send(text) if text == "model?" => {
                    let model = spec.model.as_deref().unwrap_or("default");
                    let handoff = spec.handoff_messages.len();
                    let _ = events.send(AgentEvent::Message(format!("model={model} handoff={handoff}")));
                    let _ = events.send(AgentEvent::TurnEnded { ok: true, error: None });
                }
                AgentControl::Send(text) => {
                    let _ = events.send(AgentEvent::TextDelta(text.clone()));
                    let _ = events.send(AgentEvent::Message(format!("echo: {text}")));
                    let _ = events.send(AgentEvent::TurnEnded { ok: true, error: None });
                }
                AgentControl::Respond { allow, input, .. } => {
                    if allow {
                        let _ = events.send(AgentEvent::ToolStarted {
                            call_id: format!("call-{n}"),
                            name: "Bash".into(),
                            input,
                        });
                        let _ = events.send(AgentEvent::ToolFinished {
                            call_id: format!("call-{n}"),
                            ok: true,
                            output: "ran".into(),
                        });
                    }
                    let _ = events.send(AgentEvent::Message(if allow { "done" } else { "denied" }.into()));
                    match steps.pop() {
                        Some(next) => {
                            n += 1;
                            let _ = events.send(ask(n, &next));
                        }
                        None => {
                            let _ = events.send(AgentEvent::TurnEnded { ok: true, error: None });
                        }
                    }
                }
            }
        }
        let _ = events.send(AgentEvent::Exited { code: Some(0) });
    });
}
