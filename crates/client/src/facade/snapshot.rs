use crate::Session;

use super::models::{employee_favorite_label, first_user_prompt_title, is_sidebar_hidden, DEFAULT_CHAT_PAGE_SIZE};
use super::*;

impl<T: CommandTransport> AppFacade<T> {
    pub(super) fn upsert_employee_favorite(&mut self, room_name: &str, employee_name: &str, manual_prompt: &str) {
        let fav_label = employee_favorite_label(room_name, employee_name);
        let fallback_label = format!("직원: {}", employee_name.trim());
        let fav_id = if let Some(existing) =
            self.prompt_favorites.iter_mut().find(|f| f.label == fav_label || f.label == fallback_label)
        {
            existing.label = fav_label.clone();
            existing.body = manual_prompt.to_string();
            existing.mode = SessionMode::Orchestration;
            existing.pinned = true;
            existing.id.clone()
        } else {
            let id = format!("emp-{}", Uuid::now_v7());
            self.prompt_favorites.push(PromptFavoriteVm {
                id: id.clone(),
                label: fav_label.clone(),
                body: manual_prompt.to_string(),
                mode: SessionMode::Orchestration,
                pinned: true,
            });
            id
        };
        if self.state.connected && self.transport.is_some() {
            let _ = self.send_query(Query::SavePromptFavorite {
                id: fav_id,
                label: fav_label,
                body: manual_prompt.to_string(),
                mode: SessionMode::Orchestration.as_wire_str().to_string(),
                pinned: true,
            });
        }
    }

    pub(super) fn remove_employee_favorite(&mut self, room_name: &str, employee_name: &str) {
        let fav_label = employee_favorite_label(room_name, employee_name);
        let fallback_label = format!("직원: {}", employee_name.trim());
        let removed_ids: Vec<String> = self
            .prompt_favorites
            .iter()
            .filter(|f| f.label == fav_label || f.label == fallback_label)
            .map(|f| f.id.clone())
            .collect();
        self.prompt_favorites.retain(|f| !removed_ids.contains(&f.id));
        if self.state.connected && self.transport.is_some() {
            for id in removed_ids {
                let _ = self.send_query(Query::DeletePromptFavorite { id });
            }
        }
    }

    pub(super) fn is_office_employee_session(&self, session_id: SessionId) -> bool {
        self.state.session(session_id).is_some_and(|s| s.office_room_id.is_some())
            || self.state.office.schedules.iter().any(|sched| sched.active_session_id == Some(session_id))
    }

    pub(super) fn session_alert_label(&self, session_id: SessionId) -> String {
        if let Some(title) = self.session_titles.get(&session_id).map(String::as_str).filter(|t| !t.is_empty()) {
            return title.to_string();
        }
        if let Some(s) = self.state.session(session_id) {
            if let Some(prompt_title) = first_user_prompt_title(s) {
                return prompt_title;
            }
            if let Some(name) = s.workspace.file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty()) {
                return name.to_string();
            }
        }
        "세션".to_string()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_session_alert(
        &mut self,
        event_id: Uuid,
        session_id: SessionId,
        kind: SessionAlertKind,
        title: String,
        message: String,
        employee_id: Option<String>,
        room_id: Option<String>,
        is_live: bool,
    ) {
        let badge = match kind {
            SessionAlertKind::NeedsInput | SessionAlertKind::NeedsApproval => {
                Some(SessionNotificationBadge::NeedsInput)
            }
            SessionAlertKind::Completed | SessionAlertKind::Failed => {
                let currently_viewing = self.section == AppSection::Chat && self.selected_session == Some(session_id);
                (!currently_viewing).then_some(SessionNotificationBadge::CompletedUnread)
            }
        };
        if let Some(b) = badge {
            self.session_notifications.insert(session_id, b);
        } else {
            self.session_notifications.remove(&session_id);
        }
        if is_live {
            let banner_id = event_id.to_string();
            self.alert_banners.retain(|a| !(a.session_id == session_id && a.kind == kind));
            self.alert_banners.push(InAppAlertVm {
                id: banner_id.clone(),
                session_id,
                kind,
                title: title.clone(),
                message: message.clone(),
                employee_id,
                room_id,
            });
            if self.alert_banners.len() > 8 {
                self.alert_banners.drain(0..self.alert_banners.len() - 8);
            }
            if self.user_preferences.notifications_enabled {
                self.pending_os_notifications.push(OsNotificationVm {
                    id: banner_id,
                    session_id,
                    title,
                    body: message,
                });
            }
        }
    }

