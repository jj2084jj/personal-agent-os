use super::*;
use crate::{Item, TurnMetrics};
use super::models::*;
use std::cell::RefCell;

#[derive(Default)]
struct MockTransport {
    commands: RefCell<Vec<(CommandId, Command)>>,
    queries: RefCell<Vec<(Uuid, Query)>>,
    runtime: Option<tokio::runtime::Handle>,
}

impl CommandTransport for MockTransport {
    fn send_command(&self, cmd: Command) -> CommandId {
        let id = Uuid::now_v7();
        self.commands.borrow_mut().push((id, cmd));
        id
    }

    fn send_query(&self, query: Query) -> Uuid {
        let id = Uuid::now_v7();
        self.queries.borrow_mut().push((id, query));
        id
    }

    fn runtime_handle(&self) -> Option<tokio::runtime::Handle> {
        self.runtime.clone()
    }
}

fn host_ev(seq: u64, session_id: SessionId, task_id: Option<TaskId>, body: EventBody) -> ClientEvent {
    ClientEvent::Host(HostMsg::Event(Event { seq, id: Uuid::now_v7(), at: 0, session_id, task_id, body }))
}

#[test]
fn facade_enforces_preconditions_and_projects_headless_snapshot() {
    let mut disconnected: AppFacade<MockTransport> = AppFacade::new(None);
    assert_eq!(disconnected.dispatch(AppIntent::EmergencyStop), Err(FacadeError::Disconnected));

    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    // Sending a message before creating a session fails cleanly.
    assert_eq!(app.dispatch(AppIntent::SendMessage { text: "hello".into() }), Err(FacadeError::NoActiveSession));
    assert_eq!(app.dispatch(AppIntent::SendMessage { text: "   ".into() }), Err(FacadeError::EmptyMessage));

    // Create session and simulate Host CommandResult + SessionCreated event.
    let DispatchAck::CommandSent(create_cmd_id) = app
        .dispatch(AppIntent::CreateSession {
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: "/work".into(),
        })
        .unwrap()
    else {
        panic!("expected CommandSent");
    };
    let sid = Uuid::now_v7();
    app.on_event(&host_ev(
        1,
        sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: "/work".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id: create_cmd_id,
        outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
    }));

    // Dispatch message & model switch through the explicit facade.
    assert!(matches!(
        app.dispatch(AppIntent::SendMessage { text: "  블로그 초안 써줘  ".into() }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(matches!(
        app.dispatch(AppIntent::SetModel { model: Some("opus".into()) }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(matches!(app.dispatch(AppIntent::RefreshAdmin(AdminResource::Skills)), Ok(DispatchAck::QuerySent(_))));

    let snap = app.snapshot();
    assert!(snap.connected);
    assert_eq!(snap.sessions.len(), 1);
    assert_eq!(snap.active_session.as_ref().map(|s| s.summary.id), Some(sid));

    // Verify trimmed message & model change reached transport without UI coupling.
    let transport = app.transport.as_ref().unwrap();
    assert_eq!(transport.commands.borrow().len(), 3);
    assert_eq!(
        transport.commands.borrow()[1].1,
        Command::SendMessage { session_id: sid, text: "블로그 초안 써줘".into() }
    );
    assert_eq!(transport.queries.borrow().len(), 2);
    assert_eq!(transport.queries.borrow()[0].1, Query::RoutingPreferences);
    assert_eq!(transport.queries.borrow()[1].1, Query::Skills);
}

#[test]
fn facade_tracks_running_task_cancel_and_session_close_fallback() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    let (s1, s2, t1) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

    app.on_event(&host_ev(
        1,
        s1,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Mock,
            model: None,
            workspace: "/a".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    app.on_event(&host_ev(
        2,
        s2,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Mock,
            model: None,
            workspace: "/b".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));

    // Select s1; canceling with no running task fails cleanly.
    assert_eq!(app.dispatch(AppIntent::SelectSession(s1)), Ok(DispatchAck::LocalStateChanged));
    assert_eq!(app.dispatch(AppIntent::CancelActiveTask), Err(FacadeError::NoRunningTask));

    // Mark task running; cancel succeeds with the active task_id.
    app.on_event(&host_ev(3, s1, Some(t1), EventBody::TaskStateChanged { state: TaskState::Running }));
    assert!(matches!(app.dispatch(AppIntent::CancelActiveTask), Ok(DispatchAck::CommandSent(_))));

    // Closing s1 automatically shifts selection to s2.
    app.on_event(&host_ev(4, s1, None, EventBody::SessionClosed));
    assert_eq!(app.snapshot().active_session.map(|s| s.summary.id), Some(s2));
}

#[test]
fn admin_panel_projects_query_cache_without_exposing_state() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    {
        let p = app.admin_panel();
        assert!(p.devices.is_none() && p.skills.is_none() && p.stats.is_none());
        assert!(p.audit.is_empty() && p.workflows.is_empty());
    }
    app.set_admin_error(Some("boom".into()));
    assert_eq!(app.admin_panel().error.as_deref(), Some("boom"));
    app.clear_admin_artifact();
    assert!(app.admin_panel().error.is_none());

    let sid = Uuid::now_v7();
    app.on_event(&host_ev(
        1,
        sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Mock,
            model: None,
            workspace: "/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    assert_eq!(app.admin_panel().audit.len(), 1, "events reach the audit trail");
}

#[test]
fn snapshot_projects_pending_approvals_and_session_summaries() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    let sid = Uuid::now_v7();
    app.on_event(&host_ev(
        1,
        sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Mock,
            model: Some("m".into()),
            workspace: "/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    let snap = app.snapshot();
    assert!(snap.connected && snap.pending_approvals.is_empty());
    assert_eq!(snap.sessions[0].model.as_deref(), Some("m"));
    assert_eq!(snap.sessions[0].pending_approvals, 0);
    assert!(!snap.sessions[0].busy);
    assert_eq!(snap.section, AppSection::Chat);
    app.dispatch(AppIntent::SelectSection(AppSection::Admin)).unwrap();
    assert_eq!(app.snapshot().section, AppSection::Admin);
}

#[test]
fn facade_forbids_offline_approval_queueing() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    let intent = AppIntent::RespondApproval {
        approval_id: Uuid::now_v7(),
        action_hash: "h".into(),
        response: ApprovalResponse::ApproveOnce,
    };
    // Disconnected state must fail closed and never enqueue an approval command.
    assert_eq!(app.dispatch(intent.clone()), Err(FacadeError::OfflineApprovalForbidden));
    assert!(app.transport.as_ref().unwrap().commands.borrow().is_empty());

    app.on_event(&ClientEvent::Connected);
    assert!(matches!(app.dispatch(intent), Ok(DispatchAck::CommandSent(_))));
}

#[test]
fn overview_snapshot_and_admin_panel_project_full_read_models_via_mock_transport() {
    let mut app: AppFacade<MockTransport> = AppFacade::new(None);
    assert!(!app.has_transport());
    app.attach_transport(MockTransport::default());
    assert!(app.has_transport());

    app.on_event(&ClientEvent::Connected);

    // Create a session and verify pending_create tracking before CommandResult arrives.
    let DispatchAck::CommandSent(create_id) = app
        .dispatch(AppIntent::CreateSession {
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: "/proj".into(),
        })
        .unwrap()
    else {
        panic!("expected CommandSent");
    };
    assert!(app.is_pending_create(create_id));

    let (sid, tid, aid, wid) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    app.on_event(&host_ev(
        1,
        sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: "/proj".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id: create_id,
        outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
    }));
    assert!(!app.is_pending_create(create_id));
    assert_eq!(app.selected_session(), Some(sid));
    assert_eq!(app.active_session().map(|s| s.id), Some(sid));

    // Stream delta, write artifact, and raise an approval request.
    app.on_event(&host_ev(2, sid, Some(tid), EventBody::TaskCreated { text: "배포 점검".into() }));
    app.on_event(&host_ev(3, sid, Some(tid), EventBody::TaskStateChanged { state: TaskState::Running }));
    app.on_event(&ClientEvent::Host(HostMsg::Delta {
        session_id: sid, task_id: tid, text: "점검 중…".into()
    }));
    app.on_event(&host_ev(
        4,
        sid,
        Some(tid),
        EventBody::ToolStarted {
            call_id: "c1".into(),
            name: "Write".into(),
            input: serde_json::json!({"file_path": "/proj/report.md"}),
        },
    ));
    let req = ApprovalRequest {
        approval_id: aid,
        task_id: tid,
        tool: "Bash".into(),
        input: serde_json::json!({"command": "git status"}),
        risk: Risk::Medium,
        action_hash: "hash-123".into(),
        expires_at: 0,
        warning: None,
    };
    app.on_event(&host_ev(5, sid, Some(tid), EventBody::ApprovalRequested(req.clone())));
    app.on_event(&host_ev(
        6,
        sid,
        Some(tid),
        EventBody::Usage { input_tokens: 10, output_tokens: 20, cost_usd: Some(0.25) },
    ));

    // Start a workflow so both snapshot and admin_panel project it.
    let wf_spec = WorkflowSpec {
        name: "ci-check".into(),
        workspace: "/proj".into(),
        steps: vec![StepSpec {
            id: "lint".into(),
            prompt: "cargo clippy".into(),
            depends_on: vec![],
            isolate: false,
            timeout_secs: Some(60),
            role_id: None,
            profile_id: None,
            model: None,
            agent: None,
        }],
        max_parallel: 1,
        budget_usd: Some(1.0),
        model: None,
        agent: AgentKind::Mock,
        parent_session_id: None,
        batch_approved: false,
        office_room_id: None,
        office_task_id: None,
    };
    app.on_event(&host_ev(
        7,
        wid,
        None,
        EventBody::WorkflowStarted {
            spec: wf_spec,
            parent_session_id: None,
            batch_approved: false,
            office_room_id: None,
            office_task_id: None,
        },
    ));

    // Dispatch admin & artifact queries through MockTransport and populate the query cache.
    for intent in [
        AppIntent::RefreshAdmin(AdminResource::Devices),
        AppIntent::RefreshAdmin(AdminResource::Skills),
        AppIntent::RefreshAdmin(AdminResource::Accounts),
        AppIntent::RefreshAdmin(AdminResource::Stats),
        AppIntent::CreateInvite,
        AppIntent::ReadArtifact { session_id: sid, path: "/proj/report.md".into() },
    ] {
        assert!(matches!(app.dispatch(intent), Ok(DispatchAck::QuerySent(_))));
    }
    assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), 7);

    for res in [
        QueryResult::Devices {
            devices: vec![DeviceInfo {
                id: "d1".into(),
                name: "iPhone".into(),
                paired_at: 100,
                office_access: OfficeAccessLevel::Off,
                local_cli_control: false,
                account_access: false,
            }],
        },
        QueryResult::Skills {
            skills: vec![SkillInfo {
                id: "blog".into(),
                version: "1.0.0".into(),
                builtin: true,
                description: "Blog writer".into(),
                allowed_tools: vec!["Read".into()],
                representative: false,
                companion_skills: vec![],
                default_room: None,
            }],
        },
        QueryResult::Accounts {
            accounts: vec![AccountInfo {
                id: "naver".into(),
                service: "Naver".into(),
                alias: "main".into(),
                purpose: "blog".into(),
                allowed_origins: vec!["https://nid.naver.com".into()],
            }],
        },
        QueryResult::Stats { stats: StatsInfo { tasks: 3, completed: 2, cost_usd: 0.25, ..Default::default() } },
        QueryResult::Invite { json: "{\"room\":\"r\"}".into() },
        QueryResult::Artifact {
            artifact: ArtifactContent {
                path: "/proj/report.md".into(),
                size: 12,
                text: Some("# Report".into()),
                image_base64: None,
                truncated: false,
            },
        },
    ] {
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult { query_id: Uuid::nil(), result: res }));
    }

    // Check overview + snapshot projections.
    app.set_last_error(Some("local warning".into()));
    let overview = app.overview();
    assert!(overview.connected);
    assert_eq!(overview.sessions.len(), 1);
    assert_eq!(overview.pending_approvals, vec![ApprovalCardVm { session_id: sid, request: req }]);

    let snap = app.snapshot();
    assert_eq!(snap.last_error.as_deref(), Some("local warning"));
    assert_eq!(snap.workflows.len(), 1);
    assert_eq!(snap.workflows[0].name, "ci-check");
    let active = snap.active_session.expect("active session projected");
    assert!(active.summary.busy);
    assert_eq!(active.summary.pending_approvals, 1);
    assert_eq!(active.summary.artifact_count, 1);
    assert_eq!(active.summary.cost_usd, 0.25);
    assert_eq!(active.streaming, "점검 중…");
    assert_eq!(active.artifacts, vec![PathBuf::from("/proj/report.md")]);

    // Check borrowed AdminPanelVm projection and cache-clearing helpers.
    {
        let panel = app.admin_panel();
        assert_eq!(panel.devices.as_ref().map(Vec::len), Some(1));
        assert_eq!(panel.skills.as_ref().unwrap()[0].id, "blog");
        assert_eq!(panel.accounts.as_ref().unwrap()[0].id, "naver");
        assert_eq!(panel.stats.as_ref().unwrap().tasks, 3);
        assert_eq!(panel.invite.as_deref(), Some("{\"room\":\"r\"}"));
        assert_eq!(panel.artifact.as_ref().and_then(|a| a.text.as_deref()), Some("# Report"));
        assert_eq!(panel.workflows.len(), 1);
        assert_eq!(panel.audit.len(), 7);
    }
    app.clear_admin_invite();
    app.clear_admin_artifact();
    let panel = app.admin_panel();
    assert!(panel.invite.is_none());
    assert!(panel.artifact.is_none());
}

#[test]
fn user_preferences_and_prompt_favorites_enforce_secret_guard_and_pin_ordering() {
    let mut app: AppFacade<MockTransport> = AppFacade::new(None);

    // Starter favorites are pre-populated with web/blog workflows and zero secrets.
    let initial = app.prompt_favorites();
    assert_eq!(initial.len(), 4);
    assert!(initial.iter().any(|f| f.label == "웹 최저가 비교" && f.mode == SessionMode::BrowserTask));
    assert!(initial.iter().any(|f| f.label == "웹 페이지 요약" && f.mode == SessionMode::BrowserTask));
    assert!(initial.iter().any(|f| f.label == "/browser-operator" && f.body == "/browser-operator "));
    assert!(initial.iter().any(|f| f.label == "/naver-blog" && f.mode == SessionMode::BlogPost));

    // Reject secret patterns in body or label (POL-UI-03).
    for bad_body in [
        "내 키는 sk-ant-api03-1234567890",
        "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9",
        "네이버 로그인 password=supersecret",
        "API_KEY=abcd1234",
    ] {
        assert_eq!(
            app.dispatch(AppIntent::SavePromptFavorite {
                id: None,
                label: "잘못된 프롬프트".into(),
                body: bad_body.into(),
                mode: SessionMode::GeneralChat,
                pinned: false,
            }),
            Err(FacadeError::SecretInFavoriteForbidden),
            "secret body must be rejected: {bad_body}"
        );
    }
    assert_eq!(
        app.dispatch(AppIntent::SavePromptFavorite {
            id: None,
            label: "sk-ant-leak".into(),
            body: "정상 본문".into(),
            mode: SessionMode::GeneralChat,
            pinned: false,
        }),
        Err(FacadeError::SecretInFavoriteForbidden)
    );
    assert_eq!(
        app.dispatch(AppIntent::SavePromptFavorite {
            id: None,
            label: "빈 본문".into(),
            body: "   ".into(),
            mode: SessionMode::GeneralChat,
            pinned: false,
        }),
        Err(FacadeError::EmptyMessage)
    );

    // Add an unpinned favorite, toggle pin, and delete.
    assert_eq!(
        app.dispatch(AppIntent::SavePromptFavorite {
            id: Some("custom-1".into()),
            label: String::new(),
            body: "과장 형용사 빼고 사실 위주로 다듬어줘".into(),
            mode: SessionMode::BlogPost,
            pinned: false,
        }),
        Ok(DispatchAck::LocalStateChanged)
    );
    let after_add = app.prompt_favorites();
    assert_eq!(after_add.len(), 5);
    assert_eq!(after_add.last().unwrap().id, "custom-1");
    assert!(!after_add.last().unwrap().pinned);
    assert!(!after_add.last().unwrap().label.is_empty(), "empty label auto-derives from body");

    assert_eq!(
        app.dispatch(AppIntent::TogglePromptFavoritePin { id: "custom-1".into() }),
        Ok(DispatchAck::LocalStateChanged)
    );
    assert!(app.prompt_favorites().iter().find(|f| f.id == "custom-1").unwrap().pinned);

    assert_eq!(
        app.dispatch(AppIntent::DeletePromptFavorite { id: "custom-1".into() }),
        Ok(DispatchAck::LocalStateChanged)
    );
    assert_eq!(app.prompt_favorites().len(), 4);
    assert_eq!(
        app.dispatch(AppIntent::DeletePromptFavorite { id: "missing".into() }),
        Err(FacadeError::FavoriteNotFound)
    );

    // UserPreferencesVm updates round-trip through snapshot.
    let prefs = UserPreferencesVm {
        appearance: AppearanceMode::Dark,
        default_session_mode: SessionMode::BrowserTask,
        default_agent: AgentKind::Agy,
        default_model: Some("gemini-2.5-pro".into()),
        cellular_preview_fallback: false,
        notifications_enabled: false,
        complex_plan_confirm: true,
        cross_platform_fallback: false,
        cross_platform_priority: Vec::new(),
        auto_compact_enabled: true,
        auto_compact_threshold_chars: DEFAULT_AUTO_COMPACT_THRESHOLD_CHARS,
    };
    assert_eq!(app.dispatch(AppIntent::UpdateUserPreferences(prefs.clone())), Ok(DispatchAck::LocalStateChanged));
    assert_eq!(app.snapshot().user_preferences, prefs);
    assert_eq!(app.dispatch(AppIntent::SetAppearance(AppearanceMode::Light)), Ok(DispatchAck::LocalStateChanged));
    assert_eq!(app.user_preferences().appearance, AppearanceMode::Light);
}

#[test]
fn session_modes_aliases_and_filters_project_cleanly() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    // Set default mode to BrowserTask, then create s1 via default and s2 with explicit BlogPost mode.
    app.dispatch(AppIntent::UpdateUserPreferences(UserPreferencesVm {
        default_session_mode: SessionMode::BrowserTask,
        ..UserPreferencesVm::default()
    }))
    .unwrap();

    let (s1, s2, s3, t2) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    app.on_event(&host_ev(
        1,
        s1,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: "/web".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    let DispatchAck::CommandSent(cmd2) = app
        .create_session_with_mode(AgentKind::Claude, Some("opus".into()), "/blog".into(), SessionMode::BlogPost)
        .unwrap()
    else {
        panic!("expected CommandSent");
    };
    app.on_event(&host_ev(
        2,
        s2,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some("opus".into()),
            workspace: "/blog".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id: cmd2,
        outcome: Outcome::Ok { session_id: Some(s2), task_id: None },
    }));
    app.on_event(&host_ev(
        3,
        s3,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: "/chat".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    app.dispatch(AppIntent::SetSessionMode { session_id: s3, mode: SessionMode::GeneralChat }).unwrap();
    app.dispatch(AppIntent::RenameSession { session_id: s2, title: Some("성수동 맛집 리뷰".into()) }).unwrap();
    app.on_event(&host_ev(4, s2, Some(t2), EventBody::TaskStateChanged { state: TaskState::Running }));

    assert_eq!(app.session_mode(s1), SessionMode::BrowserTask);
    assert_eq!(app.session_mode(s2), SessionMode::BlogPost);
    assert_eq!(app.session_mode(s3), SessionMode::GeneralChat);
    assert_eq!(app.session_title(s2), Some("성수동 맛집 리뷰"));

    // Mode filter: BrowserTask only -> [s1].
    app.dispatch(AppIntent::SetSessionFilter {
        query: String::new(),
        mode_filter: Some(SessionMode::BrowserTask),
        busy_only: false,
    })
    .unwrap();
    assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s1]);

    // Busy-only filter -> [s2].
    app.dispatch(AppIntent::SetSessionFilter { query: String::new(), mode_filter: None, busy_only: true }).unwrap();
    assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s2]);

    // Query search matches custom session alias.
    app.dispatch(AppIntent::SetSessionFilter { query: "성수동".into(), mode_filter: None, busy_only: false })
        .unwrap();
    assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s2]);

    // Clearing alias falls back to None.
    app.dispatch(AppIntent::RenameSession { session_id: s2, title: Some("  ".into()) }).unwrap();
    assert_eq!(app.session_title(s2), None);
}

