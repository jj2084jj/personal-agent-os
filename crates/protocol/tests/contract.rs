//! Frozen v1 wire fixtures: every message must round-trip unchanged.
//! Breaking one of these means a protocol major bump.
use pao_protocol::{ClientMsg, ErrorCode, HostMsg};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

fn round_trip<T: Serialize + DeserializeOwned>(file: &str) {
    let all: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    for v in all {
        let msg: T = serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{e}: {v}"));
        assert_eq!(serde_json::to_value(&msg).unwrap(), v);
    }
}

#[test]
fn client_v1() {
    round_trip::<ClientMsg>("tests/fixtures/client_v1.json");
}

#[test]
fn host_v1() {
    round_trip::<HostMsg>("tests/fixtures/host_v1.json");
}

#[test]
fn unknown_error_code_from_newer_host() {
    let c: ErrorCode = serde_json::from_str("\"quota_exceeded\"").unwrap();
    assert_eq!(c, ErrorCode::Unknown);
}

#[test]
fn query_v1_round_trip() {
    use pao_protocol::{Query, QueryResult};
    for q in [r#"{"type":"devices"}"#, r#"{"type":"create_invite"}"#, r#"{"type":"revoke_device","id":"ab12"}"#] {
        let v: serde_json::Value = serde_json::from_str(q).unwrap();
        let parsed: Query = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), v);
    }
    let r = r#"{"type":"devices","devices":[{"id":"ab","name":"iPhone","paired_at":1}]}"#;
    let v: serde_json::Value = serde_json::from_str(r).unwrap();
    let parsed: QueryResult = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), v);
}

#[test]
fn v21_additive_query_and_result_round_trip() {
    use pao_protocol::{PromptFavoriteWire, ProviderStatusWire, Query, QueryResult, UncertainPublishWire};

    let queries = [
        Query::PromptFavorites,
        Query::SavePromptFavorite {
            id: "fav-1".into(),
            label: "Summary".into(),
            body: "Summarize key facts".into(),
            mode: "blog_post".into(),
            pinned: true,
        },
        Query::DeletePromptFavorite { id: "fav-1".into() },
        Query::Providers,
        Query::UncertainPublishes,
    ];
    for q in queries {
        let json = serde_json::to_value(&q).unwrap();
        let parsed: Query = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(parsed, q);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), json);
    }

    let results = [
        QueryResult::PromptFavorites {
            favorites: vec![PromptFavoriteWire {
                id: "fav-1".into(),
                label: "Summary".into(),
                body: "Summarize key facts".into(),
                mode: "blog_post".into(),
                pinned: true,
                shared: false,
            }],
        },
        QueryResult::Providers {
            providers: vec![
                ProviderStatusWire {
                    id: "claude-cli".into(),
                    provider: "anthropic".into(),
                    runtime: "claude_cli".into(),
                    billing: "unknown (CLI)".into(),
                    egress: "approved_cloud".into(),
                    gate_ready: true,
                    gate_reason: None,
                    display_name: "Claude Code CLI".into(),
                    default_model: "sonnet".into(),
                    models: vec![pao_protocol::ProviderModelWire {
                        model_id: "sonnet".into(),
                        label: "Sonnet".into(),
                        verification: "verified".into(),
                        failure_reason: None,
                    }],
                    connected: true,
                    connection_reason: None,
                    quota: None,
                },
                ProviderStatusWire {
                    id: "agy-cli".into(),
                    provider: "google".into(),
                    runtime: "agy_cli".into(),
                    billing: "unknown (CLI)".into(),
                    egress: "approved_cloud".into(),
                    gate_ready: false,
                    gate_reason: Some("UnverifiedHostApproval".into()),
                    display_name: "Antigravity CLI (agy)".into(),
                    default_model: "gemini-2.5-pro".into(),
                    models: vec![],
                    connected: false,
                    connection_reason: Some("CLI 미설치".into()),
                    quota: None,
                },
            ],
        },
        QueryResult::UncertainPublishes {
            publishes: vec![UncertainPublishWire {
                id: "pub-1".into(),
                channel: "naver-blog".into(),
                account_alias: "main".into(),
                revision_hash: "abc123".into(),
            }],
        },
    ];
    for r in results {
        let json = serde_json::to_value(&r).unwrap();
        let parsed: QueryResult = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(parsed, r);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), json);
    }

    let sid = pao_protocol::Uuid::now_v7();
    let switch_cmd = pao_protocol::Command::SwitchProvider {
        session_id: sid,
        profile_id: "openai-direct".into(),
        model: Some("gpt-4.1".into()),
    };
    let switch_json = serde_json::to_value(&switch_cmd).unwrap();
    assert_eq!(serde_json::from_value::<pao_protocol::Command>(switch_json).unwrap(), switch_cmd);

    let switched_ev = pao_protocol::EventBody::ProviderChanged {
        profile_id: "openai-direct".into(),
        agent: pao_protocol::AgentKind::Codex,
        model: Some("gpt-4.1".into()),
        handoff_messages: 4,
    };
    let ev_json = serde_json::to_value(&switched_ev).unwrap();
    assert_eq!(serde_json::from_value::<pao_protocol::EventBody>(ev_json).unwrap(), switched_ev);
}

