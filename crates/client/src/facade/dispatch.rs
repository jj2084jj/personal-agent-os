use std::path::PathBuf;

use super::models::contains_secret_pattern;
use super::*;

impl<T: CommandTransport> AppFacade<T> {
    /// Creates a new session pre-tagged with the desired `SessionMode`.
    pub fn create_session_with_mode(
        &mut self,
        agent: AgentKind,
        model: Option<String>,
        workspace: PathBuf,
        mode: SessionMode,
    ) -> Result<DispatchAck, FacadeError> {
        self.create_session_with_profile(agent, None, model, workspace, mode)
    }

    /// Creates a new session pre-tagged with `SessionMode` and switches to `profile_id` once created.
    pub fn create_session_with_profile(
        &mut self,
        agent: AgentKind,
        profile_id: Option<String>,
        model: Option<String>,
        workspace: PathBuf,
        mode: SessionMode,
    ) -> Result<DispatchAck, FacadeError> {
        self.pending_create_mode = Some(mode);
        let res = self.dispatch(AppIntent::CreateSession { agent, model: model.clone(), workspace });
        if res.is_ok() {
            self.pending_create_profile = profile_id
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .map(|p| (agent, p, model));
        } else {
            self.pending_create_mode = None;
            self.pending_create_profile = None;
        }
        res
    }

