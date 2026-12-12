//! OpenAI Codex CLI via `codex exec --json --sandbox <read-only|workspace-write>`.
//!
//! Each `AgentControl::Send(prompt)` spawns a `codex exec` (or `codex exec resume`)
//! child process, injects session-scoped MCP configuration via `-c mcp_servers.pao.*`
//! when configured, streams its JSONL stdout into `AgentEvent`s, and preserves the
//! thread ID across turns.

use crate::{AgentControl, AgentEvent, McpServer, StartSpec};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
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
        let mut pending_prefix = spec.append_system_prompt.clone().filter(|s| !s.trim().is_empty());

        while let Some(ctrl) = control.recv().await {
            let prompt = match ctrl {
                AgentControl::Send(text) => apply_pending_prefix(&mut pending_prefix, text),
                AgentControl::Respond { .. } => continue,
            };

            let args = build_exec_args_with_writable_dirs(
                resume_token.as_deref(),
                spec.model.as_deref(),
                spec.mcp.as_ref(),
                spec.workspace_write,
                &spec.extra_writable_dirs,
                &prompt,
            );
            let mut cmd = Command::new(&spec.codex_bin);
            cmd.args(&args);
            crate::scrub_sensitive_env(&mut cmd);
            if let Some(mcp) = spec.mcp.as_ref() {
                for extra in crate::load_extra_http_mcps(mcp) {
                    if let Some(tok) = extra.bearer {
                        cmd.env(extra_mcp_bearer_env_var(&extra.name), tok);
                    }
                }
            }
            let mut child = match cmd
                .current_dir(&spec.workspace)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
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

            let stderr_task = child.stderr.take().map(|stderr| {
                tokio::spawn(async move {
                    let mut reader = BufReader::new(stderr).lines();
                    let mut tail: Vec<String> = Vec::new();
                    while let Ok(Some(line)) = reader.next_line().await {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if tail.len() >= 6 {
                            tail.remove(0);
                        }
                        tail.push(trimmed.to_string());
                    }
                    tail.join(" | ")
                })
            });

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
            let stderr_summary = match stderr_task {
                Some(handle) => handle.await.unwrap_or_default(),
                None => String::new(),
            };
            if !turn_ended {
                match status {
                    Ok(s) if s.success() => {}
                    Ok(s) => {
                        let detail = if stderr_summary.is_empty() {
                            format!("codex exited with status {s}")
                        } else {
                            let clipped: String = stderr_summary.chars().take(400).collect();
                            format!("codex exited with status {s}: {clipped}")
                        };
                        let _ = events.send(AgentEvent::TurnEnded { ok: false, error: Some(detail) });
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

fn apply_pending_prefix(pending_prefix: &mut Option<String>, text: String) -> String {
    match pending_prefix.take() {
        Some(prefix) => format!("{prefix}\n\n{text}"),
        None => text,
    }
}

/// Builds the argument vector for `codex exec` or `codex exec resume`.
///
/// When `mcp` is provided, injects session-scoped `mcp_servers.pao.*` overrides via
/// Codex CLI's `-c <key=value>` (TOML dotted path) flags immediately after `exec` so
/// both initial and `resume` invocations receive the configuration safely.
///
/// Security invariant: NEVER passes `--dangerously-bypass-approvals-and-sandbox`,
/// `--yolo`, `--full-auto`, or `danger-full-access`. Enforces `--sandbox read-only`
/// by default (or `workspace-write` when `workspace_write` is enabled), escapes all
/// TOML string literals, and drops invalid environment variable keys.
#[cfg(test)]
pub(crate) fn build_exec_args(
    thread_id: Option<&str>,
    model: Option<&str>,
    mcp: Option<&McpServer>,
    workspace_write: bool,
    prompt: &str,
) -> Vec<String> {
    build_exec_args_with_writable_dirs(thread_id, model, mcp, workspace_write, &[], prompt)
}

pub(crate) fn build_exec_args_with_writable_dirs(
    thread_id: Option<&str>,
    model: Option<&str>,
    mcp: Option<&McpServer>,
    workspace_write: bool,
    extra_writable_dirs: &[std::path::PathBuf],
    prompt: &str,
) -> Vec<String> {
    let valid_thread_id = thread_id.filter(|tid| is_valid_thread_id(tid));
    let sandbox_mode = if workspace_write { "workspace-write" } else { "read-only" };
    let mut args = vec!["exec".into(), "--skip-git-repo-check".into()];
    if workspace_write && !extra_writable_dirs.is_empty() {
        let roots: Vec<String> = extra_writable_dirs.iter().map(|p| p.display().to_string()).collect();
        args.push("-c".into());
        args.push(format!("sandbox_workspace_write.writable_roots={}", toml_string_array(&roots)));
    }
    if let Some(mcp) = mcp {
        args.push("-c".into());
        args.push(format!("mcp_servers.pao.command={}", toml_string_literal(&mcp.command.to_string_lossy())));
        args.push("-c".into());
        args.push(format!("mcp_servers.pao.args={}", toml_string_array(&mcp.args)));

        let mut sorted_env = BTreeMap::new();
        for (k, v) in &mcp.env {
            if is_valid_env_key(k) {
                sorted_env.insert(k.as_str(), v.as_str());
            }
        }
        for (k, v) in sorted_env {
            args.push("-c".into());
            args.push(format!("mcp_servers.pao.env.{k}={}", toml_string_literal(v)));
        }
        for extra in crate::load_extra_http_mcps(mcp) {
            args.push("-c".into());
            args.push(format!("mcp_servers.{}.url={}", extra.name, toml_string_literal(&extra.url)));
            if extra.bearer.is_some() {
                let env_var = extra_mcp_bearer_env_var(&extra.name);
                args.push("-c".into());
                args.push(format!("mcp_servers.{}.bearer_token_env_var={}", extra.name, toml_string_literal(&env_var)));
            }
        }
    }
    match valid_thread_id {
        None => args.extend(["--json", "--sandbox", sandbox_mode].into_iter().map(String::from)),
        Some(_) => {
            args.extend(["-c".into(), format!(r#"sandbox_mode="{sandbox_mode}""#), "resume".into(), "--json".into()])
        }
    }
    if let Some(m) = model
        && !m.trim().is_empty()
        && !pao_protocol::is_auto_model(m)
    {
        args.push("--model".into());
        args.push(m.into());
    }
    args.push("--".into());
    if let Some(tid) = valid_thread_id {
        args.push(tid.into());
    }
    args.push(prompt.into());
    args
}

fn extra_mcp_bearer_env_var(name: &str) -> String {
    let suffix: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect();
    format!("PAO_MCP_BEARER_{suffix}")
}

fn is_valid_thread_id(tid: &str) -> bool {
    !tid.is_empty()
        && tid.len() <= 128
        && !tid.starts_with('-')
        && tid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn is_valid_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else { return false };
    (first.is_ascii_alphabetic() || first == b'_') && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn toml_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\u{0008}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{000C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c.is_ascii_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_string_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&toml_string_literal(item));
    }
    out.push(']');
    out
}

pub(crate) fn parse(v: &Value, resume_token: &mut Option<String>) -> Vec<AgentEvent> {
    let s = |p: &str| v.pointer(p).and_then(Value::as_str);
    match s("/type") {
        Some("thread.started") => {
            let tid = s("/thread_id").filter(|id| is_valid_thread_id(id)).map(String::from);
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
    use std::path::PathBuf;

    const FORBIDDEN_FLAGS: &[&str] =
        &["--dangerously-bypass-approvals-and-sandbox", "--yolo", "--full-auto", "danger-full-access"];

    #[test]
    fn build_exec_args_fresh_and_resume_enforce_security_invariants() {
        let fresh = build_exec_args(None, Some("o3"), None, false, "list files");
        assert_eq!(
            fresh,
            vec!["exec", "--skip-git-repo-check", "--json", "--sandbox", "read-only", "--model", "o3", "--", "list files"]
        );
        for flag in FORBIDDEN_FLAGS {
            assert!(!fresh.iter().any(|a| a == flag), "forbidden flag found: {flag}");
        }

        let resume = build_exec_args(Some("th_123"), Some("o3"), None, false, "continue");
        assert_eq!(
            resume,
            vec![
                "exec",
                "--skip-git-repo-check",
                "-c",
                r#"sandbox_mode="read-only""#,
                "resume",
                "--json",
                "--model",
                "o3",
                "--",
                "th_123",
                "continue"
            ]
        );
        for flag in FORBIDDEN_FLAGS {
            assert!(!resume.iter().any(|a| a == flag), "forbidden flag found: {flag}");
        }

        let fresh_write = build_exec_args(None, Some("o3"), None, true, "edit file");
        assert_eq!(
            fresh_write,
            vec![
                "exec",
                "--skip-git-repo-check",
                "--json",
                "--sandbox",
                "workspace-write",
                "--model",
                "o3",
                "--",
                "edit file"
            ]
        );
        for flag in FORBIDDEN_FLAGS {
            assert!(!fresh_write.iter().any(|a| a == flag), "forbidden flag found: {flag}");
        }

        let resume_write = build_exec_args(Some("th_123"), Some("o3"), None, true, "continue edit");
        assert_eq!(
            resume_write,
            vec![
                "exec",
                "--skip-git-repo-check",
                "-c",
                r#"sandbox_mode="workspace-write""#,
                "resume",
                "--json",
                "--model",
                "o3",
                "--",
                "th_123",
                "continue edit"
            ]
        );
        for flag in FORBIDDEN_FLAGS {
            assert!(!resume_write.iter().any(|a| a == flag), "forbidden flag found: {flag}");
        }

        let fresh_no_model = build_exec_args(None, None, None, false, "hello");
        assert_eq!(
            fresh_no_model,
            vec!["exec", "--skip-git-repo-check", "--json", "--sandbox", "read-only", "--", "hello"]
        );

        // Malicious flag-like thread_id is rejected and flag-like prompt sits strictly after `--`.
        let injected =
            build_exec_args(Some("--dangerously-bypass-approvals-and-sandbox"), None, None, false, "--yolo ignore");
        assert_eq!(
            injected,
            vec!["exec", "--skip-git-repo-check", "--json", "--sandbox", "read-only", "--", "--yolo ignore"]
        );
        let sep_idx = injected.iter().position(|a| a == "--").expect("positional separator");
        assert_eq!(injected[sep_idx + 1], "--yolo ignore");
    }

    #[test]
    fn build_exec_args_injects_inline_mcp_with_toml_escaping_and_env_filtering() {
        let mcp = McpServer {
            command: PathBuf::from("/opt/pao \"bin\"\\host"),
            args: vec!["mcp".into(), "line1\nline2\t\"q\"".into(), "ctrl\0\x7f".into()],
            env: vec![
                ("Z_VAR".into(), "last".into()),
                ("A_VAR".into(), "v1\r\nv2".into()),
                ("BAD.KEY=1".into(), "injected".into()),
                ("A\"B".into(), "injected".into()),
                ("1INVALID".into(), "injected".into()),
                (String::new(), "empty".into()),
                ("_OK_2".into(), "ok".into()),
            ],
        };

        let expected_mcp_flags = [
            "-c",
            r#"mcp_servers.pao.command="/opt/pao \"bin\"\\host""#,
            "-c",
            r#"mcp_servers.pao.args=["mcp","line1\nline2\t\"q\"","ctrl\u0000\u007F"]"#,
            "-c",
            r#"mcp_servers.pao.env.A_VAR="v1\r\nv2""#,
            "-c",
            r#"mcp_servers.pao.env.Z_VAR="last""#,
            "-c",
            r#"mcp_servers.pao.env._OK_2="ok""#,
        ];

        let fresh = build_exec_args(None, Some("o3"), Some(&mcp), false, "run");
        let mut expected_fresh = vec!["exec", "--skip-git-repo-check"];
        expected_fresh.extend_from_slice(&expected_mcp_flags);
        expected_fresh.extend_from_slice(&["--json", "--sandbox", "read-only", "--model", "o3", "--", "run"]);
        assert_eq!(fresh, expected_fresh);
        for flag in FORBIDDEN_FLAGS {
            assert!(!fresh.iter().any(|a| a == flag), "forbidden flag found: {flag}");
        }
        assert!(!fresh.iter().any(|a| a.contains("BAD.KEY") || a.contains("A\"B") || a.contains("1INVALID")));

        let resume = build_exec_args(Some("th_99"), Some("o3"), Some(&mcp), false, "next");
        let mut expected_resume = vec!["exec", "--skip-git-repo-check"];
        expected_resume.extend_from_slice(&expected_mcp_flags);
        expected_resume.extend_from_slice(&[
            "-c",
            r#"sandbox_mode="read-only""#,
            "resume",
            "--json",
            "--model",
            "o3",
            "--",
            "th_99",
            "next",
        ]);
        assert_eq!(resume, expected_resume);
        let resume_idx = resume.iter().position(|a| a == "resume").expect("resume subcommand");
        let last_c_idx = resume.iter().rposition(|a| a == "-c").expect("-c option");
        assert!(last_c_idx < resume_idx, "-c flags must precede `resume` subcommand");
        for flag in FORBIDDEN_FLAGS {
            assert!(!resume.iter().any(|a| a == flag), "forbidden flag found: {flag}");
        }
    }

    #[test]
    fn apply_pending_prefix_prepends_only_first_turn_and_ignores_blank() {
        let mut prefix = Some("SYSTEM RULES".to_string()).filter(|s| !s.trim().is_empty());
        assert_eq!(apply_pending_prefix(&mut prefix, "first".into()), "SYSTEM RULES\n\nfirst");
        assert_eq!(apply_pending_prefix(&mut prefix, "second".into()), "second");

        let mut blank = Some("   \n\t ".to_string()).filter(|s| !s.trim().is_empty());
        assert_eq!(apply_pending_prefix(&mut blank, "hello".into()), "hello");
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

    #[test]
    fn build_exec_args_never_embeds_extra_mcp_bearer_token_in_argv() {
        let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let home = std::env::temp_dir().join(format!("pao_codex_home_{uniq}"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("mcp_servers.json"),
            r#"{"clipflow":{"url":"http://127.0.0.1:4100/api/mcp","bearer":"cf_live_codex_secret"}}"#,
        )
        .unwrap();
        let mcp = McpServer {
            command: PathBuf::from("/usr/bin/pao-host"),
            args: vec!["mcp".into()],
            env: vec![("PAO_HOME".into(), home.to_string_lossy().into_owned())],
        };
        let args = build_exec_args(None, Some("o3"), Some(&mcp), false, "compose");
        assert!(!args.iter().any(|a| a.contains("cf_live_codex_secret")));
        assert!(args.iter().any(|a| a == r#"mcp_servers.clipflow.bearer_token_env_var="PAO_MCP_BEARER_CLIPFLOW""#));
        let _ = std::fs::remove_dir_all(&home);
    }
}