#[test]
fn runtime_auto_routing_and_quota_wire_backward_compat_and_round_trip() {
    use pao_protocol::{
        AUTO_MODEL_ID, AgentKind, Command, EventBody, PlannedStepWire, ProviderQuotaBucketWire,
        ProviderQuotaStatusWire, ProviderStatusWire, Query, QueryResult, RouteAttributionWire, RoutingPreferencesWire,
        StepSpec, is_auto_model,
    };

    assert!(is_auto_model(AUTO_MODEL_ID));
    assert!(is_auto_model(" Auto "));
    assert!(!is_auto_model("sonnet"));

    // v1 ProviderStatusWire without connected / quota fields must still deserialize.
    let legacy_provider_json = r#"{
        "id": "claude-cli",
        "provider": "anthropic",
        "runtime": "claude_cli",
        "billing": "unknown (CLI)",
        "egress": "approved_cloud",
        "gate_ready": true,
        "gate_reason": null
    }"#;
    let legacy_provider: ProviderStatusWire = serde_json::from_str(legacy_provider_json).unwrap();
    assert!(!legacy_provider.connected);
    assert!(legacy_provider.connection_reason.is_none());
    assert!(legacy_provider.quota.is_none());

    // v1 StepSpec without role_id/profile_id/model/agent must deserialize and serialize unchanged.
    let legacy_step_json = r#"{"id":"s1","prompt":"check","depends_on":[],"isolate":false,"timeout_secs":null}"#;
    let legacy_step: StepSpec = serde_json::from_str(legacy_step_json).unwrap();
    assert!(legacy_step.role_id.is_none());
    assert!(legacy_step.model.is_none());
    assert_eq!(
        serde_json::to_value(&legacy_step).unwrap(),
        serde_json::from_str::<serde_json::Value>(legacy_step_json).unwrap()
    );

    // RoutingPreferencesWire defaults: complex_plan_confirm=true, cross_platform_fallback=false, auto_compact=true.
    let prefs: RoutingPreferencesWire = serde_json::from_str("{}").unwrap();
    assert!(prefs.complex_plan_confirm);
    assert!(!prefs.cross_platform_fallback);
    assert!(prefs.cross_platform_priority.is_empty());
    assert!(prefs.auto_compact_enabled);
    assert_eq!(prefs.auto_compact_threshold_chars, pao_protocol::DEFAULT_AUTO_COMPACT_THRESHOLD_CHARS);

    for q in [Query::RefreshProviderQuotas, Query::RoutingPreferences] {
        let v = serde_json::to_value(&q).unwrap();
        assert_eq!(serde_json::from_value::<Query>(v).unwrap(), q);
    }

    let quota = ProviderQuotaStatusWire {
        supported: true,
        summary: "Gemini 5h 94% · Weekly 28%".into(),
        buckets: vec![ProviderQuotaBucketWire {
            label: "Gemini Models".into(),
            window: "Five Hour Limit Remaining".into(),
            remaining_percent: Some(94),
            reset_at: Some("2026-12-05 03:49 KST".into()),
        }],
        pao_input_tokens: 1200,
        pao_output_tokens: 450,
        pao_cost_micros: 125_000,
        note: None,
    };
    assert!((quota.pao_cost_usd() - 0.125).abs() < 1e-9);

    let pref_result = QueryResult::RoutingPreferences {
        preferences: RoutingPreferencesWire {
            complex_plan_confirm: false,
            cross_platform_fallback: true,
            cross_platform_priority: vec!["claude-cli".into(), "agy-cli".into()],
            ..RoutingPreferencesWire::default()
        },
    };
    assert_eq!(
        serde_json::from_value::<QueryResult>(serde_json::to_value(&pref_result).unwrap()).unwrap(),
        pref_result
    );

    let sid = pao_protocol::Uuid::now_v7();
    for cmd in [
        Command::UpdateRoutingPreferences { preferences: RoutingPreferencesWire::default() },
        Command::RespondWorkflowPlan { session_id: sid, plan_id: "plan-1".into(), approve: true },
    ] {
        let v = serde_json::to_value(&cmd).unwrap();
        assert_eq!(serde_json::from_value::<Command>(v).unwrap(), cmd);
    }

    for ev in [
        EventBody::RouteAssigned {
            attribution: RouteAttributionWire {
                role_id: "developer".into(),
                role_label: "개발자".into(),
                tier: "coding".into(),
                profile_id: "agy-cli".into(),
                model: "gemini-4-neon-high".into(),
                mode: "auto".into(),
                activity: Some("코드 구현 응답 작성 중".into()),
                downgraded_from: None,
                cross_fallback_from: None,
            },
        },
        EventBody::WorkflowPlanProposed {
            plan_id: "plan-1".into(),
            title: "복합 작업 실행 계획".into(),
            steps: vec![PlannedStepWire {
                id: "s1".into(),
                role_id: "researcher".into(),
                role_label: "탐색".into(),
                tier: "fast".into(),
                profile_id: "agy-cli".into(),
                model: "gemini-4-carbon-low".into(),
                parallel_group: 1,
                summary: "관련 코드 조사".into(),
                depends_on: vec![],
            }],
            requires_confirmation: true,
            batch_approval_notice: None,
            representative_skill: None,
        },
        EventBody::WorkflowPlanResolved { plan_id: "plan-1".into(), approved: true },
        EventBody::SessionCompacted {
            compacted_messages: 14,
            retained_messages: 6,
            original_chars: 28_000,
            compacted_chars: 7_800,
            summary: "[목표·요구사항]\n- 핵심 요약".into(),
            used_ai: true,
        },
    ] {
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(serde_json::from_value::<EventBody>(v).unwrap(), ev);
    }

    let step_with_route = StepSpec {
        id: "s1".into(),
        prompt: "implement".into(),
        depends_on: vec![],
        isolate: false,
        timeout_secs: None,
        role_id: Some("developer".into()),
        profile_id: Some("agy-cli".into()),
        model: Some("gemini-4-neon-high".into()),
        agent: Some(AgentKind::Agy),
    };
    assert_eq!(
        serde_json::from_value::<StepSpec>(serde_json::to_value(&step_with_route).unwrap()).unwrap(),
        step_with_route
    );
}

