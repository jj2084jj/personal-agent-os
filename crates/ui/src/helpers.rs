use crate::{chat_format, tokens::*};
use gpui::{AnyElement, Hsla, ImageFormat, div, img, prelude::*, px, relative, rgb};
use pao_client::facade::{ActiveSessionVm, SessionSummaryVm, agent_display_label, agent_short_label};
use pao_client::{Item, TurnMetrics};
use pao_protocol::*;
use std::path::{Path, PathBuf};

/// Monospace for commands and tool output. iOS can't resolve named font families
/// through GPUI's text system (it panics), so the phone uses the system font.
#[cfg(target_os = "ios")]
pub(crate) const MONO: &str = ".SystemUIFont";
#[cfg(not(target_os = "ios"))]
pub(crate) const MONO: &str = "Menlo";

/// Remote iOS builds connect with the Device role (ADR-019): admin write forms
/// stay hidden and only Mac Owner builds expose pairing/account/skill mutations.
#[cfg(target_os = "ios")]
pub(crate) const IS_REMOTE_IOS: bool = true;
#[cfg(not(target_os = "ios"))]
pub(crate) const IS_REMOTE_IOS: bool = false;


pub(crate) const AUTO_MODEL_OPTION_LABEL: &str = "Auto · 작업별 자동 배정";

pub(crate) const CLAUDE_MODELS: &[(&str, Option<&str>)] = &[
    (AUTO_MODEL_OPTION_LABEL, Some(AUTO_MODEL_ID)),
    ("기본", None),
    ("Sonnet", Some("sonnet")),
    ("Opus", Some("opus")),
    ("Haiku", Some("haiku")),
    ("Claude Opus 5.5", Some("claude-opus-5-5")),
    ("Claude Sonnet 5.5", Some("claude-sonnet-5-5")),
    ("Claude Haiku 5.5", Some("claude-haiku-5-5")),
    ("Claude Fable 5.2", Some("claude-fable-5-2")),
];

pub(crate) const AGY_MODELS: &[(&str, Option<&str>)] = &[
    (AUTO_MODEL_OPTION_LABEL, Some(AUTO_MODEL_ID)),
    ("기본", None),
    ("Gemini 4 Neon (High)", Some("gemini-4-neon-high")),
    ("Gemini 4 Neon (Medium)", Some("gemini-4-neon-medium")),
    ("Gemini 4 Carbon (High)", Some("gemini-4-carbon-high")),
    ("Gemini 4 Carbon (Medium)", Some("gemini-4-carbon-medium")),
    ("Gemini 4 Carbon (Low)", Some("gemini-4-carbon-low")),
    ("Gemini 4 Hydrogen (Medium)", Some("gemini-4-hydrogen-medium")),
    ("Claude Opus 5.5 (High)", Some("claude-opus-5-5-high")),
    ("Claude Opus 5.5 (Medium)", Some("claude-opus-5-5-medium")),
    ("Claude Sonnet 5.5 (High)", Some("claude-sonnet-5-5-high")),
    ("Claude Sonnet 5.5 (Medium)", Some("claude-sonnet-5-5-medium")),
    ("Gemini 2.5 Pro", Some("gemini-2.5-pro")),
    ("Gemini 2.5 Flash", Some("gemini-2.5-flash")),
];

pub(crate) const CODEX_MODELS: &[(&str, Option<&str>)] = &[
    (AUTO_MODEL_OPTION_LABEL, Some(AUTO_MODEL_ID)),
    ("기본", None),
    ("GPT-5 Codex", Some("gpt-5-codex")),
    ("GPT-5.5", Some("gpt-5.5")),
    ("GPT-4.1", Some("gpt-4.1")),
    ("o3", Some("o3")),
];

pub(crate) fn models_for_agent(agent: AgentKind) -> &'static [(&'static str, Option<&'static str>)] {
    match agent {
        AgentKind::Claude | AgentKind::Mock => CLAUDE_MODELS,
        AgentKind::Agy => AGY_MODELS,
        AgentKind::Codex => CODEX_MODELS,
    }
}

pub(crate) fn image_format(p: &Path) -> Option<ImageFormat> {
    match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::Webp),
        _ => None,
    }
}

pub(crate) fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
}

pub(crate) fn strip_uuid_prefix(s: &str) -> &str {
    // Matches canonical UUID (`8-4-4-4-12` hex + `-` = 36 chars) followed by `_`.
    if let Some((head, tail)) = s.split_once('_')
        && head.len() == 36
    {
        let parts: Vec<&str> = head.split('-').collect();
        if parts.len() == 5
            && [8usize, 4, 4, 4, 12].iter().enumerate().all(|(idx, &expected)| {
                parts[idx].len() == expected && parts[idx].bytes().all(|b| b.is_ascii_hexdigit())
            })
            && !tail.is_empty()
        {
            return tail;
        }
    }
    s
}