#[test]
fn sections_media_view_uncertain_publishes_and_always_ask_tool_rules() {
    let mut app: AppFacade<MockTransport> = AppFacade::new(None);

    // S2 / S5 / S6 top-level sections round-trip through snapshot.
    for sec in [AppSection::Home, AppSection::Approvals, AppSection::BrowserView] {
        assert_eq!(app.dispatch(AppIntent::SelectSection(sec)), Ok(DispatchAck::LocalStateChanged));
        assert_eq!(app.snapshot().section, sec);
    }

    // ALWAYS_ASK tools must always hide ApproveForSession.
    for tool in [
        "mcp__pao__browser_login",
        "mcp__pao__browser_resume",
        "mcp__pao__blog_publish",
        "browser_login",
        "browser_resume",
        "blog_publish",
    ] {
        assert!(is_always_ask_tool(tool), "expected always-ask for {tool}");
    }
    for tool in ["Bash", "Write", "mcp__pao__blog_draft_save", "mcp__pao__workflow_run"] {
        assert!(!is_always_ask_tool(tool), "expected session-approvable for {tool}");
    }

    // Uncertain publish projection & resolution.
    let uncertain = UncertainPublishVm {
        id: "pub-1".into(),
        channel: "naver-blog".into(),
        account_alias: "main".into(),
        revision_hash: "abcdef123456".into(),
        summary: "발행 응답 타임아웃으로 원격 게시 여부 불명".into(),
    };
    app.push_uncertain_publish(uncertain.clone());
    app.push_uncertain_publish(uncertain.clone()); // deduplicated by id
    assert_eq!(app.snapshot().uncertain_publishes, vec![uncertain]);
    app.resolve_uncertain_publish("pub-1");
    assert!(app.snapshot().uncertain_publishes.is_empty());
}

/// `UX-10@1`: capture is requested only while the browser view is open, re-requested
/// after a reconnect, and the in-memory frame is dropped when the view closes.
#[test]
fn browser_view_watches_only_while_open_and_drops_frames_on_close() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    let watches = |app: &AppFacade<MockTransport>| -> Vec<bool> {
        let t = app.transport.as_ref().unwrap();
        t.queries
            .borrow()
            .iter()
            .filter_map(|(_, q)| match q {
                Query::WatchBrowser { on } => Some(*on),
                _ => None,
            })
            .collect()
    };

    app.dispatch(AppIntent::SelectSection(AppSection::Chat)).unwrap();
    assert_eq!(watches(&app), Vec::<bool>::new());
    app.dispatch(AppIntent::SelectSection(AppSection::BrowserView)).unwrap();
    app.dispatch(AppIntent::SelectSection(AppSection::BrowserView)).unwrap();
    assert_eq!(watches(&app), vec![true], "re-selecting the open view does not restart capture");
    assert_eq!(app.media_view().state, MediaViewState::Connecting);

    let sid = Uuid::now_v7();
    app.on_event(&ClientEvent::Host(HostMsg::BrowserFrame {
        session_id: sid,
        title: "블로그 글쓰기".into(),
        url: "https://blog.example/write".into(),
        jpeg_base64: "/9j/AA==".into(),
    }));
    let mv = app.snapshot().media_view;
    assert_eq!(mv.state, MediaViewState::Streaming);
    assert_eq!(
        (mv.session_id, mv.tab_label.as_str(), mv.frame.as_deref()),
        (Some(sid), "블로그 글쓰기", Some("/9j/AA=="))
    );
    assert_eq!(mv.frame_seq, 1);
    assert!(
        app.transport.as_ref().unwrap().queries.borrow().iter().any(|(_, q)| *q == Query::BrowserFrameAck),
        "each frame is acked so the host sends the next"
    );

    app.on_event(&ClientEvent::Host(HostMsg::BrowserIdle));
    assert_eq!(app.media_view().state, MediaViewState::Idle);
    assert_eq!(app.media_view().frame, None);

    app.on_event(&ClientEvent::Disconnected("x".into()));
    app.on_event(&ClientEvent::Connected);
    assert_eq!(watches(&app), vec![true, true], "watch is re-requested on reconnect");

    app.dispatch(AppIntent::SelectSection(AppSection::Chat)).unwrap();
    assert_eq!(watches(&app), vec![true, true, false]);
    app.on_event(&ClientEvent::Host(HostMsg::BrowserFrame {
        session_id: sid,
        title: "late".into(),
        url: String::new(),
        jpeg_base64: "/9j/BB==".into(),
    }));
    assert_eq!(app.media_view().frame, None, "a late frame after closing is not kept");
}

