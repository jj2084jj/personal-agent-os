//! Path canonicalization, workspace boundary, host data protection, and origin guards.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// Normalizes a macOS path string: unifies slashes, strips `/System/Volumes/Data`
/// prefix case-insensitively, and trims trailing slashes (preserving `/`).
pub fn normalize_mac_path_str(raw: &str) -> String {
    let mut s = raw.replace("\\\\", "/").replace('\\', "/");
    let lower = s.to_ascii_lowercase();
    if lower == "/system/volumes/data" {
        return "/".to_string();
    }
    if lower.starts_with("/system/volumes/data/") {
        s = s["/system/volumes/data".len()..].to_string();
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

/// Resolves symlinks via deepest existing ancestor and returns a lowercased,
/// `/System/Volumes/Data`-normalized path string for APFS case-insensitive checks (`ORCH-19`).
pub fn normalize_path_for_security_compare(path: &Path) -> String {
    let resolved = resolve_with_existing_ancestor(path).unwrap_or_else(|| path.to_path_buf());
    normalize_mac_path_str(&resolved.to_string_lossy()).to_ascii_lowercase()
}

fn path_starts_with_dir(norm_target_lower: &str, norm_dir_lower: &str) -> bool {
    if norm_dir_lower == "/" {
        return norm_target_lower.starts_with('/');
    }
    if norm_target_lower == norm_dir_lower {
        return true;
    }
    norm_target_lower.strip_prefix(norm_dir_lower).is_some_and(|rest| rest.starts_with('/'))
}

pub(crate) fn normalize_text_for_security_scan(raw: &str) -> String {
    let mut s = raw.replace("\\\\", "/").replace('\\', "/").to_ascii_lowercase();
    while s.contains("/system/volumes/data/") {
        s = s.replace("/system/volumes/data/", "/");
    }
    s
}

/// Returns `Some(reason)` when `path` is forbidden as a remote Mac local CLI workspace (`ORCH-19`).
///
/// Permits existing or new project subdirectories (e.g. `~/Desktop/my-app`, `~/Documents`,
/// `~/Projects/foo`), while blocking `/` root, home root (`~`), `~/.pao` host data,
/// `~/Library/*`, hidden home dotfiles/dotdirs (`~/.zshrc`, `~/.ssh`, ...), and system roots.
pub fn is_forbidden_local_workspace_path(path: &Path, home_dir: &Path, host_data_dir: &Path) -> Option<&'static str> {
    if path.as_os_str().is_empty() || path == Path::new(".") || has_parent_dir(path) {
        return Some("workspace path must be a concrete project subdirectory");
    }
    let resolved = resolve_with_existing_ancestor(path)?;
    let target = normalize_mac_path_str(&resolved.to_string_lossy()).to_ascii_lowercase();
    let home = normalize_path_for_security_compare(home_dir);
    let data = normalize_path_for_security_compare(host_data_dir);

    if target == "/" {
        return Some("root directory (/) cannot be used as a workspace");
    }
    if target == home {
        return Some("home root (~) cannot be used directly; choose a project subfolder");
    }
    if path_starts_with_dir(&target, &data) {
        return Some("PAO host data directory (~/.pao) is forbidden");
    }

    for sys_dir in [
        "/system",
        "/library",
        "/applications",
        "/etc",
        "/private/etc",
        "/private/var/root",
        "/private/var/db",
        "/usr",
        "/bin",
        "/sbin",
        "/opt/homebrew",
    ] {
        if path_starts_with_dir(&target, sys_dir) {
            return Some("system directories are forbidden as workspaces");
        }
    }

    if let Some(rel) = target.strip_prefix(&home).and_then(|r| r.strip_prefix('/')) {
        let first = rel.split('/').next().unwrap_or("");
        if first == "library" {
            return Some("~/Library directories cannot be used as workspaces");
        }
        if first.starts_with('.') {
            return Some("hidden home dotfiles and config directories (~/.ssh, ~/.zshrc, etc.) are forbidden");
        }
    }
    None
}

pub(crate) fn touches_host_data_dir(raw: &str, host_data_dir: &Path, workspace: &Path) -> bool {
    let normalized = normalize_text_for_security_scan(raw);
    let host_dir = normalize_text_for_security_scan(&host_data_dir.to_string_lossy());
    let canon_host_dir =
        host_data_dir.canonicalize().ok().map(|p| normalize_text_for_security_scan(&p.to_string_lossy()));
    let mentions_host_dir = (!host_dir.is_empty() && normalized.contains(host_dir.as_str()))
        || canon_host_dir.as_deref().is_some_and(|c| !c.is_empty() && normalized.contains(c));
    let mentions_literal_pao = contains_pao_dir_ref(&normalized);
    if !mentions_host_dir && !mentions_literal_pao {
        return false;
    }
    let dev_root = host_data_dir.join("device-workspaces");
    let is_device_ws = workspace
        .strip_prefix(&dev_root)
        .ok()
        .and_then(|rel| rel.components().next())
        .is_some_and(|c| matches!(c, Component::Normal(_)));
    if !is_device_ws || normalized.contains("..") {
        return true;
    }
    let ws = normalize_text_for_security_scan(&workspace.to_string_lossy());
    let mut stripped = strip_exact_path_prefix(&normalized, ws.as_str());
    if let Ok(rel_ws) = workspace.strip_prefix(host_data_dir) {
        let rel_str = normalize_text_for_security_scan(&rel_ws.to_string_lossy());
        if !rel_str.is_empty() {
            stripped = strip_exact_path_prefix(&stripped, &format!("~/.pao/{rel_str}"));
            stripped = strip_exact_path_prefix(&stripped, &format!("/.pao/{rel_str}"));
        }
    }
    (!host_dir.is_empty() && stripped.contains(host_dir.as_str()))
        || canon_host_dir.as_deref().is_some_and(|c| !c.is_empty() && stripped.contains(c))
        || contains_pao_dir_ref(&stripped)
}

fn contains_pao_dir_ref(normalized: &str) -> bool {
    for pat in ["~/.pao", "/.pao"] {
        let mut rest = normalized;
        while let Some(pos) = rest.find(pat) {
            let after = &rest[pos + pat.len()..];
            let boundary = after.is_empty()
                || after.starts_with(|c: char| {
                    matches!(c, '/' | '"' | '\'' | ';' | ':' | ')' | '}' | ']' | ',' | '&' | '|' | '>' | '<' | '$')
                        || c.is_whitespace()
                });
            if boundary {
                return true;
            }
            rest = after;
        }
    }
    false
}

fn strip_exact_path_prefix(raw: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(pos) = rest.find(prefix) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + prefix.len()..];
        let boundary = after.is_empty() || after.starts_with(['/', '\\', '"']);
        if !boundary {
            out.push_str(prefix);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn has_parent_dir(p: &Path) -> bool {
    p.components().any(|c| matches!(c, Component::ParentDir))
}

fn resolve_with_existing_ancestor(target: &Path) -> Option<PathBuf> {
    if let Ok(canon) = target.canonicalize() {
        return Some(canon);
    }
    let mut tail: Vec<OsString> = Vec::new();
    let mut cur = target;
    loop {
        match std::fs::symlink_metadata(cur) {
            Ok(_) => {
                let mut resolved = cur.canonicalize().ok()?;
                for seg in tail.into_iter().rev() {
                    resolved.push(seg);
                }
                return Some(resolved);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tail.push(cur.file_name()?.to_os_string());
                cur = cur.parent()?;
            }
            Err(_) => return None,
        }
    }
}

/// Checks that `target` contains no `..` components and resolves (via `canonicalize` on itself
/// or its deepest existing ancestor directory) inside `canon_dir`.
pub fn resolves_inside_dir(target: &Path, canon_dir: &Path) -> bool {
    !has_parent_dir(target) && resolve_with_existing_ancestor(target).is_some_and(|r| r.starts_with(canon_dir))
}

fn valid_port(port: &str) -> bool {
    !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p > 0)
}

fn valid_authority(authority: &str) -> bool {
    if authority.is_empty()
        || authority.starts_with('.')
        || authority.ends_with('.')
        || authority.contains(['/', '?', '#', '@', '\\'])
        || authority.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((addr, tail)) = bracketed.split_once(']') else {
            return false;
        };
        if addr.is_empty() || addr.contains(['[', ']']) {
            return false;
        }
        return match tail.strip_prefix(':') {
            Some(port) => valid_port(port),
            None => tail.is_empty(),
        };
    }
    if let Some((host, port)) = authority.rsplit_once(':') {
        !host.is_empty() && !host.contains(':') && valid_port(port)
    } else {
        true
    }
}

