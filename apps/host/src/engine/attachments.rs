//! Host-side attachment staging into the active session's workspace (`<workspace>/attachments/`).
//!
//! Copies user-attached local or ClipFlow-uploaded files into the session workspace before
//! dispatching the prompt to the agent so that:
//! 1. `mcp__pao__browser_upload_file` (`validate_upload_paths`) always accepts the paths.
//! 2. Sandboxed runtimes (`claude`, `agy`, `codex`, `api`) can read and upload them without
//!    macOS TCC or sandbox permission denials.
//! 3. Files survive ClipFlow's 24-hour `/tmp/clipflow-uploads` TTL cleanup and stay available
//!    across all steps of a multi-step AI Office employee run.

use super::is_forbidden_host_data_path;
use std::path::{Component, Path, PathBuf};

const MAX_STAGED_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB

const SENSITIVE_FRAGMENTS: &[&str] = &[
    "/.ssh/",
    "/.aws/",
    "/.gnupg/",
    "/.kube/",
    "/.pao/",
    "keychain",
    "id_rsa",
    "id_ed25519",
    "vault.enc",
    "/etc/passwd",
    "/etc/shadow",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StagedAttachments {
    pub prompt: String,
    pub staged_paths: Vec<String>,
}

/// Scans `prompt` for `[첨부 파일]` blocks, copies eligible files into `<workspace>/attachments/`,
/// and rewrites each `- <path>` entry to point to the staged workspace copy.
pub(super) fn stage_attachments_in_prompt(
    prompt: &str,
    workspace: &Path,
    host_data_dir: &Path,
) -> StagedAttachments {
    if !prompt.contains("[첨부 파일") {
        return StagedAttachments { prompt: prompt.to_string(), staged_paths: Vec::new() };
    }

    let mut out_lines: Vec<String> = Vec::new();
    let mut staged_paths: Vec<String> = Vec::new();
    let mut in_attach_block = false;
    let mut header_idx: Option<usize> = None;
    let mut block_staged_any = false;

    for line in prompt.lines() {
        let trimmed = line.trim();
        if trimmed == "[첨부 파일]" || trimmed.starts_with("[첨부 파일 (") {
            if in_attach_block && block_staged_any && let Some(idx) = header_idx {
                out_lines[idx] = "[첨부 파일 (작업 폴더에 준비됨 — browser_upload_file 바로 사용 가능)]".to_string();
            }
            in_attach_block = true;
            block_staged_any = false;
            header_idx = Some(out_lines.len());
            out_lines.push(line.to_string());
            continue;
        }

        if in_attach_block {
            if let Some(raw_entry) = trimmed.strip_prefix("- ") {
                let raw_path = strip_outer_quotes(raw_entry.trim());
                if raw_path.is_empty() {
                    out_lines.push(line.to_string());
                    continue;
                }
                match stage_single_file(raw_path, workspace, host_data_dir) {
                    Ok(staged) => {
                        let staged_str = staged.to_string_lossy().into_owned();
                        if !staged_paths.iter().any(|p| p == &staged_str) {
                            staged_paths.push(staged_str.clone());
                        }
                        block_staged_any = true;
                        out_lines.push(format!("- {staged_str}"));
                    }
                    Err(reason) => {
                        tracing::warn!(path = %raw_path, reason = %reason, "attachment staging skipped");
                        out_lines.push(format!("- {raw_path} (작업 폴더 복사 불가: {reason})"));
                    }
                }
                continue;
            } else {
                if block_staged_any && let Some(idx) = header_idx {
                    out_lines[idx] =
                        "[첨부 파일 (작업 폴더에 준비됨 — browser_upload_file 바로 사용 가능)]".to_string();
                }
                in_attach_block = false;
                header_idx = None;
                block_staged_any = false;
            }
        }

        out_lines.push(line.to_string());
    }

    if in_attach_block && block_staged_any && let Some(idx) = header_idx {
        out_lines[idx] = "[첨부 파일 (작업 폴더에 준비됨 — browser_upload_file 바로 사용 가능)]".to_string();
    }

    let mut rewritten = out_lines.join("\n");
    if prompt.ends_with('\n') && !rewritten.ends_with('\n') {
        rewritten.push('\n');
    }

    StagedAttachments { prompt: rewritten, staged_paths }
}

/// Formats staged workspace attachment paths as a prompt block for multi-step employee turns.
pub(super) fn format_staged_attachments_section(paths: &[String]) -> Option<String> {
    let existing: Vec<&str> = paths.iter().map(String::as_str).filter(|p| Path::new(p).is_file()).collect();
    if existing.is_empty() {
        return None;
    }
    let mut buf = String::from("[첨부 파일 (작업 폴더에 준비됨 — browser_upload_file 바로 사용 가능)]");
    for path in existing {
        buf.push_str("\n- ");
        buf.push_str(path);
    }
    Some(buf)
}

fn strip_outer_quotes(s: &str) -> &str {
    if s.len() >= 2 && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\''))) {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn is_sensitive_source_path(real_path: &Path, host_data_dir: &Path) -> bool {
    if is_forbidden_host_data_path(real_path, host_data_dir) {
        return true;
    }
    let lower = real_path.to_string_lossy().to_ascii_lowercase();
    if SENSITIVE_FRAGMENTS.iter().any(|frag| lower.contains(frag)) {
        return true;
    }
    if let Some(name) = real_path.file_name().and_then(|n| n.to_str()) {
        let name_lower = name.to_ascii_lowercase();
        if name_lower == ".env" || name_lower.starts_with(".env.") {
            return true;
        }
    }
    false
}

/// Strips ClipFlow's `upl_<32hex>_` prefix so staged filenames keep their readable original name
/// (e.g. `upl_0123456789abcdef0123456789abcdef_IMG_7832.jpg` -> `IMG_7832.jpg`).
fn clean_attachment_filename(src: &Path) -> String {
    let raw = src.file_name().and_then(|n| n.to_str()).unwrap_or("attachment");
    let stripped = if let Some(rest) = raw.strip_prefix("upl_")
        && rest.len() > 33
        && rest.as_bytes().get(32) == Some(&b'_')
        && rest[..32].bytes().all(|b| b.is_ascii_hexdigit())
    {
        &rest[33..]
    } else {
        raw
    };
    let sanitized: String = stripped
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == '\0' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = sanitized.trim().trim_start_matches('.');
    if trimmed.is_empty() { "attachment".to_string() } else { trimmed.to_string() }
}

fn stage_single_file(raw_path: &str, workspace: &Path, host_data_dir: &Path) -> Result<PathBuf, String> {
    let src = PathBuf::from(raw_path);
    if !src.is_absolute() {
        return Err("절대 경로가 아닙니다".into());
    }
    if src.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("상위 경로 참조(..)는 허용되지 않습니다".into());
    }
    let real_src = src.canonicalize().map_err(|e| format!("원본 파일을 찾을 수 없거나 접근할 수 없음 ({e})"))?;
    if is_sensitive_source_path(&real_src, host_data_dir) {
        return Err("보호된 민감 경로는 첨부할 수 없습니다".into());
    }
    let meta = std::fs::metadata(&real_src).map_err(|e| format!("파일 메타데이터 확인 실패 ({e})"))?;
    if !meta.is_file() {
        return Err("일반 파일이 아닙니다".into());
    }
    if meta.len() > MAX_STAGED_ATTACHMENT_BYTES {
        return Err(format!("파일 크기 초과 ({}MB > 100MB)", meta.len() / (1024 * 1024)));
    }

    let attach_dir = workspace.join("attachments");
    std::fs::create_dir_all(&attach_dir).map_err(|e| format!("attachments 폴더 생성 실패 ({e})"))?;
    let real_attach_dir = attach_dir.canonicalize().unwrap_or(attach_dir);

    if real_src.starts_with(&real_attach_dir) {
        return Ok(real_src);
    }

    let base_name = clean_attachment_filename(&real_src);
    let dest = choose_dest_path(&real_attach_dir, &base_name, &real_src, meta.len())?;
    if !dest.exists() {
        std::fs::copy(&real_src, &dest).map_err(|e| format!("파일 복사 실패 ({e})"))?;
    }
    Ok(dest.canonicalize().unwrap_or(dest))
}