    pub(super) fn session_summary(&self, s: &Session) -> SessionSummaryVm {
        let mut summary = SessionSummaryVm::from(s);
        let linked_emp = self.state.office.schedules.iter().find(|sched| {
            sched.active_session_id == Some(s.id)
                || sched.last_task_id.as_deref().is_some_and(|tid| {
                    self.state.office.tasks.iter().any(|t| t.id == tid && t.session_id == Some(s.id))
                })
        });
        if let Some(sched) = linked_emp {
            summary.employee_id = Some(sched.id.clone());
            if sched.is_running && sched.total_steps > 0 {
                summary.progress = Some((sched.completed_steps, sched.total_steps));
            }
        }
        summary.title = self
            .session_titles
            .get(&s.id)
            .cloned()
            .or_else(|| linked_emp.map(|sched| sched.name.clone()))
            .or_else(|| first_user_prompt_title(s));
        summary.mode = self.session_modes.get(&s.id).copied().unwrap_or(self.user_preferences.default_session_mode);
        if self.pending_send_sessions.contains_key(&s.id) {
            summary.busy = true;
        }
        summary.notification = if summary.pending_approvals > 0 {
            Some(SessionNotificationBadge::NeedsInput)
        } else {
            self.session_notifications.get(&s.id).copied()
        };
        summary
    }

    /// Current user preferences (`Personal Settings`).
    pub fn user_preferences(&self) -> &UserPreferencesVm {
        &self.user_preferences
    }

    /// Saved prompt favorites ordered with pinned items first (`POL-UI-03`).
    pub fn prompt_favorites(&self) -> Vec<PromptFavoriteVm> {
        let mut out: Vec<PromptFavoriteVm> = self.prompt_favorites.iter().filter(|f| f.pinned).cloned().collect();
        out.extend(self.prompt_favorites.iter().filter(|f| !f.pinned).cloned());
        out
    }

    /// Returns the mode assigned to `session_id` (falling back to default preference).
    pub fn session_mode(&self, session_id: SessionId) -> SessionMode {
        self.session_modes.get(&session_id).copied().unwrap_or(self.user_preferences.default_session_mode)
    }

    /// Returns the custom title alias assigned to `session_id`, if any.
    pub fn session_title(&self, session_id: SessionId) -> Option<&str> {
        self.session_titles.get(&session_id).map(String::as_str)
    }

    /// Current session search query text.
    pub fn session_query(&self) -> &str {
        &self.session_query
    }

    /// Current session mode filter (`None` means all modes).
    pub fn session_mode_filter(&self) -> Option<SessionMode> {
        self.session_mode_filter
    }

    /// True when the session list is filtered to running/pending-approval sessions only.
    pub fn session_busy_only(&self) -> bool {
        self.session_busy_only
    }

