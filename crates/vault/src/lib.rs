//! Account registry (metadata only, `accounts.json`) + secrets in the macOS Keychain.
//! The AI sees `AccountView`s; secrets only flow Keychain → browser template.

use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

/// Per-account Keychain items from before the vault (read for compatibility).
const LEGACY_SERVICE: &str = "dev.pao.account";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Account {
    pub id: String,
    pub service: String,
    pub alias: String,
    pub purpose: String,
    /// Exact origins (`https://accounts.example.com`) where the secret may be typed.
    pub allowed_origins: Vec<String>,
    pub username: String,
}

/// What the AI may see: no username, no secret.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct AccountView {
    pub id: String,
    pub service: String,
    pub alias: String,
    pub purpose: String,
    pub allowed_origins: Vec<String>,
}

impl From<&Account> for AccountView {
    fn from(a: &Account) -> Self {
        Self {
            id: a.id.clone(),
            service: a.service.clone(),
            alias: a.alias.clone(),
            purpose: a.purpose.clone(),
            allowed_origins: a.allowed_origins.clone(),
        }
    }
}

pub use pao_core::check_https_origin as check_origin;

/// Resolves `$PAO_HOME`, falling back to `$HOME/.pao`. Returns `None` if neither is set.
pub fn pao_home() -> Option<PathBuf> {
    match std::env::var_os("PAO_HOME") {
        Some(d) => Some(PathBuf::from(d)),
        None => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".pao")),
    }
}

/// Writes bytes atomically via a sibling `.tmp` file with mode `0600` and `sync_all()`.
pub fn write_bytes_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut f =
        OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(bytes).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Serializes `value` as pretty JSON and writes it atomically (`0600` + `sync_all()`).
pub fn write_json_atomic<T: Serialize + ?Sized>(path: &std::path::Path, value: &T) -> Result<(), String> {
    let bytes = serde_json::to_string_pretty(value).expect("serializable");
    write_bytes_atomic(path, bytes.as_bytes())
}

/// Reads a JSON file, returning `T::default()` if the file does not exist yet.
pub fn read_json_or_default<T: for<'de> Deserialize<'de> + Default>(path: &std::path::Path) -> Result<T, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn check_id(id: &str) -> Result<(), String> {
    if !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        Ok(())
    } else {
        Err("account id: 1-64 chars of [A-Za-z0-9_-]".into())
    }
}

pub struct Registry {
    path: PathBuf,
}

impl Registry {
    pub fn new(data_dir: &std::path::Path) -> Self {
        Self { path: data_dir.join("accounts.json") }
    }

    pub fn list(&self) -> Result<Vec<Account>, String> {
        read_json_or_default(&self.path)
    }

    pub fn get(&self, id: &str) -> Result<Account, String> {
        self.list()?.into_iter().find(|a| a.id == id).ok_or_else(|| format!("unknown account: {id}"))
    }

    pub fn upsert(&self, account: Account) -> Result<(), String> {
        check_id(&account.id)?;
        if account.allowed_origins.is_empty() {
            return Err("at least one allowed origin is required".into());
        }
        for o in &account.allowed_origins {
            check_origin(o)?;
        }
        let mut all = self.list()?;
        all.retain(|a| a.id != account.id);
        all.push(account);
        self.save(&all)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut all = self.list()?;
        all.retain(|a| a.id != id);
        self.save(&all)?;
        delete_secret(self.path.parent().expect("data dir"), id)
    }

    fn save(&self, all: &[Account]) -> Result<(), String> {
        write_json_atomic(&self.path, all)
    }
}

/// Generic Keychain item (used for the host's Noise key).
pub fn keychain_set(service: &str, account: &str, secret: &str) -> Result<(), String> {
    security_framework::passwords::set_generic_password(service, account, secret.as_bytes()).map_err(|e| e.to_string())
}

/// `Ok(None)` only when the item does not exist. Any other failure (the user
/// denied access, keychain locked) is an error, so callers never mistake it for
/// "no key yet" and overwrite a key they could not read.
pub fn keychain_get(service: &str, account: &str) -> Result<Option<String>, String> {
    match security_framework::passwords::get_generic_password(service, account) {
        Ok(b) => String::from_utf8(b).map(Some).map_err(|_| "keychain item is not utf-8".into()),
        Err(e) if e.code() == -25300 => Ok(None), // errSecItemNotFound
        Err(e) => Err(format!("keychain access to {service}/{account} failed ({e}); allow access when macOS asks")),
    }
}

/// Platform-agnostic secure key storage port (Apple Keychain on macOS/iOS,
/// Android Keystore on Android, or in-memory store for tests).
pub trait KeyStore: Send + Sync {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String>;
    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), String>;
}