fn is_loopback_authority(authority: &str) -> bool {
    let lower = authority.to_ascii_lowercase();
    if matches!(lower.as_str(), "localhost" | "127.0.0.1" | "[::1]") {
        return true;
    }
    if let Some(port) = lower.strip_prefix("[::1]:") {
        return valid_port(port);
    }
    match lower.rsplit_once(':') {
        Some((host, port)) => matches!(host, "localhost" | "127.0.0.1") && valid_port(port),
        None => false,
    }
}

/// Extracts normalized `scheme://host[:port]` (ASCII lowercase) from an http(s) URL or origin.
/// When `default_https` is true, bare hosts (`example.com/login`) default to `https://`.
/// Rejects whitespace, control chars, backslashes, invalid ports, and `@` userinfo.
pub fn extract_origin(url: &str, default_https: bool) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (scheme, rest) = match trimmed.split_once("://") {
        Some((s, r)) => {
            let s_lower = s.to_ascii_lowercase();
            if s_lower != "https" && s_lower != "http" {
                return None;
            }
            (s_lower, r)
        }
        None if default_https => ("https".to_string(), trimmed),
        None => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    if !valid_authority(authority) {
        return None;
    }
    Some(format!("{scheme}://{}", authority.to_ascii_lowercase()))
}

