//! Layer 1 host safety guards and Layer 3 runtime invariant tests (`ORCH-11`, `ADR-030`).

mod common;

use common::{boot, boot_with, respond};
use pao_host::engine::{
    Config, HIGH_COST_REPEAT_LIMIT, RUNTIME_NO_SILENT_ABANDON_INVARIANT, detect_required_skill_for_prompt,
    is_high_cost_visual_tool, prompt_explicitly_allows_skill_bypass,
};
use pao_protocol::*;
use serde_json::json;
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

const FAKE_AGY_SENTINEL: &str = r#"#!/bin/sh
SCRIPT_DIR="$(dirname "$0")"
touch "$SCRIPT_DIR/agy_spawned.flag"
printf '{"event":"init","conversation_id":"agy-test-1"}\n'
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$SCRIPT_DIR/agy_stdin.log"
  printf '{"event":"result","result":{"conversation_id":"agy-test-1","status":"SUCCESS","response":"agy ran"}}\n'
done
"#;

const FAKE_CLAUDE_SCREENSHOTS: &str = r#"#!/bin/sh
SCRIPT_DIR="$(dirname "$0")"
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--append-system-prompt" ] && [ "$#" -ge 2 ]; then
    printf '%s' "$2" > "$SCRIPT_DIR/claude_sysprompt.txt"
    shift 2
  else
    shift
  fi
done
printf '{"type":"system","subtype":"init","session_id":"fake-claude-shots"}\n'
if IFS= read -r _user; then
  for i in 1 2 3 4 5 6; do
    printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_%d","name":"mcp__pao__browser_screenshot","input":{"step":%d}}]}}\n' "$i" "$i"
    printf '{"type":"control_request","request_id":"req_%d","request":{"subtype":"can_use_tool","tool_name":"mcp__pao__browser_screenshot","input":{"step":%d}}}\n' "$i" "$i"
    IFS= read -r _resp || break
    printf '{"type":"user","message":{"content":[{"tool_use_id":"toolu_%d","type":"tool_result","content":"shot.png","is_error":false}]}}\n' "$i"
  done
  printf '{"type":"assistant","message":{"content":[{"type":"text","text":"all 6 shots done"}]}}\n'
  printf '{"type":"result","subtype":"success","is_error":false,"result":"ok","total_cost_usd":0.001,"usage":{"input_tokens":10,"output_tokens":5}}\n'
fi
"#;

const FAKE_CODEX_RUNAWAY_SHOTS: &str = r#"#!/bin/sh
SCRIPT_DIR="$(dirname "$0")"
LAST=""
for arg in "$@"; do
  LAST="$arg"
done
printf '%s' "$LAST" > "$SCRIPT_DIR/codex_prompt.txt"
printf '{"type":"thread.started","thread_id":"fake-codex-runaway"}\n'
for i in 1 2 3 4 5 6 7 8; do
  printf '{"type":"item.started","item":{"id":"item_%d","type":"mcp_tool_call","tool":"mcp__pao__browser_screenshot","arguments":{"step":%d}}}\n' "$i" "$i"
  printf '{"type":"item.completed","item":{"id":"item_%d","type":"mcp_tool_call","tool":"mcp__pao__browser_screenshot","result":"shot.png","status":"completed"}}\n' "$i"
done
printf '{"type":"item.completed","item":{"id":"msg_1","type":"agent_message","text":"should not finish"}}\n'
printf '{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}\n'
"#;