/// Apple Keychain adapter for `KeyStore` (macOS and iOS).
#[derive(Debug, Default, Clone, Copy)]
pub struct AppleKeychainStore;

impl KeyStore for AppleKeychainStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        keychain_get(service, account)
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), String> {
        keychain_set(service, account, secret)
    }
}

/// In-memory `KeyStore` implementation for tests and platform-agnostic adapters.
#[derive(Debug, Default)]
pub struct MemoryKeyStore {
    entries: std::sync::Mutex<std::collections::HashMap<(String, String), String>>,
}

impl MemoryKeyStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl KeyStore for MemoryKeyStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        let entries = self.entries.lock().map_err(|_| "memory keystore lock poisoned".to_string())?;
        Ok(entries.get(&(service.to_string(), account.to_string())).cloned())
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|_| "memory keystore lock poisoned".to_string())?;
        entries.insert((service.to_string(), account.to_string()), secret.to_string());
        Ok(())
    }
}

// ---------------------------------------------------------------- native vault

/// Encrypted password store: `<data>/vault.enc` = "PAOV1" ‖ 24-byte nonce ‖
/// XChaCha20-Poly1305(JSON). The 256-bit key lives in the macOS Keychain, so the
/// file alone is useless. No custom cryptography: RustCrypto AEAD + OS randomness.
pub struct Vault {
    path: PathBuf,
    key: [u8; 32],
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Secret {
    pub password: String,
    #[serde(default)]
    pub notes: String,
}

const MAGIC: &[u8] = b"PAOV1";
const AAD: &[u8] = b"pao-vault-v1";
#[cfg(not(test))]
fn key_service() -> String {
    "dev.pao.vault".into()
}

// Tests use their own item per run: never the real key, and never an item a previous
// (differently signed) test binary created — reading that makes macOS ask for approval.
#[cfg(test)]
fn key_service() -> String {
    format!("dev.pao.vault.test.{}", std::process::id())
}

impl Vault {
    /// Opens (or creates) the vault. A denied/locked Keychain is an error, never a
    /// reason to make a new key — that would orphan the existing file.
    pub fn open(data_dir: &std::path::Path) -> Result<Self, String> {
        let key = match keychain_get(&key_service(), "key")? {
            Some(hex_key) => {
                let bytes: Vec<u8> = (0..hex_key.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(hex_key.get(i..i + 2).unwrap_or("zz"), 16))
                    .collect::<Result<_, _>>()
                    .map_err(|_| "vault key in Keychain is malformed".to_string())?;
                bytes.try_into().map_err(|_| "vault key has the wrong length".to_string())?
            }
            None => {
                let mut k = [0u8; 32];
                getrandom::fill(&mut k).map_err(|e| e.to_string())?;
                let hex_key: String = k.iter().map(|b| format!("{b:02x}")).collect();
                keychain_set(&key_service(), "key", &hex_key)?;
                k
            }
        };
        Ok(Self { path: data_dir.join("vault.enc"), key })
    }

    fn cipher(&self) -> chacha20poly1305::XChaCha20Poly1305 {
        use chacha20poly1305::KeyInit;
        chacha20poly1305::XChaCha20Poly1305::new(&self.key.into())
    }

    pub fn load(&self) -> Result<std::collections::BTreeMap<String, Secret>, String> {
        use chacha20poly1305::aead::{Aead, Payload};
        let raw = match std::fs::read(&self.path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
            Err(e) => return Err(e.to_string()),
        };
        let body = raw.strip_prefix(MAGIC).ok_or("vault.enc: not a PAO vault")?;
        if body.len() < 24 {
            return Err("vault.enc: truncated".into());
        }
        let (nonce, ct) = body.split_at(24);
        let plain = self
            .cipher()
            .decrypt(nonce.into(), Payload { msg: ct, aad: AAD })
            .map_err(|_| "vault.enc could not be decrypted (wrong key or modified file)".to_string())?;
        serde_json::from_slice(&plain).map_err(|e| format!("vault.enc: {e}"))
    }

    fn save(&self, all: &std::collections::BTreeMap<String, Secret>) -> Result<(), String> {
        use chacha20poly1305::aead::{Aead, Payload};
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
        let plain = serde_json::to_vec(all).expect("serializable");
        let ct = self.cipher().encrypt(&nonce.into(), Payload { msg: &plain, aad: AAD }).map_err(|e| e.to_string())?;
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        write_bytes_atomic(&self.path, &out)
    }

    pub fn get(&self, id: &str) -> Result<Option<Secret>, String> {
        Ok(self.load()?.remove(id))
    }

