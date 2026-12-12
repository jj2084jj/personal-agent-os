//! Hardened `git_run`, sandboxed `pkg_install`, workspace upload validation, and secret redaction.

use super::Server;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

impl Server {
    pub(super) async fn call_git_run(&self, args: &Value) -> Result<String, String> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing argument: action".to_string())?
            .to_ascii_lowercase();
        const ALLOWED_ACTIONS: &[&str] = &[
            "status", "diff", "log", "add", "commit", "pull", "push", "fetch", "branch", "checkout", "clone", "init",
            "remote",
        ];
        if !ALLOWED_ACTIONS.contains(&action.as_str()) {
            return Err(format!("unsupported git action: {action}"));
        }
        if pao_core::is_protected_self_repo_path(&self.cfg.workspace)
            && !matches!(action.as_str(), "status" | "diff" | "log" | "branch")
        {
            return Err(
                "self-repo guard: personal-agent-os 프로젝트에서는 읽기 전용 git 명령(status/diff/log/branch)만 허용됩니다"
                    .into(),
            );
        }
        let extra_args: Vec<String> = args
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default();

        if matches!(action.as_str(), "pull" | "checkout") {
            let mut st_cmd = build_hardened_git_command(&self.cfg.workspace, &["status", "--porcelain"]);
            let st_out = run_isolated_command(&mut st_cmd, 15).await?;
            if !st_out.trim().is_empty() {
                return Err(format!("dirty workspace guard: commit or stash local changes before `git {action}`"));
            }
        }

        if action == "clone" {
            check_min_free_disk_bytes(&self.cfg.workspace, MIN_FREE_DISK_BYTES).await?;
        }

        if action == "push" {
            let mut files_cmd = build_hardened_git_command(&self.cfg.workspace, &["diff", "--name-only", "@{u}..HEAD"]);
            let tracked_out = match run_isolated_command(&mut files_cmd, 15).await {
                Ok(out) => out,
                Err(_) => {
                    let mut ls_cmd = build_hardened_git_command(&self.cfg.workspace, &["ls-files"]);
                    run_isolated_command(&mut ls_cmd, 15).await.unwrap_or_default()
                }
            };
            for file in tracked_out.lines().map(str::trim).filter(|l| !l.is_empty()) {
                if is_sensitive_push_path(file) {
                    return Err(format!("pre-push secret guard: refusing push containing sensitive file `{file}`"));
                }
            }

            let mut diff_cmd = build_hardened_git_command(&self.cfg.workspace, &["diff", "@{u}..HEAD"]);
            if let Ok(diff_out) = run_isolated_command(&mut diff_cmd, 20).await
                && let Some(kind) = contains_secret_pattern(&diff_out)
            {
                return Err(format!("pre-push secret guard: detected {kind} in outgoing commits"));
            }
        }

        let mut git_args: Vec<String> = Vec::with_capacity(1 + extra_args.len());
        git_args.push(action);
        git_args.extend(extra_args);
        let arg_refs: Vec<&str> = git_args.iter().map(String::as_str).collect();
        let mut cmd = build_hardened_git_command(&self.cfg.workspace, &arg_refs);
        run_isolated_command(&mut cmd, 120).await
    }

    pub(super) async fn call_pkg_install(&self, args: &Value) -> Result<String, String> {
        if pao_core::is_protected_self_repo_path(&self.cfg.workspace) {
            return Err("self-repo guard: personal-agent-os 프로젝트에서는 패키지 설치가 차단됩니다".into());
        }
        let manager = args
            .get("manager")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing argument: manager".to_string())?
            .to_ascii_lowercase();
        const ALLOWED_MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "cargo", "pip"];
        if !ALLOWED_MANAGERS.contains(&manager.as_str()) {
            return Err(format!("unsupported package manager: {manager}"));
        }
        let packages: Vec<String> = args
            .get("packages")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        if packages.is_empty() {
            return Err("missing argument: packages".to_string());
        }
        let allow_scripts = args.get("allow_scripts").and_then(Value::as_bool).unwrap_or(false);
        let save_dev = args.get("save_dev").and_then(Value::as_bool).unwrap_or(false);

        if packages.iter().any(|p| p.starts_with('-') || p.contains("..")) {
            return Err("package spec cannot start with `-` or contain `..`".into());
        }
        if self.cfg.block_always_ask && packages.iter().any(|p| !is_official_pkg_spec(p)) {
            return Err("package spec must use official registry names when host permission hooks are absent".into());
        }
        check_min_free_disk_bytes(&self.cfg.workspace, MIN_FREE_DISK_BYTES).await?;

        let (bin, mut pkg_args): (&str, Vec<String>) = match manager.as_str() {
            "npm" => {
                let mut a = vec!["install".into()];
                if !allow_scripts {
                    a.push("--ignore-scripts".into());
                }
                if save_dev {
                    a.push("--save-dev".into());
                }
                ("npm", a)
            }
            "pnpm" => {
                let mut a = vec!["add".into()];
                if !allow_scripts {
                    a.push("--ignore-scripts".into());
                }
                if save_dev {
                    a.push("--save-dev".into());
                }
                ("pnpm", a)
            }
            "yarn" => {
                let mut a = vec!["add".into()];
                if !allow_scripts {
                    a.push("--ignore-scripts".into());
                }
                if save_dev {
                    a.push("--dev".into());
                }
                ("yarn", a)
            }
            "cargo" => ("cargo", vec!["add".into()]),
            "pip" => ("pip3", vec!["install".into()]),
            _ => unreachable!(),
        };
        pkg_args.extend(packages);

        let mut cmd = build_sandboxed_pkg_command(&self.cfg.workspace, &self.cfg.data_dir, bin, &pkg_args);
        run_isolated_command(&mut cmd, 180).await
    }
}

