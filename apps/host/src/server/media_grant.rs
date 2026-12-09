//! External HTTP MCP (Clipflow) ephemeral MediaImport upload grant helpers.

use super::Gateway;
use pao_protocol::*;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClipflowMcpConfig {
    url: String,
    bearer: String,
}

fn parse_clipflow_mcp_config(raw: &str) -> Result<ClipflowMcpConfig, String> {
    let root: serde_json::Value = serde_json::from_str(raw).map_err(|e| format!("invalid mcp_servers.json: {e}"))?;
    let entry = root
        .get("clipflow")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "clipflow entry not configured in mcp_servers.json".to_string())?;
    let url = entry
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "clipflow.url missing in mcp_servers.json".to_string())?
        .to_string();
    let bearer = entry
        .get("bearer")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "clipflow.bearer missing in mcp_servers.json".to_string())?
        .to_string();
    Ok(ClipflowMcpConfig { url, bearer })
}

fn derive_clipflow_endpoint(mcp_url: &str, new_suffix: &str) -> Result<url::Url, String> {
    let mut parsed = url::Url::parse(mcp_url).map_err(|e| format!("invalid clipflow url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("clipflow.url must be an http:// or https:// URL".into());
    }
    let path = parsed.path().trim_end_matches('/');
    let base_prefix = path.strip_suffix("/api/mcp").unwrap_or(path);
    parsed.set_path(&format!("{base_prefix}{new_suffix}"));
    parsed.set_query(None);
    parsed.set_fragment(None);
    Ok(parsed)
}

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim_matches(|c| c == '[' || c == ']');
    h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "::1"
}

fn derive_client_upload_url(
    server_upload_url: Option<&str>,
    mcp_url: &str,
    override_url: Option<&str>,
    relay_url: Option<&str>,
) -> Result<String, String> {
    if let Some(ov) = override_url.map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = url::Url::parse(ov).map_err(|e| format!("invalid CLIPFLOW_UPLOAD_URL: {e}"))?;
        return Ok(parsed.to_string());
    }
    let mut parsed = match server_upload_url.map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) => url::Url::parse(u).map_err(|e| format!("invalid upload_url from clipflow: {e}"))?,
        None => derive_clipflow_endpoint(mcp_url, "/api/uploads/stream")?,
    };
    if let Some(host) = parsed.host_str()
        && is_loopback_host(host)
        && let Some(relay_raw) = relay_url.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(relay) = url::Url::parse(relay_raw)
        && let Some(relay_host) = relay.host_str()
        && !is_loopback_host(relay_host)
    {
        let _ = parsed.set_host(Some(relay_host));
    }
    Ok(parsed.to_string())
}

fn decode_http_chunked(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    loop {
        let line_rel = raw[i..].windows(2).position(|w| w == b"\r\n")?;
        let size_line = std::str::from_utf8(&raw[i..i + line_rel]).ok()?;
        let size_hex = size_line.split(';').next()?.trim();
        let len = usize::from_str_radix(size_hex, 16).ok()?;
        i += line_rel + 2;
        if len == 0 {
            return Some(out);
        }
        if raw.len() < i + len + 2 {
            return None;
        }
        out.extend_from_slice(&raw[i..i + len]);
        i += len + 2;
    }
}

