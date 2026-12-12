//! Agent runtime spawning, Seatbelt deny-read assembly, stream event handling, approvals, and prompts.

use super::*;

impl Engine {
    pub(super) fn ensure_agent(&mut self, session_id: SessionId) -> Result<(), String> {
        let tx = self.tx.clone();
        let claude_bin = self.cfg.claude_bin.clone();
        let agy_bin = self.cfg.agy_bin.clone();
        let codex_bin = self.cfg.codex_bin.clone();
        // Pick up skills installed since boot; keep the old registry if the new one fails.
        match pao_skills::Registry::load(&self.cfg.data_dir) {
            Ok(r) => self.skills = r,
            Err(e) => tracing::warn!("skills: {e}"),
        }
        let author_id = match self.owner_of(session_id) {
            OwnershipScope::Owner => "owner".to_string(),
            OwnershipScope::Device { device_id, author_id } => {
                let trimmed = author_id.trim();
                if trimmed.is_empty() { device_id } else { trimmed.to_string() }
            }
        };
        if self.sessions[&session_id].agent_handle.is_some() {
            return Ok(());
        }
        let workspace = self.sessions[&session_id].workspace.clone();
        let profile_id = self.sessions[&session_id].profile_id.clone();
        let agent = self.sessions[&session_id].agent;
        let needs_handoff = self.sessions[&session_id].pending_handoff;
        let api = self.resolve_direct_api_config(&profile_id);
        let has_perm_hook = api.is_some() || supports_permission_hook(agent);
        let mcp = self.cfg.mcp.clone().map(|(bin, ego)| {
            let mut env = vec![
                ("PAO_HOME".into(), self.cfg.data_dir.display().to_string()),
                ("PAO_EGO_BIN".into(), ego.display().to_string()),
                ("PAO_AUTHOR_ID".into(), author_id),
            ];
            // Runtimes without host pre-execution permission hooks (e.g. Codex CLI) MUST NOT
            // expose or execute `ALWAYS_ASK` MCP tools (`blog_publish`, `browser_login`, `browser_resume`).
            if !has_perm_hook {
                env.push(("PAO_MCP_BLOCK_ALWAYS_ASK".into(), "1".into()));
            }
            pao_agents::McpServer {
                command: bin,
                args: vec!["mcp".into(), "--session".into(), session_id.to_string()],
                env,
            }
        });
        let handoff_messages =
            if needs_handoff || api.is_some() { self.build_handoff_messages(session_id) } else { vec![] };
        let deny_read = self.session_deny_read(session_id, &workspace);
        let lacks_mcp_capability = api.is_none() && !pao_agents::supports_inline_mcp(agent);
        let has_inline_mcp = !lacks_mcp_capability && self.cfg.mcp.is_some();
        let skill_index = self.skills.index();
        let handoff_prompt = (needs_handoff && api.is_none() && !handoff_messages.is_empty())
            .then(|| format_handoff_prompt(&handoff_messages));
        let append_system_prompt = Some(build_agent_system_prompt(
            has_inline_mcp,
            lacks_mcp_capability,
            &skill_index,
            handoff_prompt.as_deref(),
        ));
        let is_office_employee = self.employee_runs.contains_key(&session_id)
            || workspace.to_string_lossy().contains("pao-office-schedules");
        let can_write_workspace = match self.owner_of(session_id) {
            OwnershipScope::Owner => true,
            OwnershipScope::Device { device_id, .. } => {
                is_office_employee
                    || crate::devices::local_cli_control(&self.cfg.data_dir, &device_id)
                    || crate::devices::office_access(&self.cfg.data_dir, &device_id).can_manage()
            }
        };
        let role_allows_write = self.sessions[&session_id]
            .role_id
            .as_deref()
            .and_then(|id| self.resolve_runtime_profile(id))
            .is_none_or(|p| p.capabilities.allow_write);
        let workspace_write = can_write_workspace && role_allows_write;
        let s = self.sessions.get_mut(&session_id).expect("checked by caller");
        s.pending_handoff = false;
        s.generation += 1;
        let generation = s.generation;
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let extra_writable_dirs = if workspace_write {
            crate::host_policy::resolved_writable_dirs(&self.cfg.data_dir)
        } else {
            Vec::new()
        };
        let spec = StartSpec {
            kind: s.agent,
            model: s.model.clone(),
            workspace: s.workspace.clone(),
            resume_token: s.resume_token.clone(),
            claude_bin,
            agy_bin,
            codex_bin,
            deny_read,
            append_system_prompt,
            mcp,
            api,
            handoff_messages,
            workspace_write,
            extra_writable_dirs,
        };
        s.agent_handle = Some(pao_agents::start(spec, ev_tx).map_err(|e| format!("failed to start agent: {e}"))?);
        tokio::spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
                if tx.send(Msg::Agent { session_id, generation, ev }).is_err() {
                    break;
                }
            }
        });
        Ok(())
    }

    pub(super) fn session_deny_read(&self, session_id: SessionId, workspace: &Path) -> Vec<PathBuf> {
        let is_confined_device_ws = device_id_from_workspace(workspace, &self.cfg.data_dir).is_some();
        let is_office_employee = self.employee_runs.contains_key(&session_id)
            || workspace.to_string_lossy().contains("pao-office-schedules");
        let is_trusted_scope = match self.owner_of(session_id) {
            OwnershipScope::Owner => true,
            OwnershipScope::Device { device_id, .. } => {
                is_office_employee
                    || crate::devices::local_cli_control(&self.cfg.data_dir, &device_id)
                    || crate::devices::office_access(&self.cfg.data_dir, &device_id).can_manage()
            }
        };
        if is_trusted_scope && !is_confined_device_ws {
            let mut deny = vec![self.cfg.data_dir.clone()];
            if let Ok(canon) = self.cfg.data_dir.canonicalize()
                && canon != self.cfg.data_dir
            {
                deny.push(canon);
            }
            return deny;
        }
        // Only untrusted/guest paired devices deny ~/Documents, ~/Desktop, ~/Downloads.
        // Trusted personal mobile devices (`office_access == Manage` or `local_cli_control`)
        // and AI Office employee sessions can read ~/Downloads while still protecting `~/.pao`.
        let mut deny = if is_trusted_scope {
            Vec::new()
        } else {
            vec![PathBuf::from("~/Documents"), PathBuf::from("~/Desktop"), PathBuf::from("~/Downloads")]
        };
        for name in [
            "token",
            "events.db",
            "events.db-wal",
            "events.db-shm",
            "memory.db",
            "memory.db-wal",
            "memory.db-shm",
            "vault.enc",
            "accounts.json",
            "devices.json",
            "pairing.json",
            "skills.lock.json",
            "session_owners.json",
            "device_accounts.json",
            "mcp_integrations.json",
            "mcp_servers.json",
            "host_policy.json",
            PROVIDER_APPROVALS_FILE,
            ROUTING_PREFS_FILE,
        ] {
            deny.push(self.cfg.data_dir.join(name));
        }
        if let Ok(entries) = std::fs::read_dir(&self.cfg.data_dir) {
            for entry in entries.flatten() {
                if entry.file_name() != "device-workspaces" {
                    deny.push(entry.path());
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir(self.cfg.data_dir.join("device-workspaces")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.canonicalize().ok().as_deref() != Some(workspace) && path != workspace {
                    deny.push(path);
                }
            }
        }
        deny
    }

    pub(super) fn to_agent(&self, session_id: SessionId, ctrl: AgentControl) {
        if let Some(h) = self.sessions.get(&session_id).and_then(|s| s.agent_handle.as_ref()) {
            let _ = h.control.send(ctrl);
        }
    }

    /// The session's task, if it is still live.
    pub(super) fn live_task(&self, session_id: SessionId) -> Option<TaskId> {
        let t = self.sessions.get(&session_id)?.current_task?;
        (!self.tasks[&t].1.is_terminal()).then_some(t)
    }

    pub(super) fn agent_event(&mut self, session_id: SessionId, ev: AgentEvent) -> pao_store::Result<()> {
        let task = self.live_task(session_id);
        match ev {
            AgentEvent::Attached { resume_token } => {
                if resume_token.is_some() && resume_token != self.sessions[&session_id].resume_token {
                    self.emit(session_id, None, EventBody::AgentAttached { resume_token })?;
                }
            }
            AgentEvent::TextDelta(text) => {
                if let Some(task_id) = task {
                    let _ = self.live.send(HostMsg::Delta { session_id, task_id, text });
                }
            }
            AgentEvent::Message(text) => self.emit(session_id, task, EventBody::AgentMessage { text })?,
            AgentEvent::ToolStarted { call_id, name, input } => {
                self.emit(session_id, task, EventBody::ToolStarted { call_id, name, input })?;
            }
            AgentEvent::ToolFinished { call_id, ok, output } => {
                self.emit(session_id, task, EventBody::ToolFinished { call_id, ok, output })?
            }
            AgentEvent::ApprovalRequested { native_id, tool, input } => {
                self.on_approval_request(session_id, task, native_id, tool, input)?
            }
            AgentEvent::Usage { input_tokens, output_tokens, cost_usd } => {
                if let (Some(t), Some(c)) = (task, cost_usd) {
                    self.workflow_cost(t, c)?;
                    let spent = *self.task_cost.entry(t).and_modify(|x| *x += c).or_insert(c);
                    if let Some(budget) = self.cfg.task_budget_usd.filter(|b| spent > *b) {
                        if let Some(s) = self.sessions.get_mut(&session_id) {
                            s.agent_handle = None; // stop spending now; the session resumes on the next message
                        }
                        self.abandon_pending(t)?;
                        self.set_state(
                            t,
                            TaskState::Failed { reason: format!("비용 상한 ${budget} 초과 (${spent:.4})") },
                        )?;
                    }
                }
                self.emit(session_id, task, EventBody::Usage { input_tokens, output_tokens, cost_usd })?
            }
            AgentEvent::TurnEnded { ok, error } => {
                let (profile_id, model_id, is_auto, has_fallback_queue) = self
                    .sessions
                    .get_mut(&session_id)
                    .map(|s| {
                        s.skill_tools = None;
                        let is_auto = s.requested_model.as_deref().is_some_and(is_auto_model);
                        let has_queue = !s.active_fallback_queue.is_empty();
                        let active_model = s.active_route.as_ref().map(|r| r.model.clone()).or_else(|| s.model.clone());
                        (s.profile_id.clone(), active_model, is_auto, has_queue)
                    })
                    .unwrap_or_default();
                if profile_id != "mock"
                    && let Some(ref m) = model_id
                {
                    let outcome = if ok { Ok(()) } else { Err(error.clone().unwrap_or_default()) };
                    let _ = self.providers.record_model_turn_result(&profile_id, m, outcome);
                }
                if !ok
                    && is_auto
                    && error.as_deref().is_some_and(is_quota_exhausted_error)
                    && let Some(t) = task
                {
                    if has_fallback_queue && self.try_auto_fallback(session_id, t, &profile_id, model_id.as_deref())? {
                        return Ok(());
                    }
                    if let Some(s) = self.sessions.get_mut(&session_id) {
                        s.active_fallback_queue.clear();
                        s.active_prompt_text = None;
                        s.active_route = None;
                    }
                    self.abandon_pending(t)?;
                    let raw_err = error.unwrap_or_default();
                    let reason = if !self.routing_preferences.cross_platform_fallback {
                        format!(
                            "플랫폼 `{profile_id}`의 모든 모델 티어 쿼터가 소진되었습니다(타 플랫폼 자동 전환 꺼짐): {raw_err}"
                        )
                    } else {
                        format!("플랫폼 `{profile_id}` 및 허용된 대체 플랫폼의 쿼터가 모두 소진되었습니다: {raw_err}")
                    };
                    self.set_state(t, TaskState::Failed { reason })?;
                    return Ok(());
                }
                let pending_single_plan = if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.active_fallback_queue.clear();
                    s.active_prompt_text = None;
                    s.active_route = None;
                    if !ok {
                        if s.active_plan_id.is_none() {
                            s.clear_plan_state();
                        }
                        None
                    } else if s.in_plan_mode && s.active_plan_id.is_none() {
                        let title = s.plan_title.clone().unwrap_or_else(|| "실행 계획".into());
                        let exec_tier = s.plan_execution_tier.unwrap_or(ModelTier::Balanced);
                        let (role_id, role_label) =
                            s.plan_execution_role.clone().unwrap_or_else(|| ("general".into(), "일반 실행".into()));
                        let is_auto_session = s.requested_model.as_deref().is_some_and(is_auto_model);
                        Some((
                            title,
                            exec_tier,
                            role_id,
                            role_label,
                            s.profile_id.clone(),
                            s.agent,
                            s.model.clone(),
                            is_auto_session,
                        ))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((title, exec_tier, role_id, role_label, profile_id, agent, current_model, is_auto_session)) =
                    pending_single_plan
                    && let Some(t) = task
                {
                    let exec_model = if is_auto_session {
                        self.resolve_model_for_tier(&profile_id, agent, exec_tier)
                    } else {
                        current_model.unwrap_or_else(|| self.resolve_model_for_tier(&profile_id, agent, exec_tier))
                    };
                    let step = PlannedStepWire {
                        id: "parent-run".into(),
                        role_id: role_id.clone(),
                        role_label: role_label.clone(),
                        tier: if is_auto_session { exec_tier.as_str().to_string() } else { "manual".into() },
                        profile_id,
                        model: exec_model,
                        parallel_group: 0,
                        summary: "질문에 답하거나 계획을 조정한 뒤 [실행]을 누르거나 '진행해줘'라고 입력하면 현재 세션에서 바로 실행합니다.".into(),
                        depends_on: Vec::new(),
                    };
                    let plan_id = format!("plan-{}", Uuid::now_v7().simple());
                    self.emit(
                        session_id,
                        Some(t),
                        EventBody::WorkflowPlanProposed {
                            plan_id: plan_id.clone(),
                            title: title.clone(),
                            steps: vec![step.clone()],
                            requires_confirmation: true,
                            batch_approval_notice: None,
                            representative_skill: None,
                        },
                    )?;
                    self.insert_pending_workflow_plan(PendingWorkflowPlan {
                        session_id,
                        plan_id: plan_id.clone(),
                        title: title.clone(),
                        steps: vec![step],
                        execution: PendingPlanExecution::SingleSession {
                            title,
                            execution_tier: exec_tier,
                            role_id,
                            role_label,
                        },
                        created_at_ms: now_ms(),
                    });
                    if let Some(s) = self.sessions.get_mut(&session_id) {
                        s.active_plan_id = Some(plan_id);
                    }
                }
                if let Some(t) = task {
                    self.abandon_pending(t)?;
                    let state = if ok {
                        TaskState::Completed
                    } else {
                        TaskState::Failed { reason: error.clone().unwrap_or_default() }
                    };
                    self.set_state(t, state)?;
                    self.advance_employee_run_on_turn_ended(session_id, t, ok, error.as_deref())?;
                    if ok {
                        self.maybe_spawn_session_compaction(session_id);
                    }
                }
            }
            AgentEvent::Exited { code } => {
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.agent_handle = None;
                    s.skill_tools = None;
                    s.active_fallback_queue.clear();
                    s.active_prompt_text = None;
                    s.active_route = None;
                    if s.active_plan_id.is_none() {
                        s.clear_plan_state();
                    }
                }
                if let Some(t) = task {
                    self.abandon_pending(t)?;
                    self.set_state(t, TaskState::Interrupted)?;
                }
                let is_paused_employee =
                    self.employee_runs.get(&session_id).is_some_and(|run| run.awaiting_user_input);
                if !is_paused_employee {
                    let _ = self.cleanup_employee_run_on_session(session_id, "에이전트 프로세스가 종료되었습니다.");
                }
                self.emit(session_id, None, EventBody::AgentExited { code })?;
            }
        }
        Ok(())
    }

    fn evaluate_dev_and_self_repo_guard(
        &self,
        session_id: SessionId,
        tool: &str,
        input: &Value,
        host_policy: &pao_protocol::HostPolicy,
    ) -> Option<String> {
        // 1. Dev-team exclusive permissions (can be relaxed via HostPolicy in `AI 관리 → 기기`).
        if !host_policy.allow_non_dev_git_and_pkg
            && let Some(run) = self.employee_runs.get(&session_id)
        {
            let is_dev_room =
                run.active_room_id == "dev-room" || run.active_room_id.to_ascii_lowercase().contains("dev");
            if !is_dev_room && matches!(tool, "mcp__pao__git_run" | "mcp__pao__pkg_install") {
                return Some(
                    "개발팀 전용 권한: Git/GitHub 및 패키지 관리 도구는 개발팀 직원만 사용할 수 있습니다".into(),
                );
            }
        }

        // 2. Self-repo guard: `personal-agent-os` is read-only unless explicitly allowed in HostPolicy.
        if host_policy.allow_self_repo_write {
            return None;
        }
        let workspace = &self.sessions[&session_id].workspace;
        match tool {
            "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => {
                let raw_path = input
                    .get("file_path")
                    .or_else(|| input.get("notebook_path"))
                    .or_else(|| input.get("path"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let target = match raw_path {
                    Some(p) => {
                        let pb = PathBuf::from(p);
                        if pb.is_absolute() { pb } else { workspace.join(pb) }
                    }
                    None => workspace.clone(),
                };
                if pao_core::is_protected_self_repo_path(&target) {
                    return Some(
                        "본체 프로젝트(personal-agent-os)는 파일 생성·수정·삭제가 금지되어 있습니다 (읽기 전용)"
                            .into(),
                    );
                }
            }
            "mcp__pao__git_run" => {
                if pao_core::is_protected_self_repo_path(workspace) {
                    let action = input
                        .get("action")
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_ascii_lowercase())
                        .unwrap_or_default();
                    if !matches!(action.as_str(), "status" | "diff" | "log" | "branch") {
                        return Some(
                            "본체 프로젝트(personal-agent-os)에서는 읽기 전용 git 명령(status/diff/log/branch)만 허용됩니다"
                                .into(),
                        );
                    }
                }
            }
            "mcp__pao__pkg_install" => {
                if pao_core::is_protected_self_repo_path(workspace) {
                    return Some("본체 프로젝트(personal-agent-os)에서는 패키지 설치가 금지되어 있습니다".into());
                }
            }
            "Bash" | "command_execution" => {
                let cmd = input.get("command").and_then(Value::as_str).unwrap_or("");
                let cmd_lower = cmd.to_ascii_lowercase();
                if pao_core::is_protected_self_repo_path(workspace) || cmd_lower.contains("personal-agent-os") {
                    const MUTATING_PATTERNS: &[&str] = &[
                        "rm ",
                        "rm\t",
                        "mv ",
                        "cp ",
                        ">",
                        "tee ",
                        "sed -i",
                        "perl -i",
                        "chmod ",
                        "chown ",
                        "touch ",
                        "mkdir ",
                        "rmdir ",
                        "git add",
                        "git commit",
                        "git push",
                        "git pull",
                        "git checkout",
                        "git reset",
                        "git clean",
                        "git merge",
                        "git rebase",
                        "git apply",
                        "cargo fix",
                    ];
                    if MUTATING_PATTERNS.iter().any(|pat| cmd_lower.contains(pat)) {
                        return Some(
                            "본체 프로젝트(personal-agent-os)에서는 파일 변경·삭제 및 Git 변경 명령이 금지되어 있습니다 (읽기 전용)"
                                .into(),
                        );
                    }
                }
            }
            _ => {}
        }
        None
    }

    pub(super) fn on_approval_request(
        &mut self,
        session_id: SessionId,
        task: Option<TaskId>,
        native_id: String,
        tool: String,
        input: Value,
    ) -> pao_store::Result<()> {
        let deny = |reason: String| AgentControl::Respond {
            native_id: native_id.clone(),
            allow: false,
            input: input.clone(),
            reason,
        };
        let Some(task_id) = task else {
            self.to_agent(session_id, deny("No active task.".into()));
            return Ok(());
        };
        if tool == "mcp__pao__workflow_run"
            && let Err(e) = self.workflow_from_input(session_id, &input)
        {
            self.to_agent(session_id, deny(format!("Invalid workflow: {e}")));
            return self.emit(session_id, Some(task_id), EventBody::PolicyDecision { tool, allowed: false, reason: e });
        }
        let host_policy = crate::host_policy::load(&self.cfg.data_dir);
        let mut decision = {
            let s = &self.sessions[&session_id];
            let ctx = PolicyCtx {
                host_data_dir: &self.cfg.data_dir,
                workspace: &s.workspace,
                skill_tools: s.skill_tools.as_deref(),
            };
            match s.role_id.as_deref() {
                Some(id) => match self.resolve_runtime_profile(id) {
                    Some(profile) => pao_core::orchestration::evaluate_agent_action_with_policy(
                        profile,
                        &tool,
                        &input,
                        &ctx,
                        &host_policy,
                    ),
                    None => Decision::Deny(format!("role `{id}` is not an allowed Runtime agent profile")),
                },
                None => pao_core::evaluate_with_host_policy(&tool, &input, &ctx, &host_policy),
            }
        };
        // Dev-team exclusive permissions + self-repo guard (configurable via HostPolicy).
        if let Some(deny_reason) = self.evaluate_dev_and_self_repo_guard(session_id, &tool, &input, &host_policy) {
            decision = Decision::Deny(deny_reason);
        }
        // External HTTP MCP master switch + per-server write policy (`ADR-033`).
        if matches!(decision, Decision::Allow(_))
            && let Some((server_id, remote_tool)) = pao_core::parse_external_mcp_tool(&tool)
        {
            if !host_policy.allow_external_mcp {
                decision = Decision::Deny("기기 정책에서 외부 MCP 도구 호출이 비활성화되어 있습니다".into());
            } else if let Ok(integration) = pao_vault::McpRegistry::new(&self.cfg.data_dir).get(server_id)
                && !crate::mcp::external_mcp::is_external_tool_read_only(&integration, remote_tool)
            {
                match integration.write_policy {
                    McpWritePolicy::Allow => {}
                    McpWritePolicy::Ask => decision = Decision::Ask(Risk::High),
                    McpWritePolicy::ReadOnly => {
                        decision = Decision::Deny(format!(
                            "`{}` 연동은 읽기 전용으로 설정되어 있어 `{remote_tool}` 실행이 차단되었습니다",
                            integration.display_name
                        ));
                    }
                }
            }
        }
        let security_warning = pao_core::security_core_file_warning(&tool, &input);
        let is_owner = matches!(self.owner_of(session_id), OwnershipScope::Owner);
        if matches!(decision, Decision::Allow(_)) && security_warning.is_some() && !is_owner {
            decision = Decision::Ask(Risk::High);
        }
        let (allowed, reason) = match decision {
            Decision::Allow(r) => (true, security_warning.map(|w| format!("{r} · {w}")).unwrap_or(r)),
            Decision::Deny(r) => (false, r),
            Decision::Ask(risk) => {
                let warning = pao_core::high_risk_one_time_reason_with_policy(&tool, &input, &host_policy)
                    .or(security_warning)
                    .map(String::from);
                return self.enqueue_approval(
                    session_id,
                    task_id,
                    native_id,
                    tool,
                    input.clone(),
                    input,
                    risk,
                    warning,
                );
            }
        };
        // An auto-allowed workflow proposal runs on the host, same as an approved one in `resolve`.
        let workflow = (allowed && tool == "mcp__pao__workflow_run")
            .then(|| self.workflow_from_input(session_id, &input).ok())
            .flatten();
        let skill = (allowed && tool == "mcp__pao__skill_load")
            .then(|| input["id"].as_str().map(str::to_string))
            .flatten()
            .and_then(|id| {
                let version = self.skills.skills.get(&id)?.manifest.version.clone();
                Some((id.clone(), version, self.skills.allowed_tools(&id).ok()?))
            });
        self.to_agent(
            session_id,
            AgentControl::Respond {
                native_id,
                allow: allowed,
                input,
                reason: format!("Blocked by host policy: {reason}"),
            },
        );
        self.emit(session_id, Some(task_id), EventBody::PolicyDecision { tool, allowed, reason })?;
        if let Some(spec) = workflow
            && let Err(e) = self.start_workflow_for(spec, self.owner_of(session_id))
        {
            tracing::warn!("auto-allowed workflow did not start: {e:?}");
        }
        if let Some((skill_id, version, allowed_tools)) = skill {
            let effective_tools = if let Some(s) = self.sessions.get_mut(&session_id) {
                let is_companion_load = !s.loaded_skills.is_empty()
                    && s.loaded_skills.iter().all(|prev| self.skills.are_companion_skills(prev, &skill_id));
                let mut narrowed = match s.skill_tools.as_deref() {
                    Some(existing) if is_companion_load => {
                        let mut merged = existing.to_vec();
                        for pat in allowed_tools {
                            if !merged.iter().any(|e| e == &pat) {
                                merged.push(pat);
                            }
                        }
                        merged
                    }
                    Some(existing) => pao_core::intersect_tool_patterns(existing, &allowed_tools),
                    None => allowed_tools,
                };
                if let Some(role_id) = s.role_id.as_deref() {
                    let profile = self
                        .agent_registry
                        .get(role_id)
                        .filter(|p| p.plane == pao_core::orchestration::AgentPlane::Runtime)
                        .or_else(|| {
                            self.agent_registry
                                .find_by_skill(role_id)
                                .into_iter()
                                .find(|p| p.plane == pao_core::orchestration::AgentPlane::Runtime)
                        });
                    if let Some(profile) = profile {
                        narrowed = filter_tools_against_profile(&narrowed, profile);
                    } else {
                        narrowed.clear();
                    }
                }
                s.skill_tools = Some(narrowed.clone());
                if !s.loaded_skills.iter().any(|id| id == &skill_id) {
                    s.loaded_skills.push(skill_id.clone());
                }
                narrowed
            } else {
                allowed_tools
            };
            self.emit(
                session_id,
                Some(task_id),
                EventBody::SkillActivated { skill_id, version, allowed_tools: effective_tools },
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn enqueue_approval(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        native_id: String,
        tool: String,
        display_input: Value,
        original_input: Value,
        risk: Risk,
        warning: Option<String>,
    ) -> pao_store::Result<()> {
        let approval_id = Uuid::now_v7();
        let req = ApprovalRequest {
            approval_id,
            task_id,
            action_hash: pao_core::action_hash(approval_id, task_id, &tool, &display_input),
            tool,
            input: display_input,
            risk,
            expires_at: now_ms() + self.cfg.approval_ttl_ms,
            warning,
        };
        self.pending.insert(approval_id, Pending { req: req.clone(), original_input, session_id, native_id });
        self.emit(session_id, Some(task_id), EventBody::ApprovalRequested(req.clone()))?;
        if self.tasks[&task_id].1 == TaskState::Running {
            self.set_state(task_id, TaskState::WaitingForApproval { approval_id })?;
        }
        self.notify_employee_approval_requested(session_id, task_id, &req.tool)?;
        Ok(())
    }

    /// Collects structured compacted state (if any) + recent user/assistant turns from `events.db` (`ADR-028`).
    pub(super) fn build_handoff_messages(&self, session_id: SessionId) -> Vec<ChatMessage> {
        const MAX_MESSAGES: usize = 16;
        const MAX_CHARS: usize = 12_000;
        let (compacted_summary, after_seq) = self
            .sessions
            .get(&session_id)
            .map(|s| (s.compacted_summary.clone(), s.compacted_through_seq))
            .unwrap_or((None, 0));
        let Ok(events) = self.store.session_events_after(session_id, after_seq) else {
            return Vec::new();
        };
        let mut raw = Vec::new();
        for ev in events {
            match ev.body {
                EventBody::TaskCreated { text } => raw.push(ChatMessage { role: "user".into(), content: text }),
                EventBody::AgentMessage { text } => raw.push(ChatMessage { role: "assistant".into(), content: text }),
                _ => {}
            }
        }
        let mut recent = Vec::new();
        let mut total_chars = compacted_summary.as_deref().map(|s| s.chars().count()).unwrap_or(0);
        for msg in raw.into_iter().rev().take(MAX_MESSAGES) {
            let len = msg.content.chars().count();
            if total_chars + len > MAX_CHARS && !recent.is_empty() {
                break;
            }
            total_chars += len;
            recent.push(msg);
        }
        recent.reverse();
        let mut out = Vec::with_capacity(recent.len() + usize::from(compacted_summary.is_some()));
        if let Some(summary) = compacted_summary.filter(|s| !s.trim().is_empty()) {
            out.push(ChatMessage {
                role: "assistant".into(),
                content: format!("[압축된 핵심 상태 — 중간 대화 포함]\n{summary}"),
            });
        }
        out.extend(recent);
        out
    }

    pub(super) fn resolve_direct_api_config(&self, profile_id: &str) -> Option<DirectApiConfig> {
        let profile = self.providers.get(profile_id)?;
        if !profile.runtime.is_api() {
            return None;
        }
        let endpoint = profile.binary_or_endpoint.clone()?;
        let api_key = profile
            .credential_ref
            .as_deref()
            .and_then(|cred_ref| {
                let account = cred_ref.strip_prefix("keychain:").unwrap_or(cred_ref);
                pao_vault::get_secret(&self.cfg.data_dir, account).ok().filter(|v| !v.trim().is_empty())
            })
            .or_else(|| {
                let env_key = if profile.id == "raon-direct" {
                    "RAON_API_KEY"
                } else {
                    match profile.provider {
                        ProviderKind::Anthropic => "ANTHROPIC_API_KEY",
                        ProviderKind::OpenAI => "OPENAI_API_KEY",
                        ProviderKind::Google => "GOOGLE_API_KEY",
                        ProviderKind::Local => return None,
                    }
                };
                std::env::var(env_key).ok().filter(|v| !v.trim().is_empty())
            });
        Some(DirectApiConfig { provider: profile.provider, endpoint, api_key })
    }
}

pub(super) fn default_profile_for_agent(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude-cli",
        AgentKind::Agy => "agy-cli",
        AgentKind::Codex => "codex-cli",
        AgentKind::Mock => "mock",
    }
}

pub(super) fn agent_kind_for_profile(runtime: RuntimeKind, provider: ProviderKind) -> AgentKind {
    match runtime {
        RuntimeKind::ClaudeCli => AgentKind::Claude,
        RuntimeKind::AgyCli | RuntimeKind::GeminiCli => AgentKind::Agy,
        RuntimeKind::CodexCli | RuntimeKind::OpenCodeCli => AgentKind::Codex,
        RuntimeKind::DirectApi | RuntimeKind::LocalApi => match provider {
            ProviderKind::Anthropic => AgentKind::Claude,
            ProviderKind::Google => AgentKind::Agy,
            ProviderKind::OpenAI | ProviderKind::Local => AgentKind::Codex,
        },
    }
}

pub(super) fn format_handoff_prompt(messages: &[ChatMessage]) -> String {
    let mut buf = String::from("[Context Handoff — prior turns in this session]\n");
    for m in messages {
        let speaker = if m.role == "assistant" { "Assistant" } else { "User" };
        buf.push_str(&format!("{speaker}: {}\n", m.content));
    }
    buf
}

pub const PROVIDER_APPROVALS_FILE: &str = "provider_approvals.json";
pub const ROUTING_PREFS_FILE: &str = "routing_preferences.json";

/// Builds the system prompt appended to an agent session (`D-030`, `D-034`, `ADR-030`).
pub fn build_agent_system_prompt(
    has_inline_mcp: bool,
    lacks_mcp_capability: bool,
    skill_index: &str,
    handoff_prompt: Option<&str>,
) -> String {
    let mut system_parts = Vec::new();
    system_parts.push(
        "[PAO Rule Hierarchy]\n\
         When instructions come from multiple layers, resolve conflicts strictly in this order:\n\
         1. Layer 1 — Host Security & Runtime Invariants (code-enforced permissions, approvals, and this block)\n\
         2. Layer 2 — Team Guideline (`[Layer 2 · 팀 공통 지침]`: domain style, editor, and workflow rules)\n\
         3. Layer 3 — Employee Manual & Step Task (`[Layer 3 · 직원 업무]`: goal and steps for this run)"
            .to_string(),
    );
    if has_inline_mcp {
        system_parts.push(
            "Host MCP routing: use `mcp__pao__git_run` for Git commands and `mcp__pao__pkg_install` for package installs. \
             For browser inspection, use DOM snapshots (`mcp__pao__browser_snapshot`) first and reserve `mcp__pao__browser_screenshot` for visual layout or canvas checks."
                .to_string(),
        );
        if !skill_index.trim().is_empty() {
            system_parts.push(format!(
                "The host provides optional skills below. When a task matches one, call mcp__pao__skill_load with its id \
                 and follow it; while a skill is active the host only permits its allowed tools. \
                 If no listed skill matches, proceed directly with your available tools.\n{skill_index}"
            ));
        } else {
            system_parts.push(
                "No host skills are currently installed. Do not require or wait for skill_load; \
                 proceed directly using your available browser and workspace tools (such as browser_goto, browser_snapshot, mcp__pao__browser_*)."
                    .to_string(),
            );
        }
    } else if lacks_mcp_capability {
        system_parts.push(
            "Note: This runtime does not have inline mcp__pao__* browser/skill tools attached. \
             Do not pretend to execute unavailable host MCP tools; report clearly if a request requires them."
                .to_string(),
        );
    }
    system_parts.push(RUNTIME_NO_SILENT_ABANDON_INVARIANT.to_string());
    system_parts.push(
        "[응답 스타일] 사용자에게 보고할 때는 간결한 한국어 요약 위주로 답하고, 사용자가 명시적으로 요청하지 않은 코드 블록·원본 명령어·내부 도구명(mcp__pao__*)은 출력하지 마세요."
            .to_string(),
    );
    if let Some(handoff) = handoff_prompt.filter(|h| !h.trim().is_empty()) {
        system_parts.push(handoff.to_string());
    }
    system_parts.join("\n\n")
}

/// Layer 3 runtime invariant injected into every agent's system prompt (`D-030`, `D-034`, `ADR-030`).
pub const RUNTIME_NO_SILENT_ABANDON_INVARIANT: &str = "\
[PAO Runtime Invariant — No Silent Abandonment]\n\
- Having no installed skills (empty skill list) is normal and NOT an error; proceed directly with your available tools.\n\
- When an actual tool call fails or a primary structural method (HTML/DOM snapshot, etc.) is blocked, \
DO NOT silently abandon or claim success without verification. Report the concrete error, methods already attempted, \
and untried alternatives, and ask the owner whether to retry, try an alternative, or stop.\n\
- If the owner explicitly asks you to proceed, retry, or work around an issue (e.g. \"우회해서\", \"진행해줘\"), \
execute immediately using your available tools instead of repeating the same question.\n\
- External public publishing (`mcp__pao__blog_publish` or clicking a final publish button) still requires owner confirmation.";

/// Maximum number of high-cost visual tool calls (screenshots / image reads) allowed per turn before
/// the Layer 1-B circuit breaker pauses or interrupts execution (`ORCH-11`, `ADR-030`).
pub const HIGH_COST_REPEAT_LIMIT: u32 = 5;

/// Detects whether `prompt` requires a registered skill (`ORCH-11`, `ADR-030`).
pub fn detect_required_skill_for_prompt(prompt: &str, skills: &pao_skills::Registry) -> Option<String> {
    let lower = prompt.to_lowercase();
    for id in skills.skills.keys() {
        let id_lower = id.to_ascii_lowercase();
        if contains_skill_id_token(&lower, &id_lower) {
            return Some(id.clone());
        }
    }
    if skills.skills.contains_key("naver-blog")
        && [
            "네이버 블로그",
            "스마트에디터",
            "블로그 발행",
            "블로그 글",
            "블로그 봇",
            "블로그봇",
            "블로그 써",
            "블로그 작성",
            "블로그 후기",
            "맛집 후기",
            "naver blog",
        ]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        return Some("naver-blog".to_string());
    }
    if skills.skills.contains_key("tistory-blog") && ["티스토리", "tistory"].iter().any(|kw| lower.contains(kw)) {
        return Some("tistory-blog".to_string());
    }
    None
}

pub(super) fn filter_tools_against_profile(
    patterns: &[String],
    profile: &pao_core::orchestration::AgentProfile,
) -> Vec<String> {
    let intersected = pao_core::intersect_tool_patterns(patterns, &profile.capabilities.allowed_tools);
    intersected
        .into_iter()
        .filter(|pat| match pat.strip_suffix('*') {
            Some(prefix) => !pao_core::tool_matches(&profile.capabilities.denied_tools, prefix),
            None => profile.capabilities.permits_tool(pat).is_ok(),
        })
        .collect()
}

pub(super) fn truncate_artifact_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() <= MAX_ARTIFACT_ID_BYTES {
        return trimmed.to_string();
    }
    let mut end = 0usize;
    for (idx, ch) in trimmed.char_indices() {
        let next = idx + ch.len_utf8();
        if next > MAX_ARTIFACT_ID_BYTES {
            break;
        }
        end = next;
    }
    trimmed[..end].to_string()
}

pub(super) fn extract_artifact_from_tool_input(tool: &str, input: &Value) -> Option<String> {
    match tool {
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => ["file_path", "path", "notebook_path"]
            .iter()
            .find_map(|k| input.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        "mcp__pao__blog_draft_save" => input
            .get("id")
            .or_else(|| input.get("draft_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|id| format!("draft:{id}")),
        _ => None,
    }
}

pub(super) fn extract_artifact_from_tool_output(tool: &str, output: &str) -> Option<String> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return None;
    }
    match tool {
        "mcp__pao__blog_draft_save" => serde_json::from_str::<Value>(trimmed)
            .ok()
            .and_then(|v| v.get("draft_id").and_then(Value::as_str).map(|id| format!("draft:{id}"))),
        "mcp__pao__browser_screenshot" => trimmed
            .lines()
            .map(str::trim)
            .find(|l| l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".webp"))
            .map(str::to_string),
        _ => None,
    }
}

/// Returns `true` when the owner explicitly authorized bypassing skill loading via a leading marker.
/// Prefix-only matching prevents untrusted pasted content or workflow outputs from injecting a bypass.
pub fn prompt_explicitly_allows_skill_bypass(prompt: &str) -> bool {
    let lower = prompt.trim_start().to_lowercase();
    ["[우회 승인]", "스킬 없이 우회", "스킬 검증 없이 우회", "우회 진행", "우회해서", "[bypass-skill]"]
        .iter()
        .any(|m| lower.starts_with(m))
}

pub(super) fn supports_permission_hook(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Claude | AgentKind::Mock)
}