pub(crate) const MIN_FREE_DISK_BYTES: u64 = 5 * 1024 * 1024 * 1024;

fn build_hardened_git_command(workspace: &Path, git_args: &[&str]) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("git");
    cmd.args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.sshCommand=ssh",
        "-c",
        "protocol.ext.allow=never",
    ])
    .args(git_args)
    .current_dir(workspace)
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped());
    pao_agents::scrub_sensitive_env(&mut cmd);
    cmd
}

fn expand_home_for_sbpl(raw: &str, home: &Path) -> String {
    if raw == "~" {
        home.to_string_lossy().into_owned()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest).to_string_lossy().into_owned()
    } else {
        raw.to_string()
    }
}

pub(crate) fn build_pkg_sandbox_profile(home_dir: &Path, data_dir: &Path) -> String {
    let mut subpaths: Vec<String> =
        pao_agents::default_sandbox_deny_read().into_iter().map(|p| expand_home_for_sbpl(&p, home_dir)).collect();
    subpaths.push(data_dir.to_string_lossy().into_owned());
    if let Ok(canon) = data_dir.canonicalize() {
        let s = canon.to_string_lossy().into_owned();
        if !subpaths.contains(&s) {
            subpaths.push(s);
        }
    }
    let mut rules = String::from("(version 1)\n(allow default)\n(deny file-read*\n");
    for path in subpaths {
        let escaped = path.replace('\\', "\\\\").replace('"', "\\\"");
        rules.push_str(&format!("  (subpath \"{escaped}\")\n"));
    }
    rules.push_str(")\n");
    rules
}

fn build_sandboxed_pkg_command(
    workspace: &Path,
    data_dir: &Path,
    bin: &str,
    pkg_args: &[String],
) -> tokio::process::Command {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let sandbox_bin = Path::new("/usr/bin/sandbox-exec");
        if sandbox_bin.is_file() {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
            let profile = build_pkg_sandbox_profile(&home, data_dir);
            let mut c = tokio::process::Command::new(sandbox_bin);
            c.args(["-p", &profile, bin]).args(pkg_args);
            c
        } else {
            let mut c = tokio::process::Command::new(bin);
            c.args(pkg_args);
            c
        }
    };
    #[cfg(not(target_os = "macos"))]
    let mut cmd = {
        let _ = data_dir;
        let mut c = tokio::process::Command::new(bin);
        c.args(pkg_args);
        c
    };
    cmd.current_dir(workspace)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    pao_agents::scrub_sensitive_env(&mut cmd);
    cmd
}

#[cfg(unix)]
fn terminate_process_group(pgid: u32) {
    let target = format!("-{pgid}");
    let _ = std::process::Command::new("/bin/kill").args(["-TERM", &target]).output();
    let _ = std::process::Command::new("/bin/kill").args(["-KILL", &target]).output();
}

async fn run_isolated_command(cmd: &mut tokio::process::Command, timeout_secs: u64) -> Result<String, String> {
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    cmd.kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| format!("failed to spawn command: {e}"))?;
    #[cfg(unix)]
    let pgid = child.id();
    let res = tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), child.wait_with_output()).await;
    match res {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = match (stdout.trim(), stderr.trim()) {
                ("", "") => String::new(),
                (o, "") => o.to_string(),
                ("", e) => e.to_string(),
                (o, e) => format!("{o}\n{e}"),
            };
            let masked = redact_secrets(&combined);
            if out.status.success() {
                Ok(if masked.is_empty() { "ok".into() } else { masked })
            } else {
                Err(if masked.is_empty() { format!("command exited with status {}", out.status) } else { masked })
            }
        }
        Ok(Err(e)) => Err(format!("command failed: {e}")),
        Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = pgid {
                terminate_process_group(pid);
            }
            Err(format!("command timed out after {timeout_secs}s and process group was terminated"))
        }
    }
}

