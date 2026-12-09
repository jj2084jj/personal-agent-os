//! Host-mediated HTTP GET tool (`account_http_get`) that injects a Vault secret
//! only after validating author/device access and `allowed_origins`.
//! Secrets are passed to `curl` via stdin config (`-K -`) so they never appear in argv.

use super::Server;
use super::auth::account_allowed_for_author;
use pao_browser::untrusted;
use pao_vault::Registry;
use serde_json::Value;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use url::Url;

const MAX_RESPONSE_CHARS: usize = 120_000;
const MAX_DOWNLOAD_BYTES: &str = "2097152";
const REQUEST_TIMEOUT_SECS: &str = "25";

impl Server {
    pub(super) async fn call_account_http_get(&self, args: &Value) -> Result<String, String> {
        let author = self.require_author_id()?;
        let account_id = args
            .get("account_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing argument: account_id")?;
        let raw_url = args
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing argument: url")?;

        let account = Registry::new(&self.cfg.data_dir).get(account_id)?;
        let grants = self.read_device_account_grants();
        let device_id = self.resolve_device_id();
        let has_device_access = self.device_has_account_access(device_id.as_deref());
        if !account_allowed_for_author(&account, author, device_id.as_deref(), &grants, has_device_access) {
            return Err(format!("unauthorized: author `{author}` cannot access account `{}`", account.id));
        }

        let mut parsed = parse_allowed_url(raw_url, &account.allowed_origins)?;
        append_extra_query(&mut parsed, args.get("query"))?;

        let secret = pao_vault::get_secret(&self.cfg.data_dir, &account.id)?;
        if secret.is_empty() {
            return Err(format!("account `{}` has an empty secret in Vault", account.id));
        }
        if secret.contains('\r') || secret.contains('\n') {
            return Err("account secret contains invalid newline characters".into());
        }

        let secret_header = args.get("secret_header").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let secret_param = args.get("secret_param").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let secret_prefix = args.get("secret_prefix").and_then(Value::as_str).unwrap_or("");
        let secret_raw = args.get("secret_raw").and_then(Value::as_bool).unwrap_or(false);

        if secret_prefix.contains('\r') || secret_prefix.contains('\n') {
            return Err("invalid secret_prefix".into());
        }

        let (final_url, auth_header) = if let Some(header_name) = secret_header {
            validate_header_name(header_name)?;
            (parsed.to_string(), Some(format!("{header_name}: {secret_prefix}{secret}")))
        } else {
            let param = secret_param.unwrap_or("serviceKey");
            validate_param_name(param)?;
            let url_with_secret = inject_query_secret(parsed, param, &secret, secret_raw)?;
            (url_with_secret, None)
        };

        let (status, raw_body) = execute_curl_get(&final_url, auth_header.as_deref(), &secret).await?;
        let safe_body = redact_api_secret(&raw_body, &secret);
        let truncated = truncate_chars(&safe_body, MAX_RESPONSE_CHARS);
        let output = format!("HTTP {status}\n{truncated}");
        Ok(untrusted(&output))
    }
}

fn parse_allowed_url(raw_url: &str, allowed_origins: &[String]) -> Result<Url, String> {
    if allowed_origins.is_empty() {
        return Err("account has no allowed_origins configured; refusing outbound request".into());
    }
    let parsed = Url::parse(raw_url).map_err(|e| format!("invalid url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("unsupported url scheme `{}` (only http/https allowed)", parsed.scheme()));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("url must not contain embedded credentials".into());
    }
    if !origin_matches_allowed(&parsed, allowed_origins) {
        return Err(format!(
            "origin `{}` is not in account allowed_origins",
            parsed.origin().ascii_serialization()
        ));
    }
    Ok(parsed)
}

fn origin_matches_allowed(url: &Url, allowed_origins: &[String]) -> bool {
    let target = url.origin().ascii_serialization();
    allowed_origins.iter().any(|entry| {
        Url::parse(entry.trim())
            .map(|u| u.origin().ascii_serialization().eq_ignore_ascii_case(&target))
            .unwrap_or(false)
    })
}

fn append_extra_query(url: &mut Url, query: Option<&Value>) -> Result<(), String> {
    let Some(val) = query else {
        return Ok(());
    };
    let Some(obj) = val.as_object() else {
        return Err("query must be a JSON object".into());
    };
    let mut pairs = url.query_pairs_mut();
    for (k, v) in obj {
        let s = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Null => continue,
            _ => return Err(format!("query parameter `{k}` must be string, number, or boolean")),
        };
        pairs.append_pair(k, &s);
    }
    Ok(())
}

