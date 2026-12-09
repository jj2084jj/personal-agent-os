//! Runtime Auto routing, tier fallback, opt-in cross-platform fallback, complex plan confirmation,
//! and per-provider usage aggregation tests (`ORCH-07`, `ORCH-09`, `ORCH-10`, `UX-06`).

mod common;

use common::boot_with;
use pao_host::engine::{Config, PROVIDER_APPROVALS_FILE, ROUTING_PREFS_FILE, load_routing_preferences};
use pao_host::stats::{ProviderUsageTotals, compute_provider_usage};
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

const FAKE_CLAUDE_OK: &str = r#"#!/bin/sh
MODEL="default"
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--model" ] && [ "$#" -ge 2 ]; then
    MODEL="$2"
    shift 2
  else
    shift
  fi
done
printf '{"type":"system","subtype":"init","session_id":"fake-claude-%s"}\n' "$MODEL"
while IFS= read -r _line; do
  printf '{"type":"assistant","message":{"content":[{"type":"text","text":"ok from %s"}]}}\n' "$MODEL"
  printf '{"type":"result","subtype":"success","is_error":false,"result":"ok","total_cost_usd":0.001,"usage":{"input_tokens":10,"output_tokens":5}}\n'
done
"#;

const FAKE_CLAUDE_OPUS_429: &str = r#"#!/bin/sh
MODEL="default"
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--model" ] && [ "$#" -ge 2 ]; then
    MODEL="$2"
    shift 2
  else
    shift
  fi
done
printf '{"type":"system","subtype":"init","session_id":"fake-claude-%s"}\n' "$MODEL"
while IFS= read -r _line; do
  if [ "$MODEL" = "opus" ]; then
    printf '{"type":"result","subtype":"error","is_error":true,"result":"HTTP 429 rate limit exceeded","usage":{"input_tokens":5,"output_tokens":0}}\n'
  else
    printf '{"type":"assistant","message":{"content":[{"type":"text","text":"recovered on %s"}]}}\n' "$MODEL"
    printf '{"type":"result","subtype":"success","is_error":false,"result":"ok","total_cost_usd":0.001,"usage":{"input_tokens":12,"output_tokens":6}}\n'
  fi
done
"#;

const FAKE_CLAUDE_ALL_429: &str = r#"#!/bin/sh
MODEL="default"
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--model" ] && [ "$#" -ge 2 ]; then
    MODEL="$2"
    shift 2
  else
    shift
  fi
done
printf '{"type":"system","subtype":"init","session_id":"fake-claude-%s"}\n' "$MODEL"
while IFS= read -r _line; do
  printf '{"type":"result","subtype":"error","is_error":true,"result":"HTTP 429 quota exceeded on %s","usage":{"input_tokens":5,"output_tokens":0}}\n' "$MODEL"
done
"#;

const FAKE_CODEX_OK: &str = r#"#!/bin/sh
MODEL="default"
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--model" ] && [ "$#" -ge 2 ]; then
    MODEL="$2"
    shift 2
  else
    shift
  fi
done
printf '{"type":"thread.started","thread_id":"fake-codex-%s"}\n' "$MODEL"
printf '{"type":"item.completed","item":{"id":"m1","type":"agent_message","text":"recovered on codex %s"}}\n' "$MODEL"
printf '{"type":"turn.completed","usage":{"input_tokens":15,"output_tokens":8}}\n'
"#;

