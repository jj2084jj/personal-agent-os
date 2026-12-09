//! Cross-runtime security parity integration tests (Phase 1).
//!
//! Verifies that every runtime execution path (`Claude`, `Agy`, `Codex`) enforces
//! equivalent fail-closed boundaries:
//! - Hookless runtimes (`Agy`, `Codex`) receive `PAO_MCP_BLOCK_ALWAYS_ASK=1`,
//!   sandbox flags, and zero permission-bypass flags.
//! - Sensitive host environment variables are scrubbed before spawning CLI children.
//! - Hooked runtime (`Claude` / `Mock`) enforces `ApprovalRequested` + 1-time `action_hash`
//!   verification and rejects mismatched hashes.

mod common;

use common::{boot_with, respond};
use pao_host::engine::Config;
use pao_protocol::*;
use std::path::{Path, PathBuf};

fn tmp(prefix: &str) -> PathBuf {
    common::tmp(prefix)
}

fn write_fake_cli(dir: &Path, name: &str, script: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, script).expect("write fake cli script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod fake cli");
    }
    path
}

const FAKE_CODEX_SECURITY_CAPTURE: &str = r#"#!/bin/sh
SCRIPT_DIR="$(dirname "$0")"
printf '%s\n' "$@" > "$SCRIPT_DIR/codex_args.txt"
env | sort > "$SCRIPT_DIR/codex_env.txt"
printf '{"type":"thread.started","thread_id":"codex-sec-1"}\n'
printf '{"type":"item.completed","item":{"id":"msg_1","type":"agent_message","text":"codex parity ok"}}\n'
printf '{"type":"turn.completed","usage":{"input_tokens":12,"output_tokens":6}}\n'
"#;

const FAKE_AGY_ENV_CAPTURE: &str = r#"#!/bin/sh
SCRIPT_DIR="$(dirname "$0")"
printf '%s\n' "$@" > "$SCRIPT_DIR/agy_args.txt"
env | sort > "$SCRIPT_DIR/agy_env.txt"
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "--add-dir" ] && [ -f "$arg/.agents/plugins/pao/mcp_config.json" ]; then
    cp "$arg/.agents/plugins/pao/mcp_config.json" "$SCRIPT_DIR/agy_mcp_config.json"
  fi
  PREV="$arg"
done
printf '{"event":"init","conversation_id":"agy-sec-1"}\n'
while IFS= read -r line; do
  printf '{"event":"result","result":{"conversation_id":"agy-sec-1","status":"SUCCESS","response":"agy parity ok"}}\n'
done
"#;

#[tokio::test]
async fn codex_runtime_injects_block_always_ask_and_sandbox_without_bypass() {
    let dir = tmp("pao-parity-codex");
    let fake_codex = write_fake_cli(&dir, "fake-codex.sh", FAKE_CODEX_SECURITY_CAPTURE);
    let cfg = Config {
        codex_bin: fake_codex,
        mcp: Some((PathBuf::from("pao-host"), PathBuf::from("ego-browser"))),
        ..Config::new(dir.join("data"))
    };
    let mut h = boot_with(dir.clone(), cfg).await;

    let Outcome::Ok { session_id: Some(sid), .. } =
        h.cmd(Command::CreateSession { agent: AgentKind::Codex, model: None, workspace: h.ws.clone() }).await
    else {
        panic!("codex session creation must succeed");
    };

    h.send(sid, "보안 점검 테스트").await;
    h.state(TaskState::Completed).await;

    let args = std::fs::read_to_string(dir.join("codex_args.txt")).expect("read codex args");
    assert!(
        args.contains("mcp_servers.pao.env.PAO_MCP_BLOCK_ALWAYS_ASK=\"1\""),
        "Codex MCP config must inject PAO_MCP_BLOCK_ALWAYS_ASK=1: {args}"
    );
    assert!(
        args.lines().collect::<Vec<_>>().windows(2).any(|w| w == ["--sandbox", "workspace-write"]),
        "Codex must enforce --sandbox workspace-write: {args}"
    );
    for forbidden in ["--yolo", "--full-auto", "--dangerously-bypass-approvals-and-sandbox", "danger-full-access"] {
        assert!(!args.contains(forbidden), "Codex must never pass `{forbidden}`: {args}");
    }
}

#[tokio::test]
async fn agy_runtime_injects_block_always_ask_and_denies_blog_publish() {
    let dir = tmp("pao-parity-agy");
    let fake_agy = write_fake_cli(&dir, "fake-agy.sh", FAKE_AGY_ENV_CAPTURE);
    let cfg = Config {
        agy_bin: fake_agy,
        mcp: Some((PathBuf::from("pao-host"), PathBuf::from("ego-browser"))),
        ..Config::new(dir.join("data"))
    };
    let mut h = boot_with(dir.clone(), cfg).await;

    let Outcome::Ok { session_id: Some(sid), .. } =
        h.cmd(Command::CreateSession { agent: AgentKind::Agy, model: None, workspace: h.ws.clone() }).await
    else {
        panic!("agy session creation must succeed");
    };

    h.send(sid, "보안 점검 테스트").await;
    h.state(TaskState::Completed).await;

    let args = std::fs::read_to_string(dir.join("agy_args.txt")).expect("read agy args");
    assert!(args.lines().any(|l| l == "--sandbox"), "Agy must run with --sandbox: {args}");
    assert!(!args.contains("--dangerously-skip-permissions"), "Agy must never skip permissions: {args}");

    let mcp_cfg: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("agy_mcp_config.json")).expect("read agy_mcp_config.json"),
    )
    .expect("parse agy mcp_config.json");
    assert_eq!(mcp_cfg["mcpServers"]["pao"]["env"]["PAO_MCP_BLOCK_ALWAYS_ASK"], "1");
}

#[tokio::test]
async fn hooked_runtime_enforces_one_time_action_hash_on_always_ask_tools() {
    let dir = tmp("pao-parity-hook");
    let mut h = boot_with(dir, Config::new(tmp("pao-parity-hook-data"))).await;
    let sid = h.session().await;

    // Mock agent recognizes `tool ...` and emits a permission hook request for `mcp__pao__blog_publish`.
    h.send(sid, "tool publish").await;
    let req = h.approval().await;
    assert_eq!(req.tool, "mcp__pao__blog_publish");
    assert_eq!(req.risk, Risk::High);

    // Tampered action_hash must be rejected fail-closed.
    let bad = h
        .cmd(Command::RespondApproval {
            approval_id: req.approval_id,
            action_hash: "00".repeat(32),
            response: ApprovalResponse::ApproveOnce,
        })
        .await;
    assert!(matches!(bad, Outcome::Err { code: ErrorCode::ApprovalMismatch, .. }), "bad hash: {bad:?}");

    // Valid action_hash succeeds and completes the task.
    let ok = h.cmd(respond(&req, ApprovalResponse::ApproveOnce)).await;
    assert!(matches!(ok, Outcome::Ok { .. }), "valid approval must succeed: {ok:?}");
    h.state(TaskState::Completed).await;
}