#[test]
fn ai_office_and_unified_workflow_v1_backward_compat_and_round_trip() {
    use pao_protocol::{
        AgentKind, Command, DateTime, EmployeeSubtaskWire, EventBody, HostMsg, OfficeAccessLevel, OfficeFeedItemWire,
        OfficeRoomStatus, OfficeRoomWire, OfficeScheduleWire, OfficeSnapshotWire, OfficeSubtaskWire, OfficeTaskStatus,
        OfficeTaskWire, Query, QueryResult, SessionAlertKind, SkillInfo, StepSpec, StepState, Utc, Uuid, WorkflowSpec,
    };

    // 1. Legacy v1 payloads without any newly added fields deserialize with safe defaults
    //    and round-trip identically without breaking v1 fixtures.
    let legacy_welcome: HostMsg = serde_json::from_str(r#"{"type":"welcome","protocol":1,"latest_seq":7}"#).unwrap();
    assert_eq!(
        legacy_welcome,
        HostMsg::Welcome {
            protocol: 1,
            latest_seq: 7,
            is_owner: true,
            office_access: OfficeAccessLevel::Off,
            local_cli_control: false,
        }
    );
    assert_eq!(
        serde_json::to_value(&legacy_welcome).unwrap(),
        serde_json::json!({"type":"welcome","protocol":1,"latest_seq":7})
    );

    let guest_welcome = HostMsg::Welcome {
        protocol: 1,
        latest_seq: 9,
        is_owner: false,
        office_access: OfficeAccessLevel::Off,
        local_cli_control: false,
    };
    let guest_json = serde_json::to_value(&guest_welcome).unwrap();
    assert_eq!(guest_json["is_owner"], false);
    assert_eq!(serde_json::from_value::<HostMsg>(guest_json).unwrap(), guest_welcome);

    let legacy_session: EventBody =
        serde_json::from_str(r#"{"type":"session_created","agent":"claude","model":"sonnet","workspace":"/tmp/w"}"#)
            .unwrap();
    assert_eq!(
        legacy_session,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: "/tmp/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        }
    );

    let legacy_wf_spec: WorkflowSpec = serde_json::from_str(
        r#"{"name":"wf","workspace":"/w","steps":[{"id":"s1","prompt":"go"}],"max_parallel":2,"budget_usd":null,"model":null,"agent":"claude"}"#,
    )
    .unwrap();
    assert!(legacy_wf_spec.parent_session_id.is_none());
    assert!(!legacy_wf_spec.batch_approved);
    assert!(legacy_wf_spec.office_room_id.is_none());
    assert!(legacy_wf_spec.office_task_id.is_none());

    let legacy_wf_started: EventBody = serde_json::from_value(serde_json::json!({
        "type": "workflow_started",
        "spec": legacy_wf_spec,
    }))
    .unwrap();
    assert!(matches!(
        legacy_wf_started,
        EventBody::WorkflowStarted {
            parent_session_id: None,
            batch_approved: false,
            office_room_id: None,
            office_task_id: None,
            ..
        }
    ));

    let legacy_step_changed: EventBody =
        serde_json::from_str(r#"{"type":"workflow_step_changed","step_id":"s1","state":{"state":"done"}}"#).unwrap();
    assert_eq!(
        legacy_step_changed,
        EventBody::WorkflowStepChanged {
            step_id: "s1".into(),
            state: StepState::Done,
            role_id: None,
            step_title: None,
            summary: None,
            artifact_ids: vec![],
        }
    );

    let legacy_wf_finished: EventBody =
        serde_json::from_str(r#"{"type":"workflow_finished","ok":true,"reason":null}"#).unwrap();
    assert_eq!(
        legacy_wf_finished,
        EventBody::WorkflowFinished { ok: true, reason: None, summary: None, awaiting_review: false }
    );

    let legacy_plan: EventBody = serde_json::from_str(
        r#"{"type":"workflow_plan_proposed","plan_id":"p1","title":"plan","steps":[],"requires_confirmation":true}"#,
    )
    .unwrap();
    assert_eq!(
        legacy_plan,
        EventBody::WorkflowPlanProposed {
            plan_id: "p1".into(),
            title: "plan".into(),
            steps: vec![],
            requires_confirmation: true,
            batch_approval_notice: None,
            representative_skill: None,
        }
    );

    let legacy_skill: SkillInfo = serde_json::from_str(
        r#"{"id":"naver-blog","version":"2.0.0","builtin":true,"description":"desc","allowed_tools":["Read"]}"#,
    )
    .unwrap();
    assert!(!legacy_skill.representative);
    assert!(legacy_skill.companion_skills.is_empty());
    assert!(legacy_skill.default_room.is_none());

    // 2. Round-trip populated unified workflow & AI Office wire types.
    let ts: DateTime<Utc> = DateTime::from_timestamp(1_796_043_523, 0).unwrap();
    let parent_sid = Uuid::now_v7();
    let wf_id = Uuid::now_v7();

    let snapshot = OfficeSnapshotWire {
        rooms: vec![OfficeRoomWire {
            id: "blog-room".into(),
            name: "블로그 실".into(),
            description: "블로그 작성과 편집".into(),
            avatar_key: "blog".into(),
            skill_ids: vec!["naver-blog".into(), "tistory-blog".into()],
            is_default: true,
            status: OfficeRoomStatus::Working,
            status_bubble: "초안 작성 중".into(),
            pending_review_count: 1,
            active_task_count: 2,
        }],
        tasks: vec![OfficeTaskWire {
            id: "task-1".into(),
            room_id: "blog-room".into(),
            title: "신제품 리뷰 초안".into(),
            status: OfficeTaskStatus::AwaitingReview,
            workflow_id: Some(wf_id),
            session_id: Some(parent_sid),
            artifact_ids: vec!["draft-1.md".into()],
            summary: "검토 대기 중".into(),
            subtasks: vec![OfficeSubtaskWire {
                id: "sub-1".into(),
                task_id: "task-1".into(),
                title: "사진 캡션 확인".into(),
                assignee: "image-inspector".into(),
                done: false,
                created_at: ts,
                updated_at: ts,
            }],
            created_at: ts,
            updated_at: ts,
        }],
        feed: vec![OfficeFeedItemWire {
            id: "feed-1".into(),
            room_id: "blog-room".into(),
            room_name: "블로그 실".into(),
            actor: "blog-writer".into(),
            message: "초안 저장 완료".into(),
            level: "info".into(),
            at: ts,
        }],
        schedules: vec![OfficeScheduleWire {
            id: "sched-1".into(),
            room_id: "blog-room".into(),
            name: "주간 트렌드 초안".into(),
            prompt: "이번 주 기술 트렌드 블로그 초안 작성".into(),
            representative_skill: Some("naver-blog".into()),
            cron_expr: "0 9 * * 1".into(),
            enabled: true,
            last_run_at: None,
            next_run_at: Some(ts),
            last_status: Some("scheduled".into()),
            last_task_id: Some("task-1".into()),
            avatar_key: "emp-writer".into(),
            subtasks: vec![EmployeeSubtaskWire {
                id: "sub-1".into(),
                title: "키워드 수집".into(),
                prompt: "이번 주 키워드 수집".into(),
                assignee_employee_id: Some("sched-1".into()),
                depends_on: vec![],
                input_contract: None,
                output_contract: Some("keywords".into()),
                verification_check: None,
            }],
            favorite: true,
            is_running: false,
            completed_steps: 0,
            total_steps: 1,
            active_session_id: None,
            active_step_title: None,
            experimental: false,
            kill_date: None,
            target_success_rate_pct: None,
            eval_summary: None,
        }],
        total_pending_review: 1,
    };

    let legacy_sched: OfficeScheduleWire = serde_json::from_str(
        r#"{"id":"sched-legacy","room_id":"dev-room","name":"레거시","prompt":"체크","representative_skill":null,"cron_expr":"0 9 * * *","enabled":true,"last_run_at":null,"next_run_at":null,"last_status":null,"last_task_id":null}"#,
    )
    .unwrap();
    assert_eq!(legacy_sched.avatar_key, "");
    assert!(legacy_sched.subtasks.is_empty());
    assert!(!legacy_sched.favorite);
    assert!(!legacy_sched.is_running);

    let compress_q = Query::CompressSessionForEmployee { session_id: parent_sid };
    assert_eq!(serde_json::from_value::<Query>(serde_json::to_value(&compress_q).unwrap()).unwrap(), compress_q);
    let draft_res = QueryResult::EmployeeDraft {
        suggested_name: "블로그 초안 직원".into(),
        summary_prompt: "1) 키워드 조사\n2) 초안 작성".into(),
        subtasks: vec![EmployeeSubtaskWire {
            id: "step-1".into(),
            title: "키워드 조사".into(),
            prompt: "키워드를 조사한다".into(),
            ..Default::default()
        }],
        used_ai: true,
    };
    assert_eq!(serde_json::from_value::<QueryResult>(serde_json::to_value(&draft_res).unwrap()).unwrap(), draft_res);
    let alert_ev = EventBody::SessionAlert {
        kind: SessionAlertKind::NeedsInput,
        title: "확인 필요".into(),
        message: "톤을 정해주세요".into(),
        employee_id: Some("sched-1".into()),
        room_id: Some("marketing-room".into()),
    };
    assert_eq!(serde_json::from_value::<EventBody>(serde_json::to_value(&alert_ev).unwrap()).unwrap(), alert_ev);

    let q_json = serde_json::to_value(&Query::OfficeState).unwrap();
    assert_eq!(serde_json::from_value::<Query>(q_json).unwrap(), Query::OfficeState);

    let qr = QueryResult::OfficeState { snapshot: snapshot.clone() };
    let qr_json = serde_json::to_value(&qr).unwrap();
    assert_eq!(serde_json::from_value::<QueryResult>(qr_json).unwrap(), qr);

    let cmds = vec![
        Command::SaveOfficeRoom {
            room_id: Some("custom-room".into()),
            name: "리서치 실".into(),
            description: "자료 조사".into(),
            avatar_key: "research".into(),
            skill_ids: vec!["browser-operator".into()],
        },
        Command::DeleteOfficeRoom { room_id: "custom-room".into() },
        Command::CreateOfficeTask { room_id: "blog-room".into(), title: "새 글".into(), summary: "요약".into() },
        Command::UpdateOfficeTaskStatus { task_id: "task-1".into(), status: OfficeTaskStatus::Done },
        Command::AddOfficeSubtask { task_id: "task-1".into(), title: "최종 검수".into(), assignee: "owner".into() },
        Command::ToggleOfficeSubtask { task_id: "task-1".into(), subtask_id: "sub-1".into(), done: true },
        Command::DeleteOfficeSubtask { task_id: "task-1".into(), subtask_id: "sub-1".into() },
        Command::SaveOfficeSchedule {
            schedule_id: None,
            room_id: "blog-room".into(),
            name: "매일 오전 브리핑".into(),
            prompt: "브리핑 작성".into(),
            representative_skill: Some("naver-blog".into()),
            cron_expr: "30 8 * * 1-5".into(),
            enabled: true,
            avatar_key: Some("emp-writer".into()),
            subtasks: vec![],
            favorite: Some(true),
        },
        Command::DeleteOfficeSchedule { schedule_id: "sched-1".into() },
        Command::RunOfficeScheduleNow {
            schedule_id: "sched-1".into(),
            extra_prompt: Some("오늘 핵심 이슈 포함".into()),
            session_id: None,
        },
        Command::CancelEmployeeRun { session_id: Uuid::nil() },
        Command::ProposeEmployeeImprovement { schedule_id: "sched-1".into() },
        Command::ApplyEmployeeImprovement { proposal_id: "prop-1".into() },
        Command::RollbackEmployeeRevision { proposal_id: "prop-1".into() },
        Command::DismissEmployeeImprovement { proposal_id: "prop-1".into() },
        Command::RecordImpossibleEntry {
            schedule_id: Some("sched-1".into()),
            title: "캡차 통과".into(),
            prompt: "로그인 후 캡차 해결".into(),
            model_or_runtime: "claude-cli".into(),
            failed_check: "captcha gate".into(),
            root_cause: "env_constraint".into(),
        },
        Command::RerunImpossibleEntry { entry_id: "IMP-1".into(), model: Some("claude-sonnet-4-6".into()) },
        Command::RetireExperimentalEmployee { schedule_id: "sched-1".into(), reason: "kill date reached".into() },
    ];
    for cmd in cmds {
        let v = serde_json::to_value(&cmd).unwrap();
        assert_eq!(serde_json::from_value::<Command>(v).unwrap(), cmd);
    }

    let rich_spec = WorkflowSpec {
        name: "blog-pipeline".into(),
        workspace: "/tmp/ws".into(),
        steps: vec![StepSpec {
            id: "draft".into(),
            prompt: "write".into(),
            depends_on: vec![],
            isolate: false,
            timeout_secs: None,
            role_id: Some("blog-writer".into()),
            profile_id: None,
            model: None,
            agent: None,
        }],
        max_parallel: 2,
        budget_usd: Some(1.5),
        model: None,
        agent: AgentKind::Claude,
        parent_session_id: Some(parent_sid),
        batch_approved: true,
        office_room_id: Some("blog-room".into()),
        office_task_id: Some("task-1".into()),
    };
    let events = vec![
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: "/tmp/ws".into(),
            parent_session_id: Some(parent_sid),
            hidden_from_sidebar: true,
            office_room_id: Some("blog-room".into()),
        },
        EventBody::WorkflowStarted {
            spec: rich_spec,
            parent_session_id: Some(parent_sid),
            batch_approved: true,
            office_room_id: Some("blog-room".into()),
            office_task_id: Some("task-1".into()),
        },
        EventBody::WorkflowStepChanged {
            step_id: "draft".into(),
            state: StepState::Done,
            role_id: Some("blog-writer".into()),
            step_title: Some("초안 작성".into()),
            summary: Some("본문 3단락 생성".into()),
            artifact_ids: vec!["draft-1.md".into()],
        },
        EventBody::WorkflowFinished {
            ok: true,
            reason: None,
            summary: Some("검토 준비 완료".into()),
            awaiting_review: true,
        },
        EventBody::WorkflowPlanProposed {
            plan_id: "plan-2".into(),
            title: "블로그 작성".into(),
            steps: vec![],
            requires_confirmation: true,
            batch_approval_notice: Some(
                "중간 브라우저·초안 도구는 일괄 승인되며 발행·로그인은 별도 승인합니다.".into(),
            ),
            representative_skill: Some("naver-blog".into()),
        },
        EventBody::OfficeStateUpdated { snapshot },
    ];
    for ev in events {
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(serde_json::from_value::<EventBody>(v).unwrap(), ev);
    }

    let rich_skill = SkillInfo {
        id: "naver-blog".into(),
        version: "2.0.0".into(),
        builtin: true,
        description: "Naver".into(),
        allowed_tools: vec!["mcp__pao__blog_draft_save".into()],
        representative: true,
        companion_skills: vec!["blog-pm".into(), "blog-writer".into()],
        default_room: Some("blog-room".into()),
    };
    let sk_json = serde_json::to_value(&rich_skill).unwrap();
    assert_eq!(serde_json::from_value::<SkillInfo>(sk_json).unwrap(), rich_skill);
}

#[test]
fn office_access_level_v1_backward_compat_and_round_trip() {
    use pao_protocol::{DeviceInfo, EventBody, HostMsg, OfficeAccessLevel, Query};

    // Helper predicates and Default
    assert_eq!(OfficeAccessLevel::default(), OfficeAccessLevel::Off);
    assert!(OfficeAccessLevel::Off.is_off());
    assert!(!OfficeAccessLevel::Off.can_read());
    assert!(!OfficeAccessLevel::Off.can_manage());

    assert!(!OfficeAccessLevel::ReadOnly.is_off());
    assert!(OfficeAccessLevel::ReadOnly.can_read());
    assert!(!OfficeAccessLevel::ReadOnly.can_manage());

    assert!(!OfficeAccessLevel::Manage.is_off());
    assert!(OfficeAccessLevel::Manage.can_read());
    assert!(OfficeAccessLevel::Manage.can_manage());

    // a) DeviceInfo: missing office_access defaults to Off and omits field when Off
    let legacy_device_json = serde_json::json!({"id": "dev-1", "name": "iPhone", "paired_at": 1700000000});
    let legacy_device: DeviceInfo = serde_json::from_value(legacy_device_json.clone()).unwrap();
    assert_eq!(legacy_device.office_access, OfficeAccessLevel::Off);
    let legacy_device_out = serde_json::to_value(&legacy_device).unwrap();
    assert_eq!(legacy_device_out, legacy_device_json);
    assert!(legacy_device_out.get("office_access").is_none());

    for (level, wire_str) in [(OfficeAccessLevel::ReadOnly, "read_only"), (OfficeAccessLevel::Manage, "manage")] {
        let device = DeviceInfo {
            id: "dev-2".into(),
            name: "iPad".into(),
            paired_at: 1700000001,
            office_access: level,
            local_cli_control: false,
            account_access: false,
        };
        let v = serde_json::to_value(&device).unwrap();
        assert_eq!(v["office_access"], wire_str);
        assert!(v.get("local_cli_control").is_none());
        assert_eq!(serde_json::from_value::<DeviceInfo>(v).unwrap(), device);
    }

    // b) HostMsg::Welcome: missing office_access defaults to Off and omits field when Off
    let legacy_welcome_json = serde_json::json!({"type": "welcome", "protocol": 1, "latest_seq": 42});
    let legacy_welcome: HostMsg = serde_json::from_value(legacy_welcome_json.clone()).unwrap();
    assert_eq!(
        legacy_welcome,
        HostMsg::Welcome {
            protocol: 1,
            latest_seq: 42,
            is_owner: true,
            office_access: OfficeAccessLevel::Off,
            local_cli_control: false,
        }
    );
    let legacy_welcome_out = serde_json::to_value(&legacy_welcome).unwrap();
    assert_eq!(legacy_welcome_out, legacy_welcome_json);
    assert!(legacy_welcome_out.get("office_access").is_none());
    assert!(legacy_welcome_out.get("local_cli_control").is_none());

    for (level, wire_str) in [(OfficeAccessLevel::ReadOnly, "read_only"), (OfficeAccessLevel::Manage, "manage")] {
        let welcome = HostMsg::Welcome {
            protocol: 1,
            latest_seq: 43,
            is_owner: false,
            office_access: level,
            local_cli_control: false,
        };
        let v = serde_json::to_value(&welcome).unwrap();
        assert_eq!(v["is_owner"], false);
        assert_eq!(v["office_access"], wire_str);
        assert_eq!(serde_json::from_value::<HostMsg>(v).unwrap(), welcome);
    }

    // c) Query::SetDeviceOfficeAccess & EventBody::DeviceOfficeAccessChanged round-trip
    for (level, wire_str) in [
        (OfficeAccessLevel::Off, "off"),
        (OfficeAccessLevel::ReadOnly, "read_only"),
        (OfficeAccessLevel::Manage, "manage"),
    ] {
        let query = Query::SetDeviceOfficeAccess { id: "dev-1".into(), access: level };
        let qv = serde_json::to_value(&query).unwrap();
        assert_eq!(qv, serde_json::json!({"type": "set_device_office_access", "id": "dev-1", "access": wire_str}));
        assert_eq!(serde_json::from_value::<Query>(qv).unwrap(), query);

        let ev = EventBody::DeviceOfficeAccessChanged { device_id: "dev-1".into(), access: level };
        let ev_v = serde_json::to_value(&ev).unwrap();
        assert_eq!(
            ev_v,
            serde_json::json!({"type": "device_office_access_changed", "device_id": "dev-1", "access": wire_str})
        );
        assert_eq!(serde_json::from_value::<EventBody>(ev_v).unwrap(), ev);
    }
}

#[test]
fn v21_remote_local_cli_control_wire_round_trip_and_defaults() {
    use pao_protocol::{
        ApprovalRequest, DeviceInfo, EventBody, HostMsg, LocalWorkspaceEntry, OfficeAccessLevel, Query, QueryResult,
        Risk, Uuid,
    };

    // DeviceInfo & Welcome default local_cli_control to false when omitted.
    let old_dev: DeviceInfo = serde_json::from_str(r#"{"id":"dev-1","name":"iPhone","paired_at":100}"#).unwrap();
    assert!(!old_dev.local_cli_control);
    let enabled_dev = DeviceInfo {
        id: "dev-1".into(),
        name: "iPhone".into(),
        paired_at: 100,
        office_access: OfficeAccessLevel::Off,
        local_cli_control: true,
        account_access: false,
    };
    let dev_json = serde_json::to_value(&enabled_dev).unwrap();
    assert_eq!(dev_json["local_cli_control"], true);
    assert_eq!(serde_json::from_value::<DeviceInfo>(dev_json).unwrap(), enabled_dev);

    let welcome = HostMsg::Welcome {
        protocol: 1,
        latest_seq: 99,
        is_owner: false,
        office_access: OfficeAccessLevel::Manage,
        local_cli_control: true,
    };
    let w_json = serde_json::to_value(&welcome).unwrap();
    assert_eq!(w_json["local_cli_control"], true);
    assert_eq!(serde_json::from_value::<HostMsg>(w_json).unwrap(), welcome);

    // ApprovalRequest omits warning when None and round-trips when Some.
    let legacy_req_json = serde_json::json!({
        "approval_id": Uuid::nil(),
        "task_id": Uuid::nil(),
        "tool": "Bash",
        "input": {"command": "ls"},
        "risk": "low",
        "action_hash": "abc",
        "expires_at": 500
    });
    let legacy_req: ApprovalRequest = serde_json::from_value(legacy_req_json.clone()).unwrap();
    assert_eq!(legacy_req.warning, None);
    assert_eq!(serde_json::to_value(&legacy_req).unwrap(), legacy_req_json);

    let warned_req = ApprovalRequest { warning: Some("보안 핵심 파일 수정 경고".into()), ..legacy_req };
    let warned_json = serde_json::to_value(&warned_req).unwrap();
    assert_eq!(warned_json["warning"], "보안 핵심 파일 수정 경고");
    assert_eq!(serde_json::from_value::<ApprovalRequest>(warned_json).unwrap(), warned_req);

    // Queries, QueryResult::LocalWorkspaces, and EventBody::DeviceLocalCliControlChanged
    for q in [Query::SetDeviceLocalCliControl { id: "dev-1".into(), enabled: true }, Query::ListLocalWorkspaces] {
        let qv = serde_json::to_value(&q).unwrap();
        assert_eq!(serde_json::from_value::<Query>(qv).unwrap(), q);
    }
    let res = QueryResult::LocalWorkspaces {
        recent: vec![LocalWorkspaceEntry {
            label: "personal-agent-os".into(),
            path: "/Users/owner/personal-agent-os".into(),
            kind: "recent".into(),
        }],
        presets: vec![LocalWorkspaceEntry {
            label: "바탕화면".into(),
            path: "/Users/owner/Desktop".into(),
            kind: "preset".into(),
        }],
        home_dir: "/Users/owner".into(),
    };
    let rv = serde_json::to_value(&res).unwrap();
    assert_eq!(serde_json::from_value::<QueryResult>(rv).unwrap(), res);

    let ev = EventBody::DeviceLocalCliControlChanged { device_id: "dev-1".into(), enabled: false };
    let ev_v = serde_json::to_value(&ev).unwrap();
    assert_eq!(serde_json::from_value::<EventBody>(ev_v).unwrap(), ev);

    let grant_q = Query::MediaUploadGrant;
    let grant_qv = serde_json::to_value(&grant_q).unwrap();
    assert_eq!(serde_json::from_value::<Query>(grant_qv).unwrap(), grant_q);

    let grant_res = QueryResult::MediaUploadGrant {
        upload_url: "http://192.168.0.200:4100/api/uploads/stream".into(),
        bearer_token: "cf_upl_test".into(),
        expires_in_secs: 900,
    };
    let grant_rv = serde_json::to_value(&grant_res).unwrap();
    assert_eq!(serde_json::from_value::<QueryResult>(grant_rv).unwrap(), grant_res);

    let _ = Risk::High;
}