/// Strips server `upl_<32hex>_` and iOS picker `<uuid>_` temp prefixes for readable chip/toast labels.
pub(crate) fn display_attachment_name(p: &Path) -> String {
    let raw = file_name(p);
    let mut s = raw.as_str();
    if let Some(rest) = s.strip_prefix("upl_")
        && let Some((hex_id, tail)) = rest.split_once('_')
        && hex_id.len() == 32
        && hex_id.bytes().all(|b| b.is_ascii_hexdigit())
        && !tail.is_empty()
    {
        s = tail;
    }
    s = strip_uuid_prefix(s);
    if s.is_empty() { raw } else { s.to_string() }
}

pub(crate) fn session_display_name(s: &SessionSummaryVm) -> String {
    s.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "새 대화".to_string())
}

pub(crate) fn office_access_label(level: OfficeAccessLevel) -> &'static str {
    match level {
        OfficeAccessLevel::Off => "차단",
        OfficeAccessLevel::ReadOnly => "읽기 전용",
        OfficeAccessLevel::Manage => "관리 허용",
    }
}

pub(crate) fn truncate_chars(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push('…');
    }
    out
}

/// Pure UTF-8-safe 2-line collapsible preview helper (`UX-09`, Strict DRY).
///
/// Preserves explicit newlines while soft-wrapping lines longer than `max_chars_per_line`
/// Unicode scalar characters. Returns `(preview, is_truncated)`.
pub(crate) fn preview_two_lines(text: &str, max_chars_per_line: usize) -> (String, bool) {
    let width = max_chars_per_line.max(1);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim_end();
    if trimmed.is_empty() {
        return (String::new(), false);
    }

    let mut visual_lines: Vec<(String, bool)> = Vec::with_capacity(2);
    let mut truncated = false;

    'outer: for (para_idx, raw_line) in trimmed.split('\n').enumerate() {
        let chars: Vec<char> = raw_line.chars().collect();
        if chars.is_empty() {
            if visual_lines.len() >= 2 {
                truncated = true;
                break;
            }
            visual_lines.push((String::new(), para_idx > 0));
            continue;
        }
        let mut offset = 0usize;
        while offset < chars.len() {
            if visual_lines.len() >= 2 {
                truncated = true;
                break 'outer;
            }
            let end = (offset + width).min(chars.len());
            let chunk: String = chars[offset..end].iter().collect();
            let is_new_para = para_idx > 0 && offset == 0;
            visual_lines.push((chunk, is_new_para));
            offset = end;
        }
    }

    if !truncated {
        return (trimmed.to_string(), false);
    }

    if let Some((last_line, _)) = visual_lines.last_mut() {
        let last_chars: Vec<char> = last_line.chars().collect();
        let cut = if last_chars.len() >= width { width.saturating_sub(1) } else { last_chars.len() };
        let prefix: String = last_chars[..cut].iter().collect();
        *last_line = format!("{}…", prefix.trim_end());
    }

    let mut out = String::new();
    for (idx, (line, is_new_para)) in visual_lines.into_iter().enumerate() {
        if idx > 0 && is_new_para {
            out.push('\n');
        }
        out.push_str(&line);
    }
    (out, true)
}

/// Renders multiline text cleanly as stacked `div()` lines preserving explicit newlines (`UX-09`).
pub(crate) fn render_multiline_text(text: &str, color: Hsla) -> gpui::Div {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim_end();
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_0p5()
        .text_sm()
        .line_height(relative(1.45))
        .text_color(color)
        .children(trimmed.split('\n').map(|line| {
            if line.is_empty() {
                div().w_full().min_h(px(12.))
            } else {
                div().w_full().min_w_0().child(line.to_string())
            }
        }))
}

