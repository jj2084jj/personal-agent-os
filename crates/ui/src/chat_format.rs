//! Pure chat formatting helpers for concise Korean tool/skill labels and code-free replies.
//!
//! Kept decoupled from GPUI widgets so formatting rules remain cohesive, easy to maintain,
//! and independently unit-tested.

/// Maps internal skill IDs to readable Korean display names.
pub(crate) fn friendly_skill_name(skill_id: &str) -> String {
    let trimmed = skill_id.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "naver-blog" => "네이버 블로그".into(),
        "tistory-blog" => "티스토리 블로그".into(),
        "browser-operator" => "브라우저 자동화".into(),
        "reasoning" => "추론".into(),
        "research" | "web-research" => "자료 조사".into(),
        "writer" | "content-writer" => "문서 작성".into(),
        "" => "스킬".into(),
        _ => trimmed.replace(['-', '_'], " "),
    }
}

/// Extracts a skill ID from a `skill_load` input summary (JSON or plain key/value text).
fn extract_skill_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed)
        && let Some(id) = v.get("id").or_else(|| v.get("skill_id")).and_then(|s| s.as_str())
    {
        let id = id.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    // `pao_client::summarize` often extracts the plain value or `"id=..."`.
    let token = trimmed
        .strip_prefix("id=")
        .or_else(|| trimmed.strip_prefix("skill_id="))
        .unwrap_or(trimmed)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c| matches!(c, '"' | '\'' | ',' | '{' | '}'));
    (!token.is_empty() && token.len() <= 64 && !token.contains('/')).then(|| token.to_string())
}

/// Returns `(in_progress_verb, done_noun)` for a tool invocation without leaking raw identifiers.
fn tool_korean_action(name: &str, input: &str) -> (String, String) {
    let n = name.trim();
    match n {
        "mcp__pao__browser_goto" => ("브라우저 접근 중…".into(), "브라우저 접근".into()),
        "mcp__pao__browser_snapshot" => ("웹 화면 읽는 중…".into(), "웹 화면 확인".into()),
        "mcp__pao__browser_screenshot" => ("화면 캡처 중…".into(), "화면 캡처".into()),
        "mcp__pao__browser_click" | "mcp__pao__browser_press" | "mcp__pao__browser_type" => {
            ("브라우저 조작 중…".into(), "브라우저 조작".into())
        }
        "mcp__pao__browser_login" => ("로그인 처리 중…".into(), "로그인 처리".into()),
        "mcp__pao__account_http_get" => ("외부 API 조회 중…".into(), "외부 API 조회".into()),
        "mcp__pao__browser_upload_file" => ("파일 업로드 중…".into(), "파일 업로드".into()),
        "mcp__pao__browser_download" => ("파일 다운로드 중…".into(), "파일 다운로드".into()),
        "mcp__pao__generate_image" => ("이미지 생성 중…".into(), "이미지 생성".into()),
        "mcp__pao__generate_video" => ("영상 생성 중…".into(), "영상 생성".into()),
        "mcp__pao__browser_resume" => ("브라우저 이어받기 중…".into(), "브라우저 이어받기".into()),
        "mcp__pao__blog_draft_save" => ("블로그 임시저장 중…".into(), "블로그 임시저장".into()),
        "mcp__pao__blog_publish" => ("블로그 발행 중…".into(), "블로그 발행".into()),
        "mcp__pao__skill_load" => {
            let label = extract_skill_id(input).map(|id| friendly_skill_name(&id)).unwrap_or_else(|| "스킬".into());
            (format!("{label} 스킬 준비 중…"), format!("{label} 스킬 준비"))
        }
        "mcp__pao__git_run" => ("저장소 작업 중…".into(), "저장소 작업".into()),
        "mcp__pao__pkg_install" => ("도구 설치 중…".into(), "도구 설치".into()),
        "mcp__pao__workflow_run" => ("협업 작업 실행 중…".into(), "협업 작업".into()),
        "Read" | "Glob" | "Grep" | "LS" => ("자료 확인 중…".into(), "자료 확인".into()),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => ("문서 정리 중…".into(), "문서 정리".into()),
        "Bash" | "command_execution" => ("작업 실행 중…".into(), "작업 실행".into()),
        "WebFetch" | "WebSearch" => ("웹 검색 중…".into(), "웹 검색".into()),
        "Task" | "Agent" => ("세부 작업 처리 중…".into(), "세부 작업".into()),
        other if other.starts_with("mcp__pao__browser_") => ("브라우저 접근 중…".into(), "브라우저 작업".into()),
        other if other.starts_with("mcp__pao__blog_") => ("블로그 작업 중…".into(), "블로그 작업".into()),
        other if other.starts_with("mcp__pao__skill_") => ("스킬 확인 중…".into(), "스킬 확인".into()),
        other if other.starts_with("mcp__") => ("연동 도구 작업 중…".into(), "연동 도구 작업".into()),
        _ => ("작업 처리 중…".into(), "작업 처리".into()),
    }
}