pub(crate) fn parse_df_k_available_bytes(stdout: &str) -> Option<u64> {
    let data_line = stdout.lines().skip(1).find(|l| !l.trim().is_empty())?;
    let mut cols = data_line.split_whitespace();
    let _fs = cols.next()?;
    let _blocks = cols.next()?;
    let _used = cols.next()?;
    let avail_kib: u64 = cols.next()?.parse().ok()?;
    avail_kib.checked_mul(1024)
}

async fn check_min_free_disk_bytes(path: &Path, min_bytes: u64) -> Result<(), String> {
    let target = if path.exists() { path } else { Path::new("/") };
    let out = tokio::process::Command::new("df")
        .args(["-k"])
        .arg(target)
        .output()
        .await
        .map_err(|e| format!("disk space check failed: {e}"))?;
    if !out.status.success() {
        return Err("disk space check failed".into());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let Some(avail) = parse_df_k_available_bytes(&stdout) else {
        return Err("unable to parse free disk space".into());
    };
    if avail < min_bytes {
        let avail_gb = avail as f64 / (1024.0 * 1024.0 * 1024.0);
        let min_gb = min_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        return Err(format!("insufficient free disk space ({avail_gb:.2} GiB available < {min_gb:.0} GiB required)"));
    }
    Ok(())
}

pub(crate) fn is_official_pkg_spec(spec: &str) -> bool {
    let s = spec.trim();
    if s.is_empty() || s.starts_with('-') || s.contains("..") {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("git+")
        || lower.starts_with("file:")
        || lower.starts_with("github:")
        || lower.starts_with("ssh://")
        || lower.starts_with("./")
        || lower.starts_with('/'))
}

pub(crate) fn is_sensitive_push_path(path: &str) -> bool {
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    let base = norm.rsplit('/').next().unwrap_or(norm.as_str());
    if base == ".env"
        || (base.starts_with(".env.") && !matches!(base, ".env.example" | ".env.sample" | ".env.template"))
    {
        return true;
    }
    base.ends_with(".pem")
        || base.ends_with(".key")
        || base.ends_with(".p12")
        || base.ends_with(".pfx")
        || matches!(
            base,
            "id_rsa" | "id_ed25519" | "id_ecdsa" | "credentials.json" | "secrets.json" | ".npmrc" | ".pypirc"
        )
}

pub(crate) fn contains_secret_pattern(text: &str) -> Option<&'static str> {
    if text.contains("-----BEGIN ") && text.contains("PRIVATE KEY-----") {
        return Some("private key block");
    }
    for prefix in ["ghp_", "github_pat_", "sk-ant-", "sk-proj-", "AKIA", "xoxb-", "xoxp-", "npm_"] {
        if let Some(pos) = text.find(prefix) {
            let tail = &text[pos + prefix.len()..];
            if tail.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).count() >= 10 {
                return Some("API token / credential literal");
            }
        }
    }
    None
}

const MAX_UPLOAD_FILES: usize = 20;
const MAX_UPLOAD_FILE_BYTES: u64 = 50 * 1024 * 1024;
const ALLOWED_UPLOAD_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "avif", "bmp", "svg", "mp4", "mov", "m4v", "webm", "mp3",
    "wav", "m4a", "pdf", "txt", "csv", "md", "docx", "xlsx", "pptx", "zip",
];
const SENSITIVE_UPLOAD_FRAGMENTS: &[&str] = &[
    "/.ssh",
    "/.aws",
    "/.gnupg",
    "library/keychains",
    "library/cookies",
    "/.git-credentials",
    "/.netrc",
    "/.npmrc",
    "/.claude",
    "/.codex",
];