/// Translates English host/protocol/network error messages into clear Korean for the UI.
pub(crate) fn localize_error_message(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "알 수 없는 오류가 발생했습니다.".into();
    }
    // Already contains Korean characters: keep as-is.
    if trimmed.chars().any(|c| ('가'..='힣').contains(&c)) {
        return trimmed.to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("not_found_error") || lower.contains("api error: 404") {
        return "선택한 모델을 현재 런타임에서 찾을 수 없습니다 (404). 다른 모델이나 런타임을 선택하세요.".into();
    }
    if lower.contains("unparseable message") || lower.contains("failed to parse") || lower.contains("unknown variant") {
        return "호스트와 메시지 형식이 맞지 않습니다. Mac 호스트를 최신 버전으로 재시작해 주세요.".into();
    }
    if lower.contains("host connection is not available")
        || lower.contains("disconnected")
        || lower.contains("not connected")
    {
        return "호스트에 연결되어 있지 않습니다. 연결 상태를 확인해 주세요.".into();
    }
    if lower.contains("connection refused") || lower.contains("connect error") || lower.contains("websocket") {
        return "호스트 서버에 연결할 수 없습니다. 서버 실행 상태와 네트워크를 확인해 주세요.".into();
    }
    if lower.contains("approvals cannot be queued while offline") {
        return "오프라인 상태에서는 승인할 수 없습니다. 재연결 후 다시 시도해 주세요.".into();
    }
    if lower.contains("no session is currently selected")
        || lower.contains("session not found")
        || lower.contains("no active session")
    {
        return "선택된 세션이 없습니다. 먼저 새 세션을 만들거나 세션을 선택해 주세요.".into();
    }
    if lower.contains("message text cannot be empty") {
        return "메시지 내용을 입력해 주세요.".into();
    }
    if lower.contains("no running task") {
        return "현재 중지할 실행 중인 작업이 없습니다.".into();
    }
    if lower.contains("secrets or credentials cannot be saved") {
        return "보안 정책상 API 키·토큰·비밀번호는 즐겨찾기에 저장할 수 없습니다.".into();
    }
    if lower.contains("favorite was not found") || lower.contains("favorite not found") {
        return "저장된 프롬프트를 찾을 수 없습니다.".into();
    }
    if lower.contains("this build cannot pair") {
        return "이 빌드에서는 기기 페어링을 지원하지 않습니다.".into();
    }
    if lower.contains("invite") || lower.contains("pairing code") || lower.contains("pair code") {
        return "초대 코드 형식이 올바르지 않거나 만료되었습니다. Mac에서 다시 복사해 주세요.".into();
    }
    if lower.contains("requires host owner permission") || lower.contains("owneronlyforbidden") {
        return "소유자 전용 기능입니다.".into();
    }
    if lower.contains("unauthorized")
        || lower.contains("invalid token")
        || lower.contains("owner role")
        || lower.contains("forbidden")
    {
        return "권한이 없습니다. Mac 호스트(소유자)에서 실행하거나 기기 연결을 다시 확인해 주세요.".into();
    }
    if lower.contains("failed to spawn") || lower.contains("no such file or directory") {
        return "실행 파일(CLI)을 찾지 못했거나 시작에 실패했습니다. Mac 호스트에 해당 CLI가 설치되어 있는지 확인해 주세요.".into();
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return "응답 시간이 초과되었습니다. 잠시 후 다시 시도해 주세요.".into();
    }
    if lower.contains("budget") || lower.contains("cost cap") {
        return "설정된 작업 예산 한도를 초과해 작업이 중단되었습니다.".into();
    }
    if lower.contains("policy") || lower.contains("denied") {
        return "보안 정책에 의해 요청이 차단되었습니다.".into();
    }
    if lower.contains("expired") {
        return "유효 시간이 만료되었습니다. 다시 요청해 주세요.".into();
    }
    if lower.contains("too large") || lower.contains("truncated") {
        return "데이터 크기가 제한을 초과했습니다.".into();
    }
    format!("요청을 처리하는 중 오류가 발생했습니다. ({trimmed})")
}

pub(crate) fn model_display_label(model: Option<&str>) -> String {
    match model {
        None | Some("") => "기본".to_string(),
        Some(m) if is_auto_model(m) => "Auto".to_string(),
        Some(m) => CLAUDE_MODELS
            .iter()
            .chain(AGY_MODELS.iter())
            .chain(CODEX_MODELS.iter())
            .find_map(|(label, val)| (*val == Some(m)).then(|| (*label).to_string()))
            .unwrap_or_else(|| m.to_string()),
    }
}

pub(crate) fn provider_agent_kind(p: &ProviderStatusWire) -> AgentKind {
    if p.id == "agy-cli" || p.provider == "antigravity" || p.provider == "google" || p.id.starts_with("google") {
        AgentKind::Agy
    } else if p.id == "codex-cli" || p.provider == "openai" || p.id.starts_with("openai") || p.id.starts_with("codex") {
        AgentKind::Codex
    } else {
        AgentKind::Claude
    }
}

/// Returns `true` when `model_id` belongs to `agent` (or is empty / `Auto`).
pub(crate) fn model_matches_agent(agent: AgentKind, model_id: &str) -> bool {
    let trimmed = model_id.trim();
    if trimmed.is_empty() || is_auto_model(trimmed) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    match agent {
        AgentKind::Claude | AgentKind::Mock => {
            lower.contains("claude") || matches!(lower.as_str(), "sonnet" | "opus" | "haiku")
        }
        AgentKind::Agy => lower.contains("gemini") || lower.contains("agy"),
        AgentKind::Codex => {
            lower.contains("gpt")
                || lower.contains("codex")
                || lower.starts_with("o1")
                || lower.starts_with("o3")
                || lower.starts_with("o4")
        }
    }
}

/// Returns `true` when `model_id` is eligible for `provider` (Antigravity CLI supports both Gemini and Claude models).
pub(crate) fn model_matches_provider(provider: &ProviderStatusWire, model_id: &str) -> bool {
    let trimmed = model_id.trim();
    if trimmed.is_empty() || is_auto_model(trimmed) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if provider.id == "agy-cli" || provider.provider == "antigravity" {
        return lower.contains("gemini") || lower.contains("agy") || lower.contains("claude");
    }
    model_matches_agent(provider_agent_kind(provider), trimmed)
}