#[test]
fn e2e_favorites_providers_and_uncertain_publishes_sync_over_transport() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    // RefreshAdmin dispatches the new v21 additive queries.
    for res in [AdminResource::PromptFavorites, AdminResource::Providers, AdminResource::UncertainPublishes] {
        assert!(matches!(app.dispatch(AppIntent::RefreshAdmin(res)), Ok(DispatchAck::QuerySent(_))));
    }

    // Connected SavePromptFavorite / DeletePromptFavorite persist via CommandTransport
    // while still rejecting secrets before sending.
    assert_eq!(
        app.dispatch(AppIntent::SavePromptFavorite {
            id: Some("bad".into()),
            label: "bad".into(),
            body: "sk-ant-api03-1234567890".into(),
            mode: SessionMode::GeneralChat,
            pinned: false,
        }),
        Err(FacadeError::SecretInFavoriteForbidden)
    );
    assert!(matches!(
        app.dispatch(AppIntent::SavePromptFavorite {
            id: Some("sync-1".into()),
            label: "Synced".into(),
            body: "Summarize carefully".into(),
            mode: SessionMode::BlogPost,
            pinned: true,
        }),
        Ok(DispatchAck::QuerySent(_))
    ));
    assert!(matches!(
        app.dispatch(AppIntent::DeletePromptFavorite { id: "sync-1".into() }),
        Ok(DispatchAck::QuerySent(_))
    ));

    let sent = app.transport.as_ref().unwrap().queries.borrow();
    assert_eq!(sent.len(), 6);
    assert_eq!(sent[0].1, Query::RoutingPreferences);
    assert_eq!(sent[1].1, Query::PromptFavorites);
    assert_eq!(sent[2].1, Query::Providers);
    assert_eq!(sent[3].1, Query::UncertainPublishes);
    assert_eq!(
        sent[4].1,
        Query::SavePromptFavorite {
            id: "sync-1".into(),
            label: "Synced".into(),
            body: "Summarize carefully".into(),
            mode: "blog_post".into(),
            pinned: true,
        }
    );
    assert_eq!(sent[5].1, Query::DeletePromptFavorite { id: "sync-1".into() });
    drop(sent);

    // Incoming QueryResults project cleanly into snapshot and admin_panel.
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::PromptFavorites {
            favorites: vec![PromptFavoriteWire {
                id: "host-fav".into(),
                label: "Host Fav".into(),
                body: "Check facts".into(),
                mode: "browser_task".into(),
                pinned: true,
                shared: false,
            }],
        },
    }));
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::Providers {
            providers: vec![ProviderStatusWire {
                id: "claude-cli".into(),
                provider: "anthropic".into(),
                runtime: "claude_cli".into(),
                billing: "unknown (CLI)".into(),
                egress: "approved_cloud".into(),
                gate_ready: true,
                gate_reason: None,
                display_name: "Claude Code CLI".into(),
                default_model: "sonnet".into(),
                models: vec![ProviderModelWire {
                    model_id: "sonnet".into(),
                    label: "Sonnet".into(),
                    verification: "verified".into(),
                    failure_reason: None,
                }],
                connected: true,
                connection_reason: None,
                quota: None,
            }],
        },
    }));
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::UncertainPublishes {
            publishes: vec![UncertainPublishWire {
                id: "pub-99".into(),
                channel: "naver-blog".into(),
                account_alias: "main".into(),
                revision_hash: "deadbeef".into(),
            }],
        },
    }));

    let snap = app.snapshot();
    assert_eq!(snap.prompt_favorites.len(), 1);
    assert_eq!(snap.prompt_favorites[0].id, "host-fav");
    assert_eq!(snap.prompt_favorites[0].mode, SessionMode::BrowserTask);
    assert_eq!(snap.uncertain_publishes.len(), 1);
    assert_eq!(snap.uncertain_publishes[0].id, "pub-99");

    let panel = app.admin_panel();
    let providers = panel.providers.as_ref().expect("providers projected");
    assert_eq!(providers.len(), 1);
    assert!(providers[0].gate_ready);
}

#[test]
fn session_mode_defaults_to_orchestration_and_classifies_intents() {
    assert_eq!(SessionMode::default(), SessionMode::Orchestration);
    assert_eq!(SessionMode::Orchestration.label(), "오케스트레이션");
    assert_eq!(SessionMode::Orchestration.short_label(), "오케스트");
    assert_eq!(SessionMode::Orchestration.as_wire_str(), "orchestration");
    assert_eq!(SessionMode::from_wire_str("orchestration"), SessionMode::Orchestration);
    assert_eq!(SessionMode::from_wire_str("general_chat"), SessionMode::GeneralChat);
    assert_eq!(SessionMode::from_wire_str("browser_task"), SessionMode::BrowserTask);
    assert_eq!(SessionMode::from_wire_str("blog_post"), SessionMode::BlogPost);
    assert_eq!(UserPreferencesVm::default().default_session_mode, SessionMode::Orchestration);

    assert_eq!(
        classify_orchestration_intent("https://example.com 웹 페이지 최저가 비교해줘"),
        IntentClassification::Matched(SessionMode::BrowserTask)
    );
    assert_eq!(
        classify_orchestration_intent("네이버 블로그 초안 작성해줘"),
        IntentClassification::Matched(SessionMode::BlogPost)
    );
    assert_eq!(
        classify_orchestration_intent("Rust 코드 리팩토링 방법 설명해줘"),
        IntentClassification::Matched(SessionMode::GeneralChat)
    );

    for vague in ["", "   ", "해줘", "이거 처리해", "부탁해", "웹 크롤링해서 블로그 포스팅해줘"]
    {
        assert!(
            matches!(classify_orchestration_intent(vague), IntentClassification::Ambiguous { .. }),
            "expected Ambiguous ask-back for `{vague}`"
        );
    }

    // Free-form conversation auto-assigns without ever blocking.
    assert_eq!(auto_assign_session_mode("https://example.com 최저가 비교해줘"), SessionMode::BrowserTask);
    assert_eq!(auto_assign_session_mode("네이버 블로그 초안 작성해줘"), SessionMode::BlogPost);
    assert_eq!(auto_assign_session_mode("안녕 오늘 뭐하지?"), SessionMode::GeneralChat);
    assert_eq!(auto_assign_session_mode("도와줘"), SessionMode::GeneralChat);
}

#[test]
fn reverse_chat_pagination_slices_latest_tail_and_loads_older_messages() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    let sid = Uuid::now_v7();
    app.on_event(&host_ev(
        1,
        sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Mock,
            model: None,
            workspace: "/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));

    let total = DEFAULT_CHAT_PAGE_SIZE + 25;
    for i in 0..total {
        let tid = Uuid::now_v7();
        app.on_event(&host_ev((i + 2) as u64, sid, Some(tid), EventBody::TaskCreated { text: format!("msg-{i}") }));
    }

    let snap = app.snapshot();
    let active = snap.active_session.expect("active session");
    assert_eq!(active.total_items, total);
    assert!(active.has_more_history);
    assert_eq!(active.items.len(), DEFAULT_CHAT_PAGE_SIZE);
    assert!(matches!(&active.items[0], Item::User(t) if t == "msg-25"));
    assert!(matches!(active.items.last().unwrap(), Item::User(t) if t == &format!("msg-{}", total - 1)));

    // Load 15 older messages -> 45 visible, still 10 hidden.
    assert_eq!(
        app.dispatch(AppIntent::LoadOlderMessages { session_id: sid, step: 15 }),
        Ok(DispatchAck::LocalStateChanged)
    );
    let active = app.snapshot().active_session.unwrap();
    assert_eq!(active.items.len(), DEFAULT_CHAT_PAGE_SIZE + 15);
    assert!(active.has_more_history);
    assert!(matches!(&active.items[0], Item::User(t) if t == "msg-10"));

    // Load remaining older messages -> clamped to total, has_more_history == false.
    assert_eq!(
        app.dispatch(AppIntent::LoadOlderMessages { session_id: sid, step: 50 }),
        Ok(DispatchAck::LocalStateChanged)
    );
    let active = app.snapshot().active_session.unwrap();
    assert_eq!(active.items.len(), total);
    assert!(!active.has_more_history);
    assert!(matches!(&active.items[0], Item::User(t) if t == "msg-0"));
}

#[test]
fn stop_generation_works_during_cold_spawn_and_multi_agent_labels_resolve() {
    assert_eq!(agent_display_label(AgentKind::Claude), "Claude Code");
    assert_eq!(agent_display_label(AgentKind::Agy), "Antigravity (agy)");
    assert_eq!(agent_display_label(AgentKind::Codex), "Codex CLI");
    assert_eq!(agent_short_label(AgentKind::Agy), "agy");

    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    let sid = Uuid::now_v7();
    app.on_event(&host_ev(
        1,
        sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Agy,
            model: Some("gemini-2.5-pro".into()),
            workspace: "/agy-ws".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));

    // Immediately after SendMessage (before TaskCreated arrives), session reports busy and can be cancelled.
    assert!(matches!(
        app.dispatch(AppIntent::SendMessage { text: "테스트 질문".into() }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(app.snapshot().active_session.unwrap().summary.busy);
    assert_eq!(app.dispatch(AppIntent::CancelActiveTask), Ok(DispatchAck::LocalStateChanged));

    // Unrelated command errors must NOT wipe a queued cold-spawn cancel.
    let unrelated_cmd = Uuid::now_v7();
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id: unrelated_cmd,
        outcome: Outcome::Err { code: ErrorCode::Internal, message: "unrelated".into() },
    }));
    assert!(app.snapshot().active_session.unwrap().summary.busy);

    // When TaskCreated arrives from Host, the queued cancel automatically sends Command::Cancel { task_id }.
    let tid = Uuid::now_v7();
    app.on_event(&host_ev(2, sid, Some(tid), EventBody::TaskCreated { text: "테스트 질문".into() }));
    let sent = app.transport.as_ref().unwrap().commands.borrow();
    assert!(sent.iter().any(|(_, cmd)| matches!(cmd, Command::Cancel { task_id } if *task_id == tid)));
    drop(sent);

    // A failing SendMessage command matching its own CommandId clears the pending busy flag.
    let send_cmd_id = match app.dispatch(AppIntent::SendMessage { text: "실패할 전송".into() }).unwrap() {
        DispatchAck::CommandSent(id) => id,
        other => panic!("expected CommandSent, got {other:?}"),
    };
    assert!(app.snapshot().active_session.unwrap().summary.busy);
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id: send_cmd_id,
        outcome: Outcome::Err { code: ErrorCode::Internal, message: "boom".into() },
    }));
    assert!(!app.snapshot().active_session.unwrap().summary.busy);
}

#[test]
fn switch_provider_dispatches_command_and_updates_active_session_projection() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    let sid = Uuid::now_v7();
    app.on_event(&host_ev(
        1,
        sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: "/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));

    assert!(matches!(
        app.dispatch(AppIntent::SwitchProvider {
            profile_id: "openai-direct".into(),
            model: Some("gpt-4.1".into()),
        }),
        Ok(DispatchAck::CommandSent(_))
    ));

    app.on_event(&host_ev(
        2,
        sid,
        None,
        EventBody::ProviderChanged {
            profile_id: "openai-direct".into(),
            agent: AgentKind::Codex,
            model: Some("gpt-4.1".into()),
            handoff_messages: 2,
        },
    ));

    let active = app.snapshot().active_session.expect("active session");
    assert_eq!(active.summary.profile_id.as_deref(), Some("openai-direct"));
    assert_eq!(active.summary.agent, AgentKind::Codex);
    assert_eq!(active.summary.model.as_deref(), Some("gpt-4.1"));
    assert!(active.items.iter().any(|it| matches!(it, Item::Notice(t) if t.contains("openai-direct"))));
}

#[test]
fn route_attribution_activity_priority_and_turn_metrics_project_into_active_session() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    let (sid, tid, aid) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let ev_at = |seq, at, task_id, body| {
        ClientEvent::Host(HostMsg::Event(Event { seq, id: Uuid::now_v7(), at, session_id: sid, task_id, body }))
    };

    app.on_event(&ev_at(
        1,
        1_000,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some(AUTO_MODEL_ID.into()),
            workspace: "/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    assert!(app.snapshot().active_session.unwrap().active_activity.is_none());

    // Busy fallback: "작업 처리 중"
    app.on_event(&ev_at(2, 10_000, Some(tid), EventBody::TaskCreated { text: "리팩터링 해줘".into() }));
    app.on_event(&ev_at(3, 10_010, Some(tid), EventBody::TaskStateChanged { state: TaskState::Running }));
    assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("작업 처리 중"));

    // Streaming overrides generic fallback: "응답 작성 중"
    app.on_event(&ClientEvent::Host(HostMsg::Delta { session_id: sid, task_id: tid, text: "분석 중".into() }));
    assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("응답 작성 중"));

    // RouteAssigned.activity overrides streaming
    let route = RouteAttributionWire {
        role_id: "developer".into(),
        role_label: "개발자".into(),
        tier: "medium".into(),
        profile_id: "claude-cli".into(),
        model: "claude-sonnet-4-5".into(),
        mode: "auto".into(),
        activity: Some("코드 수정 중".into()),
        downgraded_from: None,
        cross_fallback_from: None,
    };
    app.on_event(&ev_at(4, 10_100, Some(tid), EventBody::RouteAssigned { attribution: route.clone() }));
    let active = app.snapshot().active_session.unwrap();
    assert_eq!(active.active_route.as_ref(), Some(&route));
    assert_eq!(active.active_activity.as_deref(), Some("코드 수정 중"));

    // WaitingForApproval overrides route.activity
    app.on_event(&ev_at(
        5,
        10_200,
        Some(tid),
        EventBody::TaskStateChanged { state: TaskState::WaitingForApproval { approval_id: aid } },
    ));
    assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("승인 대기 중"));

    // Active tool has highest priority
    app.on_event(&ev_at(6, 10_300, Some(tid), EventBody::TaskStateChanged { state: TaskState::Running }));
    app.on_event(&ev_at(
        7,
        10_350,
        Some(tid),
        EventBody::ToolStarted {
            call_id: "t1".into(),
            name: "Read".into(),
            input: serde_json::json!({"file_path": "/w/src/main.rs"}),
        },
    ));
    assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("Read 실행 중 (main.rs)"));

    app.on_event(&ev_at(
        8,
        10_500,
        Some(tid),
        EventBody::ToolFinished { call_id: "t1".into(), ok: true, output: "done".into() },
    ));
    assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("코드 수정 중"));

    // Usage before + after AgentMessage and Completed latency projection
    app.on_event(&ev_at(
        9,
        10_900,
        Some(tid),
        EventBody::Usage { input_tokens: 320, output_tokens: 80, cost_usd: None },
    ));
    app.on_event(&ev_at(10, 11_400, Some(tid), EventBody::AgentMessage { text: "리팩터링 완료".into() }));
    app.on_event(&ev_at(
        11,
        11_500,
        Some(tid),
        EventBody::Usage { input_tokens: 80, output_tokens: 45, cost_usd: Some(0.05) },
    ));
    app.on_event(&ev_at(12, 11_750, Some(tid), EventBody::TaskStateChanged { state: TaskState::Completed }));

    let active = app.snapshot().active_session.unwrap();
    assert!(active.active_route.is_none());
    assert!(active.active_activity.is_none());
    let assistant_idx = active.items.iter().position(|it| matches!(it, Item::Assistant(_))).unwrap();
    assert_eq!(active.assistant_routes.get(&assistant_idx), Some(&route));
    assert_eq!(
        active.assistant_metrics.get(&assistant_idx),
        Some(&TurnMetrics { elapsed_ms: Some(1_750), input_tokens: 400, output_tokens: 125 })
    );
}

