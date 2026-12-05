//! Developer REPL client (`pao-host repl`). Not the product UI.

use futures_util::{SinkExt, StreamExt};
use pao_protocol::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_tungstenite::tungstenite::Message;

#[derive(Default)]
struct Last {
    session: Option<SessionId>,
    task: Option<TaskId>,
    approval: Option<(ApprovalId, String)>,
    /// The current message already streamed as deltas.
    streamed: bool,
}

const HELP: &str = "commands:
  /new [claude|mock] [workspace] [model]   create a session (default: claude, cwd)
  /use <session-id>                        switch session
  /approve | /approve-session | /reject    answer the latest approval
  /cancel                                  cancel the current task
  /stop                                    emergency stop (cancel everything)
  anything else                            send as a message";

pub async fn run(url: &str, token: String) -> anyhow::Result<()> {
    let (ws, _) = tokio_tungstenite::connect_async(url).await?;
    let (mut tx, mut rx) = ws.split();
    let hello =
        ClientMsg::Hello { protocol: PROTOCOL_VERSION, min_protocol: MIN_PROTOCOL_VERSION, token, resume_from: None };
    tx.send(Message::Text(serde_json::to_string(&hello)?.into())).await?;
    println!("{HELP}");

    let last = Arc::new(Mutex::new(Last::default()));
    let reader_last = last.clone();
    let reader = tokio::spawn(async move {
        while let Some(Ok(Message::Text(t))) = rx.next().await {
            let Ok(msg) = serde_json::from_str::<HostMsg>(t.as_str()) else { continue };
            print(&msg, &mut reader_last.lock().unwrap());
        }
        println!("[disconnected]");
    });

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let line = line.trim();
        let mut parts = line.split_whitespace();
        let cmd = {
            let l = last.lock().unwrap();
            match parts.next() {
                None => continue,
                Some("/help") => {
                    println!("{HELP}");
                    continue;
                }
                Some("/new") => Command::CreateSession {
                    agent: match parts.next() {
                        Some("mock") => AgentKind::Mock,
                        Some("agy") => AgentKind::Agy,
                        Some("codex") => AgentKind::Codex,
                        _ => AgentKind::Claude,
                    },
                    workspace: parts.next().map(Into::into).unwrap_or(std::env::current_dir()?),
                    model: parts.next().map(Into::into),
                },
                Some("/use") => {
                    drop(l);
                    last.lock().unwrap().session = parts.next().and_then(|s| s.parse().ok());
                    continue;
                }
                Some(a @ ("/approve" | "/approve-session" | "/reject")) => {
                    let Some((approval_id, action_hash)) = l.approval.clone() else {
                        println!("no pending approval");
                        continue;
                    };
                    let response = match a {
                        "/approve" => ApprovalResponse::ApproveOnce,
                        "/approve-session" => ApprovalResponse::ApproveForSession,
                        _ => ApprovalResponse::Reject { reason: None },
                    };
                    Command::RespondApproval { approval_id, action_hash, response }
                }
                Some("/cancel") => match l.task {
                    Some(task_id) => Command::Cancel { task_id },
                    None => continue,
                },
                Some("/stop") => Command::EmergencyStop,
                Some(_) => match l.session {
                    Some(session_id) => Command::SendMessage { session_id, text: line.into() },
                    None => {
                        println!("no session; use /new");
                        continue;
                    }
                },
            }
        };
        let msg = ClientMsg::Command { cmd_id: Uuid::now_v7(), cmd };
        tx.send(Message::Text(serde_json::to_string(&msg)?.into())).await?;
    }
    reader.abort();
    Ok(())
}

fn print(msg: &HostMsg, last: &mut Last) {
    use std::io::Write;
    match msg {
        HostMsg::Welcome { latest_seq, .. } => println!("[connected, {latest_seq} events]"),
        HostMsg::BrowserFrame { .. } | HostMsg::BrowserIdle => {}
        HostMsg::Delta { text, .. } => {
            last.streamed = true;
            print!("{text}");
            let _ = std::io::stdout().flush();
        }
        HostMsg::CommandResult { outcome: Outcome::Ok { session_id, task_id }, .. } => {
            if let Some(s) = session_id
                && (last.session.is_none() || task_id.is_none())
            {
                last.session = Some(*s);
                println!("[session {s}]");
            }
            if task_id.is_some() {
                last.task = *task_id;
            }
        }
        HostMsg::CommandResult { outcome: Outcome::Err { code, message }, .. } | HostMsg::Error { code, message } => {
            println!("[error {code:?}] {message}")
        }
        HostMsg::Event(ev) => match &ev.body {
            EventBody::ApprovalRequested(r) => {
                last.approval = Some((r.approval_id, r.action_hash.clone()));
                println!("\n[approval {:?}] {} {}  → /approve /approve-session /reject", r.risk, r.tool, r.input);
            }
            EventBody::ApprovalResolved { resolution, .. } => println!("[approval → {resolution:?}]"),
            EventBody::AgentMessage { text } if !std::mem::take(&mut last.streamed) => println!("{text}"),
            EventBody::AgentMessage { .. } => println!(),
            EventBody::ToolStarted { name, input, .. } => println!("[tool {name}] {input}"),
            EventBody::ToolFinished { ok, output, .. } => {
                println!("[tool {}] {}", if *ok { "ok" } else { "error" }, output.chars().take(300).collect::<String>())
            }
            EventBody::TaskStateChanged { state } => println!("[task {state:?}]"),
            EventBody::PolicyDecision { tool, allowed, reason } => {
                println!("[policy {tool} allowed={allowed}] {reason}")
            }
            EventBody::Usage { input_tokens, output_tokens, cost_usd } => {
                println!("[usage in={input_tokens} out={output_tokens} cost={cost_usd:?}]")
            }
            EventBody::SessionCreated { agent, workspace, .. } => {
                println!("[session {} {agent:?} {}]", ev.session_id, workspace.display())
            }
            _ => {}
        },
        HostMsg::Pong | HostMsg::QueryResult { .. } => {}
    }
}
