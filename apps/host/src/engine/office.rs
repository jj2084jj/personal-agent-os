//! AI Office room management, task/subtask checklist sync, live room bubbles,
//! activity feed, and explicit recurring schedules (`UX-07`, `ORCH-14`).

use super::*;
use pao_store::{OfficeScheduleInput, WorkflowTaskUpsert};
use std::time::SystemTime;

fn now_utc() -> DateTime<Utc> {
    DateTime::<Utc>::from(SystemTime::now())
}

fn office_store_err(e: pao_store::Error) -> Outcome {
    match &e {
        pao_store::Error::ToSqlConversionFailure(inner) => {
            let msg = inner.to_string();
            if msg.contains("not found") { err(ErrorCode::NotFound, msg) } else { err(ErrorCode::BadRequest, msg) }
        }
        _ => err(ErrorCode::Internal, e.to_string()),
    }
}

fn truncate_bubble(text: &str) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = clean.chars().take(60).collect();
    if clean.chars().count() > 60 {
        out.push('…');
    }
    out
}

fn task_status_label(status: OfficeTaskStatus) -> &'static str {
    match status {
        OfficeTaskStatus::InProgress => "진행 중",
        OfficeTaskStatus::AwaitingReview => "검수 대기",
        OfficeTaskStatus::OnHold => "보류",
        OfficeTaskStatus::Done => "완료",
    }
}

fn verify_real_dir(path: &Path) -> Result<(), Outcome> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| err(ErrorCode::Internal, format!("schedule workspace metadata: {e}")))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(err(
            ErrorCode::BadRequest,
            format!("schedule workspace `{}` must be a real directory, not a symlink", path.display()),
        ));
    }
    Ok(())
}