#[test]
fn workflow_plan_proposed_respond_and_resolved_roundtrip() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    let sid = Uuid::now_v7();
    app.on_event(&host_ev(
        1,
        sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some(AUTO_MODEL_ID.into()),
            workspace: "/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));

    let step = PlannedStepWire {
        id: "step-1".into(),
        role_id: "architect".into(),
        role_label: "아키텍트".into(),
        tier: "high".into(),
        profile_id: "claude-cli".into(),
        model: "opus".into(),
        parallel_group: 0,
        summary: "변경 범위 설계".into(),
        depends_on: vec![],
    };
    app.on_event(&host_ev(
        2,
        sid,
        None,
        EventBody::WorkflowPlanProposed {
            plan_id: "plan-42".into(),
            title: "멀티 스텝 자동 실행".into(),
            steps: vec![step.clone()],
            requires_confirmation: true,
            batch_approval_notice: None,
            representative_skill: None,
        },
    ));
    assert!(app.snapshot().active_session.unwrap().items.contains(&Item::WorkflowPlan {
        plan_id: "plan-42".into(),
        title: "멀티 스텝 자동 실행".into(),
        steps: vec![step.clone()],
        requires_confirmation: true,
        resolution: None,
        batch_approval_notice: None,
        representative_skill: None,
    }));

    assert!(matches!(
        app.dispatch(AppIntent::RespondWorkflowPlan { plan_id: "plan-42".into(), approve: true }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert_eq!(
        app.transport.as_ref().unwrap().commands.borrow().last().map(|(_, c)| c.clone()),
        Some(Command::RespondWorkflowPlan { session_id: sid, plan_id: "plan-42".into(), approve: true })
    );

    app.on_event(&host_ev(
        3,
        sid,
        None,
        EventBody::WorkflowPlanResolved { plan_id: "plan-42".into(), approved: true },
    ));
    assert!(app.snapshot().active_session.unwrap().items.contains(&Item::WorkflowPlan {
        plan_id: "plan-42".into(),
        title: "멀티 스텝 자동 실행".into(),
        steps: vec![step],
        requires_confirmation: true,
        resolution: Some(true),
        batch_approval_notice: None,
        representative_skill: None,
    }));
}

#[test]
fn refresh_provider_quotas_and_connected_providers_filter() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    assert!(!app.admin_panel().providers_loading);

    assert!(matches!(app.dispatch(AppIntent::RefreshProviderQuotas), Ok(DispatchAck::QuerySent(_))));
    assert!(app.admin_panel().providers_loading);
    assert_eq!(
        app.transport.as_ref().unwrap().queries.borrow().last().map(|(_, q)| q.clone()),
        Some(Query::RefreshProviderQuotas)
    );

    let make_provider = |id: &str, connected: bool, gate_ready: bool| ProviderStatusWire {
        id: id.into(),
        provider: "anthropic".into(),
        runtime: "claude_cli".into(),
        billing: "unknown (CLI)".into(),
        egress: "approved_cloud".into(),
        gate_ready,
        gate_reason: (!gate_ready).then(|| "gate blocked".into()),
        display_name: id.into(),
        default_model: "sonnet".into(),
        models: vec![],
        connected,
        connection_reason: (!connected).then(|| "not logged in".into()),
        quota: None,
    };

    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::Providers {
            providers: vec![
                make_provider("claude-cli", true, true),
                make_provider("codex-cli", false, true),
                make_provider("agy-cli", true, false),
            ],
        },
    }));

    assert!(!app.admin_panel().providers_loading);
    let connected = app.connected_providers();
    assert_eq!(connected.len(), 1);
    assert_eq!(connected[0].id, "claude-cli");
}

#[test]
fn routing_preferences_defaults_toggle_and_host_sync() {
    let mut app = AppFacade::new(Some(MockTransport::default()));

    // Safe defaults (`ORCH-09`, `ORCH-10`)
    assert!(app.user_preferences().complex_plan_confirm);
    assert!(!app.user_preferences().cross_platform_fallback);
    assert!(app.user_preferences().cross_platform_priority.is_empty());
    assert_eq!(app.routing_preferences(), &RoutingPreferencesWire::default());

    // Connecting queries host routing preferences and hydrates both state and user_preferences
    app.on_event(&ClientEvent::Connected);
    assert_eq!(app.transport.as_ref().unwrap().queries.borrow()[0].1, Query::RoutingPreferences);

    let host_prefs = RoutingPreferencesWire {
        complex_plan_confirm: false,
        cross_platform_fallback: true,
        cross_platform_priority: vec!["claude-cli".into(), "codex-cli".into()],
        ..RoutingPreferencesWire::default()
    };
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::RoutingPreferences { preferences: host_prefs.clone() },
    }));
    assert_eq!(app.routing_preferences(), &host_prefs);
    assert_eq!(app.user_preferences().routing_preferences(), host_prefs);

    // Explicit UpdateRoutingPreferences updates local state and dispatches Command::UpdateRoutingPreferences
    let toggled = RoutingPreferencesWire {
        complex_plan_confirm: true,
        cross_platform_fallback: false,
        cross_platform_priority: vec!["claude-cli".into()],
        ..RoutingPreferencesWire::default()
    };
    assert!(matches!(
        app.dispatch(AppIntent::UpdateRoutingPreferences { preferences: toggled.clone() }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert_eq!(app.routing_preferences(), &toggled);
    assert_eq!(app.user_preferences().routing_preferences(), toggled);
    assert_eq!(
        app.transport.as_ref().unwrap().commands.borrow().last().map(|(_, c)| c.clone()),
        Some(Command::UpdateRoutingPreferences { preferences: toggled })
    );

    // UpdateUserPreferences also syncs routing changes to Host
    let mut next_vm = app.user_preferences().clone();
    next_vm.cross_platform_fallback = true;
    assert!(matches!(
        app.dispatch(AppIntent::UpdateUserPreferences(next_vm.clone())),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(app.routing_preferences().cross_platform_fallback);
    assert_eq!(
        app.transport.as_ref().unwrap().commands.borrow().last().map(|(_, c)| c.clone()),
        Some(Command::UpdateRoutingPreferences { preferences: next_vm.routing_preferences() })
    );
}

#[test]
fn create_session_and_send_creates_session_and_dispatches_message_on_confirmation() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    let ack = app
        .dispatch(AppIntent::CreateSessionAndSend {
            agent: AgentKind::Agy,
            profile_id: Some("agy-cli".into()),
            model: Some("auto".into()),
            workspace: "/work".into(),
            mode: SessionMode::GeneralChat,
            text: "  안녕 PAO  ".into(),
        })
        .expect("auto-create and send should dispatch CreateSession");
    let DispatchAck::CommandSent(create_cmd_id) = ack else {
        panic!("expected CommandSent, got {ack:?}");
    };

    assert_eq!(
        app.transport.as_ref().unwrap().commands.borrow().as_slice(),
        &[(
            create_cmd_id,
            Command::CreateSession { agent: AgentKind::Agy, model: Some("auto".into()), workspace: "/work".into() }
        )]
    );

    let sid = Uuid::now_v7();
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        id: Uuid::now_v7(),
        seq: 1,
        at: 100,
        session_id: sid,
        task_id: None,
        body: EventBody::SessionCreated {
            agent: AgentKind::Agy,
            model: Some("auto".into()),
            workspace: "/work".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    })));
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id: create_cmd_id,
        outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
    }));

    assert_eq!(app.selected_session(), Some(sid));
    assert_eq!(app.session_mode(sid), SessionMode::GeneralChat);
    let cmds = app.transport.as_ref().unwrap().commands.borrow();
    assert_eq!(cmds.len(), 2, "expected CreateSession then SendMessage (no redundant SwitchProvider)");
    assert_eq!(cmds[1].1, Command::SendMessage { session_id: sid, text: "안녕 PAO".into() });
    assert!(app.snapshot().active_session.is_some_and(|s| s.summary.busy));
}

#[test]
fn create_session_and_send_switches_non_default_provider_before_sending() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    let DispatchAck::CommandSent(create_cmd_id) = app
        .dispatch(AppIntent::CreateSessionAndSend {
            agent: AgentKind::Codex,
            profile_id: Some("openai-direct".into()),
            model: Some("gpt-4.1".into()),
            workspace: "/work".into(),
            mode: SessionMode::Orchestration,
            text: "코드 리뷰해줘".into(),
        })
        .expect("should create session")
    else {
        panic!("expected CommandSent");
    };

    let sid = Uuid::now_v7();
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        id: Uuid::now_v7(),
        seq: 1,
        at: 100,
        session_id: sid,
        task_id: None,
        body: EventBody::SessionCreated {
            agent: AgentKind::Codex,
            model: Some("gpt-4.1".into()),
            workspace: "/work".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    })));
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id: create_cmd_id,
        outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
    }));

    let cmds = app.transport.as_ref().unwrap().commands.borrow();
    assert_eq!(cmds.len(), 3, "expected CreateSession -> SwitchProvider -> SendMessage");
    assert_eq!(
        cmds[1].1,
        Command::SwitchProvider {
            session_id: sid,
            profile_id: "openai-direct".into(),
            model: Some("gpt-4.1".into()),
        }
    );
    assert_eq!(cmds[2].1, Command::SendMessage { session_id: sid, text: "코드 리뷰해줘".into() });
}

#[test]
fn create_session_and_send_rejects_empty_text_without_creating_session() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    let err = app
        .dispatch(AppIntent::CreateSessionAndSend {
            agent: AgentKind::Claude,
            profile_id: None,
            model: None,
            workspace: "/work".into(),
            mode: SessionMode::GeneralChat,
            text: "   \n\t  ".into(),
        })
        .expect_err("blank message must be rejected");
    assert_eq!(err, FacadeError::EmptyMessage);
    assert!(app.transport.as_ref().unwrap().commands.borrow().is_empty());
}

#[test]
fn create_session_and_send_clears_pending_state_on_error_or_disconnect() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    let DispatchAck::CommandSent(first_create) = app
        .dispatch(AppIntent::CreateSessionAndSend {
            agent: AgentKind::Claude,
            profile_id: None,
            model: None,
            workspace: "/work".into(),
            mode: SessionMode::GeneralChat,
            text: "첫 메시지".into(),
        })
        .unwrap()
    else {
        panic!("expected CommandSent");
    };

    // Host rejects the first CreateSession; pending message must be cleared.
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id: first_create,
        outcome: Outcome::Err { code: ErrorCode::InvalidState, message: "failed".into() },
    }));

    // A later plain CreateSession must NOT auto-send the stale first message.
    let DispatchAck::CommandSent(second_create) = app
        .dispatch(AppIntent::CreateSession { agent: AgentKind::Claude, model: None, workspace: "/work".into() })
        .unwrap()
    else {
        panic!("expected CommandSent");
    };
    let sid = Uuid::now_v7();
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id: second_create,
        outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
    }));

    let cmds = app.transport.as_ref().unwrap().commands.borrow();
    assert_eq!(cmds.len(), 2, "stale pending send must not fire after CreateSession error");
    assert!(matches!(cmds[1].1, Command::CreateSession { .. }));
}

#[test]
fn create_session_and_send_prevents_duplicate_session_while_create_in_flight() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    assert!(matches!(
        app.dispatch(AppIntent::CreateSessionAndSend {
            agent: AgentKind::Claude,
            profile_id: None,
            model: None,
            workspace: "/work".into(),
            mode: SessionMode::GeneralChat,
            text: "첫 번째".into(),
        }),
        Ok(DispatchAck::CommandSent(_))
    ));

    // Second rapid submit while CreateSession is still in-flight must not create a second session.
    let second = app.dispatch(AppIntent::CreateSessionAndSend {
        agent: AgentKind::Claude,
        profile_id: None,
        model: None,
        workspace: "/work".into(),
        mode: SessionMode::GeneralChat,
        text: "두 번째".into(),
    });
    assert_eq!(second, Err(FacadeError::SessionCreationPending));
    assert_eq!(app.transport.as_ref().unwrap().commands.borrow().len(), 1);
}

#[test]
fn hidden_child_workflow_sessions_are_excluded_from_sidebar_and_fallback_selection() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    let (parent_id, child_only_id, child_after_parent_id) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

    // Hidden child session arriving first must never become the fallback active session or appear in lists.
    app.on_event(&host_ev(
        1,
        child_only_id,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: "/w".into(),
            parent_session_id: Some(parent_id),
            hidden_from_sidebar: true,
            office_room_id: Some("room-blog".into()),
        },
    ));
    assert!(app.selected_session().is_none());
    assert!(app.overview().sessions.is_empty());
    assert!(app.snapshot().sessions.is_empty());
    assert!(app.filtered_sessions().is_empty());

    // Visible parent session becomes selected and appears in sidebar lists.
    app.on_event(&host_ev(
        2,
        parent_id,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some("opus".into()),
            workspace: "/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: Some("room-blog".into()),
        },
    ));
    // Second hidden child session must also stay out of sidebar lists while keeping parent selected.
    app.on_event(&host_ev(
        3,
        child_after_parent_id,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: "/w".into(),
            parent_session_id: Some(parent_id),
            hidden_from_sidebar: true,
            office_room_id: Some("room-blog".into()),
        },
    ));

    assert_eq!(app.selected_session(), Some(parent_id));
    assert_eq!(app.overview().sessions.iter().map(|s| s.id).collect::<Vec<_>>(), vec![parent_id]);
    assert_eq!(app.snapshot().sessions.iter().map(|s| s.id).collect::<Vec<_>>(), vec![parent_id]);
    assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![parent_id]);

    // Closing the parent session must NOT fall back to selecting a hidden child session.
    app.on_event(&host_ev(4, parent_id, None, EventBody::SessionClosed));
    assert!(app.selected_session().is_none());
    assert!(app.snapshot().sessions.is_empty());
}

