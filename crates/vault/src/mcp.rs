//! External HTTP MCP integration registry (`ADR-033`).

use crate::{Vault, delete_secret, get_secret, read_json_or_default, set_secret, write_json_atomic};
use pao_protocol::{DateTime, McpAuthKind, McpIntegrationInfo, McpToolInfo, McpWritePolicy, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

/// Persisted metadata for an external HTTP MCP server (no secrets on disk).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct McpIntegration {
    pub id: String,
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub display_name: String,
    pub url: String,
    #[serde(default)]
    pub auth_kind: McpAuthKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_header: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub write_policy: McpWritePolicy,
    #[serde(default)]
    pub cached_tools: Vec<McpToolInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

fn default_true() -> bool {
    true
}

impl McpIntegration {
    pub fn into_wire(self, has_secret: bool) -> McpIntegrationInfo {
        McpIntegrationInfo {
            id: self.id,
            preset: self.preset,
            display_name: self.display_name,
            url: self.url,
            auth_kind: self.auth_kind,
            auth_header: self.auth_header,
            enabled: self.enabled,
            write_policy: self.write_policy,
            has_secret,
            cached_tools: self.cached_tools,
            last_checked_at: self.last_checked_at,
            last_error: self.last_error,
        }
    }
}

pub fn mcp_secret_key(id: &str) -> String {
    format!("mcp:{id}")
}

pub fn validate_mcp_id(id: &str) -> Result<(), String> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return Err("MCP ID는 1~48자의 영문·숫자·하이픈(-)·밑줄(_)만 사용할 수 있습니다".into());
    }
    if trimmed.eq_ignore_ascii_case("pao") {
        return Err("MCP ID로 `pao`는 예약되어 있어 사용할 수 없습니다".into());
    }
    if trimmed.contains("__") {
        return Err("MCP ID에 연속 밑줄(`__`)은 사용할 수 없습니다".into());
    }
    if !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("MCP ID는 영문·숫자·`-`·`_`만 사용할 수 있습니다".into());
    }
    Ok(())
}

pub fn validate_mcp_header_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("인증 헤더 이름이 비어 있거나 너무 깁니다".into());
    }
    if !trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(format!("유효하지 않은 HTTP 헤더 이름입니다: `{trimmed}`"));
    }
    Ok(())
}

pub fn validate_mcp_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err("MCP 서버 URL을 입력해주세요".into());
    }
    if url.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return Err("URL에 공백이나 제어 문자를 포함할 수 없습니다".into());
    }
    let (scheme, rest) = url.split_once("://").ok_or("URL은 `https://` 또는 `http://`로 시작해야 합니다")?;
    let scheme_lower = scheme.to_ascii_lowercase();
    if scheme_lower != "https" && scheme_lower != "http" {
        return Err(format!("지원하지 않는 URL 스킴입니다: `{scheme}` (https 또는 http만 허용)"));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err("URL에 호스트가 비어 있습니다".into());
    }
    if authority.contains('@') {
        return Err("URL에 `@` 인증 정보를 직접 넣지 말고 토큰 칸을 사용해주세요".into());
    }
    let host = extract_host(authority)?;
    if scheme_lower == "http" && !is_local_or_private_host(host) {
        return Err(format!(
            "원격 주소 `{host}`는 `https://`만 허용됩니다 (`http://`는 localhost·로컬망·Tailscale만 허용)"
        ));
    }
    Ok(url.to_string())
}

fn extract_host(authority: &str) -> Result<&str, String> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (ipv6, after) = rest.split_once(']').ok_or("잘못된 IPv6 호스트 형식입니다")?;
        if ipv6.is_empty() {
            return Err("빈 IPv6 호스트입니다".into());
        }
        if let Some(port) = after.strip_prefix(':') {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("잘못된 포트 번호입니다: `{port}`"));
            }
        } else if !after.is_empty() {
            return Err("잘못된 호스트 형식입니다".into());
        }
        return Ok(ipv6);
    }
    let (host, port_opt) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if host.is_empty() {
        return Err("URL에 호스트가 비어 있습니다".into());
    }
    if let Some(port) = port_opt
        && (port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(format!("잘못된 포트 번호입니다: `{port}`"));
    }
    Ok(host)
}

fn is_local_or_private_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower == "::1"
        || lower.ends_with(".local")
        || lower.ends_with(".ts.net")
        || lower.ends_with(".localhost")
    {
        return true;
    }
    if let Ok(ip) = lower.parse::<Ipv4Addr>() {
        let [a, b, _, _] = ip.octets();
        return ip.is_loopback() || ip.is_private() || (a == 100 && (64..=127).contains(&b));
    }
    false
}
pub fn set_mcp_secret(data_dir: &Path, id: &str, secret: &str) -> Result<(), String> {
    validate_mcp_id(id)?;
    set_secret(data_dir, &mcp_secret_key(id), secret)
}