/// Drops stale or cross-platform model IDs so chat badges and pickers never display an unrelated runtime's model.
pub(crate) fn sanitized_model_for_chat<'a>(
    raw_model: Option<&'a str>,
    provider: Option<&ProviderStatusWire>,
    agent: AgentKind,
) -> Option<&'a str> {
    let trimmed = raw_model?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_auto_model(trimmed) {
        return raw_model;
    }
    if let Some(p) = provider {
        if !model_matches_provider(p, trimmed) {
            return None;
        }
        if !p.models.is_empty()
            && !p.models.iter().any(|pm| pm.model_id == trimmed && model_matches_provider(p, &pm.model_id))
        {
            return None;
        }
        return raw_model;
    }
    model_matches_agent(agent, trimmed).then_some(trimmed)
}

pub(crate) fn provider_display_name(p: &ProviderStatusWire) -> &str {
    if p.display_name.is_empty() { p.id.as_str() } else { p.display_name.as_str() }
}

/// Filters host-reported providers down to connected & gate-ready platforms eligible for chat selection (`UX-06`).
pub(crate) fn selectable_providers(providers: &[ProviderStatusWire]) -> Vec<&ProviderStatusWire> {
    providers.iter().filter(|p| p.connected && p.gate_ready).collect()
}

/// Builds the model options for a connected platform, always prepending the per-platform `Auto` entry (`ORCH-07`).
pub(crate) fn provider_model_options(provider: &ProviderStatusWire) -> Vec<ProviderModelWire> {
    let mut out = Vec::with_capacity(provider.models.len() + 2);
    out.push(ProviderModelWire {
        model_id: AUTO_MODEL_ID.to_string(),
        label: AUTO_MODEL_OPTION_LABEL.to_string(),
        verification: "verified".to_string(),
        failure_reason: None,
    });
    let matching_models: Vec<ProviderModelWire> = provider
        .models
        .iter()
        .filter(|m| !is_auto_model(&m.model_id) && model_matches_provider(provider, &m.model_id))
        .cloned()
        .collect();
    if matching_models.is_empty() {
        let fallback_id = if model_matches_provider(provider, &provider.default_model) {
            provider.default_model.clone()
        } else {
            String::new()
        };
        out.push(ProviderModelWire {
            model_id: fallback_id.clone(),
            label: if fallback_id.is_empty() { "기본".to_string() } else { fallback_id },
            verification: "candidate".to_string(),
            failure_reason: None,
        });
    } else {
        out.extend(matching_models);
    }
    out
}

pub(crate) fn format_count_with_commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub(crate) fn format_duration_compact(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let total_secs = ms / 1000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins}m {secs}s")
    }
}

pub(crate) fn format_tokens_compact(input_tokens: u64, output_tokens: u64) -> Option<String> {
    let total = input_tokens.saturating_add(output_tokens);
    if total == 0 {
        return None;
    }
    Some(format!(
        "{} tok (in {} · out {})",
        format_count_with_commas(total),
        format_count_with_commas(input_tokens),
        format_count_with_commas(output_tokens),
    ))
}

/// Formats elapsed duration and token usage for the right side of an assistant reply footer.
/// Returns `None` when no positive duration or token count is recorded.
pub(crate) fn format_turn_metrics_compact(metrics: &TurnMetrics) -> Option<String> {
    let dur = metrics.elapsed_ms.filter(|&ms| ms > 0).map(format_duration_compact);
    let tok = format_tokens_compact(metrics.input_tokens, metrics.output_tokens);
    match (dur, tok) {
        (Some(d), Some(t)) => Some(format!("{d} · {t}")),
        (Some(d), None) => Some(d),
        (None, Some(t)) => Some(t),
        (None, None) => None,
    }
}

/// Formats per-message route attribution badge (`ORCH-07`).
pub(crate) fn format_route_badge_label(route: &RouteAttributionWire) -> String {
    let model = if route.model.is_empty() { "기본" } else { route.model.as_str() };
    let mut parts = vec![route.role_label.clone(), route.tier.clone(), model.to_string()];
    if let Some(from) = route.downgraded_from.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("하위 티어 폴백 ({from})"));
    }
    if let Some(from) = route.cross_fallback_from.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("교차 전환 ({from})"));
    }
    parts.join(" · ")
}

/// Returns true when a running office employee should appear in the active chat composer bar.
pub(crate) fn should_show_running_employee_in_session(emp: &OfficeScheduleWire, selected_sid: Option<SessionId>) -> bool {
    emp.is_running && selected_sid.is_some() && emp.active_session_id == selected_sid
}

/// Formats the status text displayed on the in-session employee progress bar.
pub(crate) fn running_employee_bar_label(emp_name: &str, step_label: &str, is_paused: bool, needs_input: bool) -> String {
    if is_paused {
        format!("{emp_name} 일시 중지 (대화 입력 시 재개) · {step_label}")
    } else if needs_input {
        format!("{emp_name} (확인 필요) · {step_label}")
    } else {
        format!("{emp_name} 작업 중 · {step_label}")
    }
}

pub(crate) fn default_profile_id_for_agent(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude | AgentKind::Mock => "claude-cli",
        AgentKind::Agy => "agy-cli",
        AgentKind::Codex => "codex-cli",
    }
}