/// Formats a tool execution row into a single concise Korean status string.
pub(crate) fn friendly_tool_status(name: &str, input: &str, result: Option<bool>) -> String {
    let (running, noun) = tool_korean_action(name, input);
    match result {
        None => running,
        Some(true) => format!("{noun} 완료"),
        Some(false) => format!("{noun} 실패"),
    }
}

/// Normalizes live `active_activity` text (which may contain raw tool names like `"Read 실행 중 (a.rs)"`)
/// into concise Korean status text for the chat indicator.
pub(crate) fn friendly_activity_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "작업 처리 중…".into();
    }
    if let Some((tool_part, _rest)) = trimmed.split_once(" 실행 중") {
        return friendly_tool_status(tool_part.trim(), "", None);
    }
    if trimmed.starts_with("mcp__")
        || matches!(
            trimmed,
            "Read" | "Glob" | "Grep" | "LS" | "Write" | "Edit" | "MultiEdit" | "Bash" | "WebFetch" | "WebSearch"
        )
    {
        return friendly_tool_status(trimmed, "", None);
    }
    trimmed.to_string()
}

/// Removes fenced code blocks (```` ```...``` ````) from chat markdown so assistant messages
/// remain concise and readable without dumping raw code.
pub(crate) fn strip_code_blocks_for_chat(markdown: &str) -> String {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut prev_blank = false;

    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let is_blank = trimmed.is_empty();
        if is_blank && prev_blank {
            continue;
        }
        prev_blank = is_blank;
        out.push(line);
    }

    let cleaned = out.join("\n").trim().to_string();
    if cleaned.is_empty() && !markdown.trim().is_empty() {
        "처리를 완료했습니다.".into()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_tools_and_skills_to_concise_korean_labels() {
        assert_eq!(friendly_tool_status("mcp__pao__browser_goto", "https://naver.com", None), "브라우저 접근 중…");
        assert_eq!(
            friendly_tool_status("mcp__pao__browser_goto", "https://naver.com", Some(true)),
            "브라우저 접근 완료"
        );
        assert_eq!(friendly_tool_status("mcp__pao__skill_load", r#"{"id":"naver-blog"}"#, None), "네이버 블로그 스킬 준비 중…");
        assert_eq!(friendly_tool_status("Read", "src/main.rs", Some(true)), "자료 확인 완료");
        assert_eq!(friendly_tool_status("Bash", "ls -la", Some(false)), "작업 실행 실패");
        assert_eq!(friendly_activity_label("Read 실행 중 (crates/ui/src/lib.rs)"), "자료 확인 중…");
        assert_eq!(friendly_activity_label("승인 대기 중"), "승인 대기 중");
    }

    #[test]
    fn strips_fenced_code_blocks_without_losing_prose() {
        let raw = "작업을 완료했습니다.\n\n```python\nprint('hello')\n```\n\n다음 단계로 진행할까요?";
        assert_eq!(strip_code_blocks_for_chat(raw), "작업을 완료했습니다.\n\n다음 단계로 진행할까요?");

        let code_only = "```bash\nls -la\n```";
        assert_eq!(strip_code_blocks_for_chat(code_only), "처리를 완료했습니다.");
    }
}