#[tokio::test]
async fn skill_unavailable_runtime_stops_before_spawning_instead_of_bypassing() {
    let dir = tmp("pao-guard-agy-mcp");
    let fake_agy = write_fake_cli(&dir, "fake-agy.sh", FAKE_AGY_SENTINEL);
    let cfg = Config { agy_bin: fake_agy, ..Config::new(dir.join("data")) };
    let mut h = boot_with(dir.clone(), cfg).await;

    let Outcome::Ok { session_id: Some(sid), .. } =
        h.cmd(Command::CreateSession { agent: AgentKind::Agy, model: None, workspace: h.ws.clone() }).await
    else {
        panic!("agy session creation must succeed");
    };

    // 1. Without explicit bypass, Agy (no inline MCP) stops before spawning and asks owner.
    h.send(sid, "네이버 블로그 글 발행해줘").await;
    let msg = h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    let EventBody::AgentMessage { text } = msg.body else { unreachable!() };
    assert!(text.contains("naver-blog"), "message must name required skill: {text}");
    assert!(text.contains("agy-cli"), "message must name active runtime: {text}");
    assert!(text.contains("mcp__pao__skill_load"), "message must explain missing skill_load: {text}");
    assert!(text.contains("[우회 승인]"), "message must offer explicit bypass token: {text}");
    h.state(TaskState::Completed).await;
    assert!(!dir.join("agy_spawned.flag").exists(), "agent process must not spawn when MCP skill gate blocks");

    // 2. Explicit owner bypass passes the gate and injects Layer 3 invariant + non-MCP note.
    h.send(sid, "[우회 승인] 네이버 블로그 글 발행해줘").await;
    let msg2 = h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    let EventBody::AgentMessage { text: text2 } = msg2.body else { unreachable!() };
    assert!(text2.contains("agy ran"), "expected fake agy response, got: {text2}");
    h.state(TaskState::Completed).await;
    assert!(dir.join("agy_spawned.flag").exists(), "explicit bypass must allow spawning");

    let stdin_log = std::fs::read_to_string(dir.join("agy_stdin.log")).expect("read agy stdin log");
    let first_line = stdin_log.lines().next().expect("at least one agy stdin line");
    let payload: serde_json::Value = serde_json::from_str(first_line).expect("parse agy stdin json");
    let content = payload["message"]["content"].as_str().expect("message content");
    assert!(content.contains(RUNTIME_NO_SILENT_ABANDON_INVARIANT), "Layer 3 invariant must be injected into Agy");
    assert!(
        content.contains("does not support inline mcp__pao__* skill tools"),
        "non-MCP runtime note must be injected into Agy"
    );
    assert!(!content.contains("call mcp__pao__skill_load"), "Agy must not get false skill_load guidance");
}

#[tokio::test]
async fn skill_not_loaded_blocks_session_allowed_bypass_tool_and_requires_owner_approval() {
    let mut h = boot(tmp("pao-guard-skill-bypass"), 60_000).await;
    let sid = h.session().await;

    // Session-allow Bash on an ordinary non-skill prompt.
    h.send(sid, "tool echo warmup").await;
    let warmup_req = h.approval().await;
    assert_eq!(warmup_req.tool, "Bash");
    assert!(warmup_req.input.get("pao_guard").is_none());
    assert!(matches!(h.cmd(respond(&warmup_req, ApprovalResponse::ApproveForSession)).await, Outcome::Ok { .. }));
    h.state(TaskState::Completed).await;

    // Sanity check: ordinary Bash now auto-allows without asking.
    h.send(sid, "tool echo normal").await;
    h.wait(|b| matches!(b, EventBody::PolicyDecision { tool, allowed: true, .. } if tool == "Bash")).await;
    h.state(TaskState::Completed).await;

    // Skill-bound prompt without calling mcp__pao__skill_load must block session-allowed Bash.
    let task_id = h.send(sid, "tool echo 네이버 블로그 발행; tool echo 후속").await;
    let guarded = h.approval().await;
    assert_eq!(guarded.task_id, task_id);
    assert_eq!(guarded.tool, "Bash");
    assert_eq!(guarded.risk, Risk::High);
    assert_eq!(guarded.input["pao_guard"], "skill_not_loaded");
    assert!(
        guarded.input["pao_guard_reason"].as_str().is_some_and(|r| r.contains("naver-blog")),
        "guard reason must mention naver-blog: {:?}",
        guarded.input
    );

    // Owner ApproveOnce confirms bypass for this turn, allowing the follow-up step via session allow.
    assert!(matches!(h.cmd(respond(&guarded, ApprovalResponse::ApproveOnce)).await, Outcome::Ok { .. }));
    h.wait(|b| matches!(b, EventBody::PolicyDecision { tool, allowed: true, .. } if tool == "Bash")).await;
    h.state(TaskState::Completed).await;

    // Next turn resets bypass_skill_confirmed; ApproveForSession on guarded prompt downgrades to Approved.
    h.send(sid, "tool echo naver-blog 재확인").await;
    let guarded2 = h.approval().await;
    assert_eq!(guarded2.input["pao_guard"], "skill_not_loaded");
    assert!(matches!(h.cmd(respond(&guarded2, ApprovalResponse::ApproveForSession)).await, Outcome::Ok { .. }));
    let guarded2_id = guarded2.approval_id;
    let resolved =
        h.wait(|b| matches!(b, EventBody::ApprovalResolved { approval_id, .. } if *approval_id == guarded2_id)).await;
    assert_eq!(
        resolved.body,
        EventBody::ApprovalResolved { approval_id: guarded2.approval_id, resolution: Resolution::Approved }
    );
    h.state(TaskState::Completed).await;
}