/// Formats the display label for a provider profile (preferring `profile_id` over coarse
/// `AgentKind` so Direct APIs like `google-direct` / `raon-direct` display accurately).
pub(crate) fn profile_display_label(profile_id: Option<&str>, agent: AgentKind) -> &'static str {
    match profile_id.map(str::trim) {
        Some("anthropic-direct") => "Claude API",
        Some("google-direct") => "Google Gemini API",
        Some("raon-direct") => "Krafton Raon API",
        Some("openai-direct") => "OpenAI API",
        Some("claude-cli") => "Claude Code",
        Some("agy-cli") => "Antigravity (agy)",
        Some("codex-cli") => "Codex CLI",
        Some("gemini-cli") => "Gemini CLI",
        Some("local-api") => "Local API",
        _ => agent_display_label(agent),
    }
}

/// Short provider tag for compact sidebar/home session badges (e.g. `[Raon]`, `[Gemini API]`).
pub(crate) fn profile_short_label(profile_id: Option<&str>, agent: AgentKind) -> &'static str {
    match profile_id.map(str::trim) {
        Some("anthropic-direct") => "Claude API",
        Some("google-direct") => "Gemini API",
        Some("raon-direct") => "Raon",
        Some("openai-direct") => "OpenAI",
        Some("claude-cli") => "Claude",
        Some("agy-cli") => "agy",
        Some("codex-cli") => "Codex",
        Some("gemini-cli") => "Gemini",
        Some("local-api") => "Local",
        _ => agent_short_label(agent),
    }
}

/// Formats the display label for the active session's provider profile.
pub(crate) fn session_provider_display_label(summary: &SessionSummaryVm) -> &'static str {
    profile_display_label(summary.profile_id.as_deref(), summary.agent)
}

/// Resolves `(agent, profile_id)` for a new unsaved chat draft.
/// When host providers are loaded and at least one is connected & gate-ready, never falls back
/// to a disconnected CLI (`claude-cli` / `codex-cli`); selects the first connected provider.
pub(crate) fn resolve_draft_provider(
    draft_agent: AgentKind,
    draft_profile_id: Option<&str>,
    loaded_providers: Option<&[ProviderStatusWire]>,
) -> (AgentKind, Option<String>) {
    if let Some(all) = loaded_providers {
        let connected = selectable_providers(all);
        if !connected.is_empty() {
            if let Some(pid) = draft_profile_id.map(str::trim).filter(|s| !s.is_empty())
                && let Some(p) = connected.iter().copied().find(|p| p.id == pid)
            {
                return (provider_agent_kind(p), Some(p.id.clone()));
            }
            let default_pid = default_profile_id_for_agent(draft_agent);
            if let Some(p) = connected.iter().copied().find(|p| p.id == default_pid) {
                return (provider_agent_kind(p), Some(p.id.clone()));
            }
            let first = connected[0];
            return (provider_agent_kind(first), Some(first.id.clone()));
        }
    }
    (draft_agent, draft_profile_id.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
}

/// Resolves `(agent, profile_id)` for the composer chip and model selector.
/// Existing sessions never inherit local `draft_profile_id`, keeping top header, bottom chip,
/// desktop, and mobile strictly synchronized.
pub(crate) fn resolve_composer_provider(
    active_session: Option<(AgentKind, Option<&str>)>,
    draft_agent: AgentKind,
    draft_profile_id: Option<&str>,
    loaded_providers: Option<&[ProviderStatusWire]>,
) -> (AgentKind, String) {
    if let Some((agent, session_profile_id)) = active_session {
        let pid = session_profile_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| default_profile_id_for_agent(agent).to_string());
        return (agent, pid);
    }
    let (agent, pid) = resolve_draft_provider(draft_agent, draft_profile_id, loaded_providers);
    let resolved_pid = pid.unwrap_or_else(|| default_profile_id_for_agent(agent).to_string());
    (agent, resolved_pid)
}

/// Formats the compact in-flight model + activity indicator rendered under streaming/thinking.
pub(crate) fn format_active_work_status(session: &ActiveSessionVm) -> (String, String) {
    let route_matches_session = session.active_route.as_ref().is_some_and(|route| {
        session
            .summary
            .profile_id
            .as_deref()
            .filter(|p| !p.is_empty())
            .is_none_or(|p| p == route.profile_id)
    });
    let model_text = if route_matches_session
        && let Some(route) = &session.active_route
    {
        let model = if route.model.is_empty() { "기본" } else { route.model.as_str() };
        format!("{} · {} ({} · {})", route.profile_id, model, route.role_label, route.tier)
    } else {
        let platform = session
            .summary
            .profile_id
            .as_deref()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| agent_short_label(session.summary.agent));
        let model_label = model_display_label(session.summary.model.as_deref());
        format!("{platform} · {model_label}")
    };
    let activity_text = chat_format::friendly_activity_label(
        session.active_activity.as_deref().unwrap_or(""),
    );
    (model_text, activity_text)
}