fn load_team_guideline_from_base(base_dir: &Path, room_name: &str) -> Option<String> {
    let clean = room_name.trim();
    if clean.is_empty() || clean.contains('/') || clean.contains('\\') || clean.contains("..") {
        return None;
    }
    let readme_path = base_dir.join("ai-company").join(clean).join("readme.md");
    let meta = std::fs::symlink_metadata(&readme_path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() || meta.len() > 16 * 1024 {
        return None;
    }
    let text = std::fs::read_to_string(&readme_path).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn enrich_prompt_with_team_guideline(room_name: &str, prompt: &str) -> String {
    let cwd = std::env::current_dir().ok();
    let guideline = cwd.as_deref().and_then(|dir| load_team_guideline_from_base(dir, room_name));
    match guideline {
        Some(text) => format!("[소속 팀 지침 (ai-company/{}/readme.md)]\n{text}\n\n{prompt}", room_name.trim()),
        None => prompt.to_string(),
    }
}

impl Engine {
    pub(super) fn can_manage_office_scope(&self, scope: &OwnershipScope) -> bool {
        match scope {
            OwnershipScope::Owner => true,
            OwnershipScope::Device { device_id, .. } => {
                crate::devices::office_access(&self.cfg.data_dir, device_id).can_manage()
            }
        }
    }

    pub(super) fn resolve_runtime_role_id(&self, skill_or_role: Option<&str>, room_id: &str) -> String {
        if let Some(id) = skill_or_role.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(profile) = self.resolve_runtime_profile(id) {
                return profile.id.clone();
            }
            return "blog-pm".to_string();
        }
        match room_id.trim() {
            "blog" | "blog-room" => "blog-pm".to_string(),
            "browser" | "browser-room" => "browser-operator".to_string(),
            "review" | "review-room" => "blog-evaluator".to_string(),
            _ => "blog-pm".to_string(),
        }
    }

    /// Builds a Runtime-plane workflow step chain whose `role_id`s strictly match each step's
    /// required tools (preventing `blog-pm` / `allowed_tools` mismatches across schedules and chat triggers).
    pub(super) fn build_office_workflow_steps(
        &self,
        title: &str,
        prompt: &str,
        representative_skill: Option<&str>,
        room_id: &str,
        profile_id: Option<&str>,
        agent: AgentKind,
    ) -> Vec<StepSpec> {
        let rep = representative_skill.map(str::trim).filter(|s| !s.is_empty());
        let room = room_id.trim();
        let make_step =
            |id: &str, step_prompt: String, depends_on: Vec<String>, role_id: String, tier: ModelTier| StepSpec {
                id: id.to_string(),
                prompt: step_prompt,
                depends_on,
                isolate: false,
                timeout_secs: Some(super::workflow::DEFAULT_STEP_TIMEOUT_SECS),
                role_id: Some(role_id),
                profile_id: profile_id.map(str::to_string),
                model: profile_id.map(|pid| self.resolve_model_for_tier(pid, agent, tier)),
                agent: Some(agent),
            };

        if matches!(rep, Some("naver-blog" | "tistory-blog")) || (rep.is_none() && matches!(room, "blog-room" | "blog"))
        {
            let channel_skill = match rep {
                Some("tistory-blog") => "tistory-blog",
                _ => "naver-blog",
            };
            let collect_prompt = format!(
                "[작업: {title} — 1/3 자료·현황 수집]\n{prompt}\n\n\
                 필요 시 `mcp__pao__skill_load`로 `browser-operator` 스킬을 로드한 뒤, \
                 열린 브라우저 에디터·사진·메모·체험단/캠페인 가이드·장소 정보를 `mcp__pao__browser_snapshot`·`mcp__pao__browser_screenshot` 등으로 확인하세요. \
                 확인된 사실, 필수 가이드 조건, 이미지 목록과 배치 힌트만 근거와 함께 간결하게 요약 보고하세요. \
                 확인되지 않은 정보는 추측하지 말고 누락 사항을 명시하세요."
            );
            let write_prompt = format!(
                "[작업: {title} — 2/3 초안 작성]\n{prompt}\n\n\
                 필요 시 `mcp__pao__skill_load`로 `blog-writer` 스킬을 로드한 뒤, \
                 앞 단계(`collect-context`)에서 확인된 사실과 사용자 지침만 근거로 완성도 높은 블로그 초안(제목·본문·사진 배치 안내·태그)을 작성하세요. \
                 모든 사실 주장은 확인된 근거에 연결하고, 출처 없는 추측이나 과장은 금지합니다."
            );
            let save_prompt = format!(
                "[작업: {title} — 3/3 임시저장 및 검수 요약]\n{prompt}\n\n\
                 필요 시 `mcp__pao__skill_load`로 `{channel_skill}` 스킬을 로드한 뒤, \
                 앞 단계(`write-draft`) 초안을 `mcp__pao__blog_draft_save`로 임시저장하고 `mcp__pao__blog_draft_read`로 재조회 검증하세요.\n\
                 [안전 규칙] 초안 임시저장 및 검증까지만 진행하세요. \
                 최종 외부 발행(mcp__pao__blog_publish)은 절대 자동 실행하지 말고, \
                 사용자 검수 대기 상태로 결과와 확인 포인트를 요약 보고하세요."
            );
            return vec![
                make_step(
                    "collect-context",
                    collect_prompt,
                    Vec::new(),
                    "browser-operator".into(),
                    ModelTier::Balanced,
                ),
                make_step(
                    "write-draft",
                    write_prompt,
                    vec!["collect-context".into()],
                    "blog-writer".into(),
                    ModelTier::Balanced,
                ),
                make_step(
                    "save-draft",
                    save_prompt,
                    vec!["write-draft".into()],
                    "channel-editor".into(),
                    ModelTier::Balanced,
                ),
            ];
        }

        if matches!(rep, Some("browser-operator")) || (rep.is_none() && matches!(room, "browser-room" | "browser")) {
            let browser_prompt = format!(
                "[작업: {title}]\n{prompt}\n\n\
                 필요 시 `mcp__pao__skill_load`로 `browser-operator` 스킬을 로드한 뒤 요청된 브라우저 확인·작업을 수행하세요. \
                 [안전 규칙] 외부 최종 발행(mcp__pao__blog_publish)은 자동 실행하지 말고 사용자 확인이 필요하면 중단 후 원인과 선택지를 보고하세요."
            );
            return vec![make_step(
                "browser-task",
                browser_prompt,
                Vec::new(),
                "browser-operator".into(),
                ModelTier::Balanced,
            )];
        }

        let role_id = self.resolve_runtime_role_id(rep, room);
        let (_, tier) = workflow::workflow_step_role_meta(&role_id);
        let step_prompt = format!(
            "[작업: {title}]\n{prompt}\n\n\
             [안전 규칙] 초안 작성 및 임시저장까지만 준비하세요. \
             최종 외부 발행(mcp__pao__blog_publish)은 절대 실행하지 말고, \
             사용자 검수 대기 상태로 요약 보고하세요."
        );
        vec![make_step("prepare-draft", step_prompt, Vec::new(), role_id, tier)]
    }
    pub(super) fn ensure_office_rooms_seeded(&mut self) -> pao_store::Result<()> {
        let infos = skill_infos_from_registry(&self.skills);
        self.store.ensure_default_office_rooms(&infos)
    }

    pub(super) fn office_snapshot(&mut self) -> pao_store::Result<OfficeSnapshotWire> {
        self.ensure_office_rooms_seeded()?;
        let mut snapshot = self.store.office_snapshot(&self.office_bubbles)?;
        for (&sid, run) in &self.employee_runs {
            if let Some(sched) = snapshot.schedules.iter_mut().find(|s| s.id == run.schedule_id) {
                let total = run.steps.len() as u32;
                let completed = (run.current_step.min(run.steps.len())) as u32;
                sched.is_running = true;
                sched.total_steps = total;
                sched.completed_steps = completed;
                sched.active_session_id = Some(sid);
                sched.active_step_title = run.steps.get(run.current_step).map(|s| s.title.clone());
            }
        }
        Ok(snapshot)
    }

    fn is_schedule_running(&self, schedule_id: &str) -> bool {
        self.workflows.values().any(|run| !run.finished && run.scheduled_by.as_deref() == Some(schedule_id))
            || self.employee_runs.values().any(|run| run.schedule_id == schedule_id)
    }

    fn room_has_other_active_work(&self, room_id: &str, ignore_session: Option<SessionId>) -> bool {
        self.workflows.values().any(|run| !run.finished && run.office_room_id.as_deref() == Some(room_id))
            || self.employee_runs.iter().any(|(&sid, run)| Some(sid) != ignore_session && run.room_id == room_id)
    }

    /// Sends a live-only event (`seq: 0`) over the broadcast channel without appending to `events.db`.
    pub(super) fn broadcast_live_event(&self, body: EventBody) {
        let ev = Event { id: Uuid::now_v7(), seq: 0, at: now_ms(), session_id: Uuid::nil(), task_id: None, body };
        let _ = self.live.send(HostMsg::Event(ev));
    }

    pub(super) fn emit_office_state(&mut self) -> pao_store::Result<OfficeSnapshotWire> {
        let snapshot = self.office_snapshot()?;
        // Live-only broadcast (`seq: 0`): AI Office tables are already durable in SQLite,
        // so do not bloat the append-only `events` table with full snapshot blobs.
        self.broadcast_live_event(EventBody::OfficeStateUpdated { snapshot: snapshot.clone() });
        Ok(snapshot)
    }

    pub(super) fn set_office_room_bubble(
        &mut self,
        room_id: &str,
        status: OfficeRoomStatus,
        bubble: impl Into<String>,
    ) {
        self.office_bubbles.insert(room_id.to_string(), (status, truncate_bubble(&bubble.into())));
    }

    pub(super) fn clear_office_room_bubble(&mut self, room_id: &str) {
        self.office_bubbles.remove(room_id);
    }

    pub(super) fn resolve_office_room_for_workflow(&self, spec: &WorkflowSpec) -> Option<String> {
        if let Some(room) = spec.office_room_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(room.to_string());
        }
        if let Some(skill_id) = detect_required_skill_for_prompt(&spec.name, &self.skills)
            && let Some(room) = self.skills.skills.get(&skill_id).and_then(|s| s.manifest.default_room.as_deref())
        {
            return Some(room.to_string());
        }
        for step in &spec.steps {
            if let Some(role) = step.role_id.as_deref()
                && let Some(room) = self.skills.skills.get(role).and_then(|s| s.manifest.default_room.as_deref())
            {
                return Some(room.to_string());
            }
            if let Some(skill_id) = detect_required_skill_for_prompt(&step.prompt, &self.skills)
                && let Some(room) = self.skills.skills.get(&skill_id).and_then(|s| s.manifest.default_room.as_deref())
            {
                return Some(room.to_string());
            }
        }
        None
    }

    pub(super) fn handle_office_command(&mut self, cmd: Command, scope: &OwnershipScope) -> Res {
        if !self.can_manage_office_scope(scope) {
            return Err(err(ErrorCode::Unauthorized, "AI Office manage permission required"));
        }
        let actor = match scope {
            OwnershipScope::Owner => "owner",
            OwnershipScope::Device { device_id, .. } => device_id.as_str(),
        };
        self.ensure_office_rooms_seeded().map_err(office_store_err)?;

        match cmd {
            Command::SaveOfficeRoom { room_id, name, description, avatar_key, skill_ids } => {
                let room = self
                    .store
                    .save_office_room(room_id.as_deref(), &name, &description, &avatar_key, &skill_ids)
                    .map_err(office_store_err)?;
                let _ = self.store.append_office_feed(
                    &room.id,
                    &room.name,
                    actor,
                    &format!("방 설정 저장: {}", room.name),
                    "info",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::DeleteOfficeRoom { room_id } => {
                let prev_name =
                    self.store.get_office_room(&room_id).map_err(office_store_err)?.map(|r| r.name).unwrap_or_default();
                let deleted = self.store.delete_office_room(&room_id).map_err(office_store_err)?;
                if !deleted {
                    return Err(err(ErrorCode::NotFound, format!("office room not found: {room_id}")));
                }
                self.clear_office_room_bubble(&room_id);
                let label = if prev_name.is_empty() { room_id.as_str() } else { prev_name.as_str() };
                let _ = self.store.append_office_feed(&room_id, label, actor, &format!("방 삭제: {label}"), "info");
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::CreateOfficeTask { room_id, title, summary } => {
                let task =
                    self.store.create_office_task(&room_id, &title, &summary, None, None).map_err(office_store_err)?;
                let _ = self.store.append_office_feed(
                    &task.room_id,
                    "",
                    actor,
                    &format!("작업 추가: {}", task.title),
                    "info",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::UpdateOfficeTaskStatus { task_id, status } => {
                let Some(task) =
                    self.store.update_office_task_status(&task_id, status, None).map_err(office_store_err)?
                else {
                    return Err(err(ErrorCode::NotFound, format!("office task not found: {task_id}")));
                };
                if matches!(status, OfficeTaskStatus::Done | OfficeTaskStatus::OnHold) {
                    self.clear_office_room_bubble(&task.room_id);
                }
                let _ = self.store.append_office_feed(
                    &task.room_id,
                    "",
                    actor,
                    &format!("작업 상태 변경: {} ({})", task.title, task_status_label(status)),
                    "info",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::AddOfficeSubtask { task_id, title, assignee } => {
                let room_id = self
                    .store
                    .get_office_task(&task_id)
                    .map_err(office_store_err)?
                    .map(|t| t.room_id)
                    .ok_or_else(|| err(ErrorCode::NotFound, format!("office task not found: {task_id}")))?;
                let sub = self.store.add_office_subtask(&task_id, &title, &assignee).map_err(office_store_err)?;
                let _ = self.store.append_office_feed(
                    &room_id,
                    "",
                    actor,
                    &format!("하위 작업 추가: {}", sub.title),
                    "info",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::ToggleOfficeSubtask { task_id, subtask_id, done } => {
                let room_id = self
                    .store
                    .get_office_task(&task_id)
                    .map_err(office_store_err)?
                    .map(|t| t.room_id)
                    .unwrap_or_default();
                let Some(sub) =
                    self.store.toggle_office_subtask(&task_id, &subtask_id, done).map_err(office_store_err)?
                else {
                    return Err(err(ErrorCode::NotFound, format!("office subtask not found: {subtask_id}")));
                };
                let state_text = if done { "완료" } else { "미완료로 되돌림" };
                let _ = self.store.append_office_feed(
                    &room_id,
                    "",
                    actor,
                    &format!("하위 작업 {state_text}: {}", sub.title),
                    "info",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::DeleteOfficeSubtask { task_id, subtask_id } => {
                let room_id = self
                    .store
                    .get_office_task(&task_id)
                    .map_err(office_store_err)?
                    .map(|t| t.room_id)
                    .unwrap_or_default();
                let deleted = self.store.delete_office_subtask(&task_id, &subtask_id).map_err(office_store_err)?;
                if !deleted {
                    return Err(err(ErrorCode::NotFound, format!("office subtask not found: {subtask_id}")));
                }
                let _ = self.store.append_office_feed(&room_id, "", actor, "하위 작업 삭제", "info");
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::SaveOfficeSchedule {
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
                if let Some(skill_id) = representative_skill.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let is_installed = self.skills.skills.contains_key(skill_id);
                    let is_runtime_skill = self
                        .agent_registry
                        .find_by_skill(skill_id)
                        .into_iter()
                        .any(|p| p.plane == pao_core::orchestration::AgentPlane::Runtime);
                    if !is_installed || !is_runtime_skill {
                        return Err(err(
                            ErrorCode::BadRequest,
                            format!("invalid or unauthorized representative_skill `{skill_id}`"),
                        ));
                    }
                }
                let sched = self
                    .store
                    .save_office_schedule(
                        &OfficeScheduleInput {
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
                        },
                        now_utc(),
                    )
                    .map_err(office_store_err)?;
                let _ = self.store.append_office_feed(
                    &sched.room_id,
                    "",
                    actor,
                    &format!("직원/정기 작업 저장: {} ({})", sched.name, sched.cron_expr),
                    "info",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::DeleteOfficeSchedule { schedule_id } => {
                let room_id = self
                    .store
                    .get_office_schedule(&schedule_id)
                    .map_err(office_store_err)?
                    .map(|s| s.room_id)
                    .unwrap_or_default();
                let deleted = self.store.delete_office_schedule(&schedule_id).map_err(office_store_err)?;
                if !deleted {
                    return Err(err(ErrorCode::NotFound, format!("office schedule not found: {schedule_id}")));
                }
                let _ = self.store.append_office_feed(&room_id, "", actor, "정기 작업 삭제", "info");
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::RunOfficeScheduleNow { schedule_id } => {
                let Some(sched) = self.store.get_office_schedule(&schedule_id).map_err(office_store_err)? else {
                    return Err(err(ErrorCode::NotFound, format!("office schedule not found: {schedule_id}")));
                };
                if self.is_schedule_running(&sched.id) {
                    return Err(err(
                        ErrorCode::InvalidState,
                        format!("office schedule `{}` is already running", sched.id),
                    ));
                }
                // Remote Manage devices are capped to 1 active scheduled workflow at a time to prevent cost fan-out.
                if matches!(scope, OwnershipScope::Device { .. })
                    && (self.workflows.values().any(|run| !run.finished && run.scheduled_by.is_some())
                        || !self.employee_runs.is_empty())
                {
                    return Err(err(
                        ErrorCode::InvalidState,
                        "another scheduled AI Office workflow is already running",
                    ));
                }
                let _ = self.store.append_office_feed(
                    &sched.room_id,
                    "",
                    actor,
                    &format!("직원/정기 작업 즉시 실행: {}", sched.name),
                    "info",
                );
                self.trigger_office_schedule(sched)
            }
            _ => unreachable!("non-office command routed to handle_office_command"),
        }
    }

    /// Runs ONLY explicitly registered schedules with `enabled == true` and `next_run_at <= now_utc()` (`ORCH-14`).
    /// When no schedules are enabled/due, performs ZERO workflow starts, ZERO session spawns, and ZERO LLM calls.
    pub(super) fn run_due_office_schedules(&mut self) -> pao_store::Result<()> {
        let due = self.store.due_office_schedules(now_utc())?;
        if due.is_empty() {
            return Ok(());
        }
        for sched in due {
            if self.is_schedule_running(&sched.id) {
                continue;
            }
            if let Err(outcome) = self.trigger_office_schedule(sched.clone()) {
                tracing::warn!(schedule_id = %sched.id, ?outcome, "due office schedule failed to launch");
            }
        }
        Ok(())
    }

    pub(super) fn trigger_office_schedule(&mut self, schedule: OfficeScheduleWire) -> Res {
        self.ensure_office_rooms_seeded().map_err(office_store_err)?;
        if !schedule.subtasks.is_empty() {
            return self.trigger_employee_subtask_run(schedule);
        }
        let workspace = match self.resolve_schedule_workspace(&schedule.id) {
            Ok(ws) => ws,
            Err(outcome) => {
                // Advance `next_run_at` so `Msg::Tick` never spins in a 200ms retry loop.
                let _ = self.store.mark_office_schedule_ran(&schedule.id, now_utc(), "failed", None);
                let _ = self.store.append_office_feed(
                    &schedule.room_id,
                    "",
                    "scheduler",
                    &format!("정기 작업 워크스페이스 준비 실패: {}", schedule.name),
                    "warn",
                );
                let _ = self.emit_office_state();
                return Err(outcome);
            }
        };
        let room_name =
            self.store.get_office_room(&schedule.room_id).ok().flatten().map(|r| r.name).unwrap_or_default();
        let effective_prompt = enrich_prompt_with_team_guideline(&room_name, &schedule.prompt);
        let steps = self.build_office_workflow_steps(
            &schedule.name,
            &effective_prompt,
            schedule.representative_skill.as_deref(),
            &schedule.room_id,
            None,
            AgentKind::Claude,
        );
        let spec = WorkflowSpec {
            name: schedule.name.clone(),
            workspace,
            steps,
            max_parallel: 1,
            budget_usd: self.cfg.task_budget_usd.or(Some(2.0)),
            model: None,
            agent: AgentKind::Claude,
            parent_session_id: None,
            batch_approved: false,
            office_room_id: Some(schedule.room_id.clone()),
            office_task_id: None,
        };

        match self.start_workflow_with_schedule(spec, OwnershipScope::Owner, Some(schedule.id.clone())) {
            Ok(outcome) => {
                let wf_id = match &outcome {
                    Outcome::Ok { session_id: Some(id), .. } => Some(*id),
                    _ => None,
                };
                let task_id = wf_id.and_then(|id| self.workflows.get(&id).and_then(|r| r.office_task_id.clone()));
                let _ = self.store.mark_office_schedule_ran(&schedule.id, now_utc(), "in_progress", task_id.as_deref());
                let _ = self.store.append_office_feed(
                    &schedule.room_id,
                    "",
                    "scheduler",
                    &format!("정기 작업 실행: {}", schedule.name),
                    "info",
                );
                let _ = self.emit_office_state();
                Ok(outcome)
            }
            Err(outcome) => {
                let _ = self.store.mark_office_schedule_ran(&schedule.id, now_utc(), "failed", None);
                let _ = self.store.append_office_feed(
                    &schedule.room_id,
                    "",
                    "scheduler",
                    &format!("정기 작업 실행 실패: {}", schedule.name),
                    "warn",
                );
                let _ = self.emit_office_state();
                Err(outcome)
            }
        }
    }

    fn resolve_schedule_workspace(&self, schedule_id: &str) -> Result<PathBuf, Outcome> {
        let safe_id: String = schedule_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
            .take(64)
            .collect();
        let root = std::env::temp_dir().join("pao-office-schedules");
        if std::fs::symlink_metadata(&root).is_ok() {
            verify_real_dir(&root)?;
        }
        let dir = root.join(if safe_id.is_empty() { "default".to_string() } else { safe_id });
        if std::fs::symlink_metadata(&dir).is_ok() {
            verify_real_dir(&dir)?;
        }
        std::fs::create_dir_all(&dir).map_err(|e| err(ErrorCode::Internal, format!("schedule workspace: {e}")))?;
        verify_real_dir(&root)?;
        verify_real_dir(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| err(ErrorCode::Internal, format!("schedule workspace root permissions: {e}")))?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| err(ErrorCode::Internal, format!("schedule workspace permissions: {e}")))?;
        }
        let canon = dir.canonicalize().map_err(|e| err(ErrorCode::Internal, format!("schedule workspace: {e}")))?;
        if is_forbidden_host_data_path(&canon, &self.cfg.data_dir) {
            return Err(err(ErrorCode::BadRequest, "schedule workspace cannot be inside host data dir"));
        }
        Ok(canon)
    }

    pub(super) fn sync_workflow_office_started(
        &mut self,
        wf_id: WorkflowId,
        room_id: &str,
        spec: &WorkflowSpec,
    ) -> pao_store::Result<Option<String>> {
        self.ensure_office_rooms_seeded()?;
        if self.store.get_office_room(room_id)?.is_none() {
            return Ok(None);
        }
        let task = self.store.upsert_workflow_office_task(&WorkflowTaskUpsert {
            workflow_id: wf_id,
            room_id: room_id.to_string(),
            title: spec.name.clone(),
            status: OfficeTaskStatus::InProgress,
            session_id: spec.parent_session_id,
            summary: format!("워크플로 시작 ({}단계)", spec.steps.len()),
            artifact_ids: Vec::new(),
        })?;
        self.set_office_room_bubble(room_id, OfficeRoomStatus::Working, format!("{} 진행 중", spec.name));
        let _ =
            self.store.append_office_feed(room_id, "", "workflow", &format!("워크플로 시작: {}", spec.name), "info");
        self.emit_office_state()?;
        Ok(Some(task.id))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync_workflow_office_step(
        &mut self,
        wf_id: WorkflowId,
        room_id: &str,
        title: &str,
        step_id: &str,
        state: &StepState,
        session_id: Option<SessionId>,
        summary: Option<&str>,
        artifact_ids: &[String],
    ) -> pao_store::Result<()> {
        if self.store.get_office_room(room_id)?.is_none() {
            return Ok(());
        }
        match state {
            StepState::Running { .. } => {
                self.set_office_room_bubble(room_id, OfficeRoomStatus::Working, format!("단계 `{step_id}` 진행 중"));
                let _ = self.store.append_office_feed(
                    room_id,
                    "",
                    "workflow",
                    &format!("{title}: 단계 `{step_id}` 실행 중"),
                    "info",
                );
            }
            StepState::Done => {
                let text = summary.unwrap_or("단계 완료");
                let _ = self.store.upsert_workflow_office_task(&WorkflowTaskUpsert {
                    workflow_id: wf_id,
                    room_id: room_id.to_string(),
                    title: title.to_string(),
                    status: OfficeTaskStatus::InProgress,
                    session_id,
                    summary: text.to_string(),
                    artifact_ids: artifact_ids.to_vec(),
                });
                self.set_office_room_bubble(room_id, OfficeRoomStatus::Working, format!("단계 `{step_id}` 완료"));
                let _ = self.store.append_office_feed(
                    room_id,
                    "",
                    "workflow",
                    &format!("{title}: 단계 `{step_id}` 완료"),
                    "info",
                );
            }
            StepState::Failed { reason } => {
                self.set_office_room_bubble(room_id, OfficeRoomStatus::Blocked, format!("단계 `{step_id}` 실패"));
                let _ = self.store.append_office_feed(
                    room_id,
                    "",
                    "workflow",
                    &format!("{title}: 단계 `{step_id}` 실패 ({reason})"),
                    "warn",
                );
            }
            StepState::Pending | StepState::Skipped { .. } => return Ok(()),
        }
        self.emit_office_state()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync_workflow_office_finished(
        &mut self,
        wf_id: WorkflowId,
        room_id: &str,
        title: &str,
        ok: bool,
        awaiting_review: bool,
        session_id: Option<SessionId>,
        summary: &str,
        artifact_ids: &[String],
        scheduled_by: Option<&str>,
    ) -> pao_store::Result<()> {
        if self.store.get_office_room(room_id)?.is_none() {
            return Ok(());
        }
        let status = if !ok {
            OfficeTaskStatus::OnHold
        } else if awaiting_review {
            OfficeTaskStatus::AwaitingReview
        } else {
            OfficeTaskStatus::Done
        };
        let task = self.store.upsert_workflow_office_task(&WorkflowTaskUpsert {
            workflow_id: wf_id,
            room_id: room_id.to_string(),
            title: title.to_string(),
            status,
            session_id,
            summary: summary.to_string(),
            artifact_ids: artifact_ids.to_vec(),
        })?;
        if let Some(sched_id) = scheduled_by {
            let sched_status = if ok { "awaiting_review" } else { "failed" };
            let _ = self.store.mark_office_schedule_ran(sched_id, now_utc(), sched_status, Some(&task.id));
        }
        if !ok {
            self.set_office_room_bubble(room_id, OfficeRoomStatus::Blocked, format!("{title} 확인 필요"));
            let _ =
                self.store.append_office_feed(room_id, "", "workflow", &format!("워크플로 중단/실패: {title}"), "warn");
        } else if awaiting_review {
            self.set_office_room_bubble(room_id, OfficeRoomStatus::AwaitingReview, format!("{title} 검수 대기"));
            let _ = self.store.append_office_feed(
                room_id,
                "",
                "workflow",
                &format!("검수 대기 준비 완료: {title}"),
                "info",
            );
        } else {
            self.clear_office_room_bubble(room_id);
            let _ = self.store.append_office_feed(room_id, "", "workflow", &format!("워크플로 완료: {title}"), "info");
        }
        self.emit_office_state()?;
        Ok(())
    }

    fn select_employee_agent(&mut self) -> AgentKind {
        apply_provider_approvals(&self.cfg.data_dir, &mut self.providers);
        let has_bin = |path: &Path| {
            let raw = path.to_string_lossy();
            path.is_file() || pao_agents::probe::binary_exists_in_path(&raw)
        };
        if has_bin(&self.cfg.claude_bin) {
            return AgentKind::Claude;
        }
        if has_bin(&self.cfg.agy_bin)
            && self
                .providers
                .get("agy-cli")
                .is_some_and(|p| p.enabled && matches!(p.rollout_stage, pao_agents::RolloutStage::Full))
        {
            return AgentKind::Agy;
        }
        if has_bin(&self.cfg.codex_bin)
            && self
                .providers
                .get("codex-cli")
                .is_some_and(|p| p.enabled && matches!(p.rollout_stage, pao_agents::RolloutStage::Full))
        {
            return AgentKind::Codex;
        }
        AgentKind::Claude
    }

    fn trigger_employee_subtask_run(&mut self, schedule: OfficeScheduleWire) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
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

        let agent = self.select_employee_agent();
        let emp_sid = Uuid::now_v7();
        self.record_owner(emp_sid, OwnershipScope::Owner);
        self.emit(
            emp_sid,
            None,
            EventBody::SessionCreated {
                agent,
                model: None,
                workspace,
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: Some(schedule.room_id.clone()),
            },
        )
        .map_err(db)?;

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

        self.employee_runs.insert(
            emp_sid,
            EmployeeRun {
                schedule_id: schedule.id.clone(),
                employee_name: schedule.name.clone(),
                room_id: schedule.room_id.clone(),
                office_task_id: office_task.id.clone(),
                subtask_ids,
                steps: schedule.subtasks.clone(),
                current_step: 0,
                awaiting_user_input: false,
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

    fn start_employee_step_turn(&mut self, session_id: SessionId, step_idx: usize) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        let Some((emp_name, room_id, step, total, prev_context)) =
            self.employee_runs.get(&session_id).and_then(|run| {
                let step = run.steps.get(step_idx)?.clone();
                let prev_task = self.sessions.get(&session_id).and_then(|s| s.current_task);
                let prev = prev_task.and_then(|t| self.last_message.get(&t).cloned());
                Some((run.employee_name.clone(), run.room_id.clone(), step, run.steps.len(), prev))
            })
        else {
            return Err(err(ErrorCode::NotFound, "employee run or step not found"));
        };

        self.validate_session_ready_for_task(session_id)?;
        let room_name = self.store.get_office_room(&room_id).ok().flatten().map(|r| r.name).unwrap_or_default();
        let body = enrich_prompt_with_team_guideline(&room_name, &step.prompt);
        let mut wire_prompt = format!(
            "[AI 직원 순차 업무: {emp_name} — {}/{total}: {}]\n{body}\n\n\
             [실행 규칙]\n\
             - 이번 단계({}/{total})만 완료하고 결과를 간결히 보고하세요.\n\
             - 진행을 위해 소유자의 답변·선택·결정이 꼭 필요하면 임의로 추측하지 말고 질문과 선택지를 작성한 뒤 응답 마지막 줄에 `[PAO_NEED_USER_INPUT]` 표식을 남기세요.\n\
             - 최종 외부 발행(mcp__pao__blog_publish)은 절대 자동 실행하지 마세요.",
            step_idx + 1,
            step.title,
            step_idx + 1,
        );
        if step_idx > 0
            && let Some(prev) = prev_context.filter(|p| !p.trim().is_empty())
        {
            let trimmed_prev: String = prev.chars().take(1200).collect();
            wire_prompt.push_str(&format!("\n\n[직전 단계 결과 참고]\n{trimmed_prev}"));
        }

        let task_id = Uuid::now_v7();
        let display_text = format!("[{emp_name} {}/{total}] {}", step_idx + 1, step.title);
        self.emit(session_id, Some(task_id), EventBody::TaskCreated { text: display_text }).map_err(db)?;
        self.dispatch_existing_task_turn(session_id, task_id, wire_prompt, None, false)
    }

    pub(super) fn resume_employee_run_with_user_reply(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        text: String,
    ) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        let Some((schedule_id, employee_name, room_id, office_task_id, step_idx, total, step_title)) =
            self.employee_runs.get_mut(&session_id).map(|run| {
                run.awaiting_user_input = false;
                let step_title =
                    run.steps.get(run.current_step).map(|s| s.title.clone()).unwrap_or_else(|| "단계 실행".into());
                (
                    run.schedule_id.clone(),
                    run.employee_name.clone(),
                    run.room_id.clone(),
                    run.office_task_id.clone(),
                    run.current_step,
                    run.steps.len(),
                    step_title,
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
        let prompt = format!(
            "[소유자 답변 — {employee_name} {}/{total}: {step_title}]\n{text}\n\n\
             위 답변을 반영해 이번 단계({step_title})를 마저 완료하거나, 추가 확인이 여전히 필요하면 마지막 줄에 `[PAO_NEED_USER_INPUT]`을 남겨 주세요.",
            step_idx + 1,
        );
        self.dispatch_existing_task_turn(session_id, task_id, prompt, None, false)
    }

    pub(super) fn advance_employee_run_on_turn_ended(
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
            return self.cleanup_employee_run_on_session(session_id, &reason);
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

    pub(super) fn notify_employee_approval_requested(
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

    pub(super) fn cleanup_employee_run_on_session(
        &mut self,
        session_id: SessionId,
        reason: &str,
    ) -> pao_store::Result<()> {
        let Some(run) = self.employee_runs.remove(&session_id) else {
            return Ok(());
        };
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

    pub(super) fn spawn_compress_session_for_employee(
        &mut self,
        session_id: SessionId,
        scope: &OwnershipScope,
        reply: oneshot::Sender<Result<QueryResult, String>>,
    ) {
        if !self.has_access(scope, session_id) {
            let _ = reply.send(Err("session belongs to another principal".into()));
            return;
        }
        if !self.can_manage_office_scope(scope) {
            let _ = reply.send(Err("AI Office manage permission required".into()));
            return;
        }
        let Some(sess) = self.sessions.get(&session_id) else {
            let _ = reply.send(Err("no such session".into()));
            return;
        };
        let session_agent = sess.agent;
        let turns = collect_session_turns_for_compression(&self.store, session_id);
        let cli_runner = if session_agent == AgentKind::Mock { None } else { self.resolve_compression_cli_runner() };

        tokio::spawn(async move {
            let draft = if let Some((bin, argv_prefix, parse_kind)) = cli_runner
                && !turns.is_empty()
                && let Some(ai_draft) = try_ai_compress_session(&bin, &argv_prefix, parse_kind, &turns).await
            {
                ai_draft
            } else {
                compress_conversation_locally(&turns)
            };
            let _ = reply.send(Ok(draft));
        });
    }

    fn resolve_compression_cli_runner(&mut self) -> Option<(PathBuf, Vec<String>, RuntimeKind)> {
        apply_provider_approvals(&self.cfg.data_dir, &mut self.providers);
        let candidates = [
            ("claude-cli", self.cfg.claude_bin.clone(), RuntimeKind::ClaudeCli, ModelTier::Fast),
            ("agy-cli", self.cfg.agy_bin.clone(), RuntimeKind::AgyCli, ModelTier::Fast),
            ("codex-cli", self.cfg.codex_bin.clone(), RuntimeKind::CodexCli, ModelTier::Fast),
        ];
        for (pid, bin, runtime, tier) in candidates {
            let Some(profile) = self.providers.get(pid) else { continue };
            if !profile.enabled
                || !matches!(
                    profile.rollout_stage,
                    pao_agents::RolloutStage::Full | pao_agents::RolloutStage::ReadOnlyStructuredOnly
                )
            {
                continue;
            }
            let Some(model) = profile.model_for_tier(tier).or_else(|| Some(profile.default_model.clone())) else {
                continue;
            };
            if !pao_core::is_valid_model_name(&model) {
                continue;
            }
            let raw = bin.to_string_lossy();
            if !(bin.is_file() || pao_agents::probe::binary_exists_in_path(&raw)) {
                continue;
            }
            let argv_prefix = match runtime {
                RuntimeKind::ClaudeCli => vec![
                    "-p".into(),
                    "--output-format".into(),
                    "text".into(),
                    "--tools".into(),
                    String::new(),
                    "--setting-sources".into(),
                    String::new(),
                    "--strict-mcp-config".into(),
                    "--max-turns".into(),
                    "1".into(),
                    "--model".into(),
                    model,
                ],
                RuntimeKind::AgyCli => vec![
                    "--sandbox".into(),
                    "--disable-slash-commands".into(),
                    "--output-format".into(),
                    "text".into(),
                    "--model".into(),
                    model,
                ],
                RuntimeKind::CodexCli => {
                    vec!["exec".into(), "--sandbox".into(), "read-only".into(), "--model".into(), model]
                }
                _ => continue,
            };
            return Some((bin, argv_prefix, runtime));
        }
        None
    }
}

pub(super) struct EmployeeRun {
    pub(super) schedule_id: String,
    pub(super) employee_name: String,
    pub(super) room_id: String,
    pub(super) office_task_id: String,
    pub(super) subtask_ids: Vec<String>,
    pub(super) steps: Vec<EmployeeSubtaskWire>,
    pub(super) current_step: usize,
    pub(super) awaiting_user_input: bool,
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

fn extract_clean_user_text(raw: &str) -> String {
    if let Some((_, tail)) = raw.split_once("[사용자 요청]") {
        return tail.trim().to_string();
    }
    if let Some((_, tail)) = raw.split_once("[사용자 답변]") {
        return tail.trim().to_string();
    }
    raw.trim().to_string()
}

fn collect_session_turns_for_compression(store: &Store, session_id: SessionId) -> Vec<(String, String)> {
    let Ok(events) = store.events_after(0) else {
        return Vec::new();
    };
    let mut turns = Vec::new();
    for ev in events {
        if ev.session_id != session_id {
            continue;
        }
        match ev.body {
            EventBody::TaskCreated { text } => {
                let clean = extract_clean_user_text(&text);
                if !clean.is_empty() {
                    turns.push(("User".to_string(), clean));
                }
            }
            EventBody::AgentMessage { text } => {
                let clean = text.replace("[PAO_NEED_USER_INPUT]", "").trim().to_string();
                if !clean.is_empty() {
                    turns.push(("Assistant".to_string(), clean));
                }
            }
            _ => {}
        }
    }
    const MAX_TURNS: usize = 20;
    if turns.len() > MAX_TURNS {
        turns.drain(0..turns.len() - MAX_TURNS);
    }
    turns
}

async fn try_ai_compress_session(
    bin: &Path,
    argv_prefix: &[String],
    runtime: RuntimeKind,
    turns: &[(String, String)],
) -> Option<QueryResult> {
    let mut transcript = String::new();
    for (role, body) in turns {
        let excerpt: String = body.chars().take(500).collect();
        transcript.push_str(&format!("{role}: {excerpt}\n"));
    }
    let prompt = format!(
        "다음 대화를 바탕으로 나중에 AI 직원이 반복/즉시 실행할 최종 '순차 하위작업 리스트'로 압축하세요.\n\
         반드시 설명 없이 아래 JSON 객체 1개만 출력하세요:\n\
         {{\"suggested_name\":\"직원 이름(2~10자)\",\"summary_prompt\":\"전체 업무 한줄 요약\",\"subtasks\":[{{\"title\":\"단계 제목\",\"prompt\":\"실행할 구체 지시문\",\"input_contract\":null,\"output_contract\":null}}]}}\n\
         - 불필요한 시행착오/잡담은 빼고 실제 순차 처리될 핵심 단계 2~6개만 남기세요.\n\n\
         [대화 내용]\n{transcript}"
    );
    let mut argv = argv_prefix.to_vec();
    match runtime {
        RuntimeKind::AgyCli => argv.push(format!("--print={prompt}")),
        _ => argv.push(prompt),
    }
    let scratch_dir = std::env::temp_dir().join(format!("pao-emp-compress-{}", Uuid::now_v7()));
    let _ = std::fs::create_dir_all(&scratch_dir);
    let child = TokioCommand::new(bin)
        .args(&argv)
        .current_dir(&scratch_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn();
    let Ok(child) = child else {
        let _ = std::fs::remove_dir_all(&scratch_dir);
        return None;
    };
    let output = tokio::time::timeout(Duration::from_secs(18), child.wait_with_output()).await;
    let _ = std::fs::remove_dir_all(&scratch_dir);
    let output = output.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    parse_employee_draft_json(&raw, true)
}

#[derive(Deserialize)]
struct RawEmployeeDraftJson {
    #[serde(default)]
    suggested_name: String,
    #[serde(default)]
    summary_prompt: String,
    #[serde(default)]
    subtasks: Vec<RawEmployeeSubtaskJson>,
}

#[derive(Deserialize)]
struct RawEmployeeSubtaskJson {
    #[serde(default)]
    title: String,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    input_contract: Option<String>,
    #[serde(default)]
    output_contract: Option<String>,
}

fn parse_employee_draft_json(raw: &str, used_ai: bool) -> Option<QueryResult> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end <= start {
        return None;
    }
    let parsed: RawEmployeeDraftJson = serde_json::from_str(&raw[start..=end]).ok()?;
    let mut subtasks = Vec::new();
    for (idx, item) in parsed.subtasks.into_iter().take(12).enumerate() {
        let title = item.title.trim().to_string();
        let prompt = item.prompt.trim().to_string();
        if title.is_empty() && prompt.is_empty() {
            continue;
        }
        let eff_title = if title.is_empty() { prompt.chars().take(48).collect() } else { title };
        let eff_prompt = if prompt.is_empty() { eff_title.clone() } else { prompt };
        subtasks.push(EmployeeSubtaskWire {
            id: format!("step-{}", idx + 1),
            title: eff_title,
            prompt: eff_prompt,
            assignee_employee_id: None,
            depends_on: if idx == 0 { vec![] } else { vec![format!("step-{idx}")] },
            input_contract: item.input_contract,
            output_contract: item.output_contract,
        });
    }
    if subtasks.is_empty() {
        return None;
    }
    let suggested_name = {
        let t = parsed.suggested_name.trim();
        if t.is_empty() { "AI 업무 담당".to_string() } else { t.chars().take(32).collect() }
    };
    let summary_prompt = {
        let s = parsed.summary_prompt.trim();
        if s.is_empty() {
            subtasks.iter().enumerate().map(|(i, s)| format!("{}) {}", i + 1, s.title)).collect::<Vec<_>>().join("\n")
        } else {
            s.to_string()
        }
    };
    Some(QueryResult::EmployeeDraft { suggested_name, summary_prompt, subtasks, used_ai })
}

fn compress_conversation_locally(turns: &[(String, String)]) -> QueryResult {
    let user_msgs: Vec<String> = turns
        .iter()
        .filter(|(role, _)| role == "User")
        .map(|(_, body)| body.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let suggested_name = user_msgs
        .first()
        .map(|first| {
            let line = first.lines().next().unwrap_or(first).trim();
            let mut s: String = line.chars().take(18).collect();
            if line.chars().count() > 18 {
                s.push('…');
            }
            s
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "새 담당 직원".to_string());

    let mut candidate_steps: Vec<String> = Vec::new();
    for msg in &user_msgs {
        for part in msg.split(['\n', '>']) {
            let trimmed =
                part.trim().trim_start_matches(['-', '*', '•', '1', '2', '3', '4', '5', '6', '.', ')']).trim();
            if !trimmed.is_empty() && trimmed.chars().count() >= 2 && !candidate_steps.iter().any(|s| s == trimmed) {
                candidate_steps.push(trimmed.to_string());
            }
        }
    }
    if candidate_steps.is_empty() {
        candidate_steps.push("대화에서 요청된 목표와 조건 확인".to_string());
        candidate_steps.push("핵심 작업 수행 및 결과 정리".to_string());
    } else if candidate_steps.len() == 1 {
        let single = candidate_steps.remove(0);
        candidate_steps.push(format!("{single} — 자료·조건 파악"));
        candidate_steps.push(format!("{single} — 실행 및 결과 보고"));
    }
    let subtasks: Vec<EmployeeSubtaskWire> = candidate_steps
        .into_iter()
        .take(6)
        .enumerate()
        .map(|(idx, step_text)| {
            let title: String = step_text.chars().take(40).collect();
            EmployeeSubtaskWire {
                id: format!("step-{}", idx + 1),
                title,
                prompt: step_text,
                assignee_employee_id: None,
                depends_on: if idx == 0 { vec![] } else { vec![format!("step-{idx}")] },
                input_contract: None,
                output_contract: None,
            }
        })
        .collect();
    let summary_prompt =
        subtasks.iter().enumerate().map(|(i, s)| format!("{}) {}", i + 1, s.title)).collect::<Vec<_>>().join("\n");
    QueryResult::EmployeeDraft { suggested_name, summary_prompt, subtasks, used_ai: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_team_guideline_reads_real_readme_and_rejects_traversal() {
        let tmp = std::env::temp_dir().join(format!("pao-team-guide-{}", Uuid::now_v7()));
        let dev_dir = tmp.join("ai-company").join("개발");
        std::fs::create_dir_all(&dev_dir).unwrap();
        std::fs::write(dev_dir.join("readme.md"), "AI회사에 개발 직무를 담당한다.\n").unwrap();

        assert_eq!(load_team_guideline_from_base(&tmp, "개발").as_deref(), Some("AI회사에 개발 직무를 담당한다."));
        assert_eq!(load_team_guideline_from_base(&tmp, "../개발"), None);
        assert_eq!(load_team_guideline_from_base(&tmp, "개발/sub"), None);
        assert_eq!(load_team_guideline_from_base(&tmp, "없는팀"), None);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
