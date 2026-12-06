//! AI Employee evaluation recording, failure-driven improvement proposals (with 1-click rollback),
//! experimental employee retirement, and capability frontier (`IMPOSSIBLE.md`) re-run handling.

use super::*;
use pao_store::{EmployeeProposalInput, EmployeeRunInput, ImpossibleEntryInput};

impl Engine {
    /// Aggregates event-log metrics for `session_id` and records a durable `office_employee_runs` row.
    pub(super) fn record_employee_run_from_session(
        &self,
        session_id: SessionId,
        schedule_id: &str,
        status: &str,
        steps_completed: u32,
        steps_total: u32,
        failure_summary: Option<String>,
    ) {
        let Ok(events) = self.store.events_after(0) else {
            return;
        };
        let mut tool_calls = 0u32;
        let mut tool_errors = 0u32;
        let mut approvals_asked = 0u32;
        let mut approvals_rejected = 0u32;
        let mut policy_denials = 0u32;
        let mut cost_micros = 0u64;
        let mut first_at: Option<i64> = None;
        let mut last_at: Option<i64> = None;
        let mut approval_requested_at: HashMap<ApprovalId, i64> = HashMap::new();
        let mut decision_latencies: Vec<i64> = Vec::new();

        for ev in events {
            if ev.session_id != session_id {
                continue;
            }
            first_at = Some(first_at.map_or(ev.at, |cur| cur.min(ev.at)));
            last_at = Some(last_at.map_or(ev.at, |cur| cur.max(ev.at)));
            match ev.body {
                EventBody::ToolFinished { ok, .. } => {
                    tool_calls = tool_calls.saturating_add(1);
                    if !ok {
                        tool_errors = tool_errors.saturating_add(1);
                    }
                }
                EventBody::ApprovalRequested(req) => {
                    approvals_asked = approvals_asked.saturating_add(1);
                    approval_requested_at.insert(req.approval_id, ev.at);
                }
                EventBody::ApprovalResolved { approval_id, resolution } => {
                    if let Some(req_at) = approval_requested_at.remove(&approval_id) {
                        decision_latencies.push((ev.at - req_at).max(0));
                    }
                    if matches!(resolution, Resolution::Rejected { .. }) {
                        approvals_rejected = approvals_rejected.saturating_add(1);
                    }
                }
                EventBody::PolicyDecision { allowed: false, .. } => {
                    policy_denials = policy_denials.saturating_add(1);
                }
                EventBody::Usage { cost_usd: Some(usd), .. } if usd.is_finite() && usd > 0.0 => {
                    cost_micros = cost_micros.saturating_add((usd * 1_000_000.0).round() as u64);
                }
                _ => {}
            }
        }

        let latency_ms = match (first_at, last_at) {
            (Some(a), Some(b)) => (b - a).max(0),
            _ => 0,
        };
        let decision_latency_ms = (!decision_latencies.is_empty())
            .then(|| decision_latencies.iter().sum::<i64>() / decision_latencies.len() as i64);

        let _ = self.store.record_employee_run(EmployeeRunInput {
            schedule_id: schedule_id.to_string(),
            status: status.to_string(),
            steps_completed,
            steps_total,
            tool_calls,
            tool_errors,
            approvals_asked,
            approvals_rejected,
            policy_denials,
            cost_micros,
            latency_ms,
            decision_latency_ms,
            reverted: approvals_rejected > 0,
            failure_summary,
        });
    }