/// Returns `true` for high-cost visual tools subject to the per-turn circuit breaker (`HIGH_COST_REPEAT_LIMIT`).
pub fn is_high_cost_visual_tool(tool: &str, input: &Value) -> bool {
    let tool_lower = tool.to_ascii_lowercase();
    if tool == "mcp__pao__browser_screenshot"
        || tool_lower.contains("screenshot")
        || tool_lower.contains("screencapture")
    {
        return true;
    }
    if tool == "Read" {
        let reads_image = ["file_path", "path"].iter().filter_map(|k| input.get(*k).and_then(Value::as_str)).any(|p| {
            let lower = p.trim().to_ascii_lowercase();
            [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".tif", ".tiff", ".heic"]
                .iter()
                .any(|ext| lower.ends_with(ext))
        });
        if reads_image {
            return true;
        }
    }
    matches!(tool, "Bash" | "command_execution")
        && input.get("command").and_then(Value::as_str).is_some_and(|cmd| {
            let cmd_lower = cmd.to_ascii_lowercase();
            cmd_lower.contains("screenshot") || cmd_lower.contains("screencapture")
        })
}

pub(super) fn contains_skill_id_token(haystack_lower: &str, id_lower: &str) -> bool {
    if id_lower.is_empty() {
        return false;
    }
    let bytes = haystack_lower.as_bytes();
    let mut offset = 0;
    while let Some(pos) = haystack_lower[offset..].find(id_lower) {
        let start = offset + pos;
        let end = start + id_lower.len();
        let before_ok = start == 0 || !is_slug_boundary_byte(bytes[start - 1]);
        let after_ok = end == bytes.len() || !is_slug_boundary_byte(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        let step = haystack_lower[start..].chars().next().map_or(1, char::len_utf8);
        offset = start + step;
    }
    false
}

pub(super) fn is_slug_boundary_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}