#[tokio::test]
async fn high_cost_screenshot_circuit_breaker_forces_approval_after_limit() {
    // Subcase A: Mock session with session-allowed Bash running 6 high-cost visual commands.
    let mut h = boot(tmp("pao-guard-circuit-mock"), 60_000).await;
    let sid = h.session().await;

    h.send(sid, "tool echo setup").await;
    let setup_req = h.approval().await;
    assert!(matches!(h.cmd(respond(&setup_req, ApprovalResponse::ApproveForSession)).await, Outcome::Ok { .. }));
    h.state(TaskState::Completed).await;

    let task_id = h
        .send(
            sid,
            "tool screenshot 1; tool screenshot 2; tool screenshot 3; tool screenshot 4; tool screenshot 5; tool screenshot 6",
        )
        .await;
    let tripped = h.approval().await;
    assert_eq!(tripped.task_id, task_id);
    assert_eq!(tripped.risk, Risk::High);
    assert_eq!(tripped.input["pao_guard"], "high_cost_circuit_breaker");
    assert_eq!(tripped.input["command"], "screenshot 6");

    let auto_allowed = h
        .events()
        .iter()
        .filter(|e| e.task_id == Some(task_id) && matches!(e.body, EventBody::PolicyDecision { allowed: true, .. }))
        .count();
    assert_eq!(auto_allowed, HIGH_COST_REPEAT_LIMIT as usize, "first 5 visual calls must pass before tripping on 6th");

    assert!(matches!(h.cmd(respond(&tripped, ApprovalResponse::ApproveOnce)).await, Outcome::Ok { .. }));
    h.state(TaskState::Completed).await;

    // Subcase B: Fake Claude calling mcp__pao__browser_screenshot 6 times.
    // Verifies ApproveForSession is never stored in s.allowed and call #6 trips the circuit breaker.
    let dir = tmp("pao-guard-circuit-claude");
    let fake_claude = write_fake_cli(&dir, "fake-claude-shots.sh", FAKE_CLAUDE_SCREENSHOTS);
    let cfg = Config { claude_bin: fake_claude, ..Config::new(dir.join("data")) };
    let mut h2 = boot_with(dir.clone(), cfg).await;

    let Outcome::Ok { session_id: Some(csid), .. } =
        h2.cmd(Command::CreateSession { agent: AgentKind::Claude, model: None, workspace: h2.ws.clone() }).await
    else {
        panic!("claude session creation must succeed");
    };

    h2.send(csid, "화면 캡처해줘").await;
    for step in 1..=6u32 {
        let req = h2.approval().await;
        assert_eq!(req.tool, "mcp__pao__browser_screenshot");
        if step <= HIGH_COST_REPEAT_LIMIT {
            assert!(req.input.get("pao_guard").is_none(), "step {step} should not trip circuit breaker");
            let response = if step == 1 { ApprovalResponse::ApproveForSession } else { ApprovalResponse::ApproveOnce };
            assert!(matches!(h2.cmd(respond(&req, response)).await, Outcome::Ok { .. }));
            if step == 1 {
                let req_id = req.approval_id;
                let res = h2
                    .wait(|b| matches!(b, EventBody::ApprovalResolved { approval_id, .. } if *approval_id == req_id))
                    .await;
                assert_eq!(
                    res.body,
                    EventBody::ApprovalResolved { approval_id: req_id, resolution: Resolution::Approved },
                    "high-cost visual tool must not be approved for session"
                );
            }
        } else {
            assert_eq!(req.risk, Risk::High);
            assert_eq!(req.input["pao_guard"], "high_cost_circuit_breaker");
            assert!(matches!(h2.cmd(respond(&req, ApprovalResponse::ApproveOnce)).await, Outcome::Ok { .. }));
        }
    }
    h2.state(TaskState::Completed).await;

    let sysprompt = std::fs::read_to_string(dir.join("claude_sysprompt.txt")).expect("read claude sysprompt");
    assert!(sysprompt.contains(RUNTIME_NO_SILENT_ABANDON_INVARIANT), "Layer 3 invariant must be injected into Claude");
}

