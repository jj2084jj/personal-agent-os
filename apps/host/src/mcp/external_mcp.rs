//! Streamable HTTP / SSE external MCP client & proxy for `pao-host` (`ADR-033`).
//! Injects Vault credentials strictly via `/usr/bin/curl -K -` stdin config so tokens
//! never appear in argv, child agent environments, or logs.

use pao_protocol::{McpAuthKind, McpToolInfo, McpWritePolicy};
use pao_vault::{McpIntegration, McpRegistry, get_mcp_secret, validate_mcp_url};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const MCP_HTTP_TIMEOUT_SECS: &str = "25";
const MCP_MAX_RESPONSE_CHARS: usize = 120_000;
const MCP_MAX_DOWNLOAD_BYTES: &str = "4194304";

/// Escapes a value for curl's `-K -` stdin config format.
fn escape_curl_config_value(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Redacts a secret token from any error message or HTTP body before returning to agents/UI.
fn redact_token(text: &str, secret: Option<&str>) -> String {
    let Some(tok) = secret.filter(|s| !s.is_empty()) else {
        return text.to_string();
    };
    text.replace(tok, "[REDACTED]")
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() { format!("{collected}\n... [truncated]") } else { collected }
}

/// Parses either a direct JSON-RPC response body or a Streamable HTTP SSE (`text/event-stream`)
/// body (`data: {...}`) and returns the final JSON-RPC message matching `expected_id` (if any).
pub(crate) fn parse_mcp_http_body(body: &str, expected_id: Option<u64>) -> Result<Value, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err("외부 MCP 서버가 빈 응답을 반환했습니다".into());
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Ok(v);
    }
    let mut last_json: Option<Value> = None;
    for line in trimmed.lines() {
        let l = line.trim();
        let Some(data) = l.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(payload) {
            if let Some(eid) = expected_id
                && v.get("id").and_then(Value::as_u64) == Some(eid)
            {
                return Ok(v);
            }
            last_json = Some(v);
        }
    }
    last_json.ok_or_else(|| format!("외부 MCP 응답을 JSON-RPC로 파싱할 수 없습니다: {}", truncate_chars(trimmed, 300)))
}

