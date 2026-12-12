use crate::ClientEvent;

use super::models::is_sidebar_hidden;
use super::*;

impl<T: CommandTransport> AppFacade<T> {
    /// Applies an incoming host/connection event and keeps selection consistent.
    pub fn on_event(&mut self, event: &ClientEvent) {
        match event {
            ClientEvent::Connected => {
                if self.transport.is_some() {
                    let _ = self.send_query(Query::RoutingPreferences);
                }
                // The host forgets a watch with the old connection.
                if self.section == AppSection::BrowserView {
                    self.watch_browser(true);
                }
            }
            ClientEvent::Host(HostMsg::BrowserFrame { session_id, title, url, jpeg_base64 }) => {
                if self.section == AppSection::BrowserView {
                    let mv = &mut self.media_view;
                    mv.state = MediaViewState::Streaming;
                    mv.session_id = Some(*session_id);
                    mv.tab_label.clone_from(title);
                    mv.url.clone_from(url);
                    mv.frame = Some(jpeg_base64.as_str().into());
                    mv.frame_seq += 1;
                    let _ = self.send_query(Query::BrowserFrameAck);
                }
            }
            ClientEvent::Host(HostMsg::BrowserIdle) => {
                if self.section == AppSection::BrowserView {
                    self.media_view = MediaViewVm { frame_seq: self.media_view.frame_seq, ..Default::default() };
                }
            }
            ClientEvent::Host(HostMsg::CommandResult {
                cmd_id,
                outcome: Outcome::Ok { session_id: Some(sid), .. },
            }) if self.pending_create == Some(*cmd_id) => {
                self.selected_session = Some(*sid);
                self.pending_select_session = self.state.session(*sid).is_none().then_some(*sid);
                self.pending_create = None;
                if let Some(mode) = self.pending_create_mode.take() {
                    self.session_modes.insert(*sid, mode);
                }
                if let Some(pending) = self.pending_create_send.take() {
                    self.pending_create_profile = None;
                    if let Some(profile_id) =
                        pending.profile_id.filter(|pid| pid != default_profile_for_agent(pending.agent))
                    {
                        let _ = self.send_cmd(Command::SwitchProvider {
                            session_id: *sid,
                            profile_id,
                            model: pending.model,
                        });
                    }
                    if let Ok(send_id) = self.send_cmd(Command::SendMessage { session_id: *sid, text: pending.text }) {
                        self.pending_send_sessions.insert(*sid, (send_id, false));
                    }
                } else if let Some((agent, profile_id, model)) = self.pending_create_profile.take()
                    && profile_id != default_profile_for_agent(agent)
                {
                    let _ = self.send_cmd(Command::SwitchProvider { session_id: *sid, profile_id, model });
                }
            }
            ClientEvent::Host(HostMsg::Event(Event { session_id, body: EventBody::SessionCreated { .. }, .. }))
                if self.state.session(*session_id).is_none() =>
            {
                let default_mode = self.pending_create_mode.unwrap_or(self.user_preferences.default_session_mode);
                self.session_modes.entry(*session_id).or_insert(default_mode);
            }
            ClientEvent::Disconnected { .. } => {
                self.welcome_latest_seq = 0;
                self.pending_send_sessions.clear();
                self.pending_select_session = None;
                self.pending_create = None;
                self.pending_create_mode = None;
                self.pending_create_profile = None;
                self.pending_create_send = None;
                self.pending_upload_grant_query = None;
                self.cached_upload_grant = None;
                self.fail_pending_media_uploads("호스트 연결이 끊어졌습니다".into());
            }
            ClientEvent::Host(HostMsg::Event(Event {
                session_id,
                task_id,
                body: EventBody::TaskCreated { .. },
                ..
            })) => {
                let pending_cancel = self.pending_send_sessions.remove(session_id).is_some_and(|(_, cancel)| cancel);
                if pending_cancel && let Some(tid) = task_id {
                    let _ = self.send_cmd(Command::Cancel { task_id: *tid });
                }
            }
            ClientEvent::Host(HostMsg::CommandResult { cmd_id, outcome: Outcome::Err { .. } }) => {
                if self.pending_create == Some(*cmd_id) {
                    self.pending_create = None;
                    self.pending_create_mode = None;
                    self.pending_create_send = None;
                }
                self.pending_send_sessions.retain(|_, (pending_cmd_id, _)| pending_cmd_id != cmd_id);
            }
            ClientEvent::Host(HostMsg::Welcome { latest_seq, .. }) => {
                if *latest_seq < self.state.last_seq {
                    // Host DB reset detected: drop warm-cache flag and let cold replay rebuild cleanly.
                    self.initial_sync_completed = false;
                    self.selected_session = None;
                    self.pending_select_session = None;
                    crate::cache::clear_default();
                }
                self.welcome_latest_seq = *latest_seq;
                if *latest_seq == 0 || self.state.last_seq >= *latest_seq {
                    self.initial_sync_completed = true;
                }
            }
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id,
                session_id,
                body: EventBody::SessionAlert { kind, title, message, employee_id, room_id },
                ..
            })) => {
                let is_live = *seq == 0 || *seq > self.welcome_latest_seq;
                self.record_session_alert(
                    *id,
                    *session_id,
                    *kind,
                    title.clone(),
                    message.clone(),
                    employee_id.clone(),
                    room_id.clone(),
                    is_live,
                );
            }
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id,
                session_id,
                body: EventBody::SessionCompacted {
                    compacted_messages,
                    retained_messages,
                    original_chars,
                    compacted_chars,
                    ..
                },
                ..
            })) => {
                let is_live = *seq == 0 || *seq > self.welcome_latest_seq;
                let reduction_pct = if *original_chars > 0 {
                    let saved = original_chars.saturating_sub(*compacted_chars) as u64;
                    ((saved * 100) / (*original_chars as u64)).min(99)
                } else {
                    70
                };
                let label = self.session_alert_label(*session_id);
                self.record_session_alert(
                    *id,
                    *session_id,
                    SessionAlertKind::Completed,
                    format!("{label} · 대화 자동 압축 ({reduction_pct}% 절감)"),
                    format!("{compacted_messages}개 메시지 핵심 요약 완료 · 최근 {retained_messages}개 원문 유지"),
                    None,
                    None,
                    is_live,
                );
            }
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id,
                session_id,
                body: EventBody::ApprovalRequested(req),
                ..
            })) => {
                let is_live = *seq == 0 || *seq > self.welcome_latest_seq;
                if let Some(s) = self.state.session(*session_id)
                    && !is_sidebar_hidden(s)
                    && !self.is_office_employee_session(*session_id)
                {
                    let label = self.session_alert_label(*session_id);
                    let message = format!("{} 도구 실행 승인이 필요합니다.", req.tool);
                    self.record_session_alert(
                        *id,
                        *session_id,
                        SessionAlertKind::NeedsApproval,
                        format!("{label} · 승인 요청"),
                        message,
                        None,
                        None,
                        is_live,
                    );
                }
            }
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id,
                session_id,
                body: EventBody::TaskStateChanged { state },
                ..
            })) => {
                let is_live = *seq == 0 || *seq > self.welcome_latest_seq;
                if let Some(s) = self.state.session(*session_id)
                    && !is_sidebar_hidden(s)
                    && !self.is_office_employee_session(*session_id)
                    && s.task.as_ref().map(|(_, current)| current) != Some(state)
                {
                    let alert = match state {
                        TaskState::Completed => Some((
                            SessionAlertKind::Completed,
                            format!("{} · 작업 완료", self.session_alert_label(*session_id)),
                            "응답 생성이 완료되었습니다.".to_string(),
                        )),
                        TaskState::Failed { reason } => {
                            let body = reason.split_whitespace().collect::<Vec<_>>().join(" ");
                            let body = if body.is_empty() {
                                "작업 실행 중 오류가 발생했습니다.".to_string()
                            } else if body.chars().count() > 120 {
                                let truncated: String = body.chars().take(119).collect();
                                format!("{truncated}…")
                            } else {
                                body
                            };
                            Some((
                                SessionAlertKind::Failed,
                                format!("{} · 작업 실패", self.session_alert_label(*session_id)),
                                body,
                            ))
                        }
                        _ => None,
                    };
                    if let Some((kind, title, message)) = alert {
                        self.record_session_alert(*id, *session_id, kind, title, message, None, None, is_live);
                    }
                }
            }
            ClientEvent::Host(HostMsg::Event(Event { session_id, body: EventBody::SessionClosed, .. })) => {
                if self.pending_select_session == Some(*session_id) {
                    self.pending_select_session = None;
                }
                self.session_modes.remove(session_id);
                self.session_titles.remove(session_id);
                self.visible_item_limits.remove(session_id);
                self.pending_send_sessions.remove(session_id);
                self.session_notifications.remove(session_id);
                self.alert_banners.retain(|a| a.session_id != *session_id);
            }
            ClientEvent::Host(HostMsg::QueryResult {
                query_id,
                result: QueryResult::EmployeeDraft { suggested_name, summary_prompt, subtasks, used_ai },
            }) if self.pending_compress_query.is_some_and(|(qid, _)| qid == *query_id) => {
                let (_, sid) = self.pending_compress_query.take().expect("checked");
                self.employee_draft = Some(EmployeeDraftVm {
                    session_id: sid,
                    loading: false,
                    suggested_name: suggested_name.clone(),
                    summary_prompt: summary_prompt.clone(),
                    subtasks: subtasks.clone(),
                    used_ai: *used_ai,
                    error: None,
                });
            }
            ClientEvent::Host(HostMsg::QueryResult { query_id, result: QueryResult::Error { message } })
                if self.pending_compress_query.is_some_and(|(qid, _)| qid == *query_id) =>
            {
                let (_, sid) = self.pending_compress_query.take().expect("checked");
                self.employee_draft = Some(EmployeeDraftVm {
                    session_id: sid,
                    loading: false,
                    suggested_name: String::new(),
                    summary_prompt: String::new(),
                    subtasks: Vec::new(),
                    used_ai: false,
                    error: Some(message.clone()),
                });
            }
            ClientEvent::Host(HostMsg::QueryResult { result: QueryResult::PromptFavorites { favorites }, .. }) => {
                self.prompt_favorites = favorites
                    .iter()
                    .map(|f| PromptFavoriteVm {
                        id: f.id.clone(),
                        label: f.label.clone(),
                        body: f.body.clone(),
                        mode: SessionMode::from_wire_str(&f.mode),
                        pinned: f.pinned,
                    })
                    .collect();
            }
            ClientEvent::Host(HostMsg::QueryResult {
                result: QueryResult::RoutingPreferences { preferences }, ..
            }) => {
                self.user_preferences.apply_routing_preferences(preferences);
            }
            ClientEvent::Host(HostMsg::QueryResult {
                result: QueryResult::UncertainPublishes { publishes }, ..
            }) => {
                self.uncertain_publishes = publishes
                    .iter()
                    .map(|u| UncertainPublishVm {
                        id: u.id.clone(),
                        channel: u.channel.clone(),
                        account_alias: u.account_alias.clone(),
                        revision_hash: u.revision_hash.clone(),
                        summary: format!("{} ({}) 원격 게시 여부 확인 필요", u.channel, u.account_alias),
                    })
                    .collect();
            }
            ClientEvent::Host(HostMsg::QueryResult {
                result: QueryResult::LocalWorkspaces { recent, presets, home_dir },
                ..
            }) => {
                self.local_workspaces = Some(LocalWorkspacesVm {
                    recent: recent.clone(),
                    presets: presets.clone(),
                    home_dir: home_dir.clone(),
                });
            }
            ClientEvent::Host(HostMsg::QueryResult {
                query_id,
                result: QueryResult::MediaUploadGrant { upload_url, bearer_token, expires_in_secs },
            }) if self.pending_upload_grant_query == Some(*query_id) => {
                self.pending_upload_grant_query = None;
                match crate::media_upload::UploadTarget::parse(upload_url, bearer_token) {
                    Ok(target) => {
                        let ttl = (*expires_in_secs).max(60);
                        let invalidated = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        self.cached_upload_grant = Some(CachedUploadGrant {
                            target: target.clone(),
                            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(ttl),
                            invalidated: invalidated.clone(),
                        });
                        if let Some(rt) = self.transport.as_ref().and_then(|t| t.runtime_handle()) {
                            let pending = std::mem::take(&mut self.pending_media_uploads);
                            for job in pending {
                                Self::spawn_media_upload_on_rt(&rt, target.clone(), Some(invalidated.clone()), job);
                            }
                        } else {
                            self.fail_pending_media_uploads("백그라운드 업로드 런타임이 초기화되지 않았습니다".into());
                        }
                    }
                    Err(e) => {
                        self.fail_pending_media_uploads(e);
                    }
                }
            }
            ClientEvent::Host(HostMsg::QueryResult { query_id, result: QueryResult::Error { message } })
                if self.pending_upload_grant_query == Some(*query_id) =>
            {
                self.pending_upload_grant_query = None;
                self.fail_pending_media_uploads(message.clone());
            }
            _ => {}
        }

        self.state.apply(event);
        if !self.initial_sync_completed && self.welcome_latest_seq > 0 && self.state.last_seq >= self.welcome_latest_seq {
            self.initial_sync_completed = true;
        }

        match event {
            ClientEvent::Host(HostMsg::Event(Event {
                session_id, body: EventBody::ApprovalResolved { .. }, ..
            })) => {
                if self.state.session(*session_id).is_some_and(|s| s.pending_approvals().next().is_none()) {
                    if matches!(self.session_notifications.get(session_id), Some(SessionNotificationBadge::NeedsInput))
                    {
                        self.session_notifications.remove(session_id);
                    }
                    self.alert_banners
                        .retain(|a| !(a.session_id == *session_id && a.kind == SessionAlertKind::NeedsApproval));
                }
            }
            ClientEvent::Host(HostMsg::Welcome { .. }) => {
                if self.can_read_office() {
                    let _ = self.dispatch(AppIntent::RefreshOffice);
                } else {
                    self.selected_office_room_id = None;
                }
                if self.state.is_owner || self.state.local_cli_control {
                    let _ = self.dispatch(AppIntent::LoadLocalWorkspaces);
                } else {
                    self.local_workspaces = None;
                }
            }
            ClientEvent::Host(HostMsg::Event(Event {
                body: EventBody::DeviceOfficeAccessChanged { access, .. },
                ..
            })) if !self.state.is_owner => {
                if access.can_read() {
                    let _ = self.dispatch(AppIntent::RefreshOffice);
                } else {
                    self.selected_office_room_id = None;
                }
            }
            ClientEvent::Host(HostMsg::Event(Event {
                body: EventBody::DeviceLocalCliControlChanged { enabled, .. },
                ..
            })) if !self.state.is_owner => {
                if *enabled {
                    let _ = self.dispatch(AppIntent::LoadLocalWorkspaces);
                } else {
                    self.local_workspaces = None;
                }
            }
            _ => {}
        }

        // Clear selected office room if an office state update removed it.
        let office_updated = matches!(
            event,
            ClientEvent::Host(HostMsg::QueryResult { result: QueryResult::OfficeState { .. }, .. })
                | ClientEvent::Host(HostMsg::Event(Event { body: EventBody::OfficeStateUpdated { .. }, .. }))
        );
        if office_updated
            && let Some(selected_room) = self.selected_office_room_id.as_deref()
            && !self.state.office.rooms.iter().any(|r| r.id == selected_room)
        {
            self.selected_office_room_id = None;
        }

        // Defer initial auto-selection until backlog replay finishes so launch jumps directly
        // to the latest session without flashing historical sessions.
        if !self.is_replaying() {
            if let Some(pending_sid) = self.pending_select_session
                && self.state.session(pending_sid).is_some_and(|s| !is_sidebar_hidden(s))
            {
                self.selected_session = Some(pending_sid);
                self.pending_select_session = None;
            }
            if let Some(sel) = self.selected_session
                && self.state.session(sel).is_none_or(is_sidebar_hidden)
            {
                self.selected_session = self.state.sessions.iter().rev().find(|s| !is_sidebar_hidden(s)).map(|s| s.id);
            }
            if self.selected_session.is_none() {
                self.selected_session = self.state.sessions.iter().rev().find(|s| !is_sidebar_hidden(s)).map(|s| s.id);
            }
        }
    }

}