#[tokio::test]
async fn auto_routing_assigns_tier_and_respects_manual_pin() {
    let dir = tmp("pao-auto-tier");
    let fake_claude = write_fake_cli(&dir, "fake-claude.sh", FAKE_CLAUDE_OK);
    let cfg = Config { claude_bin: fake_claude, ..Config::new(dir.join("data")) };
    let mut h = boot_with(dir, cfg).await;

    // 1. Auto session routes Simple -> haiku, Coding -> sonnet, Reasoning -> opus.
    let Outcome::Ok { session_id: Some(auto_sid), .. } = h
        .cmd(Command::CreateSession {
            agent: AgentKind::Claude,
            model: Some(AUTO_MODEL_ID.into()),
            workspace: h.ws.clone(),
        })
        .await
    else {
        panic!("auto session creation must succeed");
    };

    for (prompt, want_tier, want_model) in [
        ("안녕", "fast", "haiku"),
        ("Rust 함수 버그 고쳐줘", "coding", "sonnet"),
        ("아키텍처 보안 감사해줘", "reasoning", "opus"),
    ] {
        h.send(auto_sid, prompt).await;
        let route_ev = h.wait(|b| matches!(b, EventBody::RouteAssigned { .. })).await;
        let EventBody::RouteAssigned { attribution } = route_ev.body else { unreachable!() };
        assert_eq!(attribution.mode, "auto");
        assert_eq!(attribution.profile_id, "claude-cli");
        assert_eq!(attribution.tier, want_tier, "prompt `{prompt}` tier mismatch");
        assert_eq!(attribution.model, want_model, "prompt `{prompt}` model mismatch");
        let msg_ev = h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
        let EventBody::AgentMessage { text } = msg_ev.body else { unreachable!() };
        assert!(text.contains(&format!("ok from {want_model}")), "unexpected reply `{text}`");
        h.state(TaskState::Completed).await;
    }

    // 2. Manual pin (`haiku`) is never overridden even for a Reasoning prompt.
    let Outcome::Ok { session_id: Some(manual_sid), .. } = h
        .cmd(Command::CreateSession { agent: AgentKind::Claude, model: Some("haiku".into()), workspace: h.ws.clone() })
        .await
    else {
        panic!("manual session creation must succeed");
    };

    h.send(manual_sid, "아키텍처 보안 감사해줘").await;
    let route_ev = h.wait(|b| matches!(b, EventBody::RouteAssigned { .. })).await;
    let EventBody::RouteAssigned { attribution } = route_ev.body else { unreachable!() };
    assert_eq!(attribution.mode, "manual");
    assert_eq!(attribution.tier, "manual");
    assert_eq!(attribution.model, "haiku");
    let msg_ev = h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    let EventBody::AgentMessage { text } = msg_ev.body else { unreachable!() };
    assert!(text.contains("ok from haiku"), "manual pin reply mismatch: `{text}`");
    h.state(TaskState::Completed).await;
}