fn extract_session_id_from_headers(headers: &str) -> Option<String> {
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("mcp-session-id")
        {
            let val = v.trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn build_auth_header(integration: &McpIntegration, secret: Option<&str>) -> Result<Option<String>, String> {
    match integration.auth_kind {
        McpAuthKind::None => Ok(None),
        McpAuthKind::Bearer => match secret.map(str::trim).filter(|s| !s.is_empty()) {
            Some(tok) => {
                if tok.contains('\r') || tok.contains('\n') {
                    return Err("토큰에 허용되지 않는 줄바꿈 문자가 포함되어 있습니다".into());
                }
                Ok(Some(format!("Authorization: Bearer {tok}")))
            }
            None => Ok(None),
        },
        McpAuthKind::Header => match secret.map(str::trim).filter(|s| !s.is_empty()) {
            Some(tok) => {
                if tok.contains('\r') || tok.contains('\n') {
                    return Err("인증 헤더 값에 허용되지 않는 줄바꿈 문자가 포함되어 있습니다".into());
                }
                let name = integration.auth_header.as_deref().unwrap_or("X-API-Key").trim();
                Ok(Some(format!("{name}: {tok}")))
            }
            None => Ok(None),
        },
    }
}

/// Sends a single JSON-RPC POST request to an external MCP endpoint using `/usr/bin/curl -K -`.
async fn post_mcp_jsonrpc(
    url: &str,
    auth_header: Option<&str>,
    session_id: Option<&str>,
    payload: &Value,
    secret_for_redaction: Option<&str>,
    timeout_secs: &str,
) -> Result<(u16, Option<String>, String), String> {
    let body_bytes = serde_json::to_vec(payload).map_err(|e| format!("JSON 직렬화 실패: {e}"))?;
    let tmp_dir = std::env::temp_dir();
    let nonce = pao_protocol::Uuid::now_v7();
    let body_path = tmp_dir.join(format!("pao-mcp-req-{nonce}.json"));
    let hdr_path = tmp_dir.join(format!("pao-mcp-hdr-{nonce}.txt"));

    pao_vault::write_bytes_atomic(&body_path, &body_bytes)?;

    let mut cfg = format!("url = \"{}\"\n", escape_curl_config_value(url));
    cfg.push_str("request = \"POST\"\n");
    cfg.push_str("header = \"Content-Type: application/json\"\n");
    cfg.push_str("header = \"Accept: application/json, text/event-stream\"\n");
    if let Some(h) = auth_header {
        cfg.push_str(&format!("header = \"{}\"\n", escape_curl_config_value(h)));
    }
    if let Some(sid) = session_id {
        cfg.push_str(&format!("header = \"Mcp-Session-Id: {}\"\n", escape_curl_config_value(sid)));
    }
    cfg.push_str(&format!("data-binary = \"@{}\"\n", escape_curl_config_value(&body_path.display().to_string())));

    let mut child = Command::new("/usr/bin/curl")
        .args([
            "--silent",
            "--show-error",
            "--max-time",
            timeout_secs,
            "--max-filesize",
            MCP_MAX_DOWNLOAD_BYTES,
            "--dump-header",
            &hdr_path.display().to_string(),
            "--write-out",
            "\n%{http_code}",
            "-K",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            let _ = std::fs::remove_file(&body_path);
            let _ = std::fs::remove_file(&hdr_path);
            format!("curl 실행 실패: {e}")
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(cfg.as_bytes()).await;
    }

    let out = child.wait_with_output().await;
    let resp_headers = std::fs::read_to_string(&hdr_path).unwrap_or_default();
    let _ = std::fs::remove_file(&body_path);
    let _ = std::fs::remove_file(&hdr_path);

    let out = out.map_err(|e| format!("외부 MCP 요청 실패: {e}"))?;
    if !out.status.success() {
        let stderr = redact_token(&String::from_utf8_lossy(&out.stderr), secret_for_redaction);
        return Err(format!("외부 MCP 연결 실패: {}", stderr.trim()));
    }

    let full = String::from_utf8_lossy(&out.stdout);
    let (body, code_str) = full.rsplit_once('\n').unwrap_or(("", full.as_ref()));
    let status = code_str.trim().parse::<u16>().unwrap_or(0);
    let new_sid = extract_session_id_from_headers(&resp_headers).or_else(|| session_id.map(str::to_string));
    Ok((status, new_sid, redact_token(body, secret_for_redaction)))
}

async fn initialize_session(
    url: &str,
    auth_header: Option<&str>,
    secret: Option<&str>,
    timeout_secs: &str,
) -> Result<Option<String>, String> {
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "pao-host", "version": env!("CARGO_PKG_VERSION") }
        }
    });
    let (status, sid, body) = post_mcp_jsonrpc(url, auth_header, None, &init_req, secret, timeout_secs).await?;
    if status == 401 || status == 403 {
        return Err(format!("인증 실패 (HTTP {status}): 토큰이 유효한지 확인해주세요"));
    }
    if !(200..300).contains(&status) {
        return Err(format!("MCP initialize 실패 (HTTP {status}): {}", truncate_chars(body.trim(), 240)));
    }
    let parsed = parse_mcp_http_body(&body, Some(1))?;
    if let Some(err) = parsed.get("error") {
        let msg = err.get("message").and_then(Value::as_str).unwrap_or("unknown initialize error");
        return Err(format!("MCP initialize 오류: {msg}"));
    }
    // Best-effort `notifications/initialized`.
    let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let _ = post_mcp_jsonrpc(url, auth_header, sid.as_deref(), &notif, secret, "5").await;
    Ok(sid)
}
/// Probes an external HTTP MCP server (`initialize` + `tools/list`) and returns discovered tools.
pub async fn probe_integration(data_dir: &Path, integration: &McpIntegration) -> Result<Vec<McpToolInfo>, String> {
    let url = validate_mcp_url(&integration.url)?;
    let secret = if integration.auth_kind == McpAuthKind::None {
        None
    } else {
        get_mcp_secret(data_dir, &integration.id)?
    };
    let auth_header = build_auth_header(integration, secret.as_deref())?;
    let sid = initialize_session(&url, auth_header.as_deref(), secret.as_deref(), MCP_HTTP_TIMEOUT_SECS).await?;

    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    });
    let (status, _, body) = post_mcp_jsonrpc(
        &url,
        auth_header.as_deref(),
        sid.as_deref(),
        &list_req,
        secret.as_deref(),
        MCP_HTTP_TIMEOUT_SECS,
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!("MCP tools/list 실패 (HTTP {status}): {}", truncate_chars(body.trim(), 240)));
    }
    let parsed = parse_mcp_http_body(&body, Some(2))?;
    if let Some(err) = parsed.get("error") {
        let msg = err.get("message").and_then(Value::as_str).unwrap_or("unknown tools/list error");
        return Err(format!("MCP tools/list 오류: {msg}"));
    }
    let tools_arr = parsed
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(Value::as_array)
        .ok_or("MCP tools/list 응답에 tools 배열이 없습니다")?;

    let mut out = Vec::with_capacity(tools_arr.len());
    for item in tools_arr {
        let Some(name) = item.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let description = item.get("description").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let read_only = item
            .get("annotations")
            .and_then(|a| a.get("readOnlyHint"))
            .and_then(Value::as_bool)
            .unwrap_or_else(|| pao_core::is_external_mcp_read_only_name(name));
        let input_schema = item.get("inputSchema").cloned();
        out.push(McpToolInfo { name: name.to_string(), description, read_only, input_schema });
    }
    Ok(out)
}

