//! AI Office room management, task/subtask checklist sync, live room bubbles,
//! activity feed, and explicit recurring schedules (`UX-07`, `ORCH-14`).

mod compress;
mod employee_run;
mod eval;

pub(super) use employee_run::EmployeeRun;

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

fn load_team_guideline_from_base(base_dir: &Path, room_name: &str) -> Option<(String, Option<i64>)> {
    let clean = room_name.trim();
    if clean.is_empty() || clean.contains('/') || clean.contains('\\') || clean.contains("..") {
        return None;
    }
    let readme_path = base_dir.join("ai-company").join(clean).join("readme.md");
    let meta = std::fs::symlink_metadata(&readme_path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() || meta.len() > 32 * 1024 {
        return None;
    }
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    let text = std::fs::read_to_string(&readme_path).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| (trimmed.to_string(), mtime_ms))
}

fn enrich_prompt_with_team_guideline(data_dir: &Path, room_name: &str, prompt: &str) -> String {
    let cwd = std::env::current_dir().ok();
    let legacy = cwd.as_deref().and_then(|dir| load_team_guideline_from_base(dir, room_name));
    let (legacy_body, legacy_mtime_ms) = match legacy {
        Some((body, mtime)) => (Some(body), mtime),
        None => (None, None),
    };
    let guideline = match pao_store::GuideStore::open_for_data_dir(data_dir) {
        Ok(store) => store
            .load_or_sync_team_guideline(room_name, legacy_body.as_deref(), legacy_mtime_ms)
            .ok()
            .flatten()
            .or(legacy_body),
        Err(_) => legacy_body,
    };
    match guideline {
        Some(text) => format!("[Layer 2 · 팀 공통 지침 (team:{})]\n{text}\n\n{prompt}", room_name.trim()),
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
                "[Layer 3 · 작업: {title} — 1/3 자료·현황 수집]\n{prompt}\n\n\
                 필요 시 `browser-operator` 스킬을 로드해 확인된 사실, 필수 가이드 조건, 이미지 목록과 배치 힌트만 근거와 함께 간결하게 정리하세요. 확인되지 않은 정보는 추측하지 말고 누락 사항을 명시하세요."
            );
            let write_prompt = format!(
                "[Layer 3 · 작업: {title} — 2/3 초안 작성]\n{prompt}\n\n\
                 필요 시 `blog-writer` 스킬을 로드해 앞 단계(`collect-context`)에서 확인된 사실과 팀 지침만 근거로 초안(제목·본문·사진 배치·태그)을 작성하세요."
            );
            let save_prompt = format!(
                "[Layer 3 · 작업: {title} — 3/3 임시저장 및 검수 요약]\n{prompt}\n\n\
                 필요 시 `{channel_skill}` 스킬을 로드해 앞 단계(`write-draft`) 초안을 임시저장하고 재조회 검증한 뒤, 검수 대기 상태로 결과와 확인 포인트를 요약 보고하세요."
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
                "[Layer 3 · 작업: {title}]\n{prompt}\n\n\
                 필요 시 `browser-operator` 스킬을 로드해 요청된 브라우저 확인·작업을 수행하고 결과를 간결히 보고하세요."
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
            "[Layer 3 · 작업: {title}]\n{prompt}\n\n\
             초안 작성 및 임시저장까지만 준비한 뒤 검수 대기 상태로 요약 보고하세요."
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
        let mut active_room_bubbles: HashMap<String, String> = HashMap::new();
        for (&sid, run) in &self.employee_runs {
            if let Some(sched) = snapshot.schedules.iter_mut().find(|s| s.id == run.schedule_id) {
                let total = run.steps.len() as u32;
                let completed = (run.current_step.min(run.steps.len())) as u32;
                let step_title = run.steps.get(run.current_step).map(|s| s.title.clone());
                sched.is_running = true;
                sched.total_steps = total;
                sched.completed_steps = completed;
                sched.active_session_id = Some(sid);
                sched.active_step_title = step_title.clone();
                let bubble = match step_title {
                    Some(t) => format!("{}: {t} ({}/{total})", run.employee_name, (completed + 1).min(total.max(1))),
                    None => format!("{}: 작업 중", run.employee_name),
                };
                active_room_bubbles.entry(run.room_id.clone()).or_insert(bubble);
            }
        }
        // Also project active workflow-backed employee runs onto both the employee card and its room.
        for wf in self.workflows.values().filter(|w| !w.finished) {
            if let Some(ref sched_id) = wf.scheduled_by
                && let Some(sched) = snapshot.schedules.iter_mut().find(|s| &s.id == sched_id)
            {
                let total = wf.spec.steps.len() as u32;
                let active_title = wf.spec.steps.first().map(|s| s.id.clone());
                sched.is_running = true;
                sched.total_steps = total.max(1);
                sched.active_session_id = wf.spec.parent_session_id;
                sched.active_step_title = active_title.clone();
                let bubble = match active_title {
                    Some(t) => format!("{}: {t} 작업 중", sched.name),
                    None => format!("{}: 작업 중", sched.name),
                };
                active_room_bubbles.entry(sched.room_id.clone()).or_insert(bubble);
            }
        }
        for room in &mut snapshot.rooms {
            if let Some(bubble) = active_room_bubbles.get(&room.id) {
                if room.status == OfficeRoomStatus::Idle {
                    room.status = OfficeRoomStatus::Working;
                }
                if room.status_bubble.trim().is_empty() {
                    room.status_bubble = truncate_bubble(bubble);
                }
                if room.active_task_count == 0 {
                    room.active_task_count = 1;
                }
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
            Command::RunOfficeScheduleNow { schedule_id, extra_prompt, session_id } => {
                let Some(sched) = self.store.get_office_schedule(&schedule_id).map_err(office_store_err)? else {
                    return Err(err(ErrorCode::NotFound, format!("office schedule not found: {schedule_id}")));
                };
                let cleaned_extra =
                    extra_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                if let Some(paused_sid) = session_id.filter(|sid| {
                    self.employee_runs
                        .get(sid)
                        .is_some_and(|run| run.schedule_id == sched.id && run.awaiting_user_input)
                        && self.has_access(scope, *sid)
                }) {
                    let raw_reply = cleaned_extra.unwrap_or_else(|| "이전 대화 내용을 참고해 이어서 진행해 주세요.".into());
                    let ws = self.sessions[&paused_sid].workspace.clone();
                    let staged = attachments::stage_attachments_in_prompt(&raw_reply, &ws, &self.cfg.data_dir);
                    let task_id = Uuid::now_v7();
                    return self.resume_employee_run_with_user_reply(
                        paused_sid,
                        task_id,
                        staged.prompt,
                        staged.staged_paths,
                    );
                }
                if self.is_schedule_running(&sched.id) {
                    return Err(err(
                        ErrorCode::InvalidState,
                        format!("office schedule `{}` is already running", sched.id),
                    ));
                }
                // Remote Manage devices can run multiple distinct employees concurrently,
                // capped to `MAX_REMOTE_CONCURRENT_OFFICE_RUNS` actively executing runs
                // (paused / awaiting-user-input employees do not block new runs).
                if matches!(scope, OwnershipScope::Device { .. }) {
                    const MAX_REMOTE_CONCURRENT_OFFICE_RUNS: usize = 4;
                    let active_workflows =
                        self.workflows.values().filter(|run| !run.finished && run.scheduled_by.is_some()).count();
                    let active_employees =
                        self.employee_runs.values().filter(|run| !run.awaiting_user_input).count();
                    if active_workflows + active_employees >= MAX_REMOTE_CONCURRENT_OFFICE_RUNS {
                        return Err(err(
                            ErrorCode::InvalidState,
                            format!(
                                "too many active AI Office workflows running concurrently (limit: {MAX_REMOTE_CONCURRENT_OFFICE_RUNS})"
                            ),
                        ));
                    }
                }
                let feed_msg = match cleaned_extra.as_deref() {
                    Some(extra) => format!("직원/정기 작업 즉시 실행: {} — {}", sched.name, truncate_bubble(extra)),
                    None => format!("직원/정기 작업 즉시 실행: {}", sched.name),
                };
                let _ = self.store.append_office_feed(&sched.room_id, "", actor, &feed_msg, "info");
                self.trigger_office_schedule(sched, cleaned_extra, session_id, scope.clone())
            }
            cmd @ (Command::ProposeEmployeeImprovement { .. }
            | Command::ApplyEmployeeImprovement { .. }
            | Command::RollbackEmployeeRevision { .. }
            | Command::DismissEmployeeImprovement { .. }
            | Command::RecordImpossibleEntry { .. }
            | Command::RerunImpossibleEntry { .. }
            | Command::RetireExperimentalEmployee { .. }) => self.handle_employee_eval_command(cmd, actor),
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
            if let Err(outcome) = self.trigger_office_schedule(sched.clone(), None, None, OwnershipScope::Owner) {
                tracing::warn!(schedule_id = %sched.id, ?outcome, "due office schedule failed to launch");
                let now = now_utc();
                let still_due = self
                    .store
                    .get_office_schedule(&sched.id)
                    .ok()
                    .flatten()
                    .and_then(|s| s.next_run_at)
                    .is_some_and(|next| next <= now);
                if still_due {
                    let reason = match &outcome {
                        Outcome::Err { message, .. } => message.clone(),
                        Outcome::Ok { .. } => "schedule launch failed".into(),
                    };
                    let _ = self.store.mark_office_schedule_ran(&sched.id, now, "failed", None);
                    let _ = self.store.append_office_feed(
                        &sched.room_id,
                        "",
                        "scheduler",
                        &format!("정기 작업 실행 실패: {} ({})", sched.name, truncate_bubble(&reason)),
                        "warn",
                    );
                    let _ = self.emit_office_state();
                }
            }
        }
        Ok(())
    }

    pub(super) fn trigger_office_schedule(
        &mut self,
        mut schedule: OfficeScheduleWire,
        extra_prompt: Option<String>,
        target_session_id: Option<SessionId>,
        scope: OwnershipScope,
    ) -> Res {
        self.ensure_office_rooms_seeded().map_err(office_store_err)?;
        if schedule.subtasks.is_empty()
            && target_session_id.is_some()
            && schedule.representative_skill.as_deref().map(str::trim).unwrap_or("").is_empty()
        {
            schedule.subtasks.push(EmployeeSubtaskWire {
                id: "step-1".into(),
                title: schedule.name.clone(),
                prompt: schedule.prompt.clone(),
                ..Default::default()
            });
        }
        if !schedule.subtasks.is_empty() {
            return self.trigger_employee_subtask_run(schedule, extra_prompt, target_session_id, scope);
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
        let base_prompt = match extra_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(extra) => {
                let staged = attachments::stage_attachments_in_prompt(extra, &workspace, &self.cfg.data_dir);
                format!("{}\n\n[사용자 추가 지시사항]\n{}", schedule.prompt, staged.prompt)
            }
            None => schedule.prompt.clone(),
        };
        let effective_prompt = enrich_prompt_with_team_guideline(&self.cfg.data_dir, &room_name, &base_prompt);
        let default_agent = self.select_employee_agent();
        let steps = self.build_office_workflow_steps(
            &schedule.name,
            &effective_prompt,
            schedule.representative_skill.as_deref(),
            &schedule.room_id,
            None,
            default_agent,
        );
        let spec = WorkflowSpec {
            name: schedule.name.clone(),
            workspace,
            steps,
            max_parallel: 1,
            budget_usd: self.cfg.task_budget_usd.or(Some(2.0)),
            model: None,
            agent: default_agent,
            parent_session_id: target_session_id,
            batch_approved: false,
            office_room_id: Some(schedule.room_id.clone()),
            office_task_id: None,
        };

        match self.start_workflow_with_schedule(spec, scope, Some(schedule.id.clone())) {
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

        assert_eq!(
            load_team_guideline_from_base(&tmp, "개발").map(|(body, _)| body).as_deref(),
            Some("AI회사에 개발 직무를 담당한다.")
        );
        assert_eq!(load_team_guideline_from_base(&tmp, "../개발"), None);
        assert_eq!(load_team_guideline_from_base(&tmp, "개발/sub"), None);
        assert_eq!(load_team_guideline_from_base(&tmp, "없는팀"), None);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