#[tokio::test]
async fn auto_routing_downgrades_within_platform_and_blocks_cross_fallback_by_default() {
    // Subcase 1: opus hits 429 -> downgrades within claude-cli to sonnet and completes.
    let dir1 = tmp("pao-auto-downgrade");
    let fake_claude = write_fake_cli(&dir1, "fake-claude-429.sh", FAKE_CLAUDE_OPUS_429);
    let cfg1 = Config { claude_bin: fake_claude, ..Config::new(dir1.join("data")) };
    let mut h1 = boot_with(dir1, cfg1).await;

    let Outcome::Ok { session_id: Some(sid1), .. } = h1
        .cmd(Command::CreateSession {
            agent: AgentKind::Claude,
            model: Some(AUTO_MODEL_ID.into()),
            workspace: h1.ws.clone(),
        })
        .await
    else {
        panic!("session creation must succeed");
    };

    h1.send(sid1, "아키텍처 보안 감사해줘").await;
    h1.state(TaskState::Completed).await;

    let evs1 = h1.events();
    let routes1: Vec<&RouteAttributionWire> = evs1
        .iter()
        .filter(|e| e.session_id == sid1)
        .filter_map(|e| match &e.body {
            EventBody::RouteAssigned { attribution } => Some(attribution),
            _ => None,
        })
        .collect();
    assert_eq!(routes1.len(), 2, "expected opus -> sonnet downgrade: {routes1:?}");
    assert_eq!(routes1[0].model, "opus");
    assert_eq!(routes1[0].downgraded_from, None);
    assert_eq!(routes1[1].model, "sonnet");
    assert_eq!(routes1[1].downgraded_from.as_deref(), Some("opus"));
    assert_eq!(routes1[1].cross_fallback_from, None);
    assert!(
        evs1.iter()
            .any(|e| matches!(&e.body, EventBody::AgentMessage { text } if text.contains("recovered on sonnet")))
    );

    // Subcase 2: all tiers on claude-cli exhaust with 429; cross_platform_fallback defaults to false
    // so codex-cli MUST NOT be invoked even when approved and connected.
    let dir2 = tmp("pao-auto-no-cross");
    let fake_claude_all = write_fake_cli(&dir2, "fake-claude-all-429.sh", FAKE_CLAUDE_ALL_429);
    let fake_codex = write_fake_cli(&dir2, "fake-codex.sh", FAKE_CODEX_OK);
    std::fs::write(dir2.join("data").join(PROVIDER_APPROVALS_FILE), r#"{"approved_profiles":["codex-cli"]}"#).unwrap();
    let cfg2 = Config { claude_bin: fake_claude_all, codex_bin: fake_codex, ..Config::new(dir2.join("data")) };
    let mut h2 = boot_with(dir2.clone(), cfg2).await;

    let default_prefs = load_routing_preferences(&dir2.join("data"));
    assert!(!default_prefs.cross_platform_fallback, "cross_platform_fallback must default to false");

    let Outcome::Ok { session_id: Some(sid2), .. } = h2
        .cmd(Command::CreateSession {
            agent: AgentKind::Claude,
            model: Some(AUTO_MODEL_ID.into()),
            workspace: h2.ws.clone(),
        })
        .await
    else {
        panic!("session creation must succeed");
    };

    h2.send(sid2, "아키텍처 보안 감사해줘").await;
    let failed_ev = h2.wait(|b| matches!(b, EventBody::TaskStateChanged { state: TaskState::Failed { .. } })).await;
    assert!(matches!(
        failed_ev.body,
        EventBody::TaskStateChanged { state: TaskState::Failed { ref reason } } if reason.contains("claude-cli")
    ));

    let evs2 = h2.events();
    let models2: Vec<&str> = evs2
        .iter()
        .filter(|e| e.session_id == sid2)
        .filter_map(|e| match &e.body {
            EventBody::RouteAssigned { attribution } => Some(attribution.model.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(models2, vec!["opus", "sonnet", "haiku"]);
    assert!(
        !evs2.iter().any(|e| matches!(e.body, EventBody::ProviderChanged { .. })),
        "must not switch platform when cross_platform_fallback is disabled"
    );
}

#[tokio::test]
async fn auto_routing_cross_platform_fallback_runs_only_when_opt_in_enabled() {
    let dir = tmp("pao-auto-cross-optin");
    let data_dir = dir.join("data");
    let fake_claude_all = write_fake_cli(&dir, "fake-claude-all-429.sh", FAKE_CLAUDE_ALL_429);
    let fake_codex = write_fake_cli(&dir, "fake-codex.sh", FAKE_CODEX_OK);
    std::fs::write(data_dir.join(PROVIDER_APPROVALS_FILE), r#"{"approved_profiles":["codex-cli"]}"#).unwrap();

    let cfg = Config { claude_bin: fake_claude_all, codex_bin: fake_codex, ..Config::new(data_dir.clone()) };
    let mut h = boot_with(dir, cfg).await;

    let prefs = RoutingPreferencesWire {
        complex_plan_confirm: true,
        cross_platform_fallback: true,
        cross_platform_priority: vec!["codex-cli".into()],
        ..RoutingPreferencesWire::default()
    };
    assert!(matches!(
        h.cmd(Command::UpdateRoutingPreferences { preferences: prefs.clone() }).await,
        Outcome::Ok { .. }
    ));

    // Verify 0600 persistence of routing_preferences.json.
    assert_eq!(load_routing_preferences(&data_dir), prefs);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(data_dir.join(ROUTING_PREFS_FILE)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "routing_preferences.json must be mode 0600");
    }

    let Outcome::Ok { session_id: Some(sid), .. } = h
        .cmd(Command::CreateSession {
            agent: AgentKind::Claude,
            model: Some(AUTO_MODEL_ID.into()),
            workspace: h.ws.clone(),
        })
        .await
    else {
        panic!("session creation must succeed");
    };

    h.send(sid, "아키텍처 보안 감사해줘").await;
    h.state(TaskState::Completed).await;

    let evs = h.events();
    assert!(
        evs.iter().any(|e| {
            e.session_id == sid
                && matches!(
                    &e.body,
                    EventBody::ProviderChanged { profile_id, agent: AgentKind::Codex, .. } if profile_id == "codex-cli"
                )
        }),
        "expected ProviderChanged to codex-cli after claude-cli exhaustion"
    );
    assert!(
        evs.iter().any(|e| {
            e.session_id == sid
                && matches!(
                    &e.body,
                    EventBody::RouteAssigned { attribution }
                        if attribution.profile_id == "codex-cli"
                            && attribution.cross_fallback_from.as_deref() == Some("claude-cli")
                )
        }),
        "expected RouteAssigned recording cross_fallback_from claude-cli"
    );
    assert!(
        evs.iter().any(|e| matches!(&e.body, EventBody::AgentMessage { text } if text.contains("recovered on codex"))),
        "expected final answer from codex fallback"
    );
}

#[tokio::test]
async fn complex_auto_request_proposes_plan_and_waits_for_owner_confirmation() {
    let dir = tmp("pao-auto-complex-plan");
    let cfg = Config::new(dir.join("data"));
    let mut h = boot_with(dir, cfg).await;

    let Outcome::Ok { session_id: Some(sid), .. } = h
        .cmd(Command::CreateSession {
            agent: AgentKind::Mock,
            model: Some(AUTO_MODEL_ID.into()),
            workspace: h.ws.clone(),
        })
        .await
    else {
        panic!("mock auto session creation must succeed");
    };

    h.send(sid, "새로운 알림 모듈을 설계하고 구현 후 테스트까지 진행해줘").await;
    let plan_route = h.wait(|b| matches!(b, EventBody::RouteAssigned { .. })).await;
    let EventBody::RouteAssigned { attribution: plan_attr } = plan_route.body else { unreachable!() };
    assert_eq!(plan_attr.tier, "reasoning");
    assert_eq!(plan_attr.model, "mock-reasoning");

    let proposed = h.wait(|b| matches!(b, EventBody::WorkflowPlanProposed { .. })).await;
    let EventBody::WorkflowPlanProposed { plan_id, steps, requires_confirmation, .. } = proposed.body else {
        unreachable!()
    };
    assert!(requires_confirmation, "complex_plan_confirm defaults to true");
    assert_eq!(steps.len(), 1, "single-parent /plan uses one parent execution step: {steps:?}");
    assert_eq!(steps[0].id, "parent-run");
    assert_eq!(steps[0].tier, "coding");
    assert_eq!(steps[0].model, "mock-coding");
    h.state(TaskState::Completed).await;

    // Single-parent /plan mode MUST NOT spawn child workflow sessions.
    assert!(
        !h.events().iter().any(|e| matches!(e.body, EventBody::WorkflowStarted { .. })),
        "single-parent /plan mode must not spawn child workflows"
    );

    // Owner can answer clarifying questions directly inside the parent chat before approving.
    h.send(sid, "1. 푸시 알림 위주로 구현하고 2. 단위 테스트도 추가해줘").await;
    let followup_route = h.wait(|b| matches!(b, EventBody::RouteAssigned { .. })).await;
    let EventBody::RouteAssigned { attribution: follow_attr } = followup_route.body else { unreachable!() };
    assert_eq!(follow_attr.tier, "reasoning");
    let followup_msg = h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    let EventBody::AgentMessage { text: follow_text } = followup_msg.body else { unreachable!() };
    assert!(follow_text.contains("푸시 알림 위주"), "follow-up reply must reach parent session: {follow_text}");
    h.state(TaskState::Completed).await;

    // Mismatched session_id must be rejected without consuming the pending plan.
    let bad = h
        .cmd(Command::RespondWorkflowPlan { session_id: Uuid::now_v7(), plan_id: plan_id.clone(), approve: true })
        .await;
    assert!(matches!(bad, Outcome::Err { code: ErrorCode::NotFound, .. }), "{bad:?}");
    assert!(!h.events().iter().any(|e| matches!(e.body, EventBody::WorkflowStarted { .. })));

    // Approving runs execution inside the SAME parent session (`sid`), without spawning child sessions.
    let Outcome::Ok { session_id: Some(exec_sid), .. } =
        h.cmd(Command::RespondWorkflowPlan { session_id: sid, plan_id: plan_id.clone(), approve: true }).await
    else {
        panic!("approving plan must succeed");
    };
    assert_eq!(exec_sid, sid, "approved /plan execution must stay in the parent session");

    let exec_route = h.wait(|b| matches!(b, EventBody::RouteAssigned { .. })).await;
    let EventBody::RouteAssigned { attribution: exec_attr } = exec_route.body else { unreachable!() };
    assert_eq!(exec_attr.tier, "coding");
    assert_eq!(exec_attr.model, "mock-coding");
    h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    h.state(TaskState::Completed).await;

    let evs = h.events();
    assert!(evs.iter().any(|e| {
        e.session_id == sid
            && matches!(&e.body, EventBody::WorkflowPlanResolved { plan_id: pid, approved: true } if pid == &plan_id)
    }));
    assert!(
        !evs.iter().any(|e| matches!(e.body, EventBody::WorkflowStarted { .. })),
        "single-parent /plan mode must never start child workflows"
    );
    let session_count = evs.iter().filter(|e| matches!(e.body, EventBody::SessionCreated { .. })).count();
    assert_eq!(session_count, 1, "expected only 1 parent session, got {session_count}");
}

#[tokio::test]
async fn explicit_plan_command_supports_natural_approval_and_dev_prompt_avoids_office_hijack() {
    let dir = tmp("pao-explicit-plan");
    let cfg = Config::new(dir.join("data"));
    let mut h = boot_with(dir, cfg).await;

    // 1. Manual session uses `/plan ...`, accepts natural-language approval, and returns to normal mode afterward.
    let Outcome::Ok { session_id: Some(manual_sid), .. } = h
        .cmd(Command::CreateSession {
            agent: AgentKind::Mock,
            model: Some("mock-default".into()),
            workspace: h.ws.clone(),
        })
        .await
    else {
        panic!("manual session creation must succeed");
    };

    h.send(manual_sid, "/plan 로그인 버그 원인을 분석하고 고쳐줘").await;
    let proposed = h.wait(|b| matches!(b, EventBody::WorkflowPlanProposed { .. })).await;
    let EventBody::WorkflowPlanProposed { plan_id, steps, .. } = proposed.body else { unreachable!() };
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].tier, "manual");
    h.state(TaskState::Completed).await;

    h.send(manual_sid, "진행해줘").await;
    let exec_msg = h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    let EventBody::AgentMessage { text: exec_text } = exec_msg.body else { unreachable!() };
    assert!(exec_text.contains("실행 시작"), "natural approval must run execution turn: {exec_text}");
    h.state(TaskState::Completed).await;

    // After execution begins, subsequent turns are normal manual turns (no `/plan` prompt wrapper).
    h.send(manual_sid, "고마워").await;
    let normal_msg = h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    let EventBody::AgentMessage { text: normal_text } = normal_msg.body else { unreachable!() };
    assert!(!normal_text.contains("PAO /plan"), "plan mode must clear after approval: {normal_text}");
    h.state(TaskState::Completed).await;

    // 2. When `complex_plan_confirm` is disabled, a coding prompt containing "개발" must NOT be
    // hijacked into the default `개발` AI Office room workflow and runs directly on the parent session.
    let Outcome::Ok { .. } = h
        .cmd(Command::UpdateRoutingPreferences {
            preferences: RoutingPreferencesWire { complex_plan_confirm: false, ..RoutingPreferencesWire::default() },
        })
        .await
    else {
        panic!("updating routing preferences must succeed");
    };

    let Outcome::Ok { session_id: Some(auto_sid), .. } = h
        .cmd(Command::CreateSession {
            agent: AgentKind::Mock,
            model: Some(AUTO_MODEL_ID.into()),
            workspace: h.ws.clone(),
        })
        .await
    else {
        panic!("auto session creation must succeed");
    };

    h.send(auto_sid, "새로운 알림 모듈을 설계하고 개발 후 테스트까지 진행해줘").await;
    let direct_route = h.wait(|b| matches!(b, EventBody::RouteAssigned { .. })).await;
    let EventBody::RouteAssigned { attribution } = direct_route.body else { unreachable!() };
    assert_eq!(attribution.tier, "coding");
    assert_eq!(attribution.model, "mock-coding");
    h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    h.state(TaskState::Completed).await;

    let evs = h.events();
    assert!(evs.iter().any(|e| {
        e.session_id == manual_sid
            && matches!(&e.body, EventBody::WorkflowPlanResolved { plan_id: pid, approved: true } if pid == &plan_id)
    }));
    assert!(
        !evs.iter().any(|e| matches!(e.body, EventBody::WorkflowStarted { .. })),
        "neither /plan nor non-office '개발' prompt may trigger child workflows"
    );
}

#[test]
fn stats_compute_provider_usage_aggregates_tokens_and_cost_per_profile() {
    let s1 = Uuid::now_v7();
    let s2 = Uuid::now_v7();
    let mut seq = 0u64;
    let mut ev = |session_id: SessionId, body: EventBody| {
        seq += 1;
        Event { seq, id: Uuid::now_v7(), at: 1_700_000_000_000 + seq as i64, session_id, task_id: None, body }
    };

    let events = vec![
        ev(
            s1,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: "/tmp".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ),
        ev(s1, EventBody::Usage { input_tokens: 100, output_tokens: 50, cost_usd: Some(0.0125) }),
        ev(
            s1,
            EventBody::ProviderChanged {
                profile_id: "codex-cli".into(),
                agent: AgentKind::Codex,
                model: Some("gpt-5-codex".into()),
                handoff_messages: 2,
            },
        ),
        ev(s1, EventBody::Usage { input_tokens: 200, output_tokens: 80, cost_usd: Some(0.025) }),
        ev(
            s2,
            EventBody::SessionCreated {
                agent: AgentKind::Agy,
                model: None,
                workspace: "/tmp".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ),
        ev(s2, EventBody::Usage { input_tokens: 300, output_tokens: 120, cost_usd: None }),
        ev(s1, EventBody::Usage { input_tokens: 50, output_tokens: 20, cost_usd: Some(0.005) }),
    ];

    let totals = compute_provider_usage(&events);
    assert_eq!(
        totals.get("claude-cli"),
        Some(&ProviderUsageTotals { input_tokens: 100, output_tokens: 50, cost_micros: 12_500 })
    );
    assert_eq!(
        totals.get("codex-cli"),
        Some(&ProviderUsageTotals { input_tokens: 250, output_tokens: 100, cost_micros: 30_000 })
    );
    assert_eq!(
        totals.get("agy-cli"),
        Some(&ProviderUsageTotals { input_tokens: 300, output_tokens: 120, cost_micros: 0 })
    );
}