/// Loads all enabled external integrations (primary `mcp_integrations.json` + read-only fallback
/// from legacy `mcp_servers.json` for IDs not present in the registry).
pub(crate) fn load_effective_integrations(data_dir: &Path) -> Vec<(McpIntegration, Option<String>)> {
    let mut out: Vec<(McpIntegration, Option<String>)> = McpRegistry::new(data_dir)
        .list()
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.enabled)
        .map(|m| (m, None))
        .collect();

    let legacy_path = data_dir.join("mcp_servers.json");
    if let Ok(raw) = std::fs::read_to_string(&legacy_path)
        && let Ok(map) = serde_json::from_str::<HashMap<String, Value>>(&raw)
    {
        for (id, entry) in map {
            if out.iter().any(|(m, _)| m.id == id) || pao_vault::validate_mcp_id(&id).is_err() {
                continue;
            }
            let Some(url) = entry.get("url").and_then(Value::as_str) else { continue };
            let Ok(valid_url) = validate_mcp_url(url) else { continue };
            let bearer =
                entry.get("bearer").and_then(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let auth_kind = if bearer.is_some() { McpAuthKind::Bearer } else { McpAuthKind::None };
            out.push((
                McpIntegration {
                    id: id.clone(),
                    preset: "legacy".into(),
                    display_name: id,
                    url: valid_url,
                    auth_kind,
                    auth_header: None,
                    enabled: true,
                    write_policy: McpWritePolicy::Allow,
                    cached_tools: Vec::new(),
                    last_checked_at: None,
                    last_error: None,
                },
                bearer,
            ));
        }
    }
    out
}

/// Checks whether a tool on an external MCP integration is read-only (cached metadata first,
/// falling back to name heuristic).
pub fn is_external_tool_read_only(integration: &McpIntegration, remote_tool: &str) -> bool {
    integration
        .cached_tools
        .iter()
        .find(|t| t.name == remote_tool)
        .map(|t| t.read_only)
        .unwrap_or_else(|| pao_core::is_external_mcp_read_only_name(remote_tool))
}

