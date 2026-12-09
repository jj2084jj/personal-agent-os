//! Automatic ~70% structured rolling session compaction.
//!
//! Avoids "Lost in the Middle" by folding older + middle turns into a structured
//! 4-section core state block placed at the very front of the handoff context,
//! while retaining the most recent turns verbatim at the tail.

use super::*;

pub(super) const MIN_AUTO_COMPACT_THRESHOLD_CHARS: u32 = 8_000;
pub(super) const MAX_AUTO_COMPACT_THRESHOLD_CHARS: u32 = 200_000;
const RECENT_MESSAGES_KEEP: usize = 6;
const MIN_MESSAGES_TO_COMPACT: usize = 10;
const MAX_SUMMARY_CHARS: usize = 3_600;
const COMPACTION_TIMEOUT_SECS: u64 = 25;

pub(super) fn clamp_compaction_threshold(chars: u32) -> u32 {
    if chars == 0 {
        DEFAULT_AUTO_COMPACT_THRESHOLD_CHARS
    } else {
        chars.clamp(MIN_AUTO_COMPACT_THRESHOLD_CHARS, MAX_AUTO_COMPACT_THRESHOLD_CHARS)
    }
}

pub(super) struct CompactionOutcome {
    pub session_id: SessionId,
    pub compacted_through_seq: u64,
    pub compacted_messages: u32,
    pub retained_messages: u32,
    pub original_chars: u32,
    pub compacted_chars: u32,
    pub summary: String,
    pub used_ai: bool,
}

impl Engine {
    /// Checks whether `session_id` crossed the configured auto-compaction threshold and
    /// spawns a non-blocking background rolling compaction task when eligible.
    pub(super) fn maybe_spawn_session_compaction(&mut self, session_id: SessionId) {
        if !self.routing_preferences.auto_compact_enabled {
            return;
        }
        if self.employee_runs.contains_key(&session_id) {
            return;
        }
        let (prev_summary, after_seq, agent) = {
            let Some(s) = self.sessions.get(&session_id) else {
                return;
            };
            if s.closed || s.compacting || s.agent == AgentKind::Mock {
                return;
            }
            (s.compacted_summary.clone(), s.compacted_through_seq, s.agent)
        };
        let _ = agent;
        let turns = collect_uncompacted_turns(&self.store, session_id, after_seq);
        if turns.len() < MIN_MESSAGES_TO_COMPACT {
            return;
        }
        let threshold = clamp_compaction_threshold(self.routing_preferences.auto_compact_threshold_chars) as usize;
        let prev_chars = prev_summary.as_deref().map(|s| s.chars().count()).unwrap_or(0);
        let turns_chars: usize = turns.iter().map(|(_, _, text)| text.chars().count()).sum();
        let total_chars = prev_chars + turns_chars;
        if total_chars < threshold {
            return;
        }

        let split_idx = turns.len().saturating_sub(RECENT_MESSAGES_KEEP);
        if split_idx == 0 {
            return;
        }
        let middle_turns = turns[..split_idx].to_vec();
        let recent_turns = &turns[split_idx..];
        let fold_through_seq = middle_turns.last().map(|(seq, _, _)| *seq).unwrap_or(after_seq);
        let recent_chars: usize = recent_turns.iter().map(|(_, _, text)| text.chars().count()).sum();
        let compacted_messages = middle_turns.len() as u32;
        let retained_messages = recent_turns.len() as u32;
        let original_chars = total_chars.min(u32::MAX as usize) as u32;

        if let Some(s) = self.sessions.get_mut(&session_id) {
            s.compacting = true;
        }
        let cli_runner = self.resolve_compression_cli_runner();
        let tx = self.tx.clone();

        tokio::spawn(async move {
            let (summary, used_ai) = if let Some((bin, argv_prefix, runtime)) = cli_runner
                && let Some(ai_summary) =
                    try_ai_compact_turns(&bin, &argv_prefix, runtime, prev_summary.as_deref(), &middle_turns).await
            {
                (ai_summary, true)
            } else {
                (compact_turns_locally(prev_summary.as_deref(), &middle_turns), false)
            };
            let compacted_chars = (summary.chars().count() + recent_chars).min(u32::MAX as usize) as u32;
            let _ = tx.send(Msg::SessionCompactionReady(CompactionOutcome {
                session_id,
                compacted_through_seq: fold_through_seq,
                compacted_messages,
                retained_messages,
                original_chars,
                compacted_chars,
                summary,
                used_ai,
            }));
        });
    }

    pub(super) fn apply_session_compaction_ready(&mut self, out: CompactionOutcome) -> pao_store::Result<()> {
        let can_apply = if let Some(s) = self.sessions.get_mut(&out.session_id) {
            s.compacting = false;
            !s.closed && out.compacted_through_seq > s.compacted_through_seq && self.live_task(out.session_id).is_none()
        } else {
            false
        };
        if !can_apply {
            return Ok(());
        }
        if let Some(s) = self.sessions.get_mut(&out.session_id) {
            s.compacted_summary = Some(out.summary.clone());
            s.compacted_through_seq = out.compacted_through_seq;
            s.agent_handle = None;
            s.generation += 1;
            s.resume_token = None;
            s.pending_handoff = true;
        }
        self.emit(
            out.session_id,
            None,
            EventBody::SessionCompacted {
                compacted_messages: out.compacted_messages,
                retained_messages: out.retained_messages,
                original_chars: out.original_chars,
                compacted_chars: out.compacted_chars,
                summary: out.summary,
                used_ai: out.used_ai,
            },
        )
    }
}

