//! Layer 1 host safety guards and Layer 3 runtime invariant tests (`ORCH-11`, `ADR-030`).

mod common;

use common::boot_with;
use pao_host::engine::{
    Config, Engine, HIGH_COST_REPEAT_LIMIT, RUNTIME_NO_SILENT_ABANDON_INVARIANT, build_agent_system_prompt,
    detect_required_skill_for_prompt, is_high_cost_visual_tool, prompt_explicitly_allows_skill_bypass,
};
use pao_protocol::*;
use pao_store::Store;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;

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
printf '%s\n' "$@" > "$SCRIPT_DIR/agy_args.txt"
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "--add-dir" ] && [ -f "$arg/.agents/plugins/pao/mcp_config.json" ]; then
    cp "$arg/.agents/plugins/pao/mcp_config.json" "$SCRIPT_DIR/captured_mcp_config.json"
  fi
  PREV="$arg"
done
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

const FAKE_CODEX_ECHO_PROMPT: &str = r#"#!/bin/sh
SCRIPT_DIR="$(dirname "$0")"
printf '%s\n' "$@" > "$SCRIPT_DIR/codex_args.txt"
LAST=""
for arg in "$@"; do
  LAST="$arg"
done
printf '%s' "$LAST" > "$SCRIPT_DIR/codex_prompt.txt"
printf '{"type":"thread.started","thread_id":"fake-codex-echo"}\n'
printf '{"type":"item.completed","item":{"id":"msg_1","type":"agent_message","text":"codex ran"}}\n'
printf '{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}\n'
"#;

#[tokio::test]
async fn d030_agy_runtime_receives_per_session_mcp_plugin_and_workspace_write() {
    let dir = tmp("pao-guard-agy-mcp");
    let fake_agy = write_fake_cli(&dir, "fake-agy.sh", FAKE_AGY_SENTINEL);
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

    h.send(sid, "브라우저에서 example.com 열어줘").await;
    let msg = h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    let EventBody::AgentMessage { text } = msg.body else { unreachable!() };
    assert!(text.contains("agy ran"), "expected fake agy response, got: {text}");
    h.state(TaskState::Completed).await;
    assert!(dir.join("agy_spawned.flag").exists(), "D-030 must allow Agy to spawn without skill gate");

    let agy_args = std::fs::read_to_string(dir.join("agy_args.txt")).expect("read agy args");
    assert!(agy_args.lines().any(|a| a == "--sandbox"), "Agy must keep --sandbox: {agy_args}");
    assert!(
        agy_args.lines().collect::<Vec<_>>().windows(2).any(|w| w == ["--mode", "auto"]),
        "Owner Agy session must enable --mode auto for sandboxed development: {agy_args}"
    );
    assert!(agy_args.lines().any(|a| a == "--add-dir"), "Agy must receive --add-dir MCP plugin dir: {agy_args}");
    let settings_val = agy_args
        .lines()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|w| w[0] == "--settings")
        .map(|w| serde_json::from_str::<serde_json::Value>(w[1]).expect("parse --settings JSON"))
        .expect("Agy must receive --settings MCP permissions JSON");
    assert_eq!(settings_val["permissions"]["allow"], serde_json::json!(["mcp(pao_pao/*)"]));
    assert_eq!(settings_val["permissions"]["deny"], serde_json::json!(["mcp(pao_pao/blog_publish)"]));
    assert!(!agy_args.contains("--dangerously-skip-permissions"), "Agy must never skip permissions: {agy_args}");

    let captured_mcp: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("captured_mcp_config.json")).expect("read captured mcp_config.json"),
    )
    .expect("parse captured mcp_config.json");
    assert_eq!(captured_mcp["mcpServers"]["pao"]["command"], "pao-host");
    assert_eq!(captured_mcp["mcpServers"]["pao"]["env"]["PAO_MCP_BLOCK_ALWAYS_ASK"], "1");

    let stdin_log = std::fs::read_to_string(dir.join("agy_stdin.log")).expect("read agy stdin log");
    let first_line = stdin_log.lines().next().expect("at least one agy stdin line");
    let payload: serde_json::Value = serde_json::from_str(first_line).expect("parse agy stdin json");
    let content = payload["message"]["content"].as_str().expect("message content");
    assert!(content.contains(RUNTIME_NO_SILENT_ABANDON_INVARIANT), "Layer 3 invariant must be injected into Agy");
    assert!(!content.contains("does not have inline mcp__pao__*"), "Agy now has inline MCP via --add-dir");
}

