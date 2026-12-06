//! Single-session Plan Mode turn lifecycle, office prompt dispatch, and complex auto planning.

use super::*;

impl Engine {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn start_single_session_plan_turn(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        profile_id: &str,
        agent: AgentKind,
        request_text: &str,
        current_model: Option<&str>,
        requested_model: Option<&str>,
    ) -> Res {
        let (exec_tier, exec_role_id, exec_role_label) = infer_execution_role_for_plan(request_text);
        let title = make_plan_title(request_text);
        if let Some(s) = self.sessions.get_mut(&session_id) {
            s.in_plan_mode = true;
            s.active_plan_id = None;
            s.plan_title = Some(title.clone());
            s.plan_execution_tier = Some(exec_tier);
            s.plan_execution_role = Some((exec_role_id, exec_role_label));
        }
        let wire_prompt = build_plan_mode_prompt(request_text);
        let is_auto = requested_model.is_some_and(is_auto_model);
        let res = if is_auto {
            self.start_single_session_auto_turn(
                session_id,
                task_id,
                profile_id,
                agent,
                ModelTier::Reasoning,
                "pm".into(),
                "계획 수립".into(),
                format!("실행 계획 및 확인 질문 작성 중 ({title})"),
                wire_prompt,
            )
            .await
        } else {
            let resolved_model = current_model.map(str::to_string).unwrap_or_else(|| {
                self.providers.get(profile_id).map(|p| p.default_model.clone()).unwrap_or_else(|| "default".into())
            });
            let attribution = RouteAttributionWire {
                role_id: "pm".into(),
                role_label: "계획 수립".into(),
                tier: "manual".into(),
                profile_id: profile_id.to_string(),
                model: resolved_model,
                mode: "manual".into(),
                activity: Some(format!("실행 계획 및 확인 질문 작성 중 ({title})")),
                downgraded_from: None,
                cross_fallback_from: None,
            };
            self.dispatch_existing_task_turn(session_id, task_id, wire_prompt, Some(attribution), false)
        };
        if res.is_err()
            && let Some(s) = self.sessions.get_mut(&session_id)
        {
            s.clear_plan_state();
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn start_single_session_plan_followup_turn(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        profile_id: &str,
        agent: AgentKind,
        user_reply: &str,
        current_model: Option<&str>,
        requested_model: Option<&str>,
    ) -> Res {
        let wire_prompt = build_plan_mode_followup_prompt(user_reply);
        let is_auto = requested_model.is_some_and(is_auto_model);
        if is_auto {
            self.start_single_session_auto_turn(
                session_id,
                task_id,
                profile_id,
                agent,
                ModelTier::Reasoning,
                "pm".into(),
                "계획 조정".into(),
                "답변을 반영해 계획 조정 중".into(),
                wire_prompt,
            )
            .await
        } else {
            let resolved_model = current_model.map(str::to_string).unwrap_or_else(|| {
                self.providers.get(profile_id).map(|p| p.default_model.clone()).unwrap_or_else(|| "default".into())
            });
            let attribution = RouteAttributionWire {
                role_id: "pm".into(),
                role_label: "계획 조정".into(),
                tier: "manual".into(),
                profile_id: profile_id.to_string(),
                model: resolved_model,
                mode: "manual".into(),
                activity: Some("답변을 반영해 계획 조정 중".into()),
                downgraded_from: None,
                cross_fallback_from: None,
            };
            self.dispatch_existing_task_turn(session_id, task_id, wire_prompt, Some(attribution), false)
        }
    }

    pub(super) async fn start_single_session_plan_execution(
        &mut self,
        session_id: SessionId,
        title: &str,
        execution_tier: ModelTier,
        role_id: String,
        role_label: String,
        existing_task_id: Option<TaskId>,
    ) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        let (profile_id, agent, current_model, requested_model) = {
            let Some(s) = self.sessions.get_mut(&session_id) else {
                return Err(err(ErrorCode::NotFound, "no such session"));
            };
            s.clear_plan_state();
            (s.profile_id.clone(), s.agent, s.model.clone(), s.requested_model.clone())
        };
        let task_id = match existing_task_id {
            Some(tid) => tid,
            None => {
                let tid = Uuid::now_v7();
                self.emit(session_id, Some(tid), EventBody::TaskCreated { text: format!("계획 실행: {title}") })
                    .map_err(db)?;
                tid
            }
        };
        apply_provider_approvals(&self.cfg.data_dir, &mut self.providers);
        let wire_prompt = build_plan_execute_prompt(title);
        let is_auto = requested_model.as_deref().is_some_and(is_auto_model);
        if is_auto {
            self.start_single_session_auto_turn(
                session_id,
                task_id,
                &profile_id,
                agent,
                execution_tier,
                role_id,
                role_label,
                format!("계획 승인 후 실행 중 ({title})"),
                wire_prompt,
            )
            .await
        } else {
            let resolved_model = current_model.unwrap_or_else(|| {
                self.providers.get(&profile_id).map(|p| p.default_model.clone()).unwrap_or_else(|| "default".into())
            });
            let attribution = RouteAttributionWire {
                role_id,
                role_label,
                tier: "manual".into(),
                profile_id,
                model: resolved_model,
                mode: "manual".into(),
                activity: Some(format!("계획 승인 후 실행 중 ({title})")),
                downgraded_from: None,
                cross_fallback_from: None,
            };
            self.dispatch_existing_task_turn(session_id, task_id, wire_prompt, Some(attribution), false)
        }
    }

    pub(super) fn insert_pending_workflow_plan(&mut self, plan: PendingWorkflowPlan) {
        let now = plan.created_at_ms;
        self.pending_workflow_plans.retain(|_, p| now.saturating_sub(p.created_at_ms) <= PENDING_PLAN_TTL_MS);
        while self.pending_workflow_plans.len() >= MAX_PENDING_PLANS {
            if let Some(oldest_key) =
                self.pending_workflow_plans.iter().min_by_key(|(_, p)| p.created_at_ms).map(|(k, _)| k.clone())
            {
                self.pending_workflow_plans.remove(&oldest_key);
            } else {
                break;
            }
        }
        self.pending_workflow_plans.insert(plan.plan_id.clone(), plan);
    }

    #[allow(dead_code)]
    pub(super) fn detect_office_dispatch_for_prompt(&self, prompt: &str) -> Option<(String, Option<String>)> {
        self.detect_office_dispatch_with_explicit(prompt).map(|(room_id, rep_skill, _)| (room_id, rep_skill))
    }

    pub(super) fn detect_office_dispatch_with_explicit(&self, prompt: &str) -> Option<(String, Option<String>, bool)> {
        let lower = prompt.to_lowercase();
        let detected_skill = detect_required_skill_for_prompt(prompt, &self.skills);
        let rep_skill =
            detected_skill.filter(|id| self.skills.skills.get(id).is_some_and(|s| s.manifest.representative));
        let rooms = self.store.list_office_rooms().unwrap_or_default();
        let room_rep_skill = |room: &OfficeRoomWire| -> Option<String> {
            room.skill_ids
                .iter()
                .find(|id| self.skills.skills.get(id.as_str()).is_some_and(|s| s.manifest.representative))
                .cloned()
        };

        // 1. Registered room name match (prefer longer/more specific names first).
        let mut rooms_by_len: Vec<&OfficeRoomWire> = rooms.iter().filter(|r| !r.name.trim().is_empty()).collect();
        rooms_by_len.sort_by_key(|a| std::cmp::Reverse(a.name.chars().count()));
        for room in rooms_by_len {
            if matches_explicit_office_room_name(&lower, &room.name) {
                let effective_skill = rep_skill.clone().or_else(|| room_rep_skill(room));
                return Some((room.id.clone(), effective_skill, true));
            }
        }

        // 2. Explicit AI Office keyword + action verb.
        let mentions_office = lower.contains("ai 사무실") || lower.contains("사무실");
        let has_action_verb =
            ["돌려", "실행", "진행", "작업", "써", "작성", "시작", "부탁"].iter().any(|v| lower.contains(v));
        if mentions_office && has_action_verb {
            let target_room = rep_skill
                .as_deref()
                .and_then(|id| self.skills.skills.get(id).and_then(|s| s.manifest.default_room.clone()))
                .or_else(|| rooms.first().map(|r| r.id.clone()))
                .unwrap_or_else(|| "blog-room".to_string());
            let effective_skill =
                rep_skill.clone().or_else(|| rooms.iter().find(|r| r.id == target_room).and_then(room_rep_skill));
            return Some((target_room, effective_skill, true));
        }

        // 3. Representative skill detected from prompt (e.g. naver-blog, tistory-blog, browser-operator).
        if let Some(skill_id) = rep_skill {
            let target_room = self
                .skills
                .skills
                .get(&skill_id)
                .and_then(|s| s.manifest.default_room.clone())
                .unwrap_or_else(|| "blog-room".to_string());
            return Some((target_room, Some(skill_id), false));
        }

        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_complex_auto_plan(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        profile_id: &str,
        agent: AgentKind,
        workspace: PathBuf,
        text: &str,
        scope: &OwnershipScope,
        office_dispatch: Option<(String, Option<String>)>,
    ) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        let (dispatched_room_id, dispatched_skill) = match office_dispatch {
            Some((room_id, skill)) => (Some(room_id), skill),
            None => (None, None),
        };
        let representative_skill = dispatched_skill.or_else(|| {
            detect_required_skill_for_prompt(text, &self.skills)
                .filter(|id| self.skills.skills.get(id).is_some_and(|s| s.manifest.representative))
        });
        let office_room_id = dispatched_room_id.or_else(|| {
            representative_skill
                .as_deref()
                .and_then(|id| self.skills.skills.get(id).and_then(|s| s.manifest.default_room.clone()))
        });
        let can_manage_office = self.can_manage_office_scope(scope);
        let batch_approval_notice = (representative_skill.is_some() && matches!(scope, OwnershipScope::Owner)).then(|| {
            "시작 시 1회 일괄 승인 시 중간 스킬·브라우저·임시저장까지 자동 실행되며, 최종 외부 발행·비밀번호 입력만 별도 확인합니다."
                .to_string()
        });

        let title = make_plan_title(text);
        let is_office_pipeline = office_room_id.is_some() || representative_skill.is_some();
        let needs_inline_mcp_office =
            matches!(representative_skill.as_deref(), Some("naver-blog" | "tistory-blog" | "browser-operator"))
                || matches!(office_room_id.as_deref(), Some("blog-room" | "browser-room"));
        let (wf_agent, wf_profile_id): (AgentKind, &str) =
            if needs_inline_mcp_office && agent != AgentKind::Mock && !supports_permission_hook(agent) {
                (AgentKind::Claude, "claude-cli")
            } else {
                (agent, profile_id)
            };

        let mut wire_steps = Vec::new();
        let mut step_specs = Vec::new();
        if is_office_pipeline {
            let target_room = office_room_id.as_deref().unwrap_or("blog-room");
            let built_steps = self.build_office_workflow_steps(
                &title,
                text,
                representative_skill.as_deref(),
                target_room,
                Some(wf_profile_id),
                wf_agent,
            );
            for (idx, step) in built_steps.into_iter().enumerate() {
                let role_id = step
                    .role_id
                    .clone()
                    .unwrap_or_else(|| self.resolve_runtime_role_id(representative_skill.as_deref(), target_room));
                let (role_label, tier) = workflow::workflow_step_role_meta(&role_id);
                let step_model =
                    step.model.clone().unwrap_or_else(|| self.resolve_model_for_tier(wf_profile_id, wf_agent, tier));
                let summary = match step.id.as_str() {
                    "collect-context" => "브라우저 에디터·사진·메모·장소 정보 수집 및 사실 정리".to_string(),
                    "write-draft" => "확인된 근거 기반 블로그 초안(제목·본문·태그) 작성".to_string(),
                    "save-draft" => "초안 임시저장 및 재조회 검수 요약 (자동 발행 금지)".to_string(),
                    "browser-task" => "브라우저 확인·탐색 작업 수행".to_string(),
                    _ => format!("{role_label} 단계 실행"),
                };
                wire_steps.push(PlannedStepWire {
                    id: step.id.clone(),
                    role_id: role_id.clone(),
                    role_label: role_label.to_string(),
                    tier: tier.as_str().to_string(),
                    profile_id: step.profile_id.clone().unwrap_or_else(|| wf_profile_id.to_string()),
                    model: step_model,
                    parallel_group: idx,
                    summary,
                    depends_on: step.depends_on.clone(),
                });
                step_specs.push(step);
            }
        }
        if step_specs.is_empty() {
            let planned_auto = pao_core::build_auto_workflow_plan(text);
            for step in planned_auto {
                let step_model = self.resolve_model_for_tier(profile_id, agent, step.tier);
                wire_steps.push(PlannedStepWire {
                    id: step.id.clone(),
                    role_id: step.role_id.clone(),
                    role_label: step.role_label.clone(),
                    tier: step.tier.as_str().to_string(),
                    profile_id: profile_id.to_string(),
                    model: step_model.clone(),
                    parallel_group: step.parallel_group,
                    summary: step.summary.clone(),
                    depends_on: step.depends_on.clone(),
                });
                step_specs.push(StepSpec {
                    id: step.id,
                    prompt: step.prompt,
                    depends_on: step.depends_on,
                    isolate: false,
                    timeout_secs: None,
                    role_id: Some(step.role_id),
                    profile_id: Some(profile_id.to_string()),
                    model: Some(step_model),
                    agent: Some(agent),
                });
            }
        }

        let spec = WorkflowSpec {
            name: title.clone(),
            workspace,
            steps: step_specs,
            max_parallel: if is_office_pipeline { 1 } else { 2 },
            budget_usd: self.cfg.task_budget_usd,
            model: None,
            agent: wf_agent,
            parent_session_id: Some(session_id),
            // Never grant batch approval without explicit Owner plan approval (`ORCH-13`).
            batch_approved: false,
            office_room_id: if can_manage_office { office_room_id } else { None },
            office_task_id: None,
        };
        if let Err(reason) = pao_core::validate_workflow(&spec) {
            self.set_state(task_id, TaskState::Failed { reason: reason.clone() }).map_err(db)?;
            return Err(err(ErrorCode::BadRequest, reason));
        }

        let planner_model = self.resolve_model_for_tier(profile_id, agent, ModelTier::Reasoning);
        let attribution = RouteAttributionWire {
            role_id: "pm".into(),
            role_label: "오케스트레이터".into(),
            tier: ModelTier::Reasoning.as_str().to_string(),
            profile_id: profile_id.to_string(),
            model: planner_model,
            mode: "auto".into(),
            activity: Some("복합 작업 계획표 작성 중".into()),
            downgraded_from: None,
            cross_fallback_from: None,
        };
        self.emit(session_id, Some(task_id), EventBody::RouteAssigned { attribution }).map_err(db)?;
        self.set_state(task_id, TaskState::Running).map_err(db)?;

        let plan_id = format!("plan-{}", Uuid::now_v7().simple());
        let requires_confirmation = self.routing_preferences.complex_plan_confirm;
        self.emit(
            session_id,
            Some(task_id),
            EventBody::WorkflowPlanProposed {
                plan_id: plan_id.clone(),
                title: title.clone(),
                steps: wire_steps.clone(),
                requires_confirmation,
                batch_approval_notice,
                representative_skill: representative_skill.clone(),
            },
        )
        .map_err(db)?;

        if requires_confirmation {
            self.insert_pending_workflow_plan(PendingWorkflowPlan {
                session_id,
                plan_id,
                title: title.clone(),
                steps: wire_steps,
                execution: PendingPlanExecution::OfficeWorkflow { spec, representative_skill },
                created_at_ms: now_ms(),
            });
            self.emit(
                session_id,
                Some(task_id),
                EventBody::AgentMessage {
                    text: format!("복합 작업 계획표({title})를 작성했습니다. 승인하시면 단계별 모델로 실행합니다."),
                },
            )
            .map_err(db)?;
            self.set_state(task_id, TaskState::Completed).map_err(db)?;
            return Ok(Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) });
        }

