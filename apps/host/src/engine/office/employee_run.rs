//! AI Office employee subtask execution lifecycle, step turns, and user-reply resumption.

use super::*;

impl Engine {
    pub(in crate::engine) fn select_employee_agent(&mut self) -> AgentKind {
        apply_provider_approvals(&self.cfg.data_dir, &mut self.providers);
        let has_bin = |path: &Path| {
            let raw = path.to_string_lossy();
            path.is_file() || pao_agents::probe::binary_exists_in_path(&raw)
        };
        let is_full_enabled = |id: &str| {
            self.providers
                .get(id)
                .is_some_and(|p| p.enabled && matches!(p.rollout_stage, pao_agents::RolloutStage::Full))
        };
        let claude_ready = || has_bin(&self.cfg.claude_bin) && is_full_enabled("claude-cli");
        let agy_ready = || has_bin(&self.cfg.agy_bin) && is_full_enabled("agy-cli");
        let codex_ready = || has_bin(&self.cfg.codex_bin) && is_full_enabled("codex-cli");

        // Honor the user's configured priority platform first when its CLI is gate-ready (`Full`),
        // then fall back safely across gate-ready CLIs (`claude` -> `agy` -> `codex`).
        if let Some(pref) = self.routing_preferences.cross_platform_priority.first().map(String::as_str) {
            match pref {
                "claude-cli" if claude_ready() => return AgentKind::Claude,
                "agy-cli" if agy_ready() => return AgentKind::Agy,
                "codex-cli" if codex_ready() => return AgentKind::Codex,
                _ => {}
            }
        }
        if claude_ready() {
            return AgentKind::Claude;
        }
        if agy_ready() {
            return AgentKind::Agy;
        }
        if codex_ready() {
            return AgentKind::Codex;
        }
        if has_bin(&self.cfg.claude_bin) {
            return AgentKind::Claude;
        }
        if has_bin(&self.cfg.agy_bin) {
            return AgentKind::Agy;
        }
        AgentKind::Claude
    }