pub(crate) fn format_pao_usage_line(quota: &ProviderQuotaStatusWire) -> String {
    let base = format!(
        "PAO 누적 사용량: 입력 {} · 출력 {} 토큰",
        format_count_with_commas(quota.pao_input_tokens),
        format_count_with_commas(quota.pao_output_tokens),
    );
    if quota.pao_cost_micros > 0 { format!("{base} · 비용 ${:.4}", quota.pao_cost_usd()) } else { base }
}

/// Converts remaining quota percentage into `(used_pct, remaining_pct, used_ratio)` for a gauge bar.
pub(crate) fn quota_bucket_gauge(remaining_percent: Option<u8>) -> Option<(u8, u8, f32)> {
    let remaining = remaining_percent?.min(100);
    let used = 100 - remaining;
    Some((used, remaining, f32::from(used) / 100.0))
}

/// Computes `(total_tokens, output_pct, output_ratio)` for the PAO cumulative output-vs-total gauge bar.
pub(crate) fn pao_token_output_gauge(input_tokens: u64, output_tokens: u64) -> Option<(u64, u8, f32)> {
    let total = input_tokens.saturating_add(output_tokens);
    if total == 0 {
        return None;
    }
    let ratio = (output_tokens as f64 / total as f64).clamp(0.0, 1.0);
    let out_pct = (ratio * 100.0).round().clamp(0.0, 100.0) as u8;
    Some((total, out_pct, ratio as f32))
}

/// Toggles inclusion of `profile_id` in the cross-platform fallback priority list (`ORCH-09`).
pub(crate) fn toggle_fallback_priority(priority: &[String], profile_id: &str) -> Vec<String> {
    let mut next = priority.to_vec();
    if let Some(pos) = next.iter().position(|id| id == profile_id) {
        next.remove(pos);
    } else {
        next.push(profile_id.to_string());
    }
    next
}

/// Moves `profile_id` one slot up (`move_up == true`) or down (`move_up == false`) in `priority` (`ORCH-09`).
pub(crate) fn reorder_fallback_priority(priority: &[String], profile_id: &str, move_up: bool) -> Vec<String> {
    let mut next = priority.to_vec();
    let Some(pos) = next.iter().position(|id| id == profile_id) else {
        return next;
    };
    if move_up && pos > 0 {
        next.swap(pos, pos - 1);
    } else if !move_up && pos + 1 < next.len() {
        next.swap(pos, pos + 1);
    }
    next
}

/// Controls whether the iOS native UIKit `UITextView` composer overlay should be visible.
/// Must return `false` whenever any navigation drawer, dropdown, favorites tray, or modal
/// (`show_hire_modal`, `renaming_session`, `account_form`) is active over the chat screen.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_show_native_composer(
    in_chat_view: bool,
    aside_open: bool,
    select_open: bool,
    favorites_tray_open: bool,
    hire_modal_open: bool,
    renaming_session: bool,
    account_form_open: bool,
    has_transport: bool,
) -> bool {
    in_chat_view
        && !aside_open
        && !select_open
        && !favorites_tray_open
        && !hire_modal_open
        && !renaming_session
        && !account_form_open
        && has_transport
}

/// Security UX invariant: credential login, handoff resume, final blog publish,
/// and high-risk CLI/package/git actions (`ORCH-20`) must always be approved one time.
pub(crate) fn allows_session_approval(req: &ApprovalRequest) -> bool {
    pao_client::facade::allows_session_approval(req)
}

/// Translates technical tool names and inputs into clear Korean action labels and
/// readable target summaries for approval cards.
pub(crate) fn friendly_approval_title(req: &ApprovalRequest) -> (String, String) {
    let field = |k: &str| req.input.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let fallback_summary = || truncate_chars(&pao_client::summarize(&req.input), 180);

    match req.tool.as_str() {
        "Bash" => {
            let cmd = field("command").map(|s| truncate_chars(s, 180)).unwrap_or_else(fallback_summary);
            ("터미널 명령 실행".into(), cmd)
        }
        "mcp__pao__git_run" => {
            let action = field("action").unwrap_or("git");
            let args = req
                .input
                .get("args")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let target = if args.is_empty() { format!("git {action}") } else { format!("git {action} {args}") };
            ("Git 작업 실행 (Host 중계)".into(), truncate_chars(&target, 180))
        }
        "mcp__pao__pkg_install" => {
            let mgr = field("manager").unwrap_or("pkg");
            let pkgs = req
                .input
                .get("packages")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let target = if pkgs.is_empty() { mgr.to_string() } else { format!("{mgr}: {pkgs}") };
            ("패키지 설치 (Host 샌드박스)".into(), truncate_chars(&target, 180))
        }
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => {
            let path = field("file_path")
                .or_else(|| field("notebook_path"))
                .or_else(|| field("path"))
                .map(|s| truncate_chars(s, 180))
                .unwrap_or_else(fallback_summary);
            ("파일 수정/저장".into(), path)
        }
        "mcp__pao__browser_login" => {
            let account = field("account_id").or_else(|| field("account"));
            let kind = field("field").map(|f| match f {
                "username" => "아이디",
                "password" => "비밀번호",
                other => other,
            });
            let target = match (account, kind) {
                (Some(a), Some(k)) => format!("{a} · {k}"),
                (Some(a), None) => a.to_string(),
                (None, Some(k)) => k.to_string(),
                (None, None) => fallback_summary(),
            };
            ("계정 로그인 자동 입력".into(), target)
        }
        "mcp__pao__blog_draft_save" | "mcp__pao__blog_publish" => {
            let title = if req.tool == "mcp__pao__blog_publish" {
                "블로그 최종 공개 발행"
            } else {
                "블로그 임시저장"
            };
            let channel = field("channel").or_else(|| field("platform")).or_else(|| field("site"));
            let post_title = field("title").or_else(|| field("post_title")).or_else(|| field("slug"));
            let target = match (channel, post_title) {
                (Some(c), Some(t)) => format!("{c} · {}", truncate_chars(t, 120)),
                (Some(c), None) => c.to_string(),
                (None, Some(t)) => truncate_chars(t, 140),
                (None, None) => fallback_summary(),
            };
            (title.into(), target)
        }
        "mcp__pao__workflow_run" => {
            let name = field("name")
                .or_else(|| req.input.get("workflow").and_then(|w| w.get("name")).and_then(|v| v.as_str()))
                .map(|s| truncate_chars(s, 140))
                .unwrap_or_else(fallback_summary);
            ("멀티 에이전트 워크플로 실행".into(), name)
        }
        other => (other.to_string(), fallback_summary()),
    }
}