        if let Err(outcome) = self.start_workflow_for(spec, scope.clone()) {
            let reason = match &outcome {
                Outcome::Err { message, .. } => message.clone(),
                Outcome::Ok { .. } => "workflow start failed".into(),
            };
            self.set_state(task_id, TaskState::Failed { reason }).map_err(db)?;
            return Err(outcome);
        }
        self.emit(
            session_id,
            Some(task_id),
            EventBody::AgentMessage { text: format!("복합 작업 계획표({title})를 자동 실행합니다.") },
        )
        .map_err(db)?;
        self.set_state(task_id, TaskState::Completed).map_err(db)?;
        Ok(Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) })
    }
}

pub(super) fn is_extremely_ambiguous(text: &str) -> bool {
    let cleaned: String = text
        .trim()
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '?' | '!' | '.' | ',' | '~' | '…'))
        .to_lowercase();
    if cleaned.is_empty() {
        return true;
    }
    matches!(
        cleaned.as_str(),
        "이거"
            | "그거"
            | "저거"
            | "이것"
            | "그것"
            | "저것"
            | "해줘"
            | "해 줘"
            | "이거 해줘"
            | "그거 해줘"
            | "저거 해줘"
            | "알아서 해줘"
            | "아무거나"
            | "do it"
            | "this"
            | "that"
            | "help"
    )
}