    pub fn set(&self, id: &str, secret: Secret) -> Result<(), String> {
        let mut all = self.load()?;
        all.insert(id.to_string(), secret);
        self.save(&all)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut all = self.load()?;
        if all.remove(id).is_some() {
            self.save(&all)?;
        }
        Ok(())
    }
}

pub fn set_secret(data_dir: &std::path::Path, id: &str, password: &str) -> Result<(), String> {
    let v = Vault::open(data_dir)?;
    let notes = v.get(id)?.map(|s| s.notes).unwrap_or_default();
    v.set(id, Secret { password: password.into(), notes })
}

/// Vault first; accounts saved before the vault existed live as single Keychain items.
pub fn get_secret(data_dir: &std::path::Path, id: &str) -> Result<String, String> {
    if let Some(s) = Vault::open(data_dir)?.get(id)? {
        return Ok(s.password);
    }
    keychain_get(LEGACY_SERVICE, id)?.ok_or_else(|| format!("no password stored for {id}"))
}

pub fn delete_secret(data_dir: &std::path::Path, id: &str) -> Result<(), String> {
    Vault::open(data_dir)?.remove(id)?;
    match security_framework::passwords::delete_generic_password(LEGACY_SERVICE, id) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == -25300 => Ok(()), // errSecItemNotFound
        Err(e) => Err(e.to_string()),
    }
}

// ---------------------------------------------------------------- import

#[derive(Debug, Default, PartialEq)]
pub struct ImportReport {
    pub added: Vec<String>,
    /// 1-based line numbers that could not be parsed.
    pub skipped: Vec<usize>,
}

/// `https://Host:8443/login?x` → `https://host:8443`; bare hosts get https.
/// Strips CSV-exported `user@` credentials before delegating to `pao_core::extract_origin`.
pub fn origin_of(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let cleaned = match trimmed.split_once("://") {
        Some((s, r)) => format!("{s}://{}", r.split(['/', '?', '#']).next()?.rsplit('@').next()?),
        None => trimmed.split(['/', '?', '#']).next()?.rsplit('@').next()?.to_string(),
    };
    let origin = pao_core::extract_origin(&cleaned, true)?;
    check_origin(&origin).ok().map(|_| origin)
}

