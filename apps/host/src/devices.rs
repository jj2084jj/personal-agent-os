//! Paired devices and one-time pairing codes (Phase 5). Files are 0600 in the
//! host data dir; codes are stored only as hashes and expire after 5 minutes.

use pao_e2e::{DeviceHello, Keypair};
use pao_protocol::OfficeAccessLevel;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

fn devices_lock() -> &'static Mutex<()> {
    static DEVICES_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    DEVICES_LOCK.get_or_init(|| Mutex::new(()))
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub public: String,
    pub paired_at: i64,
    #[serde(default, skip_serializing_if = "OfficeAccessLevel::is_off")]
    pub office_access: OfficeAccessLevel,
    #[serde(default, skip_serializing_if = "is_false")]
    pub local_cli_control: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub account_access: bool,
}

#[derive(Serialize, Deserialize)]
struct Code {
    hash: String,
    expires: i64,
}

const CODE_TTL_MS: i64 = 5 * 60 * 1000;

fn sha(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub fn list(dir: &Path) -> Result<Vec<Device>, String> {
    pao_vault::read_json_or_default(&dir.join("devices.json"))
}

pub fn revoke(dir: &Path, id: &str) -> Result<bool, String> {
    let _guard = devices_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut all = list(dir)?;
    let before = all.len();
    all.retain(|d| d.id != id);
    pao_vault::write_json_atomic(&dir.join("devices.json"), &all)?;
    Ok(all.len() != before)
}

/// Returns the AI Office access level for `device_id`, failing closed to `Off`
/// on unknown IDs, empty IDs, or read/parse errors (`ORCH-15`).
pub fn office_access(dir: &Path, device_id: &str) -> OfficeAccessLevel {
    let id = device_id.trim();
    if id.is_empty() {
        return OfficeAccessLevel::Off;
    }
    list(dir)
        .ok()
        .and_then(|all| all.into_iter().find(|d| d.id == id).map(|d| d.office_access))
        .unwrap_or(OfficeAccessLevel::Off)
}

/// Updates a paired device's AI Office access level and persists `devices.json`
/// atomically (preserving 0600 permissions) (`ORCH-15`).
pub fn set_office_access(dir: &Path, device_id: &str, access: OfficeAccessLevel) -> Result<Vec<Device>, String> {
    let id = device_id.trim();
    if id.is_empty() {
        return Err("no such device".into());
    }
    let _guard = devices_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut all = list(dir)?;
    let Some(device) = all.iter_mut().find(|d| d.id == id) else {
        return Err("no such device".into());
    };
    device.office_access = access;
    pao_vault::write_json_atomic(&dir.join("devices.json"), &all)?;
    Ok(all)
}

/// Returns whether `device_id` is opted-in to Mac local CLI control, failing closed to `false` (`ORCH-19`).
pub fn local_cli_control(dir: &Path, device_id: &str) -> bool {
    let id = device_id.trim();
    if id.is_empty() {
        return false;
    }
    list(dir).ok().and_then(|all| all.into_iter().find(|d| d.id == id).map(|d| d.local_cli_control)).unwrap_or(false)
}

/// Updates a paired device's Mac local CLI control permission and persists `devices.json`
/// atomically (`ORCH-19`).
pub fn set_local_cli_control(dir: &Path, device_id: &str, enabled: bool) -> Result<Vec<Device>, String> {
    let id = device_id.trim();
    if id.is_empty() {
        return Err("no such device".into());
    }
    let _guard = devices_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut all = list(dir)?;
    let Some(device) = all.iter_mut().find(|d| d.id == id) else {
        return Err("no such device".into());
    };
    device.local_cli_control = enabled;
    pao_vault::write_json_atomic(&dir.join("devices.json"), &all)?;
    Ok(all)
}

/// Returns whether `device_id` is opted-in to access registered host accounts, failing closed to `false`.
pub fn account_access(dir: &Path, device_id: &str) -> bool {
    let id = device_id.trim();
    if id.is_empty() {
        return false;
    }
    list(dir).ok().and_then(|all| all.into_iter().find(|d| d.id == id).map(|d| d.account_access)).unwrap_or(false)
}

/// Updates a paired device's registered account access permission and persists `devices.json` atomically.
pub fn set_account_access(dir: &Path, device_id: &str, enabled: bool) -> Result<Vec<Device>, String> {
    let id = device_id.trim();
    if id.is_empty() {
        return Err("no such device".into());
    }
    let _guard = devices_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut all = list(dir)?;
    let Some(device) = all.iter_mut().find(|d| d.id == id) else {
        return Err("no such device".into());
    };
    device.account_access = enabled;
    pao_vault::write_json_atomic(&dir.join("devices.json"), &all)?;
    Ok(all)
}

pub fn is_paired(dir: &Path, public: &[u8]) -> bool {
    let hex_pub = hex::encode(public);
    list(dir).is_ok_and(|all| all.iter().any(|d| d.public == hex_pub))
}

pub fn new_pairing_code(dir: &Path) -> Result<String, String> {
    let code = uuid::Uuid::new_v4().simple().to_string();
    let now = pao_store::now_ms();
    let mut codes: Vec<Code> = pao_vault::read_json_or_default(&dir.join("pairing.json"))?;
    codes.retain(|c| c.expires > now);
    codes.push(Code { hash: sha(&code), expires: now + CODE_TTL_MS });
    pao_vault::write_json_atomic(&dir.join("pairing.json"), &codes)?;
    Ok(code)
}

fn consume_code(dir: &Path, code: &str) -> Result<bool, String> {
    let now = pao_store::now_ms();
    let h = sha(code);
    let codes: Vec<Code> = pao_vault::read_json_or_default(&dir.join("pairing.json"))?;
    let valid = codes.iter().any(|c| c.expires > now && c.hash == h);
    let remaining: Vec<Code> = codes.into_iter().filter(|c| c.expires > now && c.hash != h).collect();
    pao_vault::write_json_atomic(&dir.join("pairing.json"), &remaining)?;
    Ok(valid)
}

/// Known device → ok. Unknown device with a valid one-time code → paired now.
pub fn authorize(dir: &Path, public: &[u8], hello: &DeviceHello) -> Result<Device, String> {
    let _guard = devices_lock().lock().unwrap_or_else(|e| e.into_inner());
    let hex_pub = hex::encode(public);
    let mut all = list(dir)?;
    if let Some(d) = all.iter().find(|d| d.public == hex_pub) {
        return Ok(d.clone());
    }
    let code = hello.pair_code.as_deref().ok_or("unknown device")?;
    if !consume_code(dir, code)? {
        return Err("invalid or expired pairing code".into());
    }
    let name: String = hello.device_name.chars().filter(|c| !c.is_control()).take(64).collect();
    let d = Device {
        id: hex_pub[..12].to_string(),
        name,
        public: hex_pub,
        paired_at: pao_store::now_ms(),
        office_access: OfficeAccessLevel::Off,
        local_cli_control: false,
        account_access: false,
    };
    all.push(d.clone());
    pao_vault::write_json_atomic(&dir.join("devices.json"), &all)?;
    Ok(d)
}

/// The host's long-term Noise key, kept in the macOS Keychain.
pub fn host_keypair() -> Result<Keypair, String> {
    const SERVICE: &str = "dev.pao.host";
    if let Some(s) = pao_vault::keychain_get(SERVICE, "noise")?
        && let Some((private, public)) = s.split_once(':')
        && let (Ok(private), Ok(public)) = (hex::decode(private), hex::decode(public))
    {
        return Ok(Keypair { private, public });
    }
    let kp = pao_e2e::generate();
    pao_vault::keychain_set(SERVICE, "noise", &format!("{}:{}", hex::encode(&kp.private), hex::encode(&kp.public)))?;
    Ok(kp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_codes_are_one_time() {
        let dir = std::env::temp_dir().join(format!("pao-dev-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let code = new_pairing_code(&dir).unwrap();
        let key = pao_e2e::generate().public;
        let hello = |c: Option<&str>| DeviceHello { pair_code: c.map(String::from), device_name: "phone\u{7}".into() };
        assert!(authorize(&dir, &key, &hello(None)).is_err());
        let d = authorize(&dir, &key, &hello(Some(&code))).unwrap();
        assert_eq!(d.name, "phone");
        assert!(authorize(&dir, &key, &hello(None)).is_ok(), "known device needs no code");
        let other = pao_e2e::generate().public;
        assert!(authorize(&dir, &other, &hello(Some(&code))).is_err(), "code was consumed");
        assert!(revoke(&dir, &d.id).unwrap());
        assert!(authorize(&dir, &key, &hello(None)).is_err(), "revoked");
        assert!(!std::fs::read_to_string(dir.join("pairing.json")).unwrap().contains(&code), "codes stored hashed");
    }

    #[test]
    fn office_access_defaults_off_persists_and_fails_closed() {
        let dir = std::env::temp_dir().join(format!("pao-dev-office-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // Missing devices.json -> fail-closed Off.
        assert_eq!(office_access(&dir, "missing"), OfficeAccessLevel::Off);

        // Legacy devices.json without `office_access` field deserializes cleanly to Off.
        std::fs::write(
            dir.join("devices.json"),
            r#"[{"id":"legacy123456","name":"Old Phone","public":"abcdef","paired_at":123}]"#,
        )
        .unwrap();
        assert_eq!(office_access(&dir, "legacy123456"), OfficeAccessLevel::Off);

        // Newly paired device starts at Off.
        let code = new_pairing_code(&dir).unwrap();
        let key = pao_e2e::generate().public;
        let hello = DeviceHello { pair_code: Some(code), device_name: "iPhone".into() };
        let dev = authorize(&dir, &key, &hello).unwrap();
        assert_eq!(dev.office_access, OfficeAccessLevel::Off);
        assert_eq!(office_access(&dir, &dev.id), OfficeAccessLevel::Off);

        // Transition Off -> ReadOnly -> Manage -> Off.
        let updated = set_office_access(&dir, &dev.id, OfficeAccessLevel::ReadOnly).unwrap();
        assert_eq!(updated.iter().find(|d| d.id == dev.id).unwrap().office_access, OfficeAccessLevel::ReadOnly);
        assert_eq!(office_access(&dir, &dev.id), OfficeAccessLevel::ReadOnly);

        set_office_access(&dir, &format!(" {} ", dev.id), OfficeAccessLevel::Manage).unwrap();
        assert_eq!(office_access(&dir, &dev.id), OfficeAccessLevel::Manage);

        set_office_access(&dir, &dev.id, OfficeAccessLevel::Off).unwrap();
        assert_eq!(office_access(&dir, &dev.id), OfficeAccessLevel::Off);

        // Unknown / empty IDs rejected and fail closed.
        assert_eq!(set_office_access(&dir, "unknown", OfficeAccessLevel::ReadOnly).unwrap_err(), "no such device");
        assert_eq!(set_office_access(&dir, "   ", OfficeAccessLevel::ReadOnly).unwrap_err(), "no such device");
        assert_eq!(office_access(&dir, "unknown"), OfficeAccessLevel::Off);

        // Corrupt devices.json -> fail-closed Off.
        std::fs::write(dir.join("devices.json"), "{invalid json").unwrap();
        assert_eq!(office_access(&dir, &dev.id), OfficeAccessLevel::Off);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_cli_control_defaults_false_persists_and_fails_closed() {
        let dir = std::env::temp_dir().join(format!("pao-dev-cli-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        assert!(!local_cli_control(&dir, "missing"));

        std::fs::write(
            dir.join("devices.json"),
            r#"[{"id":"legacy123456","name":"Old Phone","public":"abcdef","paired_at":123}]"#,
        )
        .unwrap();
        assert!(!local_cli_control(&dir, "legacy123456"));

        let code = new_pairing_code(&dir).unwrap();
        let key = pao_e2e::generate().public;
        let dev =
            authorize(&dir, &key, &DeviceHello { pair_code: Some(code), device_name: "My iPhone".into() }).unwrap();
        assert!(!dev.local_cli_control);
        assert!(!local_cli_control(&dir, &dev.id));

        let updated = set_local_cli_control(&dir, &dev.id, true).unwrap();
        assert!(updated.iter().find(|d| d.id == dev.id).unwrap().local_cli_control);
        assert!(local_cli_control(&dir, &dev.id));

        set_local_cli_control(&dir, &format!(" {} ", dev.id), false).unwrap();
        assert!(!local_cli_control(&dir, &dev.id));

        assert_eq!(set_local_cli_control(&dir, "unknown", true).unwrap_err(), "no such device");
        assert_eq!(set_local_cli_control(&dir, " ", true).unwrap_err(), "no such device");
        assert!(!local_cli_control(&dir, "unknown"));

        std::fs::write(dir.join("devices.json"), "{broken").unwrap();
        assert!(!local_cli_control(&dir, &dev.id));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
