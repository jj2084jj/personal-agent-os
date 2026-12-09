//! Conversation-to-employee compression (AI CLI runner + local heuristic fallback).

use super::*;

impl Engine {
    pub(in crate::engine) fn spawn_compress_session_for_employee(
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

    pub(in crate::engine) fn resolve_compression_cli_runner(&mut self) -> Option<(PathBuf, Vec<String>, RuntimeKind)> {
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
    let Ok(events) = store.session_events_after(session_id, 0) else {
        return Vec::new();
    };
    let mut turns = Vec::new();
    for ev in events {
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
    const MAX_TURNS: usize = 24;
    if turns.len() > MAX_TURNS {
        turns.drain(0..turns.len() - MAX_TURNS);
    }
    turns
}

fn build_compression_prompt(turns: &[(String, String)]) -> String {
    let mut transcript = String::new();
    for (role, body) in turns {
        let excerpt: String = body.chars().take(900).collect();
        transcript.push_str(&format!("{role}: {excerpt}\n"));
    }
    format!(
        "다음 대화 세션의 내용을 분석해 나중에 AI 직원이 그대로 재사용할 수 있도록 체계적인 업무 매뉴얼과 순차 하위 작업으로 정리하세요.\n\
         반드시 설명 없이 아래 JSON 객체 1개만 출력하세요:\n\
         {{\"suggested_name\":\"역할이 드러나는 직원 이름(2~14자)\",\
         \"summary_prompt\":\"[목표]\\n...\\n[작업 규칙·톤]\\n...\\n[입력/출력]\\n...\\n[주의사항]\\n...\",\
         \"subtasks\":[{{\"title\":\"단계 제목\",\"prompt\":\"이 단계에서 수행할 구체적 지시문\",\"input_contract\":\"필요한 입력\",\"output_contract\":\"기대 결과물\"}}]}}\n\
         - 잡담·시행착오는 제거하고 대화에서 확정된 요구사항, 스타일/톤, 수정 피드백, 금지사항을 빠짐없이 반영하세요.\n\
         - 실제 실행 순서대로 2~6개의 명확한 하위 작업 단계로 나누세요.\n\n\
         [대화 내용]\n{transcript}"
    )
}

async fn try_ai_compress_session(
    bin: &Path,
    argv_prefix: &[String],
    runtime: RuntimeKind,
    turns: &[(String, String)],
) -> Option<QueryResult> {
    let prompt = build_compression_prompt(turns);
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
    let output = tokio::time::timeout(Duration::from_secs(35), child.wait_with_output()).await;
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
            verification_check: None,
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

fn clean_requirement_line(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | '>' | '#' | '.' | ')') || c.is_ascii_digit())
        .trim();
    if trimmed.chars().count() < 3 || trimmed.starts_with("```") {
        return None;
    }
    Some(trimmed.to_string())
}

fn extract_structured_steps(user_msgs: &[String], assistant_msgs: &[String]) -> Vec<String> {
    let mut steps: Vec<String> = Vec::new();
    for msg in user_msgs {
        for part in msg.split(['\n', '>']) {
            if let Some(clean) = clean_requirement_line(part)
                && !steps.iter().any(|s| s == &clean)
            {
                steps.push(clean);
            }
        }
    }
    if steps.len() < 2 {
        for msg in assistant_msgs.iter().rev().take(3) {
            for line in msg.lines() {
                let t = line.trim();
                let looks_like_step = t.starts_with("- ")
                    || t.starts_with("* ")
                    || t.starts_with("1.")
                    || t.starts_with("2.")
                    || t.starts_with("3.");
                if looks_like_step
                    && let Some(clean) = clean_requirement_line(t)
                    && !steps.iter().any(|s| s == &clean)
                {
                    steps.push(clean);
                    if steps.len() >= 5 {
                        break;
                    }
                }
            }
        }
    }
    if steps.is_empty() {
        steps.push("대화에서 요청된 목표와 입력 자료 확인".to_string());
        steps.push("핵심 작업 수행 및 결과 정리".to_string());
    } else if steps.len() == 1 {
        let single = steps.remove(0);
        steps.push(format!("{single} — 입력 자료 및 조건 파악"));
        steps.push(format!("{single} — 본 작업 실행 및 결과 정리"));
    }
    steps.truncate(6);
    steps
}

fn synthesize_local_manual(goal: &str, requirements: &[String], constraints: &[String]) -> String {
    let mut sections = Vec::new();
    sections.push(format!("[목표]\n- {goal}"));
    if !requirements.is_empty() {
        let body = requirements
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{}. {r}", i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("[작업 절차]\n{body}"));
    }
    if !constraints.is_empty() {
        let body = constraints.iter().map(|c| format!("- {c}")).collect::<Vec<_>>().join("\n");
        sections.push(format!("[주의사항·반영된 피드백]\n{body}"));
    }
    sections.join("\n\n")
}

fn compress_conversation_locally(turns: &[(String, String)]) -> QueryResult {
    let user_msgs: Vec<String> = turns
        .iter()
        .filter(|(role, _)| role == "User")
        .map(|(_, body)| body.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let assistant_msgs: Vec<String> = turns
        .iter()
        .filter(|(role, _)| role == "Assistant")
        .map(|(_, body)| body.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let goal = user_msgs
        .first()
        .and_then(|m| m.lines().find_map(clean_requirement_line))
        .unwrap_or_else(|| "대화에서 요청된 업무 수행".to_string());

    let suggested_name = {
        let mut s: String = goal.chars().take(18).collect();
        if goal.chars().count() > 18 {
            s.push('…');
        }
        if s.is_empty() { "새 담당 직원".to_string() } else { s }
    };

    let steps = extract_structured_steps(&user_msgs, &assistant_msgs);
    let constraints: Vec<String> = user_msgs
        .iter()
        .skip(1)
        .filter_map(|m| m.lines().find_map(clean_requirement_line))
        .filter(|c| !steps.iter().any(|s| s == c))
        .take(4)
        .collect();

    let subtasks: Vec<EmployeeSubtaskWire> = steps
        .iter()
        .enumerate()
        .map(|(idx, step_text)| {
            let title: String = step_text.chars().take(40).collect();
            EmployeeSubtaskWire {
                id: format!("step-{}", idx + 1),
                title,
                prompt: step_text.clone(),
                assignee_employee_id: None,
                depends_on: if idx == 0 { vec![] } else { vec![format!("step-{idx}")] },
                input_contract: None,
                output_contract: None,
                verification_check: None,
            }
        })
        .collect();
    let summary_prompt = synthesize_local_manual(&goal, &steps, &constraints);
    QueryResult::EmployeeDraft { suggested_name, summary_prompt, subtasks, used_ai: false }
}
