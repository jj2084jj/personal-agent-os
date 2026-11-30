pub mod bridge;
pub mod client;
pub mod devices;
pub mod engine;
pub mod eval;
pub mod mcp;
pub mod server;
pub mod stats;

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// `$PAO_HOME`, default `~/.pao`. Created 0700.
pub fn data_dir() -> std::io::Result<PathBuf> {
    let dir = match std::env::var_os("PAO_HOME") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME").ok_or(std::io::ErrorKind::NotFound)?).join(".pao"),
    };
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    dir.canonicalize()
}

/// Reads `<dir>/token`, creating a random one (0600) on first run.
// ponytail: any process running as this macOS user can read it, including agent
// shells. Phase 2 replaces it with per-device keys (docs/SECURITY.md T14).
pub fn load_or_create_token(dir: &Path) -> std::io::Result<String> {
    let path = dir.join("token");
    if let Ok(t) = std::fs::read_to_string(&path) {
        return Ok(t.trim().to_string());
    }
    let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(token.as_bytes())?;
    Ok(token)
}