#[test]
fn unified_workflow_card_projects_live_steps_artifacts_and_collapse_toggle() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    let (parent_id, other_id, wf_id, child_sid, child_tid) =
        (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

    app.on_event(&host_ev(
        1,
        parent_id,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: Some(AUTO_MODEL_ID.into()),
            workspace: "/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: Some("room-blog".into()),
        },
    ));
    app.on_event(&host_ev(
        2,
        other_id,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: "/other".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    assert_eq!(app.dispatch(AppIntent::SelectSession(parent_id)), Ok(DispatchAck::LocalStateChanged));

    // WorkflowPlanProposed carries batch_approval_notice & representative_skill.
    app.on_event(&host_ev(
        3,
        parent_id,
        None,
        EventBody::WorkflowPlanProposed {
            plan_id: "plan-blog".into(),
            title: "블로그 초안 및 교정".into(),
            steps: vec![],
            requires_confirmation: true,
            batch_approval_notice: Some("승인 시 하위 단계가 일괄 실행되며 외부 게시는 별도 승인됩니다.".into()),
            representative_skill: Some("naver-blog".into()),
        },
    ));
    assert!(app.snapshot().active_session.unwrap().items.iter().any(|item| matches!(
        item,
        Item::WorkflowPlan {
            plan_id,
            batch_approval_notice: Some(notice),
            representative_skill: Some(skill),
            ..
        } if plan_id == "plan-blog" && notice.contains("일괄 실행") && skill == "naver-blog"
    )));

    let spec = WorkflowSpec {
        name: "블로그 제작".into(),
        workspace: "/w".into(),
        steps: vec![
            StepSpec {
                id: "research".into(),
                prompt: "조사".into(),
                depends_on: vec![],
                isolate: false,
                timeout_secs: None,
                role_id: Some("researcher".into()),
                profile_id: None,
                model: None,
                agent: None,
            },
            StepSpec {
                id: "draft".into(),
                prompt: "집필".into(),
                depends_on: vec!["research".into()],
                isolate: false,
                timeout_secs: None,
                role_id: Some("writer".into()),
                profile_id: None,
                model: None,
                agent: None,
            },
        ],
        max_parallel: 2,
        budget_usd: None,
        model: None,
        agent: AgentKind::Claude,
        parent_session_id: Some(parent_id),
        batch_approved: true,
        office_room_id: Some("room-blog".into()),
        office_task_id: Some("task-blog-1".into()),
    };

    app.on_event(&host_ev(
        4,
        wf_id,
        None,
        EventBody::WorkflowStarted {
            spec,
            parent_session_id: Some(parent_id),
            batch_approved: true,
            office_room_id: Some("room-blog".into()),
            office_task_id: Some("task-blog-1".into()),
        },
    ));
    app.on_event(&host_ev(
        5,
        wf_id,
        None,
        EventBody::WorkflowStepChanged {
            step_id: "research".into(),
            state: StepState::Done,
            role_id: Some("researcher".into()),
            step_title: Some("키워드 및 출처 조사".into()),
            summary: Some("참고 자료 5건 정리 완료".into()),
            artifact_ids: vec!["research.md".into()],
        },
    ));
    app.on_event(&host_ev(
        6,
        wf_id,
        None,
        EventBody::WorkflowStepChanged {
            step_id: "draft".into(),
            state: StepState::Running { session_id: child_sid, task_id: child_tid, workspace: "/w".into() },
            role_id: Some("writer".into()),
            step_title: Some("초안 작성".into()),
            summary: Some("서론 및 본문 작성 중".into()),
            artifact_ids: vec![],
        },
    ));

    let active = app.snapshot().active_session.unwrap();
    assert_eq!(active.unified_workflows.len(), 1);
    let card = &active.unified_workflows[0];
    assert_eq!(card.workflow_id, wf_id);
    assert_eq!(card.name, "블로그 제작");
    assert!(card.batch_approved);
    assert_eq!(card.office_room_id.as_deref(), Some("room-blog"));
    assert!(!card.collapsed, "running workflow cards start expanded by default");
    assert!(!card.finished);
    assert!(!card.awaiting_review);
    assert_eq!(card.completed_steps, 1);
    assert_eq!(card.total_steps, 2);
    assert_eq!(card.steps.len(), 2);
    assert_eq!(card.steps[0].title, "키워드 및 출처 조사");
    assert_eq!(card.steps[0].role_id.as_deref(), Some("researcher"));
    assert!(card.steps[0].is_done);
    assert_eq!(card.steps[0].summary.as_deref(), Some("참고 자료 5건 정리 완료"));
    assert_eq!(card.steps[0].artifact_ids, vec!["research.md".to_string()]);
    assert!(card.steps[1].is_running);
    assert_eq!(card.steps[1].state_label, "진행 중");

    // Toggle collapse state via AppIntent.
    assert_eq!(app.dispatch(AppIntent::ToggleWorkflowCardCollapsed(wf_id)), Ok(DispatchAck::LocalStateChanged));
    assert!(app.snapshot().active_session.unwrap().unified_workflows[0].collapsed);
    assert_eq!(app.dispatch(AppIntent::ToggleWorkflowCardCollapsed(wf_id)), Ok(DispatchAck::LocalStateChanged));
    assert!(!app.snapshot().active_session.unwrap().unified_workflows[0].collapsed);

    // Workflow completion updates finished, awaiting_review, and summary.
    app.on_event(&host_ev(
        7,
        wf_id,
        None,
        EventBody::WorkflowStepChanged {
            step_id: "draft".into(),
            state: StepState::Done,
            role_id: Some("writer".into()),
            step_title: Some("초안 작성".into()),
            summary: Some("초안 완성".into()),
            artifact_ids: vec!["draft.md".into()],
        },
    ));
    app.on_event(&host_ev(
        8,
        wf_id,
        None,
        EventBody::WorkflowFinished {
            ok: true,
            reason: None,
            summary: Some("초안 및 참고 자료 검토 대기".into()),
            awaiting_review: true,
        },
    ));
    let done_card = &app.snapshot().active_session.unwrap().unified_workflows[0];
    assert!(done_card.finished);
    assert!(done_card.awaiting_review);
    assert_eq!(done_card.completed_steps, 2);
    assert_eq!(done_card.summary.as_deref(), Some("초안 및 참고 자료 검토 대기"));
    assert_eq!(done_card.steps[1].artifact_ids, vec!["draft.md".to_string()]);

    // Unrelated session must not receive another session's unified workflow card.
    assert_eq!(app.dispatch(AppIntent::SelectSession(other_id)), Ok(DispatchAck::LocalStateChanged));
    assert!(app.snapshot().active_session.unwrap().unified_workflows.is_empty());
}

#[test]
fn office_state_query_realtime_updates_and_navigation_project_into_snapshot() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);

    // Selecting AppSection::Office while connected refreshes Skills (if unloaded) and OfficeState.
    assert!(matches!(app.dispatch(AppIntent::SelectSection(AppSection::Office)), Ok(DispatchAck::QuerySent(_))));
    {
        let queries = app.transport.as_ref().unwrap().queries.borrow();
        assert!(queries.iter().any(|(_, q)| *q == Query::Skills));
        assert!(queries.iter().any(|(_, q)| *q == Query::OfficeState));
    }

    let now = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();
    let initial_office = OfficeSnapshotWire {
        rooms: vec![OfficeRoomWire {
            id: "room-blog".into(),
            name: "블로그 실".into(),
            description: "블로그 초안 및 발행 준비".into(),
            avatar_key: "pen".into(),
            skill_ids: vec!["naver-blog".into()],
            is_default: true,
            status: OfficeRoomStatus::AwaitingReview,
            status_bubble: "검토 대기 1건".into(),
            pending_review_count: 1,
            active_task_count: 1,
        }],
        tasks: vec![OfficeTaskWire {
            id: "task-1".into(),
            room_id: "room-blog".into(),
            title: "성수동 카페 후기 초안".into(),
            status: OfficeTaskStatus::AwaitingReview,
            workflow_id: None,
            session_id: None,
            artifact_ids: vec!["draft.md".into()],
            summary: "초안 작성 완료".into(),
            subtasks: vec![],
            created_at: now,
            updated_at: now,
        }],
        feed: vec![],
        schedules: vec![],
        total_pending_review: 1,
    };
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::OfficeState { snapshot: initial_office.clone() },
    }));

    let snap = app.snapshot();
    assert_eq!(snap.section, AppSection::Office);
    assert_eq!(snap.office, initial_office);
    assert_eq!(snap.office_pending_review_count, 1);
    assert_eq!(app.overview().office_pending_review_count, 1);

    // Tab, room, and task filter intents update local ViewModel state.
    assert_eq!(app.dispatch(AppIntent::SelectOfficeTab(OfficeTab::WorkStatus)), Ok(DispatchAck::LocalStateChanged));
    assert_eq!(
        app.dispatch(AppIntent::SelectOfficeRoom(Some("room-blog".into()))),
        Ok(DispatchAck::LocalStateChanged)
    );
    assert_eq!(
        app.dispatch(AppIntent::SetOfficeTaskFilter(OfficeTaskFilter::AwaitingReview)),
        Ok(DispatchAck::LocalStateChanged)
    );
    let snap = app.snapshot();
    assert_eq!(snap.office_tab, OfficeTab::WorkStatus);
    assert_eq!(snap.selected_office_room_id.as_deref(), Some("room-blog"));
    assert_eq!(snap.office_task_filter, OfficeTaskFilter::AwaitingReview);

    // Real-time OfficeStateUpdated updates snapshot.office and pending review count immediately.
    let mut updated_office = initial_office;
    updated_office.total_pending_review = 3;
    updated_office.rooms.clear();
    app.on_event(&host_ev(1, Uuid::nil(), None, EventBody::OfficeStateUpdated { snapshot: updated_office }));
    let snap = app.snapshot();
    assert_eq!(snap.office_pending_review_count, 3);
    assert!(snap.selected_office_room_id.is_none(), "removed room selection clears automatically");
}

#[test]
fn owner_can_mutate_office_and_guest_is_blocked_from_office_mutations() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 0,
        is_owner: true,
        office_access: OfficeAccessLevel::Manage,
        local_cli_control: false,
    }));
    assert!(app.snapshot().is_owner);
    assert!(app.overview().is_owner);

    // Owner can dispatch all Office mutation intents.
    let owner_intents = vec![
        AppIntent::SaveOfficeRoom {
            room_id: None,
            name: "리서치 실".into(),
            description: "시장 조사".into(),
            avatar_key: "search".into(),
            skill_ids: vec!["browser-operator".into()],
        },
        AppIntent::DeleteOfficeRoom { room_id: "room-custom".into() },
        AppIntent::CreateOfficeTask {
            room_id: "room-blog".into(),
            title: "주간 리포트".into(),
            summary: "요약".into(),
        },
        AppIntent::UpdateOfficeTaskStatus { task_id: "task-1".into(), status: OfficeTaskStatus::Done },
        AppIntent::AddOfficeSubtask {
            task_id: "task-1".into(),
            title: "사진 검수".into(),
            assignee: "owner".into(),
        },
        AppIntent::ToggleOfficeSubtask { task_id: "task-1".into(), subtask_id: "sub-1".into(), done: true },
        AppIntent::DeleteOfficeSubtask { task_id: "task-1".into(), subtask_id: "sub-1".into() },
        AppIntent::SaveOfficeSchedule {
            schedule_id: None,
            room_id: "room-blog".into(),
            name: "아침 브리핑".into(),
            prompt: "오늘 이슈 요약".into(),
            representative_skill: Some("naver-blog".into()),
            cron_expr: "0 9 * * *".into(),
            enabled: true,
            avatar_key: None,
            subtasks: vec![],
            favorite: None,
        },
        AppIntent::DeleteOfficeSchedule { schedule_id: "sched-1".into() },
        AppIntent::RunOfficeScheduleNow { schedule_id: "sched-1".into() },
    ];
    for intent in owner_intents.clone() {
        assert!(
            matches!(app.dispatch(intent), Ok(DispatchAck::CommandSent(_))),
            "owner must be allowed to dispatch office mutations"
        );
    }
    let owner_cmd_count = app.transport.as_ref().unwrap().commands.borrow().len();
    assert_eq!(owner_cmd_count, owner_intents.len());

    // Guest (`Welcome { is_owner: false, office_access: Off }`) is blocked from every Office mutation intent.
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 1,
        is_owner: false,
        office_access: OfficeAccessLevel::Off,
        local_cli_control: false,
    }));
    assert!(!app.snapshot().is_owner);
    assert!(!app.overview().is_owner);

    for intent in owner_intents {
        assert_eq!(
            app.dispatch(intent),
            Err(FacadeError::OwnerOnlyForbidden),
            "guest must be rejected before sending office mutations"
        );
    }
    assert_eq!(
        app.transport.as_ref().unwrap().commands.borrow().len(),
        owner_cmd_count,
        "guest rejections must not emit any host commands"
    );

    // Guest skips Owner-only `Query::OfficeState` without network noise while local tab switches still work.
    let queries_before = app.transport.as_ref().unwrap().queries.borrow().len();
    assert_eq!(app.dispatch(AppIntent::RefreshOffice), Ok(DispatchAck::NoOp));
    assert_eq!(app.dispatch(AppIntent::SelectSection(AppSection::Office)), Ok(DispatchAck::NoOp));
    assert_eq!(
        app.transport.as_ref().unwrap().queries.borrow().len(),
        queries_before,
        "guest RefreshOffice / SelectSection(Office) must not send Query::OfficeState"
    );
    assert_eq!(app.dispatch(AppIntent::SelectOfficeTab(OfficeTab::Schedules)), Ok(DispatchAck::LocalStateChanged));
}

