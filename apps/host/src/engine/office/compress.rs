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
                verification_check: None,
            }
        })
        .collect();
    let summary_prompt =
        subtasks.iter().enumerate().map(|(i, s)| format!("{}) {}", i + 1, s.title)).collect::<Vec<_>>().join("\n");
    QueryResult::EmployeeDraft { suggested_name, summary_prompt, subtasks, used_ai: false }
}