    /// Single explicit command/query entry point for all UI actions.
    pub fn dispatch(&mut self, intent: AppIntent) -> Result<DispatchAck, FacadeError> {
        match intent {
            AppIntent::SelectSection(section) => {
                let was_watching = self.section == AppSection::BrowserView;
                self.section = section;
                if was_watching != (section == AppSection::BrowserView) {
                    self.watch_browser(!was_watching);
                }
                if section == AppSection::Office && self.state.connected && self.transport.is_some() {
                    if !self.can_read_office() {
                        return Ok(DispatchAck::NoOp);
                    }
                    if self.state.admin.skills.is_none() {
                        let _ = self.send_query(Query::Skills);
                    }
                    let qid = self.send_query(Query::OfficeState)?;
                    return Ok(DispatchAck::QuerySent(qid));
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SelectSession(id) => {
                if self.state.session(id).is_none() {
                    return Err(FacadeError::NoActiveSession);
                }
                self.pending_select_session = None;
                self.selected_session = Some(id);
                if matches!(self.session_notifications.get(&id), Some(SessionNotificationBadge::CompletedUnread)) {
                    self.session_notifications.remove(&id);
                }
                self.alert_banners.retain(|a| {
                    !(a.session_id == id && matches!(a.kind, SessionAlertKind::Completed | SessionAlertKind::Failed))
                });
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::CreateSession { agent, model, workspace } => {
                let id = self.send_cmd(Command::CreateSession { agent, model, workspace })?;
                self.pending_create = Some(id);
                self.pending_create_profile = None;
                self.pending_create_send = None;
                if self.pending_create_mode.is_none() {
                    self.pending_create_mode = Some(self.user_preferences.default_session_mode);
                }
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CreateSessionAndSend { agent, profile_id, model, workspace, mode, text } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err(FacadeError::EmptyMessage);
                }
                if self.pending_create.is_some() {
                    return Err(FacadeError::SessionCreationPending);
                }
                let id = self.send_cmd(Command::CreateSession { agent, model: model.clone(), workspace })?;
                self.pending_create = Some(id);
                self.pending_create_mode = Some(mode);
                self.pending_create_profile = None;
                self.pending_create_send = Some(PendingCreateSend {
                    agent,
                    profile_id: profile_id.filter(|p| !p.trim().is_empty()),
                    model,
                    text: trimmed.to_string(),
                });
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CloseSession(session_id) => {
                let id = self.send_cmd(Command::CloseSession { session_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::SendMessage { text } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err(FacadeError::EmptyMessage);
                }
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let finished_wfs: Vec<WorkflowId> = self
                    .state
                    .workflows
                    .iter()
                    .filter(|wf| wf.parent_session_id == Some(session_id) && wf.finished.is_some())
                    .map(|wf| wf.id)
                    .collect();
                for wf_id in finished_wfs {
                    self.resolve_workflow_review_for(wf_id);
                }
                let id = self.send_cmd(Command::SendMessage { session_id, text: trimmed.to_string() })?;
                self.pending_send_sessions.insert(session_id, (id, false));
                if matches!(self.session_notifications.get(&session_id), Some(SessionNotificationBadge::NeedsInput)) {
                    self.session_notifications.remove(&session_id);
                }
                self.alert_banners.retain(|a| {
                    !(a.session_id == session_id
                        && matches!(a.kind, SessionAlertKind::NeedsInput | SessionAlertKind::NeedsApproval))
                });
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::SetModel { model } => {
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let id = self.send_cmd(Command::SetModel { session_id, model })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::SwitchProvider { profile_id, model } => {
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let id = self.send_cmd(Command::SwitchProvider { session_id, profile_id, model })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RespondApproval { approval_id, action_hash, response } => {
                if !self.state.connected {
                    return Err(FacadeError::OfflineApprovalForbidden);
                }
                let id = self.send_cmd(Command::RespondApproval { approval_id, action_hash, response })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CancelActiveTask => {
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                if let Some(task_id) = self
                    .state
                    .session(session_id)
                    .filter(|s| s.busy())
                    .and_then(|s| s.task.as_ref().map(|(tid, _)| *tid))
                {
                    self.pending_send_sessions.remove(&session_id);
                    let id = self.send_cmd(Command::Cancel { task_id })?;
                    Ok(DispatchAck::CommandSent(id))
                } else if let Some((_, pending_cancel)) = self.pending_send_sessions.get_mut(&session_id) {
                    *pending_cancel = true;
                    Ok(DispatchAck::LocalStateChanged)
                } else {
                    Err(FacadeError::NoRunningTask)
                }
            }
            AppIntent::EmergencyStop => {
                let id = self.send_cmd(Command::EmergencyStop)?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RunWorkflow(workflow) => {
                let id = self.send_cmd(Command::RunWorkflow { workflow })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CancelWorkflow(workflow_id) => {
                let id = self.send_cmd(Command::CancelWorkflow { workflow_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RefreshAdmin(resource) => {
                let q = match resource {
                    AdminResource::Devices => Query::Devices,
                    AdminResource::Skills => Query::Skills,
                    AdminResource::Accounts => Query::Accounts,
                    AdminResource::McpIntegrations => Query::McpIntegrations,
                    AdminResource::HostPolicy => Query::HostPolicy,
                    AdminResource::Stats => Query::Stats,
                    AdminResource::PromptFavorites => Query::PromptFavorites,
                    AdminResource::Providers => Query::Providers,
                    AdminResource::RoutingPreferences => Query::RoutingPreferences,
                    AdminResource::UncertainPublishes => Query::UncertainPublishes,
                };
                let qid = self.send_query(q)?;
                if resource == AdminResource::Providers {
                    self.state.providers_loading = true;
                }
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::RefreshProviderQuotas => {
                let qid = self.send_query(Query::RefreshProviderQuotas)?;
                self.state.providers_loading = true;
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::RespondWorkflowPlan { plan_id, approve } => {
                if !self.state.connected {
                    return Err(FacadeError::OfflineApprovalForbidden);
                }
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let id = self.send_cmd(Command::RespondWorkflowPlan { session_id, plan_id, approve })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::UpdateRoutingPreferences { preferences } => {
                self.user_preferences.apply_routing_preferences(&preferences);
                self.state.routing_preferences = preferences.clone();
                if self.transport.is_some() {
                    let id = self.send_cmd(Command::UpdateRoutingPreferences { preferences })?;
                    return Ok(DispatchAck::CommandSent(id));
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::ReadArtifact { session_id, path } => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::ReadArtifact { session_id, path })?))
            }
            AppIntent::DeleteArtifact { session_id, path } => {
                Ok(DispatchAck::CommandSent(self.send_cmd(Command::DeleteArtifact { session_id, path })?))
            }
            AppIntent::CreateInvite => Ok(DispatchAck::QuerySent(self.send_query(Query::CreateInvite)?)),
            AppIntent::RevokeDevice(id) => Ok(DispatchAck::QuerySent(self.send_query(Query::RevokeDevice { id })?)),
            AppIntent::SetDeviceOfficeAccess { id, access } => {
                self.require_owner()?;
                let id = id.trim();
                if id.is_empty() {
                    return Err(FacadeError::InvalidInput("device id cannot be empty".into()));
                }
                Ok(DispatchAck::QuerySent(
                    self.send_query(Query::SetDeviceOfficeAccess { id: id.to_string(), access })?,
                ))
            }
            AppIntent::SetDeviceLocalCliControl { id, enabled } => {
                self.require_owner()?;
                let id = id.trim();
                if id.is_empty() {
                    return Err(FacadeError::InvalidInput("device id cannot be empty".into()));
                }
                Ok(DispatchAck::QuerySent(
                    self.send_query(Query::SetDeviceLocalCliControl { id: id.to_string(), enabled })?,
                ))
            }
            AppIntent::SetDeviceAccountAccess { id, enabled } => {
                self.require_owner()?;
                let id = id.trim();
                if id.is_empty() {
                    return Err(FacadeError::InvalidInput("device id cannot be empty".into()));
                }
                Ok(DispatchAck::QuerySent(
                    self.send_query(Query::SetDeviceAccountAccess { id: id.to_string(), enabled })?,
                ))
            }
            AppIntent::LoadLocalWorkspaces => {
                if !(self.state.is_owner || self.state.local_cli_control) {
                    return Ok(DispatchAck::NoOp);
                }
                Ok(DispatchAck::QuerySent(self.send_query(Query::ListLocalWorkspaces)?))
            }
            AppIntent::SaveAccount { account, username, password } => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::SaveAccount { account, username, password })?))
            }
            AppIntent::DeleteAccount(id) => Ok(DispatchAck::QuerySent(self.send_query(Query::DeleteAccount { id })?)),
            AppIntent::SaveMcpIntegration { integration, secret } => {
                let qid = self.send_query(Query::SaveMcpIntegration { integration, secret })?;
                let _ = self.send_query(Query::McpIntegrations);
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::DeleteMcpIntegration(id) => {
                let qid = self.send_query(Query::DeleteMcpIntegration { id })?;
                let _ = self.send_query(Query::McpIntegrations);
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::TestMcpIntegration(id) => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::TestMcpIntegration { id })?))
            }
            AppIntent::SaveHostPolicy(policy) => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::SaveHostPolicy { policy })?))
            }
            AppIntent::SaveProviderApiKey { profile_id, api_key } => {
                let qid = self.send_query(Query::SaveProviderApiKey { profile_id, api_key })?;
                let _ = self.send_query(Query::Providers);
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::InstallSkill(path) => Ok(DispatchAck::QuerySent(self.send_query(Query::InstallSkill { path })?)),
            AppIntent::SetSkillEnabled { id, enabled } => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::SetSkillEnabled { id, enabled })?))
            }
            AppIntent::UpdateUserPreferences(prefs) => {
                let prev_routing = self.user_preferences.routing_preferences();
                let next_routing = prefs.routing_preferences();
                let routing_changed = prev_routing != next_routing;
                self.user_preferences = prefs;
                if routing_changed {
                    self.state.routing_preferences = next_routing.clone();
                    if self.transport.is_some() {
                        let id = self.send_cmd(Command::UpdateRoutingPreferences { preferences: next_routing })?;
                        return Ok(DispatchAck::CommandSent(id));
                    }
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SetAppearance(appearance) => {
                self.user_preferences.appearance = appearance;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SetSessionMode { session_id, mode } => {
                if self.state.session(session_id).is_none() {
                    return Err(FacadeError::NoActiveSession);
                }
                self.session_modes.insert(session_id, mode);
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::RenameSession { session_id, title } => {
                if self.state.session(session_id).is_none() {
                    return Err(FacadeError::NoActiveSession);
                }
                match title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    Some(clean) => {
                        self.session_titles.insert(session_id, clean.to_string());
                    }
                    None => {
                        self.session_titles.remove(&session_id);
                    }
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SetSessionFilter { query, mode_filter, busy_only } => {
                self.session_query = query;
                self.session_mode_filter = mode_filter;
                self.session_busy_only = busy_only;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SavePromptFavorite { id, label, body, mode, pinned } => {
                let body_trimmed = body.trim();
                if body_trimmed.is_empty() {
                    return Err(FacadeError::EmptyMessage);
                }
                if contains_secret_pattern(&label) || contains_secret_pattern(&body) {
                    return Err(FacadeError::SecretInFavoriteForbidden);
                }
                let clean_label = {
                    let trimmed = label.trim();
                    if trimmed.is_empty() {
                        let first_line = body_trimmed.lines().next().unwrap_or(body_trimmed).trim();
                        let mut short: String = first_line.chars().take(18).collect();
                        if first_line.chars().count() > 18 {
                            short.push('…');
                        }
                        short
                    } else {
                        trimmed.to_string()
                    }
                };
                let preserved_body = if body_trimmed.starts_with('/') && body.ends_with(' ') {
                    format!("{body_trimmed} ")
                } else {
                    body_trimmed.to_string()
                };
                let fav_id = if let Some(existing_id) = id.as_deref()
                    && let Some(slot) = self.prompt_favorites.iter_mut().find(|f| f.id == existing_id)
                {
                    slot.label = clean_label.clone();
                    slot.body = preserved_body.clone();
                    slot.mode = mode;
                    slot.pinned = pinned;
                    existing_id.to_string()
                } else {
                    let fav_id = id.unwrap_or_else(|| format!("fav-{}", Uuid::now_v7()));
                    self.prompt_favorites.push(PromptFavoriteVm {
                        id: fav_id.clone(),
                        label: clean_label.clone(),
                        body: preserved_body.clone(),
                        mode,
                        pinned,
                    });
                    fav_id
                };
                if self.state.connected && self.transport.is_some() {
                    let qid = self.send_query(Query::SavePromptFavorite {
                        id: fav_id,
                        label: clean_label,
                        body: preserved_body,
                        mode: mode.as_wire_str().to_string(),
                        pinned,
                    })?;
                    return Ok(DispatchAck::QuerySent(qid));
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::TogglePromptFavoritePin { id } => {
                let slot =
                    self.prompt_favorites.iter_mut().find(|f| f.id == id).ok_or(FacadeError::FavoriteNotFound)?;
                slot.pinned = !slot.pinned;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::DeletePromptFavorite { id } => {
                let before = self.prompt_favorites.len();
                self.prompt_favorites.retain(|f| f.id != id);
                if self.prompt_favorites.len() == before {
                    return Err(FacadeError::FavoriteNotFound);
                }
                if self.state.connected && self.transport.is_some() {
                    let qid = self.send_query(Query::DeletePromptFavorite { id })?;
                    return Ok(DispatchAck::QuerySent(qid));
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::LoadOlderMessages { session_id, step } => {
                let total = self.state.session(session_id).ok_or(FacadeError::NoActiveSession)?.items.len();
                let current = self.visible_item_limits.get(&session_id).copied().unwrap_or(DEFAULT_CHAT_PAGE_SIZE);
                let increment = if step == 0 { DEFAULT_CHAT_PAGE_SIZE } else { step };
                let next = current.saturating_add(increment).min(total);
                self.visible_item_limits.insert(session_id, next);
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::RefreshOffice => {
                if !self.can_read_office() {
                    return Ok(DispatchAck::NoOp);
                }
                Ok(DispatchAck::QuerySent(self.send_query(Query::OfficeState)?))
            }
            AppIntent::SelectOfficeTab(tab) => {
                self.office_tab = tab;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SelectOfficeRoom(room_id) => {
                self.selected_office_room_id = room_id.filter(|id| !id.trim().is_empty());
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SetOfficeTaskFilter(filter) => {
                self.office_task_filter = filter;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::ToggleWorkflowCardCollapsed(workflow_id) => {
                if !self.collapsed_workflow_cards.remove(&workflow_id) {
                    self.collapsed_workflow_cards.insert(workflow_id);
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::ResolveWorkflowReview { workflow_id } => {
                if let Some(cmd_id) = self.resolve_workflow_review_for(workflow_id) {
                    Ok(DispatchAck::CommandSent(cmd_id))
                } else {
                    Ok(DispatchAck::LocalStateChanged)
                }
            }
            AppIntent::SaveOfficeRoom { room_id, name, description, avatar_key, skill_ids } => {
                self.require_office_manage()?;
                let id =
                    self.send_cmd(Command::SaveOfficeRoom { room_id, name, description, avatar_key, skill_ids })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::DeleteOfficeRoom { room_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::DeleteOfficeRoom { room_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CreateOfficeTask { room_id, title, summary } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::CreateOfficeTask { room_id, title, summary })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::UpdateOfficeTaskStatus { task_id, status } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::UpdateOfficeTaskStatus { task_id, status })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::AddOfficeSubtask { task_id, title, assignee } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::AddOfficeSubtask { task_id, title, assignee })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::ToggleOfficeSubtask { task_id, subtask_id, done } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::ToggleOfficeSubtask { task_id, subtask_id, done })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::DeleteOfficeSubtask { task_id, subtask_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::DeleteOfficeSubtask { task_id, subtask_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::SaveOfficeSchedule {
                schedule_id,
                room_id,
                name,
                prompt,
                representative_skill,
                cron_expr,
                enabled,
                avatar_key,
                subtasks,
                favorite,
            } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::SaveOfficeSchedule {
                    schedule_id,
                    room_id,
                    name,
                    prompt,
                    representative_skill,
                    cron_expr,
                    enabled,
                    avatar_key,
                    subtasks,
                    favorite,
                })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::DeleteOfficeSchedule { schedule_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::DeleteOfficeSchedule { schedule_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RunOfficeScheduleNow { schedule_id } => {
                self.require_office_manage()?;
                let id =
                    self.send_cmd(Command::RunOfficeScheduleNow { schedule_id, extra_prompt: None, session_id: None })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RunOfficeScheduleWithPrompt { schedule_id, extra_prompt, session_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::RunOfficeScheduleNow { schedule_id, extra_prompt, session_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CancelEmployeeRun { session_id } => {
                let id = self.send_cmd(Command::CancelEmployeeRun { session_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::ProposeEmployeeImprovement { schedule_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::ProposeEmployeeImprovement { schedule_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::ApplyEmployeeImprovement { proposal_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::ApplyEmployeeImprovement { proposal_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RollbackEmployeeRevision { proposal_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::RollbackEmployeeRevision { proposal_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::DismissEmployeeImprovement { proposal_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::DismissEmployeeImprovement { proposal_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RetireExperimentalEmployee { schedule_id, reason } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::RetireExperimentalEmployee { schedule_id, reason })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RequestEmployeeDraftFromChat { session_id } => {
                self.require_office_manage()?;
                let qid = self.send_query(Query::CompressSessionForEmployee { session_id })?;
                self.pending_compress_query = Some((qid, session_id));
                self.employee_draft = Some(EmployeeDraftVm {
                    session_id,
                    loading: true,
                    suggested_name: String::new(),
                    summary_prompt: String::new(),
                    subtasks: Vec::new(),
                    used_ai: false,
                    error: None,
                });
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::ClearEmployeeDraft => {
                self.pending_compress_query = None;
                self.employee_draft = None;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::DismissAlertBanner { id } => {
                self.alert_banners.retain(|a| a.id != id);
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::HireEmployeeFromChat {
                room_id,
                room_name: _,
                employee_name,
                manual_prompt,
                cron_expr,
                run_on_schedule,
                favorite,
                avatar_key,
                subtasks,
            } => {
                self.require_office_manage()?;
                let clean_room_id = room_id.trim().to_string();
                let clean_name = employee_name.trim().to_string();
                let clean_prompt = manual_prompt.trim().to_string();
                let clean_cron = cron_expr.trim().to_string();
                if clean_room_id.is_empty() {
                    return Err(FacadeError::InvalidInput("소속 팀을 선택해 주세요.".into()));
                }
                if clean_name.is_empty() {
                    return Err(FacadeError::InvalidInput("직원 이름을 입력해 주세요.".into()));
                }
                if clean_prompt.is_empty() && subtasks.is_empty() {
                    return Err(FacadeError::InvalidInput("업무 매뉴얼 또는 순차 하위작업을 입력해 주세요.".into()));
                }
                if contains_secret_pattern(&clean_name)
                    || contains_secret_pattern(&clean_prompt)
                    || subtasks
                        .iter()
                        .any(|st| contains_secret_pattern(&st.title) || contains_secret_pattern(&st.prompt))
                {
                    return Err(FacadeError::SecretInFavoriteForbidden);
                }
                let effective_cron = if run_on_schedule {
                    if clean_cron.is_empty() {
                        return Err(FacadeError::InvalidInput("정기 실행 주기(Cron)를 입력해 주세요.".into()));
                    }
                    clean_cron
                } else if clean_cron.is_empty() {
                    "0 9 * * *".to_string()
                } else {
                    clean_cron
                };

                let cmd_id = self.send_cmd(Command::SaveOfficeSchedule {
                    schedule_id: None,
                    room_id: clean_room_id,
                    name: clean_name,
                    prompt: clean_prompt,
                    representative_skill: None,
                    cron_expr: effective_cron,
                    enabled: run_on_schedule,
                    avatar_key,
                    subtasks,
                    favorite: Some(favorite),
                })?;

                Ok(DispatchAck::CommandSent(cmd_id))
            }
            AppIntent::SetEmployeeFavorite { room_name, employee_name, manual_prompt, favorite } => {
                self.require_office_manage()?;
                let clean_room_name = room_name.trim();
                let clean_name = employee_name.trim();
                let clean_prompt = manual_prompt.trim();
                if clean_name.is_empty() || clean_prompt.is_empty() {
                    return Err(FacadeError::InvalidInput("직원 이름과 업무 매뉴얼이 필요합니다.".into()));
                }
                if contains_secret_pattern(clean_name) || contains_secret_pattern(clean_prompt) {
                    return Err(FacadeError::SecretInFavoriteForbidden);
                }
                if favorite {
                    self.upsert_employee_favorite(clean_room_name, clean_name, clean_prompt);
                } else {
                    self.remove_employee_favorite(clean_room_name, clean_name);
                }
                Ok(DispatchAck::LocalStateChanged)
            }
        }
    }
}