pub(super) fn validate_upload_paths(
    workspace: &Path,
    data_dir: &Path,
    raw_paths: &[String],
) -> Result<Vec<PathBuf>, String> {
    if raw_paths.is_empty() || raw_paths.len() > MAX_UPLOAD_FILES {
        return Err(format!("upload file count must be between 1 and {MAX_UPLOAD_FILES}"));
    }
    let canon_ws = std::fs::canonicalize(workspace).ok();
    let canon_uploads = std::fs::canonicalize("/tmp/clipflow-uploads").ok();
    let canon_movies_uploads = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Movies/clipflow-uploads"))
        .and_then(|p| std::fs::canonicalize(p).ok());
    let extra_dirs = crate::host_policy::resolved_writable_dirs(data_dir);
    let canon_data = std::fs::canonicalize(data_dir).ok();

    let mut out = Vec::with_capacity(raw_paths.len());
    for raw in raw_paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return Err("invalid upload file path".into());
        }
        let p = Path::new(trimmed);
        if p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(format!("path traversal (`..`) is forbidden in upload path `{trimmed}`"));
        }
        let full = if p.is_absolute() { p.to_path_buf() } else { workspace.join(p) };
        let canon = std::fs::canonicalize(&full).map_err(|e| format!("cannot access upload file `{trimmed}`: {e}"))?;
        let meta = std::fs::metadata(&canon).map_err(|e| format!("cannot inspect upload file `{trimmed}`: {e}"))?;
        if !meta.is_file() {
            return Err(format!("upload path `{trimmed}` is not a regular file"));
        }
        if meta.len() > MAX_UPLOAD_FILE_BYTES {
            return Err(format!("upload file `{trimmed}` exceeds {} MiB limit", MAX_UPLOAD_FILE_BYTES / (1024 * 1024)));
        }
        let ext = canon.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        if !ALLOWED_UPLOAD_EXTS.contains(&ext.as_str()) {
            return Err(format!("extension `.{ext}` is not allowed for browser_upload_file"));
        }
        let norm = pao_core::normalize_mac_path_str(&canon.to_string_lossy()).to_ascii_lowercase();
        if let Some(frag) = SENSITIVE_UPLOAD_FRAGMENTS.iter().find(|f| norm.contains(*f)) {
            return Err(format!("sensitive path `{frag}` is forbidden for upload"));
        }

        let in_ws = canon_ws.as_ref().is_some_and(|w| canon.starts_with(w));
        let in_clipflow = canon_uploads.as_ref().is_some_and(|u| canon.starts_with(u));
        let in_movies_clipflow = canon_movies_uploads.as_ref().is_some_and(|m| canon.starts_with(m));
        let in_extra = extra_dirs.iter().any(|d| canon.starts_with(d));
        if !(in_ws || in_clipflow || in_movies_clipflow || in_extra) {
            return Err(format!(
                "upload file `{trimmed}` must reside inside the session workspace, /tmp/clipflow-uploads, ~/Movies/clipflow-uploads, or an allowed host directory"
            ));
        }
        if canon_data.as_ref().is_some_and(|d| canon.starts_with(d)) && !in_ws {
            return Err("access to PAO host data files outside session workspace is forbidden".into());
        }
        out.push(canon);
    }
    Ok(out)
}

pub(crate) fn redact_secrets(text: &str) -> String {
    let mut out = text.to_string();
    if let Some(start) = out.find("-----BEGIN ")
        && let Some(end_rel) = out[start..].find("PRIVATE KEY-----")
    {
        let after = out[start + end_rel + "PRIVATE KEY-----".len()..].find("-----END ").and_then(|e_off| {
            let end_start = start + end_rel + "PRIVATE KEY-----".len() + e_off;
            out[end_start..].find("-----").map(|k| end_start + k + 5)
        });
        if let Some(end_idx) = after {
            out.replace_range(start..end_idx, "[REDACTED_PRIVATE_KEY]");
        }
    }

    for scheme in ["https://", "http://"] {
        let mut cursor = 0usize;
        while let Some(rel) = out[cursor..].find(scheme) {
            let start = cursor + rel + scheme.len();
            let tail = &out[start..];
            let delim =
                tail.find(|c: char| c.is_whitespace() || matches!(c, '/' | '"' | '\'' | ')')).unwrap_or(tail.len());
            let authority = &tail[..delim];
            if let Some(at) = authority.find('@')
                && authority[..at].contains(':')
            {
                out.replace_range(start..start + at + 1, "[REDACTED]@");
                cursor = start + "[REDACTED]@".len();
            } else {
                cursor = start + delim;
            }
        }
    }

    for prefix in
        ["ghp_", "github_pat_", "sk-ant-", "sk-proj-", "sk-", "AKIA", "ASIA", "xoxb-", "xoxp-", "xoxa-", "npm_"]
    {
        let mut cursor = 0usize;
        while let Some(rel) = out[cursor..].find(prefix) {
            let start = cursor + rel;
            let len = out[start..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .map(char::len_utf8)
                .sum::<usize>();
            if len >= prefix.len() + 8 {
                out.replace_range(start..start + len, "[REDACTED_TOKEN]");
                cursor = start + "[REDACTED_TOKEN]".len();
            } else {
                cursor = start + prefix.len();
            }
        }
    }

    let mut result = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(pos) = rest.to_ascii_lowercase().find("bearer ") {
        result.push_str(&rest[..pos]);
        result.push_str("Bearer [REDACTED]");
        let after = &rest[pos + 7..];
        let tok_len = after
            .chars()
            .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | ',' | ';'))
            .map(char::len_utf8)
            .sum::<usize>();
        rest = &after[tok_len..];
    }
    result.push_str(rest);
    result
}