#[tokio::test]
async fn d030_high_cost_visual_calls_are_not_force_interrupted() {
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
    h.state(TaskState::Completed).await;

    let evs = h.events();
    assert!(
        !evs.iter().any(|e| {
            e.task_id == Some(task_id)
                && matches!(
                    &e.body,
                    EventBody::AgentMessage { text }
                        if text.contains("고비용 회로차단기 발동")
                )
        }),
        "D-030 must not trigger screenshot circuit breaker interruption"
    );
    let interrupted = evs
        .iter()
        .any(|e| e.task_id == Some(task_id) && e.body == EventBody::TaskStateChanged { state: TaskState::Interrupted });
    assert!(!interrupted, "stream must not be interrupted by visual call count under D-030");
    let started_count =
        evs.iter().filter(|e| e.task_id == Some(task_id) && matches!(e.body, EventBody::ToolStarted { .. })).count();
    assert_eq!(started_count, 8, "all 8 ToolStarted events must be recorded without interruption");

    let codex_prompt = std::fs::read_to_string(dir.join("codex_prompt.txt")).expect("read codex prompt");
    assert!(codex_prompt.contains(RUNTIME_NO_SILENT_ABANDON_INVARIANT), "Layer 3 invariant missing in Codex");
}

#[tokio::test]
async fn empty_skill_registry_and_direct_api_prompts_never_require_skill_load() {
    // 1. Matrix check for build_agent_system_prompt:
    let empty_mcp = build_agent_system_prompt(true, false, "", None);
    assert!(empty_mcp.contains("No host skills are currently installed"));
    assert!(empty_mcp.contains(RUNTIME_NO_SILENT_ABANDON_INVARIANT));
    assert!(!empty_mcp.contains("call mcp__pao__skill_load"));

    let with_skills = build_agent_system_prompt(true, false, "- naver-blog: desc", None);
    assert!(with_skills.contains("call mcp__pao__skill_load"));
    assert!(with_skills.contains("naver-blog"));
    assert!(with_skills.contains("If no listed skill matches, proceed directly"));

    let no_mcp_cap = build_agent_system_prompt(false, true, "- naver-blog: desc", None);
    assert!(no_mcp_cap.contains("does not have inline mcp__pao__*"));
    assert!(!no_mcp_cap.contains("call mcp__pao__skill_load"));

    let mcp_disabled = build_agent_system_prompt(false, false, "", None);
    assert!(!mcp_disabled.contains("call mcp__pao__skill_load"));
    assert!(mcp_disabled.contains(RUNTIME_NO_SILENT_ABANDON_INVARIANT));

    // 2. Integration check with Engine::spawn directly (no fixture skills installed, D-034 empty state):
    let dir = tmp("pao-guard-empty-skills");
    let fake_codex = write_fake_cli(&dir, "fake-codex-echo.sh", FAKE_CODEX_ECHO_PROMPT);
    let cfg = Config {
        codex_bin: fake_codex,
        mcp: Some((PathBuf::from("pao-host"), PathBuf::from("ego-browser"))),
        ..Config::new(dir.join("data"))
    };
    let engine = Engine::spawn(cfg, Store::open(&dir.join("data/events.db")).unwrap()).unwrap();
    let mut live = engine.subscribe(u64::MAX).await.unwrap().live;

    let Outcome::Ok { session_id: Some(sid), .. } = engine
        .command(
            Uuid::now_v7(),
            Command::CreateSession { agent: AgentKind::Codex, model: None, workspace: dir.join("ws") },
        )
        .await
    else {
        panic!("codex session creation must succeed");
    };

    let Outcome::Ok { task_id: Some(tid), .. } = engine
        .command(
            Uuid::now_v7(),
            Command::SendMessage {
                session_id: sid,
                text: "브라우저에서 글쓰기 경로 : blog.naver.com/like__life?Redirect=Write".into(),
            },
        )
        .await
    else {
        panic!("send message must succeed");
    };

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let HostMsg::Event(ev) = live.recv().await.unwrap()
                && ev.task_id == Some(tid)
                && matches!(ev.body, EventBody::TaskStateChanged { state: TaskState::Completed })
            {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for empty-skill codex task completion");

    let codex_args = std::fs::read_to_string(dir.join("codex_args.txt")).expect("read codex args");
    assert!(
        codex_args.lines().collect::<Vec<_>>().windows(2).any(|w| w == ["--sandbox", "workspace-write"]),
        "Owner Codex session must enable --sandbox workspace-write for development: {codex_args}"
    );
    assert!(
        !codex_args.contains("--yolo") && !codex_args.contains("danger-full-access"),
        "Codex must never pass --yolo or danger-full-access: {codex_args}"
    );

    let codex_prompt = std::fs::read_to_string(dir.join("codex_prompt.txt")).expect("read codex prompt");
    assert!(
        codex_prompt.contains("No host skills are currently installed"),
        "empty skill registry must inform agent not to require skill_load: {codex_prompt}"
    );
    assert!(
        !codex_prompt.contains("call mcp__pao__skill_load"),
        "empty skill registry must NEVER instruct agent to call skill_load: {codex_prompt}"
    );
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
    assert!(prompt_explicitly_allows_skill_bypass("우회 진행"));
    assert!(prompt_explicitly_allows_skill_bypass("우회해서 시도해줘"));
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

    assert!(RUNTIME_NO_SILENT_ABANDON_INVARIANT.contains("empty skill list"));
    assert!(RUNTIME_NO_SILENT_ABANDON_INVARIANT.contains("우회해서"));
    assert!(RUNTIME_NO_SILENT_ABANDON_INVARIANT.contains("mcp__pao__blog_publish"));
}