pub(super) fn clarification_message(text: &str) -> String {
    let preview: String = text.trim().chars().take(60).collect();
    if preview.is_empty() {
        "요청 내용이 비어 있습니다. 어떤 작업을 원하시는지 구체적으로 알려주세요.".into()
    } else {
        format!(
            "요청(\"{preview}\")의 목표나 대상이 아직 명확하지 않습니다. \
             어떤 파일·기능·결과물을 원하시는지 한 문장으로 알려주시면 알맞은 역할과 모델로 바로 진행하겠습니다."
        )
    }
}

pub(super) fn make_plan_title(text: &str) -> String {
    let first_line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("복합 작업");
    let mut title: String = first_line.chars().take(48).collect();
    if first_line.chars().count() > 48 {
        title.push('…');
    }
    title
}

pub(super) fn parse_explicit_plan_command(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed == "/plan" {
        return Some("");
    }
    trimmed.strip_prefix("/plan").and_then(|rest| {
        let first = rest.chars().next()?;
        first.is_whitespace().then(|| rest.trim())
    })
}

pub(super) fn normalize_short_phrase(text: &str) -> String {
    text.trim().trim_end_matches(['.', '!', '?', '~', ' ']).to_lowercase()
}

pub(super) fn is_plan_approval_message(text: &str) -> bool {
    matches!(
        normalize_short_phrase(text).as_str(),
        "실행"
            | "실행해"
            | "실행해줘"
            | "실행해주세요"
            | "진행"
            | "진행해"
            | "진행해줘"
            | "진행해주세요"
            | "승인"
            | "승인해"
            | "승인합니다"
            | "이대로 진행"
            | "이대로 진행해"
            | "이대로 진행해줘"
            | "이대로 실행"
            | "이대로 실행해줘"
            | "좋아 진행해"
            | "좋아 진행해줘"
            | "좋아 실행해줘"
            | "네 실행해주세요"
            | "네 진행해주세요"
            | "execute"
            | "run"
            | "approve"
            | "approved"
            | "go ahead"
            | "proceed"
            | "lgtm"
    )
}