fn csv_fields(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut chars) = (vec![], String::new(), false, line.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// Imports browser-export CSV (header with url/username/password, optional name)
/// or plain lines `url username password` (separated by tabs, spaces, `|` or `,`).
/// Secrets go into the encrypted vault, metadata into accounts.json.
pub fn import(data_dir: &std::path::Path, text: &str) -> Result<ImportReport, String> {
    let reg = Registry::new(data_dir);
    let vault = Vault::open(data_dir)?;
    let mut secrets = vault.load()?;
    let mut existing: Vec<String> = reg.list()?.into_iter().map(|a| a.id).collect();
    let mut report = ImportReport::default();
    let mut lines = text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()).peekable();
    let header = lines.peek().map(|(_, l)| csv_fields(&l.to_ascii_lowercase())).filter(|h| {
        h.iter().any(|f| f.trim() == "password") && h.iter().any(|f| f.trim() == "url" || f.trim() == "login_uri")
    });
    if header.is_some() {
        lines.next();
    }
    let col = |h: &Vec<String>, names: &[&str]| h.iter().position(|f| names.contains(&f.trim()));
    for (n, line) in lines {
        let parsed = match &header {
            Some(h) => {
                let f = csv_fields(line);
                let get = |names: &[&str]| col(h, names).and_then(|i| f.get(i)).map(|s| s.trim().to_string());
                match (
                    get(&["url", "login_uri"]),
                    get(&["username", "login_username"]),
                    get(&["password", "login_password"]),
                ) {
                    (Some(u), Some(user), Some(pw)) if !pw.is_empty() => Some((u, user, pw, get(&["name", "title"]))),
                    _ => None,
                }
            }
            None => {
                let f: Vec<&str> = line.split(['\t', '|', ',', ' ']).map(str::trim).filter(|s| !s.is_empty()).collect();
                (f.len() >= 3).then(|| (f[0].to_string(), f[1].to_string(), f[2..].join(" "), None))
            }
        };
        let Some((url, username, password, name)) = parsed else {
            report.skipped.push(n + 1);
            continue;
        };
        let Some(origin) = origin_of(&url) else {
            report.skipped.push(n + 1);
            continue;
        };
        let host = origin.split("://").nth(1).unwrap_or_default();
        let base: String = host.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let mut id = base.chars().take(56).collect::<String>();
        let mut k = 2;
        while existing.contains(&id) {
            id = format!("{}-{k}", base.chars().take(56).collect::<String>());
            k += 1;
        }
        reg.upsert(Account {
            id: id.clone(),
            service: name.unwrap_or_else(|| host.to_string()),
            alias: username.clone(),
            purpose: "imported".into(),
            allowed_origins: vec![origin],
            username,
        })?;
        secrets.insert(id.clone(), Secret { password, notes: String::new() });
        existing.push(id.clone());
        report.added.push(id);
    }
    vault.save(&secrets)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_rules() {
        for ok in ["https://accounts.google.com", "https://a.example:8443", "http://localhost:3000"] {
            assert!(check_origin(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://example.com",
            "https://example.com/login",
            "https://evil.com@bank.com",
            "https://",
            "bank.com",
            "https://bank.com?x",
        ] {
            assert!(check_origin(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn registry_round_trip_without_secrets_on_disk() {
        let dir = std::env::temp_dir().join(format!("pao-vault-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = Registry::new(&dir);
        let a = Account {
            id: "gh".into(),
            service: "GitHub".into(),
            alias: "work".into(),
            purpose: "PR review".into(),
            allowed_origins: vec!["https://github.com".into()],
            username: "me".into(),
        };
        r.upsert(a.clone()).unwrap();
        assert_eq!(r.get("gh").unwrap(), a);
        assert!(r.upsert(Account { allowed_origins: vec!["https://x.com/path".into()], ..a.clone() }).is_err());
        assert!(r.upsert(Account { id: "../x".into(), ..a }).is_err());
        let mode = std::fs::metadata(dir.join("accounts.json")).unwrap().permissions();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777, 0o600);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn import_csv_and_lines() {
        let csv =
            "name,url,username,password,note\nGitHub,https://github.com/login,me,\"p,w\"\"1\",x\nBad,notaurl,u,\n";
        let lines = "https://naver.com/login\tkim\tpw 2\nfoo\n";
        assert_eq!(origin_of("Example.com:8443/a?b"), Some("https://example.com:8443".into()));
        assert_eq!(origin_of("http://evil.com"), None);
        assert_eq!(csv_fields(r#"a,"b,c","d""e""#), ["a", "b,c", "d\"e"]);
        let _ = (csv, lines); // parsing is exercised by the Keychain-backed test below
    }

    #[test]
    fn memory_keystore_round_trip() {
        let store = MemoryKeyStore::new();
        let ks: &dyn KeyStore = &store;
        assert_eq!(ks.get("dev.pao.test", "room-a").unwrap(), None);

        ks.set("dev.pao.test", "room-a", "secret-1").unwrap();
        assert_eq!(ks.get("dev.pao.test", "room-a").unwrap().as_deref(), Some("secret-1"));
        assert_eq!(ks.get("dev.pao.test", "room-b").unwrap(), None);
        assert_eq!(ks.get("dev.pao.other", "room-a").unwrap(), None);

        ks.set("dev.pao.test", "room-a", "secret-2").unwrap();
        assert_eq!(ks.get("dev.pao.test", "room-a").unwrap().as_deref(), Some("secret-2"));
    }

    /// Real Keychain + vault file. Run with --ignored.
    #[test]
    #[ignore]
    fn vault_round_trip_and_import() {
        let dir = std::env::temp_dir().join(format!("pao-vault-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let v = Vault::open(&dir).unwrap();
        v.set("a", Secret { password: "hunter2-한글".into(), notes: String::new() }).unwrap();
        assert_eq!(v.get("a").unwrap().unwrap().password, "hunter2-한글");
        let raw = std::fs::read(dir.join("vault.enc")).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("hunter2"), "ciphertext only");
        // A modified file is rejected, not silently read.
        let mut bad = raw.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        std::fs::write(dir.join("vault.enc"), &bad).unwrap();
        assert!(v.load().is_err());
        std::fs::write(dir.join("vault.enc"), &raw).unwrap();

        let csv = "name,url,username,password\nGitHub,https://github.com/login,me,\"p,w\"\"1\"\nBad,notaurl,u,\n";
        let r = import(&dir, csv).unwrap();
        assert_eq!(r.added, ["github-com"]);
        assert_eq!(r.skipped, [3]);
        assert_eq!(get_secret(&dir, "github-com").unwrap(), "p,w\"1");
        let r = import(&dir, "https://naver.com/login\tkim\tpw 2\nfoo\n").unwrap();
        assert_eq!(r.added, ["naver-com"]);
        assert_eq!(get_secret(&dir, "naver-com").unwrap(), "pw 2");
        assert_eq!(Registry::new(&dir).get("naver-com").unwrap().allowed_origins, ["https://naver.com"]);
        Registry::new(&dir).remove("naver-com").unwrap();
        assert!(get_secret(&dir, "naver-com").is_err());
        std::fs::remove_dir_all(dir).unwrap();
        let _ = security_framework::passwords::delete_generic_password(&key_service(), "key");
    }
}