#[tokio::test]
async fn tool_started_high_cost_circuit_breaker_interrupts_runaway_stream() {
    let dir = tmp("pao-guard-codex-stream");
    let fake_codex = write_fake_cli(&dir, "fake-codex-runaway.sh", FAKE_CODEX_RUNAWAY_SHOTS);
    let cfg = Config { codex_bin: fake_codex, ..Config::new(dir.join("data")) };
    let mut h = boot_with(dir.clone(), cfg).await;

    let Outcome::Ok { session_id: Some(sid), .. } =
        h.cmd(Command::CreateSession { agent: AgentKind::Codex, model: None, workspace: h.ws.clone() }).await
    else {
        panic!("codex session creation must succeed");
    };

    let task_id = h.send(sid, "화면 확인해줘").await;
    h.state(TaskState::Interrupted).await;

    let evs = h.events();
    assert!(
        evs.iter().any(|e| {
            e.task_id == Some(task_id)
                && matches!(
                    &e.body,
                    EventBody::AgentMessage { text }
                        if text.contains("고비용 회로차단기 발동") && text.contains("5회를 초과해 자동 중단")
                )
        }),
        "expected circuit breaker interruption message in event log"
    );
    let completed = evs
        .iter()
        .any(|e| e.task_id == Some(task_id) && e.body == EventBody::TaskStateChanged { state: TaskState::Completed });
    assert!(!completed, "runaway stream must not complete after circuit breaker interruption");
    let started_count =
        evs.iter().filter(|e| e.task_id == Some(task_id) && matches!(e.body, EventBody::ToolStarted { .. })).count();
    assert_eq!(
        started_count,
        (HIGH_COST_REPEAT_LIMIT + 1) as usize,
        "stream must halt immediately on the 6th high-cost call without processing 7th/8th"
    );

    let codex_prompt = std::fs::read_to_string(dir.join("codex_prompt.txt")).expect("read codex prompt");
    assert!(codex_prompt.contains(RUNTIME_NO_SILENT_ABANDON_INVARIANT), "Layer 3 invariant missing in Codex");
}

#[test]
fn detect_required_skill_and_high_cost_tool_helpers() {
    let dir = tmp("pao-guard-helpers");
    let skills = pao_skills::Registry::load(&dir.join("data")).expect("load built-in skills");

    assert_eq!(detect_required_skill_for_prompt("네이버 블로그 글 발행해줘", &skills).as_deref(), Some("naver-blog"));
    assert_eq!(detect_required_skill_for_prompt("스마트에디터에 초안 저장", &skills).as_deref(), Some("naver-blog"));
    assert_eq!(detect_required_skill_for_prompt("Naver Blog draft", &skills).as_deref(), Some("naver-blog"));
    assert_eq!(detect_required_skill_for_prompt("naver-blog로 포스팅", &skills).as_deref(), Some("naver-blog"));
    assert_eq!(detect_required_skill_for_prompt("tistory-blog 작성해줘", &skills).as_deref(), Some("tistory-blog"));
    assert_eq!(detect_required_skill_for_prompt("일반 Rust 코드 리뷰", &skills), None);
    assert_eq!(detect_required_skill_for_prompt("super-naver-blog-clone", &skills), None);

    assert!(prompt_explicitly_allows_skill_bypass("[우회 승인] 네이버 블로그 글 발행"));
    assert!(prompt_explicitly_allows_skill_bypass("스킬 없이 우회 진행해줘"));
    assert!(!prompt_explicitly_allows_skill_bypass("네이버 블로그 글 발행해줘"));
    assert!(!prompt_explicitly_allows_skill_bypass("우회 승인 없이 진행하지 마"));

    assert_eq!(HIGH_COST_REPEAT_LIMIT, 5);
    assert!(is_high_cost_visual_tool("mcp__pao__browser_screenshot", &json!({})));
    assert!(is_high_cost_visual_tool("custom_Screenshot_tool", &json!({})));
    assert!(is_high_cost_visual_tool("Read", &json!({ "file_path": "/tmp/cap.png" })));
    assert!(is_high_cost_visual_tool("Read", &json!({ "path": "shots/a.JPEG" })));
    assert!(is_high_cost_visual_tool("Read", &json!({ "file_path": "img.webp" })));
    assert!(is_high_cost_visual_tool("Read", &json!({ "file_path": "anim.gif" })));
    assert!(is_high_cost_visual_tool("Read", &json!({ "file_path": "raw.bmp" })));
    assert!(!is_high_cost_visual_tool("Read", &json!({ "file_path": "/tmp/notes.md" })));
    assert!(!is_high_cost_visual_tool("Read", &json!({ "file_path": "/tmp/cap.png.txt" })));
    assert!(is_high_cost_visual_tool("Bash", &json!({ "command": "ego-browser screenshot out.png" })));
    assert!(is_high_cost_visual_tool("command_execution", &json!({ "command": "take SCREENSHOT" })));
    assert!(!is_high_cost_visual_tool("Bash", &json!({ "command": "ls -la" })));
    assert!(!is_high_cost_visual_tool("mcp__pao__browser_snapshot", &json!({})));

    assert!(RUNTIME_NO_SILENT_ABANDON_INVARIANT.contains("mcp__pao__skill_load"));
    assert!(RUNTIME_NO_SILENT_ABANDON_INVARIANT.contains("DOM.getDocument(pierce:true)"));
    assert!(RUNTIME_NO_SILENT_ABANDON_INVARIANT.contains("재시도 / 우회 진행 / 중단(포기)"));
}
