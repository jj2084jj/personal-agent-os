//! Layer 1 host safety guards and Layer 3 runtime invariant tests (`ORCH-11`, `ADR-030`).

mod common;

use common::boot_with;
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
    common::install_test_skills(&dir.join("data"));
    let skills = pao_skills::Registry::load(&dir.join("data")).expect("load skills");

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