    pub(super) fn handle_employee_eval_command(&mut self, cmd: Command, actor: &str) -> Res {
        match cmd {
            Command::ProposeEmployeeImprovement { schedule_id } => {
                let Some(sched) = self.store.get_office_schedule(&schedule_id).map_err(office_store_err)? else {
                    return Err(err(ErrorCode::NotFound, format!("office schedule not found: {schedule_id}")));
                };
                let runs = self.store.list_employee_runs(&schedule_id, 15).map_err(office_store_err)?;
                let summary = self
                    .store
                    .employee_eval_summary(&schedule_id, sched.kill_date, sched.target_success_rate_pct)
                    .map_err(office_store_err)?;

                let mut failure_reasons: Vec<String> = runs
                    .iter()
                    .filter_map(|r| r.failure_summary.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                    .take(3)
                    .map(str::to_string)
                    .collect();
                failure_reasons.dedup();

                let diagnosis = if runs.is_empty() {
                    "실행 이력이 아직 없어 기본 완료 검증 기준(DoD)과 실패 복구 지침을 보강하는 개선안을 생성했습니다."
                        .to_string()
                } else {
                    let mut parts = vec![format!(
                        "최근 {}회 실행: 성공률 {}%, 연속 실패 {}회, Revert율 {}%",
                        summary.total_runs,
                        summary.success_rate_pct,
                        summary.consecutive_failures,
                        summary.revert_rate_pct
                    )];
                    if !failure_reasons.is_empty() {
                        parts.push(format!("주요 실패 원인: {}", failure_reasons.join(" / ")));
                    }
                    parts.join(" · ")
                };

                let mut guard_lines = vec![
                    "[평가 기반 보강 지침]".to_string(),
                    "- 각 단계 완료 전 산출물·상태를 직접 재조회하여 검증(DoD)하고, 실패 시 추측하지 말고 정확한 원인을 보고하세요.".to_string(),
                ];
                if summary.revert_rate_pct >= 20 {
                    guard_lines.push(
                        "- 이전 실행에서 승인 거부 또는 롤백이 발생했습니다. 외부 변경/발행 전 반드시 초안 요약과 확인 포인트를 먼저 제시하세요."
                            .to_string(),
                    );
                }
                if !failure_reasons.is_empty() {
                    guard_lines.push(format!("- 재발 방지 체크: {}", failure_reasons.join("; ")));
                }
                let guard_block = guard_lines.join("\n");
                let proposed_prompt = if sched.prompt.contains("[평가 기반 보강 지침]") {
                    sched.prompt.clone()
                } else {
                    format!("{}\n\n{}", sched.prompt.trim(), guard_block)
                };
                let proposed_subtasks: Vec<EmployeeSubtaskWire> = sched
                    .subtasks
                    .iter()
                    .map(|st| {
                        let mut next = st.clone();
                        if next.verification_check.is_none() {
                            next.verification_check =
                                Some(format!("'{}' 단계의 결과물과 오류 여부를 최종 검증", st.title));
                        }
                        next
                    })
                    .collect();

                self.store
                    .insert_employee_proposal(EmployeeProposalInput {
                        schedule_id: sched.id.clone(),
                        diagnosis,
                        proposed_prompt,
                        proposed_subtasks,
                        previous_prompt: sched.prompt.clone(),
                        previous_subtasks: sched.subtasks.clone(),
                        used_ai: false,
                    })
                    .map_err(office_store_err)?;

                let _ = self.store.append_office_feed(
                    &sched.room_id,
                    "",
                    actor,
                    &format!("직원 절차 개선안 생성: {}", sched.name),
                    "info",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::ApplyEmployeeImprovement { proposal_id } => {
                let prop = self.store.apply_employee_proposal(&proposal_id).map_err(office_store_err)?;
                let room_id = self
                    .store
                    .get_office_schedule(&prop.schedule_id)
                    .ok()
                    .flatten()
                    .map(|s| s.room_id)
                    .unwrap_or_default();
                let _ = self.store.append_office_feed(
                    &room_id,
                    "",
                    actor,
                    &format!("직원 절차 개선안 적용 ({})", prop.id),
                    "info",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::RollbackEmployeeRevision { proposal_id } => {
                let prop = self.store.rollback_employee_revision(&proposal_id).map_err(office_store_err)?;
                let room_id = self
                    .store
                    .get_office_schedule(&prop.schedule_id)
                    .ok()
                    .flatten()
                    .map(|s| s.room_id)
                    .unwrap_or_default();
                let _ = self.store.append_office_feed(
                    &room_id,
                    "",
                    actor,
                    &format!("직원 절차 개선안 롤백 ({})", prop.id),
                    "warn",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::DismissEmployeeImprovement { proposal_id } => {
                let ok = self.store.dismiss_employee_proposal(&proposal_id).map_err(office_store_err)?;
                if !ok {
                    return Err(err(ErrorCode::NotFound, format!("pending proposal not found: {proposal_id}")));
                }
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::RecordImpossibleEntry {
                schedule_id,
                title,
                prompt,
                model_or_runtime,
                failed_check,
                root_cause,
            } => {
                let entry = self
                    .store
                    .record_impossible_entry(ImpossibleEntryInput {
                        schedule_id,
                        title,
                        prompt,
                        model_or_runtime,
                        failed_check,
                        root_cause,
                    })
                    .map_err(office_store_err)?;
                let _ = self.store.append_office_feed(
                    "",
                    "",
                    actor,
                    &format!("Frontier(IMPOSSIBLE) 기록: {} ({})", entry.title, entry.id),
                    "warn",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::RerunImpossibleEntry { entry_id, model } => {
                let Some(entry) = self.store.get_impossible_entry(&entry_id).map_err(office_store_err)? else {
                    return Err(err(ErrorCode::NotFound, format!("impossible entry not found: {entry_id}")));
                };
                let label = model.clone().unwrap_or_else(|| "auto".to_string());
                let _ = self.store.bump_impossible_entry_attempt(&entry_id, &label).map_err(office_store_err)?;
                let agent = self.select_employee_agent();
                let workspace = self.cfg.data_dir.join("device-workspaces").join("frontier-reruns");
                let _ = std::fs::create_dir_all(&workspace);
                let Outcome::Ok { session_id: Some(sid), .. } =
                    self.create_session_for(agent, model, workspace, OwnershipScope::Owner)?
                else {
                    return Err(err(ErrorCode::Internal, "failed to create frontier rerun session"));
                };
                let retry_prompt = format!(
                    "[IMPOSSIBLE 재시도: {} ({})]\n이전 실패 검증 기준: {}\n원인 분류: {}\n\n[작업 프롬프트]\n{}",
                    entry.title, entry.id, entry.failed_check, entry.root_cause, entry.prompt
                );
                let tid = Uuid::now_v7();
                self.start_task_with_id(sid, retry_prompt, tid, None)?;
                Ok(Outcome::Ok { session_id: Some(sid), task_id: Some(tid) })
            }
            Command::RetireExperimentalEmployee { schedule_id, reason } => {
                let room_id = self
                    .store
                    .get_office_schedule(&schedule_id)
                    .map_err(office_store_err)?
                    .map(|s| s.room_id)
                    .unwrap_or_default();
                let ok = self.store.retire_experimental_employee(&schedule_id).map_err(office_store_err)?;
                if !ok {
                    return Err(err(ErrorCode::NotFound, format!("office schedule not found: {schedule_id}")));
                }
                let _ = self.store.append_office_feed(
                    &room_id,
                    "",
                    actor,
                    &format!("실험 직원 종료(Kill Date): {}", truncate_bubble(&reason)),
                    "info",
                );
                self.emit_office_state().map_err(office_store_err)?;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            _ => unreachable!("non-eval command routed to handle_employee_eval_command"),
        }
    }
}