fn choose_dest_path(attach_dir: &Path, base_name: &str, real_src: &Path, src_len: u64) -> Result<PathBuf, String> {
    let candidate = attach_dir.join(base_name);
    if !candidate.exists() || files_look_identical(&candidate, real_src, src_len) {
        return Ok(candidate);
    }
    let base_path = Path::new(base_name);
    let stem = base_path.file_stem().and_then(|s| s.to_str()).unwrap_or("attachment");
    let ext = base_path.extension().and_then(|e| e.to_str());
    for idx in 2..=999 {
        let next_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem}_{idx}.{e}"),
            _ => format!("{stem}_{idx}"),
        };
        let next_path = attach_dir.join(next_name);
        if !next_path.exists() || files_look_identical(&next_path, real_src, src_len) {
            return Ok(next_path);
        }
    }
    Err("동일한 이름의 첨부 파일이 너무 많습니다".into())
}

fn files_look_identical(existing: &Path, src: &Path, src_len: u64) -> bool {
    let Ok(meta) = std::fs::metadata(existing) else {
        return false;
    };
    if !meta.is_file() || meta.len() != src_len {
        return false;
    }
    if src_len <= 10 * 1024 * 1024 {
        match (std::fs::read(existing), std::fs::read(src)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    } else {
        meta.modified().ok() == std::fs::metadata(src).ok().and_then(|m| m.modified().ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("pao_attach_test_{tag}_{}_{uniq}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stages_attachments_strips_clipflow_prefix_and_rewrites_prompt() {
        let root = temp_dir("basic");
        let ws = root.join("workspace");
        let data_dir = root.join("host_data");
        let src_dir = root.join("uploads");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();

        let src1 = src_dir.join("upl_0123456789abcdef0123456789abcdef_IMG_7832.jpg");
        let src2 = src_dir.join("IMG_7838.jpg");
        std::fs::write(&src1, b"jpeg-one").unwrap();
        std::fs::write(&src2, b"jpeg-two").unwrap();

        let prompt = format!(
            "[첨부 파일]\n- {}\n- {}\n\n사진 2장으로 블로그 글 써줘",
            src1.display(),
            src2.display()
        );
        let staged = stage_attachments_in_prompt(&prompt, &ws, &data_dir);
        assert_eq!(staged.staged_paths.len(), 2);
        assert!(staged.staged_paths[0].ends_with("/attachments/IMG_7832.jpg"));
        assert!(staged.staged_paths[1].ends_with("/attachments/IMG_7838.jpg"));
        assert_eq!(std::fs::read(&staged.staged_paths[0]).unwrap(), b"jpeg-one");
        assert_eq!(std::fs::read(&staged.staged_paths[1]).unwrap(), b"jpeg-two");
        assert!(staged.prompt.contains("browser_upload_file 바로 사용 가능"));
        assert!(staged.prompt.contains(&staged.staged_paths[0]));
        assert!(staged.prompt.contains(&staged.staged_paths[1]));
        assert!(staged.prompt.contains("사진 2장으로 블로그 글 써줘"));

        // Re-staging the already-staged prompt is idempotent and does not duplicate files.
        let restaged = stage_attachments_in_prompt(&staged.prompt, &ws, &data_dir);
        assert_eq!(restaged.staged_paths, staged.staged_paths);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn blocks_sensitive_and_missing_attachment_paths() {
        let root = temp_dir("sec");
        let ws = root.join("workspace");
        let data_dir = root.join("host_data");
        let ssh_dir = root.join(".ssh");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&ssh_dir).unwrap();

        let secret_in_data = data_dir.join("token");
        let ssh_key = ssh_dir.join("id_ed25519");
        let missing = root.join("does_not_exist.jpg");
        std::fs::write(&secret_in_data, b"secret").unwrap();
        std::fs::write(&ssh_key, b"ssh-key").unwrap();

        let prompt = format!(
            "[첨부 파일]\n- {}\n- {}\n- {}\n\n테스트",
            secret_in_data.display(),
            ssh_key.display(),
            missing.display()
        );
        let staged = stage_attachments_in_prompt(&prompt, &ws, &data_dir);
        assert!(staged.staged_paths.is_empty());
        assert!(staged.prompt.contains("작업 폴더 복사 불가"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deduplicates_different_files_with_same_basename() {
        let root = temp_dir("dedup");
        let ws = root.join("workspace");
        let data_dir = root.join("host_data");
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();

        let f1 = dir_a.join("photo.jpg");
        let f2 = dir_b.join("photo.jpg");
        std::fs::write(&f1, b"first-photo").unwrap();
        std::fs::write(&f2, b"second-photo-different").unwrap();

        let prompt = format!("[첨부 파일]\n- {}\n- {}\n", f1.display(), f2.display());
        let staged = stage_attachments_in_prompt(&prompt, &ws, &data_dir);
        assert_eq!(staged.staged_paths.len(), 2);
        assert!(staged.staged_paths[0].ends_with("/attachments/photo.jpg"));
        assert!(staged.staged_paths[1].ends_with("/attachments/photo_2.jpg"));
        assert_eq!(std::fs::read(&staged.staged_paths[0]).unwrap(), b"first-photo");
        assert_eq!(std::fs::read(&staged.staged_paths[1]).unwrap(), b"second-photo-different");

        let _ = std::fs::remove_dir_all(&root);
    }
}