/// `scheme://host[:port]` with nothing else, https only (`http://` allowed for exact localhost / 127.0.0.1 / [::1]).
pub fn check_https_origin(o: &str) -> Result<(), String> {
    if let Some(rest) = o.strip_prefix("https://") {
        if valid_authority(rest) {
            return Ok(());
        }
        return Err(format!("origin must be scheme://host[:port] only: {o}"));
    }
    if let Some(rest) = o.strip_prefix("http://")
        && is_loopback_authority(rest)
    {
        return Ok(());
    }
    Err(format!("origin must be https://host: {o}"))
}

/// Returns `true` when `path` points inside the protected PAO self-repository (`personal-agent-os`),
/// preventing AI employees/agents from self-modifying, deleting, or committing to PAO itself.
pub fn is_protected_self_repo_path(path: &Path) -> bool {
    let norm_str = normalize_path_for_security_compare(path);
    let normalized = Path::new(&norm_str);
    if let Ok(env_dir) = std::env::var("PAO_SELF_REPO_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let protected_str = normalize_path_for_security_compare(Path::new(trimmed));
            if norm_str == protected_str
                || norm_str.strip_prefix(&protected_str).is_some_and(|rest| rest.starts_with('/'))
            {
                return true;
            }
        }
    }
    for ancestor in normalized.ancestors() {
        if ancestor
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("personal-agent-os"))
        {
            return true;
        }
        let cargo_toml = ancestor.join("Cargo.toml");
        if cargo_toml.is_file()
            && let Ok(text) = std::fs::read_to_string(&cargo_toml)
            && text.contains("apps/host")
            && text.contains("crates/ui")
        {
            return true;
        }
    }
    false
}