    /// Sessions matching `session_query`, `session_mode_filter`, and `session_busy_only`,
    /// excluding child workflow sessions (`hidden_from_sidebar == true`, `ORCH-12`).
    pub fn filtered_sessions(&self) -> Vec<SessionSummaryVm> {
        let q = self.session_query.trim().to_lowercase();
        self.state
            .sessions
            .iter()
            .filter(|s| !is_sidebar_hidden(s))
            .map(|s| self.session_summary(s))
            .filter(|s| {
                if self.session_busy_only && !s.busy && s.pending_approvals == 0 {
                    return false;
                }
                if let Some(mode) = self.session_mode_filter
                    && s.mode != mode
                {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let ws = s.workspace.to_string_lossy().to_lowercase();
                let title_match = s.title.as_ref().is_some_and(|t| t.to_lowercase().contains(&q));
                let model_match = s.model.as_ref().is_some_and(|m| m.to_lowercase().contains(&q));
                let agent_match = agent_display_label(s.agent).to_lowercase().contains(&q)
                    || agent_short_label(s.agent).to_lowercase().contains(&q);
                let mode_match =
                    s.mode.label().to_lowercase().contains(&q) || s.mode.short_label().to_lowercase().contains(&q);
                ws.contains(&q) || title_match || model_match || agent_match || mode_match
            })
            .collect()
    }

    /// Light projection for always-visible chrome; see [`AppOverviewVm`].
    pub fn overview(&self) -> AppOverviewVm {
        AppOverviewVm {
            connected: self.state.connected,
            is_owner: self.state.is_owner,
            office_access: self.state.office_access,
            local_cli_control: self.state.local_cli_control,
            status: self.state.status.clone(),
            sessions: self
                .state
                .sessions
                .iter()
                .filter(|s| !is_sidebar_hidden(s))
                .map(|s| self.session_summary(s))
                .collect(),
            pending_approvals: self
                .state
                .pending_approvals()
                .into_iter()
                .map(|(session_id, req)| ApprovalCardVm { session_id, request: req.clone() })
                .collect(),
            office_pending_review_count: self.office_pending_review_count(),
        }
    }

    pub(super) fn resolve_workflow_review_for(&mut self, workflow_id: WorkflowId) -> Option<CommandId> {
        self.dismissed_workflow_cards.insert(workflow_id);
        let mut linked_task_id: Option<String> = None;
        if let Some(wf) = self.state.workflows.iter_mut().find(|w| w.id == workflow_id) {
            wf.awaiting_review = false;
            linked_task_id = wf.office_task_id.clone();
        }
        if linked_task_id.is_none() {
            linked_task_id =
                self.state.office.tasks.iter().find(|t| t.workflow_id == Some(workflow_id)).map(|t| t.id.clone());
        }
        if let Some(task_id) = linked_task_id
            && self.can_manage_office()
            && self.state.connected
            && self.transport.is_some()
        {
            return self.send_cmd(Command::UpdateOfficeTaskStatus { task_id, status: OfficeTaskStatus::Done }).ok();
        }
        None
    }

    pub(super) fn project_unified_workflows(&self, parent_session_id: SessionId) -> Vec<UnifiedWorkflowCardVm> {
        self.state
            .workflows
            .iter()
            .filter(|wf| {
                wf.parent_session_id == Some(parent_session_id) && !self.dismissed_workflow_cards.contains(&wf.id)
            })
            .map(|wf| {
                let mut completed_steps = 0usize;
                let steps = wf
                    .steps
                    .iter()
                    .map(|(step_id, state)| {
                        let meta = wf.step_meta.get(step_id);
                        let is_running = matches!(state, StepState::Running { .. });
                        let is_done = matches!(state, StepState::Done);
                        let is_failed = matches!(state, StepState::Failed { .. });
                        if is_done {
                            completed_steps += 1;
                        }
                        let state_label = match state {
                            StepState::Pending => "대기 중".to_string(),
                            StepState::Running { .. } => "진행 중".to_string(),
                            StepState::Done => "완료".to_string(),
                            StepState::Failed { reason } => {
                                let trimmed = reason.trim();
                                if trimmed.is_empty() { "실패".to_string() } else { format!("실패: {trimmed}") }
                            }
                            StepState::Skipped { reason } => {
                                let trimmed = reason.trim();
                                if trimmed.is_empty() {
                                    "건너뜀".to_string()
                                } else {
                                    format!("건너뜀: {trimmed}")
                                }
                            }
                        };
                        let title = meta
                            .and_then(|m| m.step_title.as_deref())
                            .map(str::trim)
                            .filter(|t| !t.is_empty())
                            .unwrap_or(step_id.as_str())
                            .to_string();
                        WorkflowStepProgressVm {
                            step_id: step_id.clone(),
                            role_id: meta.and_then(|m| m.role_id.clone()),
                            title,
                            state_label,
                            is_running,
                            is_done,
                            is_failed,
                            summary: meta.and_then(|m| m.summary.clone()),
                            artifact_ids: meta.map(|m| m.artifact_ids.clone()).unwrap_or_default(),
                        }
                    })
                    .collect::<Vec<_>>();
                let summary =
                    wf.summary.clone().or_else(|| wf.finished.as_ref().and_then(|(_, reason)| reason.clone()));
                UnifiedWorkflowCardVm {
                    workflow_id: wf.id,
                    name: wf.name.clone(),
                    batch_approved: wf.batch_approved,
                    office_room_id: wf.office_room_id.clone(),
                    collapsed: self.collapsed_workflow_cards.contains(&wf.id),
                    finished: wf.finished.is_some(),
                    awaiting_review: wf.awaiting_review,
                    completed_steps,
                    total_steps: wf.steps.len(),
                    summary,
                    steps,
                }
            })
            .collect()
    }

    /// Produces an immutable ViewModel snapshot for the presentation layer.
    pub fn snapshot(&self) -> AppSnapshot {
        let AppOverviewVm {
            connected,
            is_owner,
            office_access,
            local_cli_control,
            status,
            sessions,
            pending_approvals,
            office_pending_review_count,
        } = self.overview();

        let active_session = self.selected_session.and_then(|id| self.state.session(id)).map(|s| {
            let total_items = s.items.len();
            let visible_limit = self.visible_item_limits.get(&s.id).copied().unwrap_or(DEFAULT_CHAT_PAGE_SIZE);
            let start = total_items.saturating_sub(visible_limit);
            let summary = self.session_summary(s);
            let active_activity = if summary.busy {
                if let Some(tool) = s.active_tool.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                    Some(tool.to_string())
                } else if matches!(s.task, Some((_, TaskState::WaitingForApproval { .. }))) {
                    Some("승인 대기 중".to_string())
                } else if let Some(act) =
                    s.active_route.as_ref().and_then(|r| r.activity.as_deref()).map(str::trim).filter(|v| !v.is_empty())
                {
                    Some(act.to_string())
                } else if !s.streaming.is_empty() {
                    Some("응답 작성 중".to_string())
                } else {
                    Some("작업 처리 중".to_string())
                }
            } else {
                None
            };
            ActiveSessionVm {
                summary,
                items: s.items[start..].to_vec(),
                has_more_history: start > 0,
                total_items,
                streaming: s.streaming.clone(),
                task: s.task.clone(),
                artifacts: s.artifacts.clone(),
                active_route: s.active_route.clone(),
                active_activity,
                assistant_routes: s.assistant_routes.clone(),
                assistant_metrics: s.assistant_metrics.clone(),
                unified_workflows: self.project_unified_workflows(s.id),
            }
        });

        AppSnapshot {
            connected,
            syncing_history: self.is_replaying(),
            is_owner,
            office_access,
            local_cli_control,
            status,
            last_error: self.state.last_error.clone(),
            section: self.section,
            sessions,
            active_session,
            pending_approvals,
            uncertain_publishes: self.uncertain_publishes.clone(),
            media_view: self.media_view.clone(),
            workflows: self.state.workflows.clone(),
            office: self.state.office.clone(),
            office_tab: self.office_tab,
            selected_office_room_id: self.selected_office_room_id.clone(),
            office_task_filter: self.office_task_filter,
            office_pending_review_count,
            user_preferences: self.user_preferences.clone(),
            prompt_favorites: self.prompt_favorites(),
            session_query: self.session_query.clone(),
            session_mode_filter: self.session_mode_filter,
            session_busy_only: self.session_busy_only,
            alert_banners: self.alert_banners.clone(),
            employee_draft: self.employee_draft.clone(),
            local_workspaces: self.local_workspaces.clone(),
        }
    }

    /// Drains one-shot live OS notifications queued since the previous poll (`UX-12`).
    pub fn take_pending_os_notifications(&mut self) -> Vec<OsNotificationVm> {
        std::mem::take(&mut self.pending_os_notifications)
    }

    /// Borrowed read-only admin/audit/workflow view (devices, skills, accounts, stats, artifact preview).
    pub fn admin_panel(&self) -> AdminPanelVm<'_> {
        let a = &self.state.admin;
        AdminPanelVm {
            devices: &a.devices,
            skills: &a.skills,
            accounts: &a.accounts,
            mcp_integrations: &a.mcp_integrations,
            host_policy: &a.host_policy,
            stats: &a.stats,
            invite: &a.invite,
            artifact: &a.artifact,
            providers: &a.providers,
            providers_loading: self.state.providers_loading,
            error: &a.error,
            audit: &self.state.audit,
            workflows: &self.state.workflows,
        }
    }

}
