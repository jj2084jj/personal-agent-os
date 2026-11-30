//! Paired devices and one-time pairing codes (Phase 5). Files are 0600 in the
//! host data dir; codes are stored only as hashes and expire after 5 minutes.

use pao_e2e::{DeviceHello, Keypair};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub public: String,
    pub paired_at: i64,
}

#[derive(Serialize, Deserialize)]
struct Code {
    hash: String,
    expires: i64,
}

const CODE_TTL_MS: i64 = 5 * 60 * 1000;

fn read<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Vec<T>, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.to_string()),
    }
}

fn write<T: Serialize>(path: &Path, items: &[T]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    f.write_all(serde_json::to_string_pretty(items).expect("serializable").as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, path).map_err(|e| e.to_string())
}

fn sha(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub fn list(dir: &Path) -> Result<Vec<Device>, String> {
    read(&dir.join("devices.json"))
}

pub fn revoke(dir: &Path, id: &str) -> Result<bool, String> {
    let mut all = list(dir)?;
    let before = all.len();
    all.retain(|d| d.id != id);
    write(&dir.join("devices.json"), &all)?;
    Ok(all.len() != before)
}

pub fn is_paired(dir: &Path, public: &[u8]) -> bool {
    let hex_pub = hex::encode(public);
    list(dir).is_ok_and(|all| all.iter().any(|d| d.public == hex_pub))
}

pub fn new_pairing_code(dir: &Path) -> Result<String, String> {
    let code = uuid::Uuid::new_v4().simple().to_string();
    let now = pao_store::now_ms();
    let mut codes: Vec<Code> = read(&dir.join("pairing.json"))?;
    codes.retain(|c| c.expires > now);
    codes.push(Code { hash: sha(&code), expires: now + CODE_TTL_MS });
    write(&dir.join("pairing.json"), &codes)?;
    Ok(code)
}

fn consume_code(dir: &Path, code: &str) -> Result<bool, String> {
    let now = pao_store::now_ms();
    let h = sha(code);
    let codes: Vec<Code> = read(&dir.join("pairing.json"))?;
    let valid = codes.iter().any(|c| c.expires > now && c.hash == h);
    let remaining: Vec<Code> = codes.into_iter().filter(|c| c.expires > now && c.hash != h).collect();
    write(&dir.join("pairing.json"), &remaining)?;
    Ok(valid)
}

/// Known device → ok. Unknown device with a valid one-time code → paired now.
pub fn authorize(dir: &Path, public: &[u8], hello: &DeviceHello) -> Result<Device, String> {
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
    let d = Device { id: hex_pub[..12].to_string(), name, public: hex_pub, paired_at: pao_store::now_ms() };
    all.push(d.clone());
    write(&dir.join("devices.json"), &all)?;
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
}