fn validate_header_name(name: &str) -> Result<(), String> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(format!("invalid secret_header name `{name}`"));
    }
    Ok(())
}

fn validate_param_name(name: &str) -> Result<(), String> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) {
        return Err(format!("invalid secret_param name `{name}`"));
    }
    Ok(())
}

fn inject_query_secret(mut url: Url, param: &str, secret: &str, raw: bool) -> Result<String, String> {
    if raw {
        if secret.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
            return Err("raw secret contains whitespace or control characters".into());
        }
        let mut s = url.to_string();
        let sep = if s.contains('?') { '&' } else { '?' };
        s.push(sep);
        s.push_str(param);
        s.push('=');
        s.push_str(secret);
        Ok(s)
    } else {
        url.query_pairs_mut().append_pair(param, secret);
        Ok(url.to_string())
    }
}

fn escape_curl_config_value(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

async fn execute_curl_get(url: &str, header: Option<&str>, secret: &str) -> Result<(u16, String), String> {
    let mut cfg = format!("url = \"{}\"\n", escape_curl_config_value(url));
    if let Some(h) = header {
        cfg.push_str(&format!("header = \"{}\"\n", escape_curl_config_value(h)));
    }

    let mut child = Command::new("/usr/bin/curl")
        .args([
            "--silent",
            "--show-error",
            "--max-time",
            REQUEST_TIMEOUT_SECS,
            "--max-filesize",
            MAX_DOWNLOAD_BYTES,
            "--write-out",
            "\n%{http_code}",
            "-K",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn curl: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(cfg.as_bytes()).await.map_err(|e| format!("failed to write curl config: {e}"))?;
    }

    let out = child.wait_with_output().await.map_err(|e| format!("curl execution failed: {e}"))?;
    if !out.status.success() {
        let stderr = redact_api_secret(&String::from_utf8_lossy(&out.stderr), secret);
        return Err(format!("account_http_get failed: {}", stderr.trim()));
    }

    let full = String::from_utf8_lossy(&out.stdout);
    let (body, code_str) = full.rsplit_once('\n').unwrap_or(("", full.as_ref()));
    let status = code_str.trim().parse::<u16>().unwrap_or(0);
    Ok((status, body.to_string()))
}

fn redact_api_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_string();
    }
    let mut out = text.replace(secret, "[REDACTED]");
    let encoded: String = url::form_urlencoded::byte_serialize(secret.as_bytes()).collect();
    if !encoded.is_empty() && encoded != secret {
        out = out.replace(&encoded, "[REDACTED]");
    }
    out
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}\n... [truncated]")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_validation_is_fail_closed_and_normalizes_trailing_slash() {
        let allowed = vec!["https://apis.data.go.kr/".to_string()];
        assert!(parse_allowed_url("https://apis.data.go.kr/B551011/KorService2/searchFestival2", &allowed).is_ok());
        assert!(parse_allowed_url("http://apis.data.go.kr/B551011", &allowed).is_err());
        assert!(parse_allowed_url("https://evil.example/B551011", &allowed).is_err());
        assert!(parse_allowed_url("https://apis.data.go.kr/test", &[]).is_err());
    }

    #[test]
    fn inject_query_secret_supports_encoded_and_raw_modes() {
        let base = Url::parse("https://apis.data.go.kr/api?MobileOS=ETC").unwrap();
        let encoded = inject_query_secret(base.clone(), "serviceKey", "a+b/c==", false).unwrap();
        assert!(encoded.contains("serviceKey=a%2Bb%2Fc%3D%3D"));

        let raw = inject_query_secret(base, "serviceKey", "abc%2Bdef%3D%3D", true).unwrap();
        assert!(raw.ends_with("&serviceKey=abc%2Bdef%3D%3D"));
    }

    #[test]
    fn redact_api_secret_masks_plain_and_urlencoded_values() {
        let secret = "my+secret/key==";
        let sample = "err key=my+secret/key== or my%2Bsecret%2Fkey%3D%3D";
        let redacted = redact_api_secret(sample, secret);
        assert!(!redacted.contains(secret));
        assert!(!redacted.contains("my%2Bsecret"));
    }
}