    pub(in crate::engine) fn trigger_employee_subtask_run(
        &mut self,
        mut schedule: OfficeScheduleWire,
        extra_prompt: Option<String>,
        target_session_id: Option<SessionId>,
        scope: OwnershipScope,
    ) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());

        // Reuse the user's current chat session when provided and eligible (no live/active task),
        // so the user keeps their exact conversation, agent, and selected model without spawning
        // a separate session. Note: `current_task` holds the last task even after completion/cancel,
        // so we must check `live_task(sid).is_none()` rather than `current_task.is_none()`.
        let reuse_sid = target_session_id.filter(|&sid| {
            self.sessions.get(&sid).is_some_and(|s| !s.closed)
                && self.live_task(sid).is_none()
                && !self.employee_runs.contains_key(&sid)
                && self.has_access(&scope, sid)
        });
        let emp_sid = if let Some(sid) = reuse_sid {
            self.employee_runs.remove(&sid);
            if let Some(s) = self.sessions.get_mut(&sid)
                && s.agent_handle.is_none()
            {
                s.pending_handoff = true;
            }
            sid
        } else {
            let inherited = target_session_id
                .filter(|&sid| self.has_access(&scope, sid))
                .and_then(|sid| self.sessions.get(&sid))
                .map(|s| (s.agent, s.model.clone()));
            let workspace = match self.resolve_schedule_workspace(&schedule.id) {
                Ok(ws) => ws,
                Err(outcome) => {
                    let _ = self.store.mark_office_schedule_ran(&schedule.id, now_utc(), "failed", None);
                    let _ = self.store.append_office_feed(
                        &schedule.room_id,
                        "",
                        "employee",
                        &format!("직원 작업 워크스페이스 준비 실패: {}", schedule.name),
                        "warn",
                    );
                    let _ = self.emit_office_state();
                    return Err(outcome);
                }
            };
            let (agent, model) = match inherited {
                Some((a, m)) => (a, m),
                None => (self.select_employee_agent(), None),
            };
            let sid = Uuid::now_v7();
            self.record_owner(sid, scope);
            self.emit(
                sid,
                None,
                EventBody::SessionCreated {
                    agent,
                    model,
                    workspace,
                    parent_session_id: None,
                    hidden_from_sidebar: false,
                    office_room_id: Some(schedule.room_id.clone()),
                },
            )
            .map_err(db)?;
            sid
        };

        let emp_workspace = self.sessions[&emp_sid].workspace.clone();
        let mut attached_files = Vec::new();
        if let Some(extra) = extra_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let staged = attachments::stage_attachments_in_prompt(extra, &emp_workspace, &self.cfg.data_dir);
            attached_files = staged.staged_paths;
            if let Some(first) = schedule.subtasks.first_mut() {
                first.prompt = format!("{}\n\n[사용자 추가 지시사항]\n{}", first.prompt, staged.prompt);
            }
        }

        let total = schedule.subtasks.len();
        let office_task = self
            .store
            .create_office_task(
                &schedule.room_id,
                &schedule.name,
                &format!("순차 하위작업 1/{total} 실행 중: {}", schedule.subtasks[0].title),
                None,
                Some(emp_sid),
            )
            .map_err(office_store_err)?;

        let mut subtask_ids = Vec::with_capacity(total);
        for step in &schedule.subtasks {
            let sub = self
                .store
                .add_office_subtask(&office_task.id, &step.title, &schedule.name)
                .map_err(office_store_err)?;
            subtask_ids.push(sub.id);
        }

        let employee_manual = {
            let trimmed = schedule.prompt.trim();
            if trimmed.is_empty()
                || (schedule.subtasks.len() == 1 && schedule.subtasks[0].prompt.trim() == trimmed)
            {
                String::new()
            } else {
                trimmed.to_string()
            }
        };
        self.employee_runs.insert(
            emp_sid,
            EmployeeRun {
                schedule_id: schedule.id.clone(),
                employee_name: schedule.name.clone(),
                employee_manual,
                room_id: schedule.room_id.clone(),
                active_room_id: schedule.room_id.clone(),
                office_task_id: office_task.id.clone(),
                subtask_ids,
                steps: schedule.subtasks.clone(),
                current_step: 0,
                awaiting_user_input: false,
                attached_files,
            },
        );

        let _ = self.store.mark_office_schedule_ran(&schedule.id, now_utc(), "in_progress", Some(&office_task.id));
        self.set_office_room_bubble(
            &schedule.room_id,
            OfficeRoomStatus::Working,
            format!("{}: {} (1/{total})", schedule.name, schedule.subtasks[0].title),
        );
        let _ = self.store.append_office_feed(
            &schedule.room_id,
            "",
            &schedule.name,
            &format!("{} 순차 업무 시작 ({total}단계)", schedule.name),
            "info",
        );
        let _ = self.emit_office_state();

        match self.start_employee_step_turn(emp_sid, 0) {
            Ok(outcome) => Ok(outcome),
            Err(outcome) => {
                let reason = match &outcome {
                    Outcome::Err { message, .. } => message.clone(),
                    Outcome::Ok { .. } => "step launch failed".into(),
                };
                let _ = self.cleanup_employee_run_on_session(emp_sid, &reason);
                Err(outcome)
            }
        }
    }

    pub(in crate::engine) fn start_employee_step_turn(&mut self, session_id: SessionId, step_idx: usize) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        let Some((base_schedule_id, emp_name, emp_manual, room_id, step, total, prev_context, attached_files)) =
            self.employee_runs.get(&session_id).and_then(|run| {
                let step = run.steps.get(step_idx)?.clone();
                let prev_task = self.sessions.get(&session_id).and_then(|s| s.current_task);
                let prev = prev_task.and_then(|t| self.last_message.get(&t).cloned());
                Some((
                    run.schedule_id.clone(),
                    run.employee_name.clone(),
                    run.employee_manual.clone(),
                    run.room_id.clone(),
                    step,
                    run.steps.len(),
                    prev,
                    run.attached_files.clone(),
                ))
            })
        else {
            return Err(err(ErrorCode::NotFound, "employee run or step not found"));
        };

        self.validate_session_ready_for_task(session_id)?;

        // Cross-employee / cross-team handoff: when a step specifies `assignee_employee_id`,
        // load that employee's manual & team guideline and update `active_room_id` for tool guards.
        let delegated = step
            .assignee_employee_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != base_schedule_id)
            .and_then(|target_id| self.store.get_office_schedule(target_id).ok().flatten());
        let (active_name, active_manual, active_room_id, handoff_banner) = if let Some(assignee) = delegated {
            let target_room_name = self
                .store
                .get_office_room(&assignee.room_id)
                .ok()
                .flatten()
                .map(|r| r.name)
                .unwrap_or_else(|| assignee.room_id.clone());
            let banner = format!("{emp_name} -> {} ({target_room_name})", assignee.name);
            self.set_office_room_bubble(
                &assignee.room_id,
                OfficeRoomStatus::Working,
                format!("{}: {} ({}/{total})", assignee.name, step.title, step_idx + 1),
            );
            let _ = self.store.append_office_feed(
                &assignee.room_id,
                "",
                &assignee.name,
                &format!("바통 터치 수신: {banner} · {}", step.title),
                "info",
            );
            let _ = self.emit_office_state();
            (assignee.name, assignee.prompt.trim().to_string(), assignee.room_id, Some(banner))
        } else {
            (emp_name.clone(), emp_manual, room_id, None)
        };

        if let Some(run) = self.employee_runs.get_mut(&session_id) {
            run.active_room_id = active_room_id.clone();
        }

        let room_name =
            self.store.get_office_room(&active_room_id).ok().flatten().map(|r| r.name).unwrap_or_default();
        let step_with_manual = if active_manual.is_empty() || step.prompt.contains(&active_manual) {
            format!("[Layer 3 · 직원 업무 ({active_name}) — 이번 단계 지침]\n{}", step.prompt)
        } else {
            format!(
                "[Layer 3 · 직원 업무 매뉴얼 ({active_name})]\n{active_manual}\n\n[Layer 3 · 이번 단계 지침]\n{}",
                step.prompt
            )
        };
        let body = enrich_prompt_with_team_guideline(&self.cfg.data_dir, &room_name, &step_with_manual);
        let header_title = match &handoff_banner {
            Some(b) => format!("{b} — {}/{total}: {}", step_idx + 1, step.title),
            None => format!("{active_name} — {}/{total}: {}", step_idx + 1, step.title),
        };
        let mut wire_prompt = format!(
            "[AI 직원 순차 업무: {header_title}]\n{body}\n\n\
             [단계 진행 규칙]\n\
             - 이번 단계({}/{total})만 완료하고 결과를 간결히 보고하세요.\n\
             - 소유자의 결정이 꼭 필요하면 질문과 선택지를 작성한 뒤 응답 마지막 줄에 `[PAO_NEED_USER_INPUT]`을 남기세요.",
            step_idx + 1,
        );
        if let Some(check) = step.verification_check.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            wire_prompt.push_str(&format!(
                "\n\n[완료 검증 기준 (DoD)]\n{check}\n반드시 위 검증 기준을 통과했는지 확인한 뒤 완료 보고하세요."
            ));
        }
        if step_idx > 0
            && let Some(attach_block) = attachments::format_staged_attachments_section(&attached_files)
        {
            wire_prompt.push_str("\n\n");
            wire_prompt.push_str(&attach_block);
        }
        if step_idx > 0
            && let Some(prev) = prev_context.filter(|p| !p.trim().is_empty())
        {
            let trimmed_prev: String = prev.chars().take(1200).collect();
            wire_prompt.push_str(&format!("\n\n[직전 단계 결과 참고]\n{trimmed_prev}"));
        }

        let task_id = Uuid::now_v7();
        let display_text = match &handoff_banner {
            Some(b) => format!("[{b} {}/{total}] {}", step_idx + 1, step.title),
            None => format!("[{active_name} {}/{total}] {}", step_idx + 1, step.title),
        };
        self.emit(session_id, Some(task_id), EventBody::TaskCreated { text: display_text }).map_err(db)?;
        self.dispatch_existing_task_turn(session_id, task_id, wire_prompt, None, false)
    }

    pub(in crate::engine) fn resume_employee_run_with_user_reply(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        text: String,
        new_staged_attachments: Vec<String>,
    ) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        let Some((
            schedule_id,
            employee_name,
            room_id,
            office_task_id,
            step_idx,
            total,
            step_title,
            step_prompt,
            all_attached_files,
        )) = self.employee_runs.get_mut(&session_id).map(|run| {
            run.awaiting_user_input = false;
            for path in new_staged_attachments {
                if !run.attached_files.iter().any(|existing| existing == &path) {
                    run.attached_files.push(path);
                }
            }
            let step_title =
                run.steps.get(run.current_step).map(|s| s.title.clone()).unwrap_or_else(|| "단계 실행".into());
            let step_prompt = run.steps.get(run.current_step).map(|s| s.prompt.clone()).unwrap_or_default();
            (
                run.schedule_id.clone(),
                run.employee_name.clone(),
                run.room_id.clone(),
                run.office_task_id.clone(),
                run.current_step,
                run.steps.len(),
                step_title,
                step_prompt,
                run.attached_files.clone(),
            )
        })
        else {
            return Err(err(ErrorCode::NotFound, "employee run not found"));
        };
        let _ = self.store.update_office_task_status(&office_task_id, OfficeTaskStatus::InProgress, None);
        let _ = self.store.mark_office_schedule_ran(&schedule_id, now_utc(), "in_progress", Some(&office_task_id));
        self.set_office_room_bubble(
            &room_id,
            OfficeRoomStatus::Working,
            format!("{employee_name}: {step_title} ({}/{total})", step_idx + 1),
        );
        let _ = self.emit_office_state();
        self.emit(session_id, Some(task_id), EventBody::TaskCreated { text: text.clone() }).map_err(db)?;
        let mut prompt = format!(
            "[소유자 수정·추가 지시 — {employee_name} {}/{total}: {step_title}]\n{text}\n\n\
             [현재 단계 기본 지침]\n{step_prompt}\n\n\
             위 사용자의 업데이트된 지시를 우선 반영해 이번 단계({step_title})를 마저 완료하거나, 추가 확인이 여전히 필요하면 마지막 줄에 `[PAO_NEED_USER_INPUT]`을 남겨 주세요.",
            step_idx + 1,
        );
        if let Some(attach_block) = attachments::format_staged_attachments_section(&all_attached_files) {
            prompt.push_str("\n\n");
            prompt.push_str(&attach_block);
        }
        self.dispatch_existing_task_turn(session_id, task_id, prompt, None, false)
    }

    pub(in crate::engine) fn advance_employee_run_on_turn_ended(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        ok: bool,
        error: Option<&str>,
    ) -> pao_store::Result<()> {
        if !self.employee_runs.contains_key(&session_id) {
            return Ok(());
        }
        if !ok {
            let reason = error.unwrap_or("단계 실행 실패").to_string();
            // Keep the employee paused at the failed step so switching provider/model
            // lets the user resume right from this step instead of restarting from 1/N.
            return self.pause_employee_run_on_session(session_id, &format!("단계 실패로 일시 중지됨: {reason}"));
        }

        let last_msg = self.last_message.get(&task_id).cloned().unwrap_or_default();
        if looks_like_employee_question(&last_msg) {
            let (emp_name, schedule_id, room_id, office_task_id) = {
                let run = self.employee_runs.get_mut(&session_id).expect("checked");
                run.awaiting_user_input = true;
                (run.employee_name.clone(), run.schedule_id.clone(), run.room_id.clone(), run.office_task_id.clone())
            };
            let _ = self.store.update_office_task_status(&office_task_id, OfficeTaskStatus::AwaitingReview, None);
            let _ =
                self.store.mark_office_schedule_ran(&schedule_id, now_utc(), "awaiting_review", Some(&office_task_id));
            self.set_office_room_bubble(
                &room_id,
                OfficeRoomStatus::AwaitingReview,
                format!("{emp_name}: 질문·결정 필요"),
            );
            let _ = self.store.append_office_feed(
                &room_id,
                "",
                &emp_name,
                &format!("{emp_name} 작업 중 질문/결정 필요"),
                "info",
            );
            let _ = self.emit_office_state();
            self.emit(
                session_id,
                Some(task_id),
                EventBody::SessionAlert {
                    kind: SessionAlertKind::NeedsInput,
                    title: format!("{emp_name} 질문·결정 필요"),
                    message: summarize_alert_text(&last_msg),
                    employee_id: Some(schedule_id),
                    room_id: Some(room_id),
                },
            )?;
            return Ok(());
        }

        enum StepOutcome {
            Next { emp_name: String, room_id: String, next_idx: usize, next_title: String, total: usize },
            Finished(EmployeeRun),
        }

        let outcome = {
            let run = self.employee_runs.get_mut(&session_id).expect("checked");
            if let Some(sub_id) = run.subtask_ids.get(run.current_step) {
                let _ = self.store.toggle_office_subtask(&run.office_task_id, sub_id, true);
            }
            run.current_step += 1;
            if run.current_step < run.steps.len() {
                let next_idx = run.current_step;
                let next_title = run.steps[next_idx].title.clone();
                StepOutcome::Next {
                    emp_name: run.employee_name.clone(),
                    room_id: run.room_id.clone(),
                    next_idx,
                    next_title,
                    total: run.steps.len(),
                }
            } else {
                StepOutcome::Finished(self.employee_runs.remove(&session_id).expect("checked"))
            }
        };

        match outcome {
            StepOutcome::Next { emp_name, room_id, next_idx, next_title, total } => {
                self.set_office_room_bubble(
                    &room_id,
                    OfficeRoomStatus::Working,
                    format!("{emp_name}: {next_title} ({}/{total})", next_idx + 1),
                );
                let _ = self.emit_office_state();
                if let Err(err_outcome) = self.start_employee_step_turn(session_id, next_idx) {
                    let reason = match err_outcome {
                        Outcome::Err { message, .. } => message,
                        Outcome::Ok { .. } => "next step launch failed".into(),
                    };
                    let _ = self.cleanup_employee_run_on_session(session_id, &reason);
                }
            }
            StepOutcome::Finished(run) => {
                self.record_employee_run_from_session(
                    session_id,
                    &run.schedule_id,
                    "completed",
                    run.steps.len() as u32,
                    run.steps.len() as u32,
                    None,
                );
                let _ = self.store.update_office_task_status(&run.office_task_id, OfficeTaskStatus::Done, None);
                let _ = self.store.mark_office_schedule_ran(
                    &run.schedule_id,
                    now_utc(),
                    "completed",
                    Some(&run.office_task_id),
                );
                if !self.room_has_other_active_work(&run.room_id, Some(session_id)) {
                    self.clear_office_room_bubble(&run.room_id);
                }
                let _ = self.store.append_office_feed(
                    &run.room_id,
                    "",
                    &run.employee_name,
                    &format!("{} 순차 업무 완료 ({}단계)", run.employee_name, run.steps.len()),
                    "info",
                );
                let _ = self.emit_office_state();
                let summary = if last_msg.trim().is_empty() {
                    format!("{}개의 하위작업을 모두 완료했습니다.", run.steps.len())
                } else {
                    summarize_alert_text(&last_msg)
                };
                self.emit(
                    session_id,
                    Some(task_id),
                    EventBody::SessionAlert {
                        kind: SessionAlertKind::Completed,
                        title: format!("{} 작업 완료", run.employee_name),
                        message: summary,
                        employee_id: Some(run.schedule_id),
                        room_id: Some(run.room_id),
                    },
                )?;
            }
        }
        Ok(())
    }

    pub(in crate::engine) fn notify_employee_approval_requested(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        tool_name: &str,
    ) -> pao_store::Result<()> {
        let Some((emp_name, schedule_id, room_id, office_task_id)) = self.employee_runs.get(&session_id).map(|run| {
            (run.employee_name.clone(), run.schedule_id.clone(), run.room_id.clone(), run.office_task_id.clone())
        }) else {
            return Ok(());
        };
        let _ = self.store.update_office_task_status(&office_task_id, OfficeTaskStatus::AwaitingReview, None);
        self.set_office_room_bubble(&room_id, OfficeRoomStatus::AwaitingReview, format!("{emp_name}: 승인 필요"));
        let _ = self.emit_office_state();
        self.emit(
            session_id,
            Some(task_id),
            EventBody::SessionAlert {
                kind: SessionAlertKind::NeedsApproval,
                title: format!("{emp_name} 승인 필요"),
                message: format!("도구 `{tool_name}` 실행 승인이 필요합니다."),
                employee_id: Some(schedule_id),
                room_id: Some(room_id),
            },
        )
    }

    /// Pauses an active employee run when the user clicks Stop ("중지"), keeping `EmployeeRun`
    /// alive in `awaiting_user_input` state so the user's next message resumes from the paused step.
    pub(in crate::engine) fn pause_employee_run_on_session(
        &mut self,
        session_id: SessionId,
        reason: &str,
    ) -> pao_store::Result<()> {
        let Some((emp_name, schedule_id, room_id, office_task_id, step_num, total, step_title)) =
            self.employee_runs.get_mut(&session_id).map(|run| {
                run.awaiting_user_input = true;
                let title =
                    run.steps.get(run.current_step).map(|s| s.title.clone()).unwrap_or_else(|| "현재 단계".into());
                (
                    run.employee_name.clone(),
                    run.schedule_id.clone(),
                    run.room_id.clone(),
                    run.office_task_id.clone(),
                    run.current_step + 1,
                    run.steps.len().max(1),
                    title,
                )
            })
        else {
            return Ok(());
        };
        let _ = self.store.update_office_task_status(&office_task_id, OfficeTaskStatus::OnHold, Some(reason));
        let _ = self.store.mark_office_schedule_ran(&schedule_id, now_utc(), "paused", Some(&office_task_id));
        self.set_office_room_bubble(
            &room_id,
            OfficeRoomStatus::AwaitingReview,
            format!("{emp_name}: 일시 중지 (새 지시 대기)"),
        );
        let _ = self.store.append_office_feed(
            &room_id,
            "",
            &emp_name,
            &format!("{emp_name} 일시 중지 ({step_num}/{total}: {step_title}) — 사용자 추가 지시 대기 중"),
            "info",
        );
        let _ = self.emit_office_state();
        self.emit(
            session_id,
            None,
            EventBody::AgentMessage {
                text: format!(
                    "작업을 일시 중지했습니다. 수정하거나 반영할 내용을 입력해 주시면 현재 단계({step_num}/{total}: {step_title})부터 업데이트된 지시에 맞춰 이어서 진행합니다."
                ),
            },
        )?;
        Ok(())
    }

    pub(in crate::engine) fn cleanup_employee_run_on_session(
        &mut self,
        session_id: SessionId,
        reason: &str,
    ) -> pao_store::Result<()> {
        let Some(run) = self.employee_runs.remove(&session_id) else {
            return Ok(());
        };
        self.record_employee_run_from_session(
            session_id,
            &run.schedule_id,
            "failed",
            run.current_step as u32,
            run.steps.len() as u32,
            Some(truncate_bubble(reason)),
        );
        let _ = self.store.update_office_task_status(&run.office_task_id, OfficeTaskStatus::OnHold, Some(reason));
        let _ = self.store.mark_office_schedule_ran(&run.schedule_id, now_utc(), "failed", Some(&run.office_task_id));
        if !self.room_has_other_active_work(&run.room_id, Some(session_id)) {
            self.clear_office_room_bubble(&run.room_id);
        }
        let _ = self.store.append_office_feed(
            &run.room_id,
            "",
            &run.employee_name,
            &format!("{} 작업 중단: {}", run.employee_name, truncate_bubble(reason)),
            "warn",
        );
        let _ = self.emit_office_state();
        self.emit(
            session_id,
            None,
            EventBody::SessionAlert {
                kind: SessionAlertKind::Failed,
                title: format!("{} 작업 중단", run.employee_name),
                message: truncate_bubble(reason),
                employee_id: Some(run.schedule_id),
                room_id: Some(run.room_id),
            },
        )
    }
}

