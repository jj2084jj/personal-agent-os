//! Persistent user-configurable Mac Host execution policy (`$PAO_HOME/host_policy.json`).

use pao_protocol::HostPolicy;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const FILE_NAME: &str = "host_policy.json";

fn policy_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn expand_tilde(raw: &str, home: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(h) = home
    {
        return h.join(rest);
    }
    if trimmed == "~"
        && let Some(h) = home
    {
        return h.to_path_buf();
    }
    PathBuf::from(trimmed)
}

fn validate_writable_dir(raw: &str, data_dir: &Path) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("빈 경로는 추가할 수 없습니다".into());
    }
    if trimmed.contains('\n') || trimmed.contains('\r') || trimmed.contains('\0') {
        return Err("경로에 제어 문자가 포함될 수 없습니다".into());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let expanded = expand_tilde(trimmed, home.as_deref());
    if !expanded.is_absolute() {
        return Err(format!("절대 경로 또는 ~/ 경로로 입력해주세요: {trimmed}"));
    }
    let norm = pao_core::normalize_path_for_security_compare(&expanded);
    if norm == "/" {
        return Err("루트 디렉터리(/) 전체는 쓰기 허용 폴더로 지정할 수 없습니다".into());
    }
    if let Some(h) = home.as_deref() {
        let norm_home = pao_core::normalize_path_for_security_compare(h);
        if norm == norm_home {
            return Err("홈 디렉터리(~) 전체 대신 하위 폴더(예: ~/Downloads, ~/Desktop)를 지정해주세요".into());
        }
    }
    let norm_data = pao_core::normalize_path_for_security_compare(data_dir);
    if norm == norm_data || norm.starts_with(&format!("{norm_data}/")) {
        return Err("호스트 데이터 폴더(~/.pao)는 보호 영역이므로 쓰기 허용할 수 없습니다".into());
    }
    let lower = norm.to_ascii_lowercase();
    for forbidden in ["/.ssh", "/.aws", "/.gnupg", "/.kube", "/library/keychains", "/system"] {
        if lower == forbidden || lower.ends_with(forbidden) || lower.contains(&format!("{forbidden}/")) {
            return Err(format!("보안 보호 경로({trimmed})는 쓰기 허용 폴더로 지정할 수 없습니다"));
        }
    }
    Ok(trimmed.to_string())
}

pub fn load(data_dir: &Path) -> HostPolicy {
    pao_vault::read_json_or_default(&data_dir.join(FILE_NAME)).unwrap_or_default()
}

pub fn save(data_dir: &Path, mut policy: HostPolicy) -> Result<HostPolicy, String> {
    let mut cleaned = Vec::new();
    for raw in policy.extra_writable_dirs {
        let valid = validate_writable_dir(&raw, data_dir)?;
        if !cleaned.iter().any(|existing: &String| existing == &valid) {
            cleaned.push(valid);
        }
    }
    policy.extra_writable_dirs = cleaned;
    let _guard = policy_lock().lock().unwrap_or_else(|e| e.into_inner());
    pao_vault::write_json_atomic(&data_dir.join(FILE_NAME), &policy)?;
    Ok(policy)
}

/// Resolves validated `extra_writable_dirs` into absolute paths for OS sandbox `allowWrite`.
pub fn resolved_writable_dirs(data_dir: &Path) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let policy = load(data_dir);
    let mut out = Vec::new();
    for raw in &policy.extra_writable_dirs {
        if validate_writable_dir(raw, data_dir).is_err() {
            continue;
        }
        let expanded = expand_tilde(raw, home.as_deref());
        let resolved = expanded.canonicalize().unwrap_or(expanded);
        if !out.contains(&resolved) {
            out.push(resolved);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_root_home_and_host_data_dir_but_allows_user_folders() {
        let data_dir = PathBuf::from("/Users/tester/.pao");
        assert!(validate_writable_dir("/", &data_dir).is_err());
        assert!(validate_writable_dir("/Users/tester/.pao", &data_dir).is_err());
        assert!(validate_writable_dir("/Users/tester/.ssh", &data_dir).is_err());
        assert!(validate_writable_dir("/System", &data_dir).is_err());
        assert!(validate_writable_dir("~/Downloads", &data_dir).is_ok());
        assert!(validate_writable_dir("~/Library/Caches", &data_dir).is_ok());
        assert!(validate_writable_dir("~/.Trash", &data_dir).is_ok());
    }
}