#[test]
fn per_device_office_access_levels_live_events_and_owner_set_device_query() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    // Default office_access before Welcome is Off.
    assert_eq!(app.office_access(), OfficeAccessLevel::Off);
    assert_eq!(app.snapshot().office_access, OfficeAccessLevel::Off);
    assert_eq!(app.overview().office_access, OfficeAccessLevel::Off);

    app.on_event(&ClientEvent::Connected);

    // Paired device with ReadOnly access: Welcome triggers RefreshOffice, reads allowed, mutations forbidden.
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 5,
        is_owner: false,
        office_access: OfficeAccessLevel::ReadOnly,
        local_cli_control: false,
    }));
    assert!(!app.is_owner());
    assert_eq!(app.office_access(), OfficeAccessLevel::ReadOnly);
    assert!(app.can_read_office());
    assert!(!app.can_manage_office());
    assert_eq!(app.snapshot().office_access, OfficeAccessLevel::ReadOnly);
    assert!(
        app.transport.as_ref().unwrap().queries.borrow().iter().any(|(_, q)| *q == Query::OfficeState),
        "ReadOnly Welcome should trigger OfficeState refresh"
    );

    // ReadOnly allows RefreshOffice and SelectSection(Office) but blocks Office mutations.
    assert!(matches!(app.dispatch(AppIntent::RefreshOffice), Ok(DispatchAck::QuerySent(_))));
    assert!(matches!(app.dispatch(AppIntent::SelectSection(AppSection::Office)), Ok(DispatchAck::QuerySent(_))));
    assert_eq!(
        app.dispatch(AppIntent::SaveOfficeRoom {
            room_id: None,
            name: "차단".into(),
            description: "읽기 전용".into(),
            avatar_key: "desk".into(),
            skill_ids: vec![],
        }),
        Err(FacadeError::OwnerOnlyForbidden)
    );
    assert_eq!(
        app.dispatch(AppIntent::SaveOfficeSchedule {
            schedule_id: None,
            room_id: "blog-room".into(),
            name: "읽기 전용 차단".into(),
            prompt: "read-only".into(),
            representative_skill: Some("naver-blog".into()),
            cron_expr: "0 9 * * 1".into(),
            enabled: true,
            avatar_key: None,
            subtasks: vec![],
            favorite: None,
        }),
        Err(FacadeError::OwnerOnlyForbidden)
    );
    assert_eq!(
        app.dispatch(AppIntent::DeleteOfficeSchedule { schedule_id: "sched-1".into() }),
        Err(FacadeError::OwnerOnlyForbidden)
    );
    assert_eq!(
        app.dispatch(AppIntent::RunOfficeScheduleNow { schedule_id: "sched-1".into() }),
        Err(FacadeError::OwnerOnlyForbidden)
    );
    // SetDeviceOfficeAccess is strictly Owner-only even if office_access is ReadOnly or Manage.
    assert_eq!(
        app.dispatch(AppIntent::SetDeviceOfficeAccess { id: "dev-2".into(), access: OfficeAccessLevel::Manage }),
        Err(FacadeError::OwnerOnlyForbidden)
    );

    // Populate office state and select a room, then revoke access live via seq == 0 event.
    let office_snap = OfficeSnapshotWire {
        rooms: vec![OfficeRoomWire {
            id: "room-blog".into(),
            name: "블로그 실".into(),
            description: "초안".into(),
            avatar_key: "pen".into(),
            skill_ids: vec![],
            is_default: true,
            status: OfficeRoomStatus::Idle,
            status_bubble: String::new(),
            pending_review_count: 0,
            active_task_count: 0,
        }],
        tasks: vec![],
        feed: vec![],
        schedules: vec![],
        total_pending_review: 2,
    };
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::OfficeState { snapshot: office_snap.clone() },
    }));
    assert_eq!(
        app.dispatch(AppIntent::SelectOfficeRoom(Some("room-blog".into()))),
        Ok(DispatchAck::LocalStateChanged)
    );
    assert_eq!(app.selected_office_room_id(), Some("room-blog"));
    assert_eq!(app.office().rooms.len(), 1);

    // Live revoke -> Off wipes cached office snapshot and clears selected room without sending queries.
    let queries_before_revoke = app.transport.as_ref().unwrap().queries.borrow().len();
    app.on_event(&host_ev(
        0,
        Uuid::nil(),
        None,
        EventBody::DeviceOfficeAccessChanged { device_id: "dev-1".into(), access: OfficeAccessLevel::Off },
    ));
    assert_eq!(app.office_access(), OfficeAccessLevel::Off);
    assert!(!app.can_read_office());
    assert!(!app.can_manage_office());
    assert_eq!(app.office(), &OfficeSnapshotWire::default());
    assert!(app.selected_office_room_id().is_none());
    assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), queries_before_revoke);
    assert_eq!(app.dispatch(AppIntent::RefreshOffice), Ok(DispatchAck::NoOp));

    // In-flight OfficeState query result & OfficeStateUpdated event arriving AFTER revocation MUST be ignored (F-04).
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::OfficeState { snapshot: office_snap.clone() },
    }));
    assert_eq!(
        app.office(),
        &OfficeSnapshotWire::default(),
        "in-flight QueryResult::OfficeState after revocation must not repopulate office"
    );
    app.on_event(&host_ev(0, Uuid::nil(), None, EventBody::OfficeStateUpdated { snapshot: office_snap }));
    assert_eq!(
        app.office(),
        &OfficeSnapshotWire::default(),
        "in-flight EventBody::OfficeStateUpdated after revocation must not repopulate office"
    );
    assert!(
        !app.state.audit.iter().any(|ev| matches!(ev.body, EventBody::OfficeStateUpdated { .. })),
        "OfficeStateUpdated must never be stored in client audit log"
    );

    // Live upgrade -> ReadOnly triggers RefreshOffice automatically.
    app.on_event(&host_ev(
        0,
        Uuid::nil(),
        None,
        EventBody::DeviceOfficeAccessChanged { device_id: "dev-1".into(), access: OfficeAccessLevel::ReadOnly },
    ));
    assert_eq!(app.office_access(), OfficeAccessLevel::ReadOnly);
    assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), queries_before_revoke + 1);
    assert_eq!(
        app.transport.as_ref().unwrap().queries.borrow().last().map(|(_, q)| q.clone()),
        Some(Query::OfficeState)
    );

    // Live upgrade -> Manage triggers RefreshOffice AND allows Office room/task/subtask/schedule mutations (`ORCH-15@2`),
    // while keeping SetDeviceOfficeAccess strictly Owner-only.
    let queries_before_manage = app.transport.as_ref().unwrap().queries.borrow().len();
    app.on_event(&host_ev(
        0,
        Uuid::nil(),
        None,
        EventBody::DeviceOfficeAccessChanged { device_id: "dev-1".into(), access: OfficeAccessLevel::Manage },
    ));
    assert_eq!(app.office_access(), OfficeAccessLevel::Manage);
    assert!(app.can_read_office());
    assert!(app.can_manage_office());
    assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), queries_before_manage + 1);
    assert!(matches!(
        app.dispatch(AppIntent::SaveOfficeRoom {
            room_id: None,
            name: "모바일 생성 실".into(),
            description: "관리 권한".into(),
            avatar_key: "desk".into(),
            skill_ids: vec![],
        }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(matches!(
        app.dispatch(AppIntent::CreateOfficeTask {
            room_id: "blog-room".into(),
            title: "모바일 태스크".into(),
            summary: "관리 허용".into(),
        }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(matches!(
        app.dispatch(AppIntent::AddOfficeSubtask {
            task_id: "task-1".into(),
            title: "모바일 체크".into(),
            assignee: "device".into(),
        }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(matches!(
        app.dispatch(AppIntent::SaveOfficeSchedule {
            schedule_id: None,
            room_id: "blog-room".into(),
            name: "모바일 정기 업무".into(),
            prompt: "manage-allowed".into(),
            representative_skill: Some("naver-blog".into()),
            cron_expr: "0 9 * * 1".into(),
            enabled: true,
            avatar_key: None,
            subtasks: vec![],
            favorite: None,
        }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(matches!(
        app.dispatch(AppIntent::DeleteOfficeSchedule { schedule_id: "sched-1".into() }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(matches!(
        app.dispatch(AppIntent::RunOfficeScheduleNow { schedule_id: "sched-1".into() }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert_eq!(
        app.dispatch(AppIntent::SetDeviceOfficeAccess { id: "dev-2".into(), access: OfficeAccessLevel::Off }),
        Err(FacadeError::OwnerOnlyForbidden)
    );

    // Owner Welcome enables SetDeviceOfficeAccess with trimmed non-empty device id validation.
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 6,
        is_owner: true,
        office_access: OfficeAccessLevel::Off,
        local_cli_control: false,
    }));
    assert!(app.is_owner());
    assert_eq!(app.office_access(), OfficeAccessLevel::Manage);
    assert!(matches!(
        app.dispatch(AppIntent::SetDeviceOfficeAccess { id: "   ".into(), access: OfficeAccessLevel::ReadOnly }),
        Err(FacadeError::InvalidInput(_))
    ));
    assert!(matches!(
        app.dispatch(AppIntent::SetDeviceOfficeAccess {
            id: "  dev-iphone  ".into(),
            access: OfficeAccessLevel::ReadOnly,
        }),
        Ok(DispatchAck::QuerySent(_))
    ));
    assert_eq!(
        app.transport.as_ref().unwrap().queries.borrow().last().map(|(_, q)| q.clone()),
        Some(Query::SetDeviceOfficeAccess { id: "dev-iphone".into(), access: OfficeAccessLevel::ReadOnly })
    );
}

#[test]
fn auto_session_title_from_prompt_formats_and_projects_with_manual_override_and_search() {
    // Empty, whitespace-only, and markdown-only prompts return None.
    assert_eq!(auto_session_title_from_prompt(""), None);
    assert_eq!(auto_session_title_from_prompt("   \n\t  "), None);
    assert_eq!(auto_session_title_from_prompt("### --- >>> ***   "), None);

    // Korean and English prompts with multiline whitespace and repeated markdown prefixes.
    assert_eq!(
        auto_session_title_from_prompt("  ##  성수동   카페\n\t후기  작성해줘 "),
        Some("성수동 카페 후기 작성해줘".into())
    );
    assert_eq!(
        auto_session_title_from_prompt("> - * Refactor client facade\n  for mobile office"),
        Some("Refactor client facade for mobi…".into())
    );
    assert_eq!(auto_session_title_from_prompt("Fix login bug"), Some("Fix login bug".into()));

    // Boundary: 32 chars stays intact; 33+ chars truncates cleanly at 31 chars + trim_end + '…'.
    let exact_32 = "가".repeat(32);
    assert_eq!(auto_session_title_from_prompt(&exact_32), Some(exact_32));

    let long_korean = "가".repeat(33);
    let expected_32 = format!("{}…", "가".repeat(31));
    assert_eq!(auto_session_title_from_prompt(&long_korean), Some(expected_32));

    // Control characters must be stripped cleanly (`F-06`).
    assert_eq!(auto_session_title_from_prompt("\0\x1b"), None);
    assert_eq!(
        auto_session_title_from_prompt("\0\x1b ## \x07성수동\0 카페\t\n후기\x1b "),
        Some("성수동 카페 후기".into())
    );

    // Huge prompt must terminate early in O(1) memory and truncate to 31 chars + '…' (`F-06`).
    let huge = format!("## {}", "x".repeat(500_000));
    assert_eq!(auto_session_title_from_prompt(&huge), Some(format!("{}…", "x".repeat(31))));

    // Space at the 31st character must be trimmed before appending '…'.
    let space_at_31 = format!("{} extra", "a".repeat(30));
    assert_eq!(auto_session_title_from_prompt(&space_at_31), Some(format!("{}…", "a".repeat(30))));

    // Integration with AppFacade: auto-title from first user prompt, manual override, clear fallback, and search.
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    let (s1, s2, t1, t2) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

    app.on_event(&host_ev(
        1,
        s1,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: "/w1".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    app.on_event(&host_ev(
        2,
        s2,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: "/w2".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));

    // Before any user prompt, title is None.
    assert_eq!(app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().title, None);

    // First prompt sets auto-title; second prompt does not overwrite it.
    app.on_event(&host_ev(3, s1, Some(t1), EventBody::TaskCreated { text: "### 제주도 여행\n일정 정리".into() }));
    app.on_event(&host_ev(4, s1, Some(t2), EventBody::TaskCreated { text: "두 번째 질문".into() }));
    assert_eq!(app.session_title(s1), None, "explicit manual alias remains None");
    assert_eq!(
        app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().title.as_deref(),
        Some("제주도 여행 일정 정리")
    );

    // Search filter matches auto-generated title.
    app.dispatch(AppIntent::SetSessionFilter { query: "제주도".into(), mode_filter: None, busy_only: false })
        .unwrap();
    assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s1]);

    // Manual RenameSession takes priority over auto-title.
    app.dispatch(AppIntent::RenameSession { session_id: s1, title: Some("여름 휴가 플랜".into()) }).unwrap();
    assert_eq!(app.session_title(s1), Some("여름 휴가 플랜"));
    assert_eq!(
        app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().title.as_deref(),
        Some("여름 휴가 플랜")
    );
    app.dispatch(AppIntent::SetSessionFilter { query: "휴가".into(), mode_filter: None, busy_only: false })
        .unwrap();
    assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s1]);

    // Clearing manual RenameSession restores session_title() to None and falls back to auto-title in summary.
    app.dispatch(AppIntent::RenameSession { session_id: s1, title: None }).unwrap();
    assert_eq!(app.session_title(s1), None);
    assert_eq!(
        app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().title.as_deref(),
        Some("제주도 여행 일정 정리")
    );
}

#[test]
fn legacy_workflow_step_sessions_are_hidden_from_sidebar() {
    let mut app: AppFacade<MockTransport> = AppFacade::new(None);
    let parent = Uuid::now_v7();
    let legacy_step = Uuid::now_v7();

    app.on_event(&host_ev(
        1,
        parent,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: PathBuf::from("/work"),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    app.on_event(&host_ev(
        2,
        parent,
        Some(Uuid::now_v7()),
        EventBody::TaskCreated { text: "블로그 글 쓰고싶어".into() },
    ));
    // Simulate a legacy persisted workflow child session whose hidden_from_sidebar was false.
    app.on_event(&host_ev(
        3,
        legacy_step,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: PathBuf::from("/work"),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    app.on_event(&host_ev(
        4,
        legacy_step,
        Some(Uuid::now_v7()),
        EventBody::TaskCreated { text: "[Workflow \"naver-blog-rewrite\", step \"s1\"]\n자료 수집".into() },
    ));

    let visible_ids: Vec<SessionId> = app.filtered_sessions().iter().map(|s| s.id).collect();
    assert_eq!(visible_ids, vec![parent], "legacy [Workflow \"...\"] step sessions must be hidden from sidebar");
    let overview_ids: Vec<SessionId> = app.overview().sessions.iter().map(|s| s.id).collect();
    assert_eq!(overview_ids, vec![parent]);
}

#[test]
fn resolve_workflow_review_and_followup_send_dismiss_card_and_complete_office_task() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 1,
        is_owner: true,
        office_access: OfficeAccessLevel::Manage,
        local_cli_control: false,
    }));

    let (parent_id, wf1_id, wf2_id) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    app.on_event(&host_ev(
        1,
        parent_id,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: "/w".into(),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: Some("room-blog".into()),
        },
    ));
    assert_eq!(app.dispatch(AppIntent::SelectSession(parent_id)), Ok(DispatchAck::LocalStateChanged));

    let make_spec = |name: &str, task_id: Option<&str>| WorkflowSpec {
        name: name.into(),
        workspace: "/w".into(),
        steps: vec![StepSpec {
            id: "draft".into(),
            prompt: "초안".into(),
            depends_on: vec![],
            isolate: false,
            timeout_secs: None,
            role_id: Some("writer".into()),
            profile_id: None,
            model: None,
            agent: None,
        }],
        max_parallel: 1,
        budget_usd: None,
        model: None,
        agent: AgentKind::Claude,
        parent_session_id: Some(parent_id),
        batch_approved: true,
        office_room_id: Some("room-blog".into()),
        office_task_id: task_id.map(str::to_string),
    };

    // 1. Explicit ResolveWorkflowReview (`확인` / `질문하기`) marks workflow completed,
    //    removes it from unified_workflows, and updates linked office_task_id -> Done.
    app.on_event(&host_ev(
        2,
        wf1_id,
        None,
        EventBody::WorkflowStarted {
            spec: make_spec("블로그 초안 1", Some("office-task-1")),
            parent_session_id: Some(parent_id),
            batch_approved: true,
            office_room_id: Some("room-blog".into()),
            office_task_id: Some("office-task-1".into()),
        },
    ));
    app.on_event(&host_ev(
        3,
        wf1_id,
        None,
        EventBody::WorkflowFinished {
            ok: true,
            reason: None,
            summary: Some("검토 대기".into()),
            awaiting_review: true,
        },
    ));
    assert_eq!(app.snapshot().active_session.unwrap().unified_workflows.len(), 1);

    assert!(matches!(
        app.dispatch(AppIntent::ResolveWorkflowReview { workflow_id: wf1_id }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(
        app.snapshot().active_session.unwrap().unified_workflows.is_empty(),
        "resolved workflow review card must disappear from chat tail"
    );
    assert!(
        !app.snapshot().workflows.iter().find(|w| w.id == wf1_id).unwrap().awaiting_review,
        "awaiting_review must transition to false (completed)"
    );
    assert_eq!(
        app.transport.as_ref().unwrap().commands.borrow().last().map(|(_, c)| c.clone()),
        Some(Command::UpdateOfficeTaskStatus { task_id: "office-task-1".into(), status: OfficeTaskStatus::Done })
    );

    // 2. Sending a follow-up message (추가 질문) while another workflow is awaiting_review
    //    (linked via OfficeTaskWire.workflow_id) automatically resolves it to Done and dismisses it.
    let now = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::OfficeState {
            snapshot: OfficeSnapshotWire {
                rooms: vec![],
                tasks: vec![OfficeTaskWire {
                    id: "office-task-2".into(),
                    room_id: "room-blog".into(),
                    title: "블로그 초안 2".into(),
                    status: OfficeTaskStatus::AwaitingReview,
                    workflow_id: Some(wf2_id),
                    session_id: Some(parent_id),
                    artifact_ids: vec![],
                    summary: "초안 완료".into(),
                    subtasks: vec![],
                    created_at: now,
                    updated_at: now,
                }],
                feed: vec![],
                schedules: vec![],
                total_pending_review: 1,
            },
        },
    }));
    app.on_event(&host_ev(
        4,
        wf2_id,
        None,
        EventBody::WorkflowStarted {
            spec: make_spec("블로그 초안 2", None),
            parent_session_id: Some(parent_id),
            batch_approved: true,
            office_room_id: Some("room-blog".into()),
            office_task_id: None,
        },
    ));
    app.on_event(&host_ev(
        5,
        wf2_id,
        None,
        EventBody::WorkflowFinished {
            ok: true,
            reason: None,
            summary: Some("검토 대기 2".into()),
            awaiting_review: true,
        },
    ));
    assert_eq!(app.snapshot().active_session.unwrap().unified_workflows.len(), 1);

    assert!(matches!(
        app.dispatch(AppIntent::SendMessage {
            text: "3번째 문단 톤을 좀 더 부드럽게 고쳐줘".into()
        }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert!(
        app.snapshot().active_session.unwrap().unified_workflows.is_empty(),
        "follow-up message must dismiss finished/awaiting-review card so latest chat stays at bottom"
    );
    assert!(
        !app.snapshot().workflows.iter().find(|w| w.id == wf2_id).unwrap().awaiting_review,
        "follow-up message must transition awaiting_review to completed"
    );
    let cmds = app.transport.as_ref().unwrap().commands.borrow();
    assert!(cmds.iter().any(|(_, c)| {
        *c == Command::UpdateOfficeTaskStatus { task_id: "office-task-2".into(), status: OfficeTaskStatus::Done }
    }));
    assert!(cmds.iter().any(|(_, c)| {
        *c == Command::SendMessage {
            session_id: parent_id, text: "3번째 문단 톤을 좀 더 부드럽게 고쳐줘".into()
        }
    }));
}

#[test]
fn extract_employee_manual_from_items_summarizes_and_redacts_secrets() {
    let items = vec![
        Item::User("매일 아침 AI 뉴스 3건 요약해줘".into()),
        Item::Assistant("1. 뉴스 요약입니다.\n2. 핵심 포인트입니다.".into()),
        Item::User("제목은 굵게 쓰고 API_KEY=secret1234 는 빼줘".into()),
        Item::Assistant("수정된 톤의 최종 요약본입니다.".into()),
    ];

    let (name, manual) = extract_employee_manual_from_items(Some("AI 뉴스 브리퍼"), &items);
    assert_eq!(name, "AI 뉴스 브리퍼");
    assert!(manual.contains("[직원 역할 및 핵심 지침]\n매일 아침 AI 뉴스 3건 요약해줘"));
    assert!(manual.contains("[대화 중 반영된 수정·선호 사항]"));
    assert!(manual.contains("[보안상 제외된 민감 정보]"));
    assert!(!manual.contains("secret1234"));
    assert!(manual.contains("[기대 출력 형식·톤 참고]\n수정된 톤의 최종 요약본입니다."));

    // Falls back to first user prompt when session title is None.
    let (fallback_name, _) = extract_employee_manual_from_items(None, &items);
    assert_eq!(fallback_name, "매일 아침 AI 뉴스 3건 요약해줘");
}

#[test]
fn hire_employee_from_chat_and_set_employee_favorite_roundtrip() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 1,
        is_owner: true,
        office_access: OfficeAccessLevel::Manage,
        local_cli_control: false,
    }));

    // Validation errors.
    assert!(matches!(
        app.dispatch(AppIntent::HireEmployeeFromChat {
            room_id: "   ".into(),
            room_name: "마케팅".into(),
            employee_name: "블로그 작가".into(),
            manual_prompt: "글 작성".into(),
            cron_expr: String::new(),
            run_on_schedule: false,
            favorite: true,
            avatar_key: Some("emp-writer".into()),
            subtasks: vec![],
        }),
        Err(FacadeError::InvalidInput(_))
    ));
    assert_eq!(
        app.dispatch(AppIntent::HireEmployeeFromChat {
            room_id: "marketing-room".into(),
            room_name: "마케팅".into(),
            employee_name: "키유출".into(),
            manual_prompt: "내 키는 sk-ant-api03-123456".into(),
            cron_expr: String::new(),
            run_on_schedule: false,
            favorite: true,
            avatar_key: Some("emp-writer".into()),
            subtasks: vec![],
        }),
        Err(FacadeError::SecretInFavoriteForbidden)
    );

    // Hire on-demand employee with subtasks + avatar + favorite = true (kept distinct from PromptFavorite).
    let subtask = EmployeeSubtaskWire {
        id: "step-1".into(),
        title: "뉴스 수집".into(),
        prompt: "AI 뉴스 3건을 모은다".into(),
        ..Default::default()
    };
    assert!(matches!(
        app.dispatch(AppIntent::HireEmployeeFromChat {
            room_id: "marketing-room".into(),
            room_name: "마케팅".into(),
            employee_name: "뉴스 브리퍼".into(),
            manual_prompt: "AI 뉴스 3건 요약".into(),
            cron_expr: String::new(),
            run_on_schedule: false,
            favorite: true,
            avatar_key: Some("emp-analyst".into()),
            subtasks: vec![subtask.clone()],
        }),
        Ok(DispatchAck::CommandSent(_))
    ));

    let cmds = app.transport.as_ref().unwrap().commands.borrow();
    assert_eq!(
        cmds.last().unwrap().1,
        Command::SaveOfficeSchedule {
            schedule_id: None,
            room_id: "marketing-room".into(),
            name: "뉴스 브리퍼".into(),
            prompt: "AI 뉴스 3건 요약".into(),
            representative_skill: None,
            cron_expr: "0 9 * * *".into(),
            enabled: false,
            avatar_key: Some("emp-analyst".into()),
            subtasks: vec![subtask],
            favorite: Some(true),
        }
    );
    drop(cmds);

    assert!(
        !app.prompt_favorites().iter().any(|f| f.label.contains("뉴스 브리퍼")),
        "employees must stay separate from PromptFavorite templates (`ORCH-18`)"
    );
}

#[test]
fn employee_draft_and_session_alert_badges_respect_replay_and_user_ack() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 10,
        is_owner: true,
        office_access: OfficeAccessLevel::Manage,
        local_cli_control: false,
    }));

    let s1 = Uuid::now_v7();
    let s2 = Uuid::now_v7();
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 5,
        id: Uuid::now_v7(),
        at: 1000,
        session_id: s1,
        task_id: None,
        body: EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: PathBuf::from("/tmp/w1"),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    })));
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 6,
        id: Uuid::now_v7(),
        at: 1001,
        session_id: s2,
        task_id: None,
        body: EventBody::SessionCreated {
            agent: AgentKind::Claude,
            model: None,
            workspace: PathBuf::from("/tmp/w2"),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: Some("marketing-room".into()),
        },
    })));

    // Replayed SessionAlert (seq <= latest_seq=10) MUST NOT emit OS notifications.
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 9,
        id: Uuid::now_v7(),
        at: 1002,
        session_id: s1,
        task_id: None,
        body: EventBody::SessionAlert {
            kind: SessionAlertKind::Completed,
            title: "과거 알림".into(),
            message: "리플레이".into(),
            employee_id: None,
            room_id: None,
        },
    })));
    assert!(app.take_pending_os_notifications().is_empty(), "replay must not trigger OS notifications");
    assert!(app.snapshot().alert_banners.is_empty());

    // Select s1 so s2 is a background session.
    assert_eq!(app.dispatch(AppIntent::SelectSession(s1)), Ok(DispatchAck::LocalStateChanged));

    // Live NeedsInput alert on s2 (seq=11 > latest_seq=10) sets banner, badge, and OS notification.
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 11,
        id: Uuid::now_v7(),
        at: 1003,
        session_id: s2,
        task_id: None,
        body: EventBody::SessionAlert {
            kind: SessionAlertKind::NeedsInput,
            title: "작가 질문".into(),
            message: "어조를 선택해주세요".into(),
            employee_id: Some("emp-1".into()),
            room_id: Some("marketing-room".into()),
        },
    })));
    assert_eq!(app.take_pending_os_notifications().len(), 1);
    let snap1 = app.snapshot();
    assert_eq!(snap1.alert_banners.len(), 1);
    assert_eq!(
        snap1.sessions.iter().find(|s| s.id == s2).unwrap().notification,
        Some(SessionNotificationBadge::NeedsInput)
    );

    // Sending user reply in s2 clears NeedsInput badge and alert banner.
    assert_eq!(app.dispatch(AppIntent::SelectSession(s2)), Ok(DispatchAck::LocalStateChanged));
    assert!(matches!(
        app.dispatch(AppIntent::SendMessage { text: "친근한 톤".into() }),
        Ok(DispatchAck::CommandSent(_))
    ));
    assert_eq!(app.snapshot().sessions.iter().find(|s| s.id == s2).unwrap().notification, None);
    assert!(app.snapshot().alert_banners.is_empty());

    // Live Completed alert while viewing s1 sets CompletedUnread badge on s2 and clears when s2 is opened.
    assert_eq!(app.dispatch(AppIntent::SelectSession(s1)), Ok(DispatchAck::LocalStateChanged));
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 12,
        id: Uuid::now_v7(),
        at: 1004,
        session_id: s2,
        task_id: None,
        body: EventBody::SessionAlert {
            kind: SessionAlertKind::Completed,
            title: "작가 완료".into(),
            message: "저장 완료".into(),
            employee_id: Some("emp-1".into()),
            room_id: Some("marketing-room".into()),
        },
    })));
    assert_eq!(app.take_pending_os_notifications().len(), 1);
    assert_eq!(
        app.snapshot().sessions.iter().find(|s| s.id == s2).unwrap().notification,
        Some(SessionNotificationBadge::CompletedUnread)
    );
    assert_eq!(app.dispatch(AppIntent::SelectSession(s2)), Ok(DispatchAck::LocalStateChanged));
    assert_eq!(app.snapshot().sessions.iter().find(|s| s.id == s2).unwrap().notification, None);
    assert!(app.snapshot().alert_banners.is_empty());

    // Live ApprovalRequested + ApprovalResolved on regular chat session `s1` (currently viewing `s2`).
    let aid = ApprovalId::now_v7();
    let tid = TaskId::now_v7();
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 13,
        id: Uuid::now_v7(),
        at: 1005,
        session_id: s1,
        task_id: Some(tid),
        body: EventBody::ApprovalRequested(ApprovalRequest {
            approval_id: aid,
            task_id: tid,
            tool: "bash".into(),
            input: serde_json::json!({ "command": "ls" }),
            risk: Risk::Medium,
            action_hash: "hash-approval".into(),
            expires_at: 9_999_999,
            warning: None,
        }),
    })));
    let os_approval = app.take_pending_os_notifications();
    assert_eq!(os_approval.len(), 1);
    assert!(os_approval[0].title.contains("승인 요청"));
    assert!(os_approval[0].body.contains("bash"));
    assert_eq!(app.snapshot().alert_banners.last().map(|b| b.kind), Some(SessionAlertKind::NeedsApproval));
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 14,
        id: Uuid::now_v7(),
        at: 1006,
        session_id: s1,
        task_id: Some(tid),
        body: EventBody::ApprovalResolved { approval_id: aid, resolution: Resolution::Approved },
    })));
    assert!(app.snapshot().alert_banners.is_empty());

    // Live TaskStateChanged::Completed while viewing s2 emits OS notification and CompletedUnread badge on s1.
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 15,
        id: Uuid::now_v7(),
        at: 1007,
        session_id: s1,
        task_id: Some(tid),
        body: EventBody::TaskStateChanged { state: TaskState::Completed },
    })));
    let os_done = app.take_pending_os_notifications();
    assert_eq!(os_done.len(), 1);
    assert!(os_done[0].title.contains("작업 완료"));
    assert_eq!(
        app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().notification,
        Some(SessionNotificationBadge::CompletedUnread)
    );

    // Office employee sessions (`office_room_id.is_some()`, like `s2`) use SessionAlert instead of duplicating TaskStateChanged.
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 16,
        id: Uuid::now_v7(),
        at: 1008,
        session_id: s2,
        task_id: Some(TaskId::now_v7()),
        body: EventBody::TaskStateChanged { state: TaskState::Completed },
    })));
    assert!(app.take_pending_os_notifications().is_empty());

    // Disabling notifications suppresses OS notifications while preserving in-app banners.
    let mut prefs = app.user_preferences().clone();
    prefs.notifications_enabled = false;
    assert_eq!(app.dispatch(AppIntent::UpdateUserPreferences(prefs)), Ok(DispatchAck::LocalStateChanged));
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 17,
        id: Uuid::now_v7(),
        at: 1009,
        session_id: s1,
        task_id: Some(tid),
        body: EventBody::TaskStateChanged { state: TaskState::Failed { reason: "timeout".into() } },
    })));
    assert!(app.take_pending_os_notifications().is_empty());
    assert_eq!(app.snapshot().alert_banners.last().map(|b| b.kind), Some(SessionAlertKind::Failed));
    let mut prefs = app.user_preferences().clone();
    prefs.notifications_enabled = true;
    assert_eq!(app.dispatch(AppIntent::UpdateUserPreferences(prefs)), Ok(DispatchAck::LocalStateChanged));
    assert_eq!(app.dispatch(AppIntent::SelectSession(s1)), Ok(DispatchAck::LocalStateChanged));

    // RequestEmployeeDraftFromChat tracks loading -> QueryResult::EmployeeDraft -> ClearEmployeeDraft.
    assert!(matches!(
        app.dispatch(AppIntent::RequestEmployeeDraftFromChat { session_id: s1 }),
        Ok(DispatchAck::QuerySent(_))
    ));
    let qid = app.transport.as_ref().unwrap().queries.borrow().last().unwrap().0;
    assert!(app.snapshot().employee_draft.as_ref().unwrap().loading);
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: qid,
        result: QueryResult::EmployeeDraft {
            suggested_name: "브리퍼".into(),
            summary_prompt: "요약".into(),
            subtasks: vec![EmployeeSubtaskWire {
                id: "step-1".into(),
                title: "자료 정리".into(),
                prompt: "정리".into(),
                ..Default::default()
            }],
            used_ai: true,
        },
    }));
    let draft = app.snapshot().employee_draft.unwrap();
    assert!(!draft.loading);
    assert_eq!(draft.suggested_name, "브리퍼");
    assert_eq!(app.dispatch(AppIntent::ClearEmployeeDraft), Ok(DispatchAck::LocalStateChanged));
    assert!(app.snapshot().employee_draft.is_none());
}