pub(in crate::engine) struct EmployeeRun {
    pub(in crate::engine) schedule_id: String,
    pub(in crate::engine) employee_name: String,
    pub(in crate::engine) employee_manual: String,
    pub(in crate::engine) room_id: String,
    pub(in crate::engine) active_room_id: String,
    pub(in crate::engine) office_task_id: String,
    pub(in crate::engine) subtask_ids: Vec<String>,
    pub(in crate::engine) steps: Vec<EmployeeSubtaskWire>,
    pub(in crate::engine) current_step: usize,
    pub(in crate::engine) awaiting_user_input: bool,
    pub(in crate::engine) attached_files: Vec<String>,
}

fn summarize_alert_text(text: &str) -> String {
    let cleaned = text.replace("[PAO_NEED_USER_INPUT]", "");
    let compact = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = compact.chars().take(120).collect();
    if compact.chars().count() > 120 {
        out.push('…');
    }
    out
}

fn looks_like_employee_question(text: &str) -> bool {
    if text.contains("[PAO_NEED_USER_INPUT]") {
        return true;
    }
    let Some(last_line) = text.lines().map(str::trim).rfind(|l| !l.is_empty()) else {
        return false;
    };
    if !(last_line.ends_with('?') || last_line.ends_with('？')) {
        return false;
    }
    let lower = last_line.to_lowercase();
    if ["완료했습니다", "마쳤습니다", "끝났습니다"].iter().any(|done| lower.contains(done)) {
        return false;
    }
    [
        "선택해",
        "알려주",
        "확인해",
        "어떤",
        "할까요",
        "인가요",
        "주실래요",
        "원하시나요",
        "진행할까요",
        "please choose",
        "which",
        "confirm",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}