pub(super) fn collect_uncompacted_turns(
    store: &Store,
    session_id: SessionId,
    after_seq: u64,
) -> Vec<(u64, String, String)> {
    let Ok(events) = store.session_events_after(session_id, after_seq) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ev in events {
        match ev.body {
            EventBody::TaskCreated { text } => {
                let clean = text.trim();
                if !clean.is_empty() {
                    out.push((ev.seq, "user".into(), clean.to_string()));
                }
            }
            EventBody::AgentMessage { text } => {
                let clean = text.trim();
                if !clean.is_empty() {
                    out.push((ev.seq, "assistant".into(), clean.to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

fn build_rolling_compaction_prompt(previous_summary: Option<&str>, middle_turns: &[(u64, String, String)]) -> String {
    let mut body = String::new();
    if let Some(prev) = previous_summary.map(str::trim).filter(|s| !s.is_empty()) {
        body.push_str("[기존 핵심 상태 블록]\n");
        body.push_str(prev);
        body.push_str("\n\n");
    }
    body.push_str("[새로 압축할 중간 대화]\n");
    for (_, role, text) in middle_turns {
        let speaker = if role == "assistant" { "Assistant" } else { "User" };
        let excerpt: String = text.chars().take(1_200).collect();
        body.push_str(&format!("{speaker}: {excerpt}\n"));
    }
    format!(
        "아래 대화를 원문 대비 약 70% 이상 줄여 핵심 상태 블록으로 통합 압축하세요.\n\
         중간 대화에 나온 결정·제약·수치·경로가 절대 누락되지 않도록 반드시 아래 4개 섹션 형식으로만 한국어로 간결하게 출력하세요 (설명·코드블록 금지, 최대 2,500자):\n\
         [목표·요구사항]\n- ...\n\
         [확정된 결정·제약]\n- ...\n\
         [핵심 사실·파일·ID·수치]\n- ...\n\
         [미해결 항목·다음 단계]\n- ...\n\n\
         {body}"
    )
}

async fn try_ai_compact_turns(
    bin: &Path,
    argv_prefix: &[String],
    runtime: RuntimeKind,
    previous_summary: Option<&str>,
    middle_turns: &[(u64, String, String)],
) -> Option<String> {
    let prompt = build_rolling_compaction_prompt(previous_summary, middle_turns);
    let mut argv = argv_prefix.to_vec();
    match runtime {
        RuntimeKind::AgyCli => argv.push(format!("--print={prompt}")),
        _ => argv.push(prompt),
    }
    let scratch_dir = std::env::temp_dir().join(format!("pao-compact-{}", Uuid::now_v7()));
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
    let output = tokio::time::timeout(Duration::from_secs(COMPACTION_TIMEOUT_SECS), child.wait_with_output()).await;
    let _ = std::fs::remove_dir_all(&scratch_dir);
    let output = output.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.chars().count() < 20 {
        return None;
    }
    Some(truncate_to_chars(&text, MAX_SUMMARY_CHARS))
}

fn compact_turns_locally(previous_summary: Option<&str>, middle_turns: &[(u64, String, String)]) -> String {
    let mut out = String::new();
    if let Some(prev) = previous_summary.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&truncate_to_chars(prev, MAX_SUMMARY_CHARS / 2));
        out.push_str("\n\n");
    }
    let mut goals: Vec<String> = Vec::new();
    let mut decisions: Vec<String> = Vec::new();
    for (_, role, text) in middle_turns {
        let first_line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        if first_line.is_empty() {
            continue;
        }
        let concise = truncate_to_chars(first_line, 160);
        if role == "user" {
            if goals.len() < 8 && !goals.contains(&concise) {
                goals.push(concise);
            }
        } else if decisions.len() < 8 && !decisions.contains(&concise) {
            decisions.push(concise);
        }
    }
    if !goals.is_empty() {
        out.push_str("[목표·요구사항]\n");
        for g in &goals {
            out.push_str(&format!("- {g}\n"));
        }
    }
    if !decisions.is_empty() {
        out.push_str("\n[확정된 결정·핵심 결과]\n");
        for d in &decisions {
            out.push_str(&format!("- {d}\n"));
        }
    }
    truncate_to_chars(out.trim(), MAX_SUMMARY_CHARS)
}

fn truncate_to_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let head: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() { format!("{head}…") } else { head }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_compaction_threshold_bounds_values() {
        assert_eq!(clamp_compaction_threshold(0), DEFAULT_AUTO_COMPACT_THRESHOLD_CHARS);
        assert_eq!(clamp_compaction_threshold(1_000), MIN_AUTO_COMPACT_THRESHOLD_CHARS);
        assert_eq!(clamp_compaction_threshold(24_000), 24_000);
        assert_eq!(clamp_compaction_threshold(999_999), MAX_AUTO_COMPACT_THRESHOLD_CHARS);
    }

    #[test]
    fn local_rolling_compaction_preserves_middle_facts_and_shrinks_payload() {
        let mut turns = Vec::new();
        for i in 1..=12u64 {
            let role = if i % 2 == 1 { "user" } else { "assistant" };
            let body = if i == 5 {
                format!("중간 핵심 제약: 파일 경로는 /tmp/report-v2.md 이고 예산은 50만원 고정. {}", "세부내용 ".repeat(200))
            } else {
                format!("턴 {i} 대화 내용. {}", "반복설명 ".repeat(200))
            };
            turns.push((i, role.to_string(), body));
        }
        let raw_chars: usize = turns.iter().map(|(_, _, t)| t.chars().count()).sum();
        let summary = compact_turns_locally(None, &turns);
        assert!(summary.contains("/tmp/report-v2.md"), "middle core constraint must survive compaction");
        assert!(summary.chars().count() * 10 < raw_chars * 3, "compacted summary should achieve >=70% reduction");
    }
}