#[test]
fn local_cli_control_and_local_workspaces_gating_roundtrip() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    // State.local_cli_control defaults fail-closed to false before Welcome.
    assert!(!app.snapshot().local_cli_control);
    assert!(!app.overview().local_cli_control);

    // Paired guest with local_cli_control=false cannot load workspaces or mutate device permissions.
    app.on_event(&ClientEvent::Connected);
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 1,
        is_owner: false,
        office_access: OfficeAccessLevel::Off,
        local_cli_control: false,
    }));
    assert!(!app.local_cli_control());
    assert_eq!(app.dispatch(AppIntent::LoadLocalWorkspaces), Ok(DispatchAck::NoOp));
    assert_eq!(
        app.dispatch(AppIntent::SetDeviceLocalCliControl { id: "dev-1".into(), enabled: true }),
        Err(FacadeError::OwnerOnlyForbidden)
    );

    // Live event enables local CLI control -> triggers ListLocalWorkspaces query.
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 0,
        id: Uuid::now_v7(),
        at: 2000,
        session_id: Uuid::nil(),
        task_id: None,
        body: EventBody::DeviceLocalCliControlChanged { device_id: "dev-1".into(), enabled: true },
    })));
    assert!(app.local_cli_control());
    assert!(
        app.transport.as_ref().unwrap().queries.borrow().iter().any(|(_, q)| *q == Query::ListLocalWorkspaces),
        "enabling local_cli_control must trigger ListLocalWorkspaces"
    );
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: Uuid::nil(),
        result: QueryResult::LocalWorkspaces {
            recent: vec![LocalWorkspaceEntry {
                label: "my-app".into(),
                path: "/Users/owner/Desktop/my-app".into(),
                kind: "recent".into(),
            }],
            presets: vec![LocalWorkspaceEntry {
                label: "바탕화면".into(),
                path: "/Users/owner/Desktop".into(),
                kind: "preset".into(),
            }],
            home_dir: "/Users/owner".into(),
        },
    }));
    assert_eq!(app.snapshot().local_workspaces.as_ref().unwrap().presets.len(), 1);

    // Live revoke clears local_workspaces cache and turns off local_cli_control.
    app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
        seq: 0,
        id: Uuid::now_v7(),
        at: 2001,
        session_id: Uuid::nil(),
        task_id: None,
        body: EventBody::DeviceLocalCliControlChanged { device_id: "dev-1".into(), enabled: false },
    })));
    assert!(!app.local_cli_control());
    assert!(app.snapshot().local_workspaces.is_none());

    // Owner can dispatch SetDeviceLocalCliControl with trimmed ID validation.
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 2,
        is_owner: true,
        office_access: OfficeAccessLevel::Manage,
        local_cli_control: false,
    }));
    assert!(app.local_cli_control());
    assert!(matches!(
        app.dispatch(AppIntent::SetDeviceLocalCliControl { id: "   ".into(), enabled: true }),
        Err(FacadeError::InvalidInput(_))
    ));
    assert!(matches!(
        app.dispatch(AppIntent::SetDeviceLocalCliControl { id: "  dev-iphone  ".into(), enabled: true }),
        Ok(DispatchAck::QuerySent(_))
    ));
    assert_eq!(
        app.transport.as_ref().unwrap().queries.borrow().last().map(|(_, q)| q.clone()),
        Some(Query::SetDeviceLocalCliControl { id: "dev-iphone".into(), enabled: true })
    );
}