pub fn get_mcp_secret(data_dir: &Path, id: &str) -> Result<Option<String>, String> {
    if !crate::vault_store_exists(data_dir) {
        return Ok(None);
    }
    match get_secret(data_dir, &mcp_secret_key(id)) {
        Ok(s) if !s.trim().is_empty() => Ok(Some(s)),
        Ok(_) => Ok(None),
        Err(e) if e.starts_with("no password stored for ") => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn delete_mcp_secret(data_dir: &Path, id: &str) -> Result<(), String> {
    if !crate::vault_store_exists(data_dir) {
        return Ok(());
    }
    delete_secret(data_dir, &mcp_secret_key(id))
}

pub struct McpRegistry {
    data_dir: PathBuf,
    path: PathBuf,
}

impl McpRegistry {
    pub fn new(data_dir: &Path) -> Self {
        Self { data_dir: data_dir.to_path_buf(), path: data_dir.join("mcp_integrations.json") }
    }

    pub fn list(&self) -> Result<Vec<McpIntegration>, String> {
        read_json_or_default(&self.path)
    }

    pub fn get(&self, id: &str) -> Result<McpIntegration, String> {
        self.list()?
            .into_iter()
            .find(|m| m.id == id)
            .ok_or_else(|| format!("등록되지 않은 MCP 연동입니다: `{id}`"))
    }

    pub fn list_wire(&self) -> Result<Vec<McpIntegrationInfo>, String> {
        let items = self.list()?;
        let secret_keys: HashSet<String> = if crate::vault_store_exists(&self.data_dir) {
            Vault::open(&self.data_dir)
                .and_then(|v| v.load())
                .map(|map| {
                    map.into_iter()
                        .filter(|(k, s)| k.starts_with("mcp:") && !s.password.trim().is_empty())
                        .map(|(k, _)| k)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            HashSet::new()
        };
        Ok(items
            .into_iter()
            .map(|m| {
                let has_secret = secret_keys.contains(&mcp_secret_key(&m.id));
                m.into_wire(has_secret)
            })
            .collect())
    }

    pub fn upsert(&self, mut item: McpIntegration) -> Result<McpIntegration, String> {
        item.id = item.id.trim().to_string();
        validate_mcp_id(&item.id)?;
        item.url = validate_mcp_url(&item.url)?;
        if item.display_name.trim().is_empty() {
            item.display_name = item.id.clone();
        } else {
            item.display_name = item.display_name.trim().to_string();
        }
        if item.preset.trim().is_empty() {
            item.preset = "custom".into();
        } else {
            item.preset = item.preset.trim().to_string();
        }
        if item.auth_kind == McpAuthKind::Header {
            let hdr = item.auth_header.as_deref().unwrap_or("");
            validate_mcp_header_name(hdr)?;
            item.auth_header = Some(hdr.trim().to_string());
        } else {
            item.auth_header = None;
        }

        let mut all = self.list()?;
        if let Some(existing) = all.iter_mut().find(|m| m.id == item.id) {
            if item.cached_tools.is_empty() && !existing.cached_tools.is_empty() && existing.url == item.url {
                item.cached_tools = existing.cached_tools.clone();
            }
            if item.last_checked_at.is_none() && existing.url == item.url {
                item.last_checked_at = existing.last_checked_at;
                item.last_error = existing.last_error.clone();
            }
            *existing = item.clone();
        } else {
            all.push(item.clone());
        }
        write_json_atomic(&self.path, &all)?;
        Ok(item)
    }

    pub fn update_probe_result(
        &self,
        id: &str,
        tools: Option<Vec<McpToolInfo>>,
        error: Option<String>,
        checked_at: DateTime<Utc>,
    ) -> Result<McpIntegration, String> {
        let mut all = self.list()?;
        let item = all
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or_else(|| format!("등록되지 않은 MCP 연동입니다: `{id}`"))?;
        if let Some(t) = tools {
            item.cached_tools = t;
        }
        item.last_checked_at = Some(checked_at);
        item.last_error = error;
        let updated = item.clone();
        write_json_atomic(&self.path, &all)?;
        Ok(updated)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut all = self.list()?;
        all.retain(|m| m.id != id);
        write_json_atomic(&self.path, &all)?;
        delete_mcp_secret(&self.data_dir, id)
    }
}