pub(crate) fn approval_ttl_hint(expires_at_ms: i64) -> Option<String> {
    if expires_at_ms <= 0 {
        return None;
    }
    let now_ms =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let rem_secs = (expires_at_ms - now_ms) / 1000;
    if rem_secs <= 0 {
        Some("시간 만료됨 — 다시 요청하세요".into())
    } else if rem_secs < 60 {
        Some(format!("유효 시간 약 {rem_secs}초 남음"))
    } else {
        Some(format!("유효 시간 약 {}분 남음", (rem_secs as u64).div_ceil(60)))
    }
}

/// width / height from the file header (PNG, GIF, JPEG), so the image box keeps its
/// proportions when scaled to the screen width instead of reserving its full height.
pub(crate) fn aspect_ratio(b: &[u8]) -> Option<f32> {
    let be = |i: usize| Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as f32);
    let (w, h) = if b.starts_with(b"\x89PNG") {
        (
            u32::from_be_bytes(b.get(16..20)?.try_into().ok()?) as f32,
            u32::from_be_bytes(b.get(20..24)?.try_into().ok()?) as f32,
        )
    } else if b.starts_with(b"GIF8") {
        (u16::from_le_bytes([*b.get(6)?, *b.get(7)?]) as f32, u16::from_le_bytes([*b.get(8)?, *b.get(9)?]) as f32)
    } else if b.starts_with(&[0xFF, 0xD8]) {
        // Walk JPEG segments to the first start-of-frame marker.
        let mut i = 2;
        loop {
            if *b.get(i)? != 0xFF {
                return None;
            }
            let marker = *b.get(i + 1)?;
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                break (be(i + 7)?, be(i + 5)?);
            }
            i += 2 + be(i + 2)? as usize;
        }
    } else {
        return None;
    };
    (w > 0. && h > 0.).then_some(w / h)
}

/// An image a chat item refers to: a browser screenshot, or an image file the agent wrote.
pub(crate) fn item_image(item: &Item) -> Option<PathBuf> {
    match item {
        Item::Tool { name, result: Some((true, out)), .. } if name == "mcp__pao__browser_screenshot" => {
            Some(PathBuf::from(out.trim()))
        }
        Item::Tool { name, input, result: Some((true, _)), .. }
            if matches!(name.as_str(), "Write" | "Edit") && image_format(Path::new(input)).is_some() =>
        {
            Some(PathBuf::from(input))
        }
        _ => None,
    }
}

/// The ratio sits on a wrapper: GPUI's `img` falls back to the bitmap's pixel height
/// whenever its width is relative, so the image just fills the wrapper.
pub(crate) fn sized_img((im, ratio): (impl Into<gpui::ImageSource>, Option<f32>), max: gpui::Pixels) -> impl IntoElement {
    let frame = div().w_full().max_w(max).rounded(px(RADIUS_INPUT_MD)).overflow_hidden();
    let frame = match ratio {
        Some(r) => frame.aspect_ratio(r),
        None => frame.h(px(300.)),
    };
    frame.child(img(im).size_full().object_fit(gpui::ObjectFit::Contain))
}