/// Builds MCP `tools/list` JSON definitions (`ext__<server_id>__<tool_name>`) for all enabled
/// external integrations allowed for the current session.
pub(crate) async fn list_enabled_external_tools(
    data_dir: &Path,
    block_always_ask: bool,
    caller_allowed: bool,
) -> Vec<Value> {
    if !caller_allowed {
        return Vec::new();
    }
    let reg = McpRegistry::new(data_dir);
    let entries = load_effective_integrations(data_dir);
    let mut out = Vec::new();

    for (integration, legacy_secret) in entries {
        let tools = if !integration.cached_tools.is_empty() {
            integration.cached_tools.clone()
        } else if legacy_secret.is_none() {
            match probe_integration(data_dir, &integration).await {
                Ok(discovered) => {
                    let _ = reg.update_probe_result(
                        &integration.id,
                        Some(discovered.clone()),
                        None,
                        pao_protocol::Utc::now(),
                    );
                    discovered
                }
                Err(_) => continue,
            }
        } else {
            let auth_header = build_auth_header(&integration, legacy_secret.as_deref()).ok().flatten();
            let sid =
                match initialize_session(&integration.url, auth_header.as_deref(), legacy_secret.as_deref(), "10").await
                {
                    Ok(s) => s,
                    Err(_) => continue,
                };
            let list_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} });
            let Ok((status, _, body)) = post_mcp_jsonrpc(
                &integration.url,
                auth_header.as_deref(),
                sid.as_deref(),
                &list_req,
                legacy_secret.as_deref(),
                "10",
            )
            .await
            else {
                continue;
            };
            if !(200..300).contains(&status) {
                continue;
            }
            let Ok(parsed) = parse_mcp_http_body(&body, Some(2)) else { continue };
            parsed
                .get("result")
                .and_then(|r| r.get("tools"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let name = item.get("name").and_then(Value::as_str)?.trim();
                            if name.is_empty() {
                                return None;
                            }
                            let description =
                                item.get("description").and_then(Value::as_str).unwrap_or("").trim().to_string();
                            let read_only = item
                                .get("annotations")
                                .and_then(|a| a.get("readOnlyHint"))
                                .and_then(Value::as_bool)
                                .unwrap_or_else(|| pao_core::is_external_mcp_read_only_name(name));
                            Some(McpToolInfo {
                                name: name.to_string(),
                                description,
                                read_only,
                                input_schema: item.get("inputSchema").cloned(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default()
        };

        for t in tools {
            if !t.read_only {
                if integration.write_policy == McpWritePolicy::ReadOnly {
                    continue;
                }
                if block_always_ask && integration.write_policy == McpWritePolicy::Ask {
                    continue;
                }
            }
            let schema = t
                .input_schema
                .unwrap_or_else(|| json!({ "type": "object", "properties": {}, "additionalProperties": true }));
            let desc = if t.description.is_empty() {
                format!("[{}] {}", integration.display_name, t.name)
            } else {
                format!("[{}] {}", integration.display_name, t.description)
            };
            out.push(json!({
                "name": format!("ext__{}__{}", integration.id, t.name),
                "description": desc,
                "inputSchema": schema,
            }));
        }
    }
    out
}

/// Calls a proxied external MCP tool (`ext__<server_id>__<remote_tool>`).
pub(crate) async fn call_external_tool(
    data_dir: &Path,
    server_id: &str,
    remote_tool: &str,
    args: &Value,
    block_always_ask: bool,
    caller_allowed: bool,
) -> Result<String, String> {
    if !caller_allowed {
        return Err("권한 없음: 이 기기 세션에서는 외부 MCP 연동을 호출할 수 없습니다".into());
    }
    let entries = load_effective_integrations(data_dir);
    let Some((integration, legacy_secret)) = entries.into_iter().find(|(m, _)| m.id == server_id) else {
        return Err(format!("활성화된 외부 MCP 연동을 찾을 수 없습니다: `{server_id}`"));
    };

    let read_only = is_external_tool_read_only(&integration, remote_tool);
    if !read_only {
        match integration.write_policy {
            McpWritePolicy::ReadOnly => {
                return Err(format!(
                    "정책 차단: `{}` 연동은 읽기 전용으로 설정되어 있어 `{remote_tool}` 호출이 차단되었습니다",
                    integration.display_name
                ));
            }
            McpWritePolicy::Ask if block_always_ask => {
                return Err(format!(
                    "정책 차단: `{}` 연동이 '쓰기만 승인'으로 설정되어 있어 승인 훅이 없는 런타임에서 `{remote_tool}`을 실행할 수 없습니다",
                    integration.display_name
                ));
            }
            McpWritePolicy::Allow | McpWritePolicy::Ask => {}
        }
    }

    let url = validate_mcp_url(&integration.url)?;
    let secret = if let Some(s) = legacy_secret {
        Some(s)
    } else if integration.auth_kind == McpAuthKind::None {
        None
    } else {
        get_mcp_secret(data_dir, &integration.id)?
    };
    let auth_header = build_auth_header(&integration, secret.as_deref())?;
    let sid = initialize_session(&url, auth_header.as_deref(), secret.as_deref(), MCP_HTTP_TIMEOUT_SECS).await?;

    let call_req = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": remote_tool,
            "arguments": args
        }
    });
    let (status, _, body) = post_mcp_jsonrpc(
        &url,
        auth_header.as_deref(),
        sid.as_deref(),
        &call_req,
        secret.as_deref(),
        MCP_HTTP_TIMEOUT_SECS,
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "[{}] `{remote_tool}` 호출 실패 (HTTP {status}): {}",
            integration.display_name,
            truncate_chars(body.trim(), 400)
        ));
    }
    let parsed = parse_mcp_http_body(&body, Some(3))?;
    if let Some(err) = parsed.get("error") {
        let msg = err.get("message").and_then(Value::as_str).unwrap_or("unknown MCP error");
        return Err(format!("[{}] `{remote_tool}` 오류: {msg}", integration.display_name));
    }
    let result = parsed.get("result").cloned().unwrap_or(Value::Null);
    let is_error = result.get("isError").and_then(Value::as_bool).unwrap_or(false);
    let rendered = render_mcp_content(&result);
    let safe = truncate_chars(&redact_token(&rendered, secret.as_deref()), MCP_MAX_RESPONSE_CHARS);
    if is_error { Err(safe) } else { Ok(safe) }
}

fn render_mcp_content(result: &Value) -> String {
    if let Some(arr) = result.get("content").and_then(Value::as_array) {
        let parts: Vec<String> = arr
            .iter()
            .filter_map(|item| {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    Some(t.to_string())
                } else {
                    serde_json::to_string_pretty(item).ok()
                }
            })
            .collect();
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    serde_json::to_string_pretty(result).unwrap_or_else(|_| result.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_json_and_sse_event_stream_responses() {
        let plain = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}"#;
        let v = parse_mcp_http_body(plain, Some(2)).unwrap();
        assert_eq!(v["id"], 2);

        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"get_issue\"}]}}\n";
        let v2 = parse_mcp_http_body(sse, Some(2)).unwrap();
        assert_eq!(v2["id"], 2);
        assert_eq!(v2["result"]["tools"][0]["name"], "get_issue");
    }

    #[test]
    fn extracts_mcp_session_id_header_case_insensitively() {
        let headers = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nmcp-session-id: sess-abc-123\r\n";
        assert_eq!(extract_session_id_from_headers(headers).as_deref(), Some("sess-abc-123"));
    }
}