pub(super) fn is_plan_cancel_message(text: &str) -> bool {
    matches!(
        normalize_short_phrase(text).as_str(),
        "취소" | "취소해" | "취소해줘" | "그만" | "중단" | "cancel" | "abort" | "stop plan"
    )
}

pub(super) fn matches_explicit_office_room_name(lower_prompt: &str, room_name: &str) -> bool {
    let name_lower = room_name.trim().to_lowercase();
    if name_lower.is_empty() {
        return false;
    }
    let has_room_suffix = name_lower.ends_with('실')
        || name_lower.ends_with('팀')
        || name_lower.ends_with('방')
        || name_lower.ends_with("room");
    if has_room_suffix {
        return lower_prompt.contains(&name_lower);
    }
    let mentions_office = lower_prompt.contains("ai 사무실") || lower_prompt.contains("사무실");
    (mentions_office && lower_prompt.contains(&name_lower))
        || lower_prompt.contains(&format!("{name_lower}방"))
        || lower_prompt.contains(&format!("{name_lower} 방"))
        || lower_prompt.contains(&format!("{name_lower}실"))
        || lower_prompt.contains(&format!("{name_lower} 실"))
}

pub(super) fn infer_execution_role_for_plan(text: &str) -> (ModelTier, String, String) {
    let lower = text.to_lowercase();
    let is_coding = [
        "구현",
        "수정",
        "버그",
        "에러",
        "오류",
        "리팩토링",
        "테스트",
        "코드",
        "함수",
        "컴파일",
        "개발",
        "설계",
        "모듈",
        "fix",
        "implement",
        "refactor",
        "debug",
        "rust",
        "api",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if is_coding {
        (ModelTier::Coding, "developer".into(), "구현·실행".into())
    } else {
        (ModelTier::Balanced, "general".into(), "요청 실행".into())
    }
}

pub(super) fn build_plan_mode_prompt(request_text: &str) -> String {
    format!(
        "[PAO /plan 모드 — 계획 수립 및 질의응답]\n\
         지금은 실행 전 계획 단계입니다. 파일을 수정하거나 외부 발행/명령을 바로 실행하지 말고, 아래 형식으로 현재 요청에 맞는 실행 계획과 확인 질문을 작성해 주세요.\n\
         1) 목표와 진행 순서 (이 요청에 꼭 필요한 단계만 간결하게 정리)\n\
         2) 확인 질문 / 결정 필요 사항 (모호하거나 사용자 선택이 필요한 부분만 질문; 없으면 '추가 확인 필요 없음' 표시)\n\
         3) 실행 안내: 답변으로 계획을 다듬은 뒤 [실행] 버튼 또는 '진행해줘'를 입력하면 이 세션에서 바로 실행됩니다.\n\n\
         [사용자 요청]\n{request_text}"
    )
}

pub(super) fn build_plan_mode_followup_prompt(user_reply: &str) -> String {
    format!(
        "[PAO /plan 모드 — 사용자 답변 반영]\n\
         사용자가 위 계획/질문에 대해 아래와 같이 답변했습니다. 답변을 반영해 실행 계획을 업데이트하고, 아직 결정이 더 필요하면 추가 질문을 남기세요. 아직 실행은 시작하지 마세요.\n\n\
         [사용자 답변]\n{user_reply}"
    )
}

pub(super) fn build_plan_execute_prompt(title: &str) -> String {
    format!(
        "[PAO /plan 승인됨 — 실행 시작]\n\
         사용자가 계획({title}) 실행을 승인했습니다. 직전까지 합의된 계획과 사용자 답변 내용을 기준으로 이 세션에서 바로 실행을 시작하고 결과를 보고하세요. 진행 중 꼭 필요한 확인 질문이 생기면 사용자에게 바로 물어볼 수 있습니다."
    )
}