/// High-contrast static QR box: always white (`0xffffff`) surface + ink (`0x0a0b0d`) modules,
/// even when Dark mode (`0x0a0b0d` canvas) is active (ADR-023).
pub(crate) fn qr(text: &str, compact: bool) -> AnyElement {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else {
        return div().child("QR을 만들 수 없습니다").into_any_element();
    };
    let w = code.width();
    let colors = code.to_colors();
    let cell_px = if compact { (260.0 / w.max(1) as f32).floor().clamp(2.0, 4.0) } else { 4.0 };
    let cell = px(cell_px);
    div()
        .p_3()
        .rounded(px(RADIUS_INPUT_MD))
        .border_1()
        .border_color(rgb(QR_BORDER_LIGHT_HEX))
        .bg(rgb(QR_SURFACE_LIGHT_HEX))
        .flex_none()
        .w(cell * (w as f32) + px(24.))
        .flex()
        .flex_col()
        .children(colors.chunks(w).map(|row| {
            div().flex().children(
                row.iter().map(|c| div().size(cell).when(*c == qrcode::Color::Dark, |d| d.bg(rgb(QR_MODULE_DARK_HEX)))),
            )
        }))
        .into_any_element()
}

pub(crate) fn event_label(b: &EventBody) -> String {
    let short = |s: &str| s.chars().take(80).collect::<String>();
    match b {
        EventBody::SessionCreated { workspace, .. } => format!("세션 생성 {}", workspace.display()),
        EventBody::SessionClosed => "세션 종료".into(),
        EventBody::ArtifactDeleted { path, .. } => format!("결과물 삭제 {}", path.display()),
        EventBody::AgentAttached { .. } => "에이전트 연결".into(),
        EventBody::AgentExited { code } => format!("에이전트 종료 {code:?}"),
        EventBody::TaskCreated { text } => format!("작업: {}", short(text)),
        EventBody::TaskStateChanged { state } => format!("상태 → {state:?}"),
        EventBody::AgentMessage { text } => format!("응답: {}", short(text)),
        EventBody::ToolStarted { name, input, .. } => format!("도구 {name} {}", pao_client::summarize(input)),
        EventBody::ToolFinished { ok, .. } => format!("도구 완료 ok={ok}"),
        EventBody::ApprovalRequested(r) => format!("승인 요청 {} {}", r.tool, pao_client::summarize(&r.input)),
        EventBody::ApprovalResolved { resolution, .. } => format!("승인 결과 {resolution:?}"),
        EventBody::PolicyDecision { tool, allowed, reason } => {
            format!("정책 {tool} {} ({reason})", if *allowed { "허용" } else { "차단" })
        }
        EventBody::Usage { cost_usd, .. } => format!("사용량 ${:.4}", cost_usd.unwrap_or(0.0)),
        EventBody::SkillActivated { skill_id, .. } => format!("스킬 활성화 {skill_id}"),
        EventBody::WorkflowStarted { spec, .. } => format!("워크플로 시작 {}", spec.name),
        EventBody::WorkflowStepChanged { step_id, state, .. } => format!("워크플로 단계 {step_id} → {state:?}"),
        EventBody::WorkflowFinished { ok, .. } => format!("워크플로 종료 ok={ok}"),
        EventBody::ModelChanged { model } => {
            format!("모델 변경 → {}", model.as_deref().unwrap_or("기본"))
        }
        EventBody::ProviderChanged { profile_id, model, handoff_messages, .. } => {
            format!(
                "런타임 전환 → {} ({}, 핸드오프 {}건)",
                profile_id,
                model.as_deref().unwrap_or("기본"),
                handoff_messages
            )
        }
        EventBody::RouteAssigned { attribution } => format!(
            "모델 배정 → {} · {} ({} · {})",
            attribution.profile_id, attribution.model, attribution.role_label, attribution.tier
        ),
        EventBody::WorkflowPlanProposed { title, steps, .. } => {
            format!("작업 계획 제안: {} ({}단계)", short(title), steps.len())
        }
        EventBody::WorkflowPlanResolved { plan_id, approved } => {
            format!("작업 계획 {} ({})", if *approved { "승인" } else { "취소" }, short(plan_id))
        }
        EventBody::OfficeStateUpdated { snapshot } => {
            format!("AI 오피스 상태 갱신 (방 {}개)", snapshot.rooms.len())
        }
        EventBody::DeviceOfficeAccessChanged { device_id, access } => {
            format!("기기 AI 사무실 권한 변경 ({device_id} → {})", office_access_label(*access))
        }
        EventBody::DeviceLocalCliControlChanged { device_id, enabled } => {
            format!("기기 로컬 CLI 제어 권한 변경 ({device_id} → {})", if *enabled { "허용" } else { "차단" })
        }
        EventBody::DeviceAccountAccessChanged { device_id, enabled } => {
            format!("기기 계정 접근 권한 변경 ({device_id} → {})", if *enabled { "허용" } else { "차단" })
        }
        EventBody::SessionAlert { title, message, .. } => {
            format!("알림: {} - {}", short(title), short(message))
        }
        EventBody::SessionCompacted {
            compacted_messages,
            retained_messages,
            original_chars,
            compacted_chars,
            ..
        } => {
            let pct = if *original_chars > 0 {
                (original_chars.saturating_sub(*compacted_chars) as u64 * 100 / *original_chars as u64).min(99)
            } else {
                70
            };
            format!("세션 자동 압축 ({pct}% 절감 · {compacted_messages}개 요약, {retained_messages}개 유지)")
        }
    }
}