#[tokio::test]
async fn media_upload_requests_grant_caches_target_and_keeps_token_out_of_snapshot() {
    let transport = MockTransport { runtime: Some(tokio::runtime::Handle::current()), ..Default::default() };
    let mut app = AppFacade::new(Some(transport));
    app.on_event(&ClientEvent::Connected);

    let rx = app.start_media_upload(PathBuf::from("/tmp/definitely_missing_test_file_for_grant.mp4"), false);
    let qid = app
        .transport
        .as_ref()
        .unwrap()
        .queries
        .borrow()
        .iter()
        .find_map(|(id, q)| matches!(q, Query::MediaUploadGrant).then_some(*id))
        .expect("must dispatch Query::MediaUploadGrant");

    // Grant arrives -> cached inside AppFacade (never exposed in AppSnapshot).
    app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
        query_id: qid,
        result: QueryResult::MediaUploadGrant {
            upload_url: "http://127.0.0.1:4100/api/uploads/stream".into(),
            bearer_token: "cf_upl_secret_ephemeral".into(),
            expires_in_secs: 900,
        },
    }));

    let snap_debug = format!("{:?}", app.snapshot());
    assert!(!snap_debug.contains("cf_upl_secret_ephemeral"));
    let res = rx.await.unwrap();
    assert!(res.is_err()); // missing local file fails cleanly on tokio runtime without panicking

    // Subsequent upload uses the cached grant without re-querying MediaUploadGrant.
    let prev_count = app.transport.as_ref().unwrap().queries.borrow().len();
    let rx2 = app.start_media_upload(PathBuf::from("/tmp/definitely_missing_test_file_for_grant2.mp4"), false);
    assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), prev_count);
    assert!(rx2.await.unwrap().is_err());
}

#[test]
fn create_session_switches_to_new_room_when_command_result_precedes_session_created() {
    let mut app = AppFacade::new(Some(MockTransport::default()));
    app.on_event(&ClientEvent::Connected);
    app.on_event(&ClientEvent::Host(HostMsg::Welcome {
        protocol: 1,
        latest_seq: 1,
        is_owner: true,
        office_access: OfficeAccessLevel::Manage,
        local_cli_control: true,
    }));
    let existing_sid = Uuid::now_v7();
    app.on_event(&host_ev(
        1,
        existing_sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Mock,
            model: None,
            workspace: PathBuf::from("/tmp"),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    assert_eq!(app.selected_session(), Some(existing_sid));

    let ack = app
        .create_session_with_mode(AgentKind::Mock, None, PathBuf::from("/tmp"), SessionMode::Orchestration)
        .expect("create session command dispatched");
    let DispatchAck::CommandSent(cmd_id) = ack else { panic!("expected CommandSent") };
    let new_sid = Uuid::now_v7();

    // CommandResult arrives BEFORE EventBody::SessionCreated.
    app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
        cmd_id,
        outcome: Outcome::Ok { session_id: Some(new_sid), task_id: None },
    }));
    // Existing session stays selected until SessionCreated materializes in state.
    assert_eq!(app.selected_session(), Some(existing_sid));

    // Once SessionCreated arrives, facade must immediately switch into the new session room.
    app.on_event(&host_ev(
        2,
        new_sid,
        None,
        EventBody::SessionCreated {
            agent: AgentKind::Mock,
            model: None,
            workspace: PathBuf::from("/tmp"),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
        },
    ));
    assert_eq!(app.selected_session(), Some(new_sid));
}