pub(super) async fn request_media_upload_grant(ctx: &Gateway) -> QueryResult {
    let mcp_path = ctx.data_dir.join("mcp_servers.json");
    let raw = match tokio::fs::read_to_string(&mcp_path).await {
        Ok(r) => r,
        Err(e) => {
            return QueryResult::Error {
                message: format!("Clipflow 설정({})을 읽지 못했습니다: {e}", mcp_path.display()),
            };
        }
    };
    let mut cfg = match parse_clipflow_mcp_config(&raw) {
        Ok(c) => c,
        Err(e) => return QueryResult::Error { message: e },
    };

    let mint_url = match derive_clipflow_endpoint(&cfg.url, "/api/auth/upload-token") {
        Ok(u) => u,
        Err(e) => {
            pao_vault::zeroize_string(&mut cfg.bearer);
            return QueryResult::Error { message: e };
        }
    };
    if mint_url.scheme() != "http" {
        pao_vault::zeroize_string(&mut cfg.bearer);
        return QueryResult::Error {
            message: "내부 Clipflow 토큰 발급은 http:// 로컬 서버만 지원합니다".into()
        };
    }
    let Some(host) = mint_url.host_str() else {
        pao_vault::zeroize_string(&mut cfg.bearer);
        return QueryResult::Error { message: "Clipflow URL에 호스트가 없습니다".into() };
    };
    let port = mint_url.port_or_known_default().unwrap_or(4100);
    let host_hdr = if let Some(p) = mint_url.port() { format!("{host}:{p}") } else { host.to_string() };
    let connect_host = host.trim_matches(|c| c == '[' || c == ']');
    let connect_addr =
        if connect_host.contains(':') { format!("[{connect_host}]:{port}") } else { format!("{connect_host}:{port}") };

    let mut req_str = format!(
        "POST {} HTTP/1.1\r\nHost: {host_hdr}\r\nAuthorization: Bearer {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        mint_url.path(),
        cfg.bearer
    );
    pao_vault::zeroize_string(&mut cfg.bearer);

    let io_res = tokio::time::timeout(Duration::from_secs(5), async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut sock = tokio::net::TcpStream::connect(&connect_addr)
            .await
            .map_err(|e| format!("Clipflow 연결 실패 ({connect_addr}): {e}"))?;
        let write_res = sock.write_all(req_str.as_bytes()).await;
        pao_vault::zeroize_string(&mut req_str);
        write_res.map_err(|e| format!("Clipflow 요청 실패: {e}"))?;
        sock.flush().await.map_err(|e| format!("Clipflow flush 실패: {e}"))?;
        let mut buf = Vec::with_capacity(2048);
        sock.take(64 * 1024).read_to_end(&mut buf).await.map_err(|e| format!("Clipflow 응답 읽기 실패: {e}"))?;
        Ok::<Vec<u8>, String>(buf)
    })
    .await;

    let resp_bytes = match io_res {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => return QueryResult::Error { message: e },
        Err(_) => return QueryResult::Error { message: "Clipflow 업로드 토큰 발급 시간 초과".into() },
    };

    let Some(hdr_end) = resp_bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
        return QueryResult::Error { message: "Clipflow에서 잘못된 HTTP 응답을 반환했습니다".into() };
    };
    let head = String::from_utf8_lossy(&resp_bytes[..hdr_end]);
    let status =
        head.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse::<u16>().ok()).unwrap_or(0);
    let raw_body = &resp_bytes[hdr_end + 4..];
    let is_chunked = head.lines().any(|l| {
        l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked")
    });
    let decoded_body =
        if is_chunked { decode_http_chunked(raw_body).unwrap_or_else(|| raw_body.to_vec()) } else { raw_body.to_vec() };

    if status != 200 && status != 201 {
        let msg = String::from_utf8_lossy(&decoded_body).trim().to_string();
        return QueryResult::Error { message: format!("Clipflow 업로드 권한 발급 실패 ({status}): {msg}") };
    }

    let json_val: serde_json::Value = match serde_json::from_slice(&decoded_body) {
        Ok(v) => v,
        Err(e) => return QueryResult::Error { message: format!("Clipflow 응답 JSON 파싱 실패: {e}") },
    };
    let Some(bearer_token) = json_val.get("upload_token").and_then(|v| v.as_str()).map(str::to_string) else {
        return QueryResult::Error { message: "Clipflow 응답에 upload_token이 없습니다".into() };
    };
    let expires_in_secs = json_val.get("expires_in_secs").and_then(|v| v.as_u64()).unwrap_or(900);
    let server_upload_url = json_val.get("upload_url").and_then(|v| v.as_str());
    let override_url = std::env::var("CLIPFLOW_UPLOAD_URL").ok();
    let env_relay_url = std::env::var("PAO_RELAY_URL").ok();
    let relay_ref = ctx.relay_url.as_deref().or(env_relay_url.as_deref());

    match derive_client_upload_url(server_upload_url, &cfg.url, override_url.as_deref(), relay_ref) {
        Ok(upload_url) => QueryResult::MediaUploadGrant { upload_url, bearer_token, expires_in_secs },
        Err(e) => QueryResult::Error { message: e },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_clipflow_mcp_config_ignores_unrelated_bearer_entries() {
        let json = r#"{
            "other_server": { "url": "https://other.example/mcp", "headers": { "Authorization": "Bearer secret_other" } },
            "clipflow": { "url": "http://127.0.0.1:4100/api/mcp", "bearer": "cf_live_test_123" }
        }"#;
        let cfg = parse_clipflow_mcp_config(json).unwrap();
        assert_eq!(cfg.url, "http://127.0.0.1:4100/api/mcp");
        assert_eq!(cfg.bearer, "cf_live_test_123");
    }

    #[test]
    fn derive_client_upload_url_rewrites_loopback_host_from_relay_and_handles_ipv6() {
        let derived = derive_client_upload_url(
            Some("http://127.0.0.1:4100/api/uploads/stream"),
            "http://127.0.0.1:4100/api/mcp",
            None,
            Some("ws://192.168.0.200:8787"),
        )
        .unwrap();
        assert_eq!(derived, "http://192.168.0.200:4100/api/uploads/stream");

        let ipv6 = derive_client_upload_url(
            Some("http://[::1]:4100/api/uploads/stream"),
            "http://[::1]:4100/api/mcp",
            None,
            Some("ws://[fd7a:115c::1]:8787"),
        )
        .unwrap();
        assert_eq!(ipv6, "http://[fd7a:115c::1]:4100/api/uploads/stream");
    }
}
