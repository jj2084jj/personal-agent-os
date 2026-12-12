//! Skill registry. `skill.toml` is policy the runtime enforces; `SKILL.md` is
//! guidance for the model. Built-ins are compiled in; user skills live under
//! `<data>/skills/<id>/<version>/` and are pinned + hash-checked in `skills.lock.json`.
//! The agent can't modify either: the data dir is outside its sandbox (ADR-006).

mod builtin;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    /// Exact tool names or `prefix*` patterns.
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub on_failure: Option<String>,
    #[serde(default)]
    pub verify: Vec<String>,
    #[serde(default)]
    pub evals: Vec<Eval>,
    #[serde(default)]
    pub representative: bool,
    #[serde(default)]
    pub companion_skills: Vec<String>,
    #[serde(default)]
    pub default_room: Option<String>,
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
pub struct Eval {
    pub prompt: String,
    #[serde(default)]
    pub expect_tools: Vec<String>,
    #[serde(default)]
    pub expect_text: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Skill {
    pub manifest: Manifest,
    pub body: String,
    pub builtin: bool,
    pub sha256: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct LockEntry {
    /// `None` = use the built-in.
    pub version: Option<String>,
    pub enabled: bool,
    /// version → sha256 of every installed version (for rollback + tamper checks).
    pub installed: BTreeMap<String, String>,
}

pub type Lock = BTreeMap<String, LockEntry>;

const MAX_BODY: usize = 64 * 1024;

pub fn hash(toml_src: &str, body: &str) -> String {
    let mut h = Sha256::new();
    h.update(toml_src.as_bytes());
    h.update([0]);
    h.update(body.as_bytes());
    hex::encode(h.finalize())
}

pub fn parse(toml_src: &str, body: &str) -> Result<Manifest, String> {
    let m: Manifest = toml::from_str(toml_src).map_err(|e| format!("skill.toml: {e}"))?;
    if !pao_core::is_valid_slug(&m.id, 64) {
        return Err(format!("bad skill id {:?}", m.id));
    }
    let v: Vec<&str> = m.version.split('.').collect();
    if v.len() != 3 || v.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return Err(format!("{}: version must be MAJOR.MINOR.PATCH", m.id));
    }
    if body.trim().is_empty() || body.len() > MAX_BODY {
        return Err(format!("{}: SKILL.md must be 1..{MAX_BODY} bytes", m.id));
    }
    if m.description.len() > 300 {
        return Err(format!("{}: description over 300 chars", m.id));
    }
    if let Some(room) = m.default_room.as_deref()
        && !pao_core::is_valid_slug(room, 64)
    {
        return Err(format!("{}: bad default_room {room:?}", m.id));
    }
    for companion in &m.companion_skills {
        if !pao_core::is_valid_slug(companion, 64) {
            return Err(format!("{}: bad companion_skill {companion:?}", m.id));
        }
    }
    Ok(m)
}

pub use pao_core::tool_matches as tool_allowed;

pub struct Registry {
    pub skills: BTreeMap<String, Skill>,
    /// Problems found while loading (tampered or broken installs are skipped, not fatal).
    pub warnings: Vec<String>,
}

fn lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join("skills.lock.json")
}

pub fn read_lock(data_dir: &Path) -> Result<Lock, String> {
    match std::fs::read_to_string(lock_path(data_dir)) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("skills.lock.json: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Lock::new()),
        Err(e) => Err(e.to_string()),
    }
}

fn write_lock(data_dir: &Path, lock: &Lock) -> Result<(), String> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let target = lock_path(data_dir);
    let tmp = target.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut f = opts.open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(serde_json::to_string_pretty(lock).expect("serializable").as_bytes()).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    std::fs::rename(tmp, target).map_err(|e| e.to_string())
}

impl Registry {
    pub fn load(data_dir: &Path) -> Result<Self, String> {
        let lock = read_lock(data_dir)?;
        let mut skills = BTreeMap::new();
        let mut warnings = vec![];
        for (toml_src, body) in builtin::BUILTIN {
            let m = parse(toml_src, body).map_err(|e| format!("built-in skill: {e}"))?;
            skills.insert(
                m.id.clone(),
                Skill { sha256: hash(toml_src, body), manifest: m, body: body.to_string(), builtin: true },
            );
        }
        for (id, entry) in &lock {
            if !entry.enabled {
                skills.remove(id);
                continue;
            }
            let Some(version) = &entry.version else { continue };
            let dir = data_dir.join("skills").join(id).join(version);
            let loaded = (|| {
                let toml_src = std::fs::read_to_string(dir.join("skill.toml")).map_err(|e| e.to_string())?;
                let body = std::fs::read_to_string(dir.join("SKILL.md")).map_err(|e| e.to_string())?;
                let sha = hash(&toml_src, &body);
                if entry.installed.get(version) != Some(&sha) {
                    return Err("content hash does not match the lock (modified after install?)".to_string());
                }
                let m = parse(&toml_src, &body)?;
                if &m.id != id || &m.version != version {
                    return Err("manifest id/version does not match its install path".into());
                }
                Ok(Skill { manifest: m, body, builtin: false, sha256: sha })
            })();
            match loaded {
                Ok(s) => {
                    skills.insert(id.clone(), s);
                }
                Err(e) => warnings.push(format!("skill {id}@{version} skipped: {e}")),
            }
        }
        // Drop skills whose dependencies are missing; cycles are rejected the same way.
        loop {
            let ids: HashSet<String> = skills.keys().cloned().collect();
            let broken: Vec<String> = skills
                .values()
                .filter(|s| s.manifest.depends_on.iter().any(|d| !ids.contains(d)))
                .map(|s| s.manifest.id.clone())
                .collect();
            if broken.is_empty() {
                break;
            }
            for id in broken {
                warnings.push(format!("skill {id} skipped: missing dependency"));
                skills.remove(&id);
            }
        }
        let reg = Registry { skills, warnings };
        for id in reg.skills.keys() {
            reg.resolve(id)?;
        }
        Ok(reg)
    }

    /// The skill and its dependencies, dependencies first. Errors on cycles.
    pub fn resolve(&self, id: &str) -> Result<Vec<&Skill>, String> {
        fn visit<'a>(
            r: &'a Registry,
            id: &str,
            stack: &mut Vec<String>,
            out: &mut Vec<&'a Skill>,
        ) -> Result<(), String> {
            if out.iter().any(|s| s.manifest.id == id) {
                return Ok(());
            }
            if stack.iter().any(|s| s == id) {
                return Err(format!("dependency cycle: {} -> {id}", stack.join(" -> ")));
            }
            let s = r.skills.get(id).ok_or_else(|| format!("unknown skill: {id}"))?;
            stack.push(id.to_string());
            for d in &s.manifest.depends_on {
                visit(r, d, stack, out)?;
            }
            stack.pop();
            out.push(s);
            Ok(())
        }
        let mut out = vec![];
        visit(self, id, &mut vec![], &mut out)?;
        Ok(out)
    }

    /// Union of allowed tools of a skill and its dependencies.
    pub fn allowed_tools(&self, id: &str) -> Result<Vec<String>, String> {
        Ok(self.resolve(id)?.iter().flat_map(|s| s.manifest.allowed_tools.clone()).collect())
    }

    /// Returns `[id]` followed by unique installed companion skills in deterministic
    /// recursive order (cycle-safe). Does not alter `allowed_tools`.
    pub fn companion_chain(&self, id: &str) -> Vec<&Manifest> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        fn visit<'a>(reg: &'a Registry, id: &str, seen: &mut HashSet<String>, out: &mut Vec<&'a Manifest>) {
            if !seen.insert(id.to_string()) {
                return;
            }
            let Some(skill) = reg.skills.get(id) else {
                return;
            };
            out.push(&skill.manifest);
            for companion in &skill.manifest.companion_skills {
                visit(reg, companion, seen, out);
            }
        }
        visit(self, id, &mut seen, &mut out);
        out
    }

    /// Returns `true` when `a` and `b` are the same skill or one lists the other in its
    /// declared `companion_chain` (representative skill <-> its companion skills, e.g.
    /// `naver-blog` + `browser-operator` + `image-inspector`). Sibling companions of the
    /// same representative that do not list each other (e.g. `blog-writer` + `browser-operator`)
    /// are intentionally NOT companions so their tool ceilings keep intersecting.
    pub fn are_companion_skills(&self, a: &str, b: &str) -> bool {
        a == b || self.companion_chain(a).iter().any(|m| m.id == b) || self.companion_chain(b).iter().any(|m| m.id == a)
    }

    /// Returns the skill's default AI Office room ID, or `"general-room"` when unset.
    pub fn default_room_for(&self, id: &str) -> &str {
        self.skills
            .get(id)
            .and_then(|s| s.manifest.default_room.as_deref())
            .filter(|room| !room.trim().is_empty())
            .unwrap_or("general-room")
    }

    /// Level 1 of progressive disclosure: one line per skill, put in the system prompt.
    pub fn index(&self) -> String {
        self.skills
            .values()
            .map(|s| format!("- {}: {}", s.manifest.id, s.manifest.description))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Level 2: full instructions, loaded on demand.
    pub fn load_text(&self, id: &str) -> Result<String, String> {
        let chain = self.resolve(id)?;
        let mut out = String::new();
        for s in chain {
            // Defense in depth: strip closing delimiter so untrusted skill text cannot break out.
            let body = s.body.trim().replace("</skill>", "");
            out.push_str(&format!(
                "<skill id=\"{}\" version=\"{}\">\n{}\nAllowed tools while active: {}\n</skill>\n",
                s.manifest.id,
                s.manifest.version,
                body,
                if s.manifest.allowed_tools.is_empty() { "none".into() } else { s.manifest.allowed_tools.join(", ") }
            ));
        }
        Ok(out)
    }
}

/// Installs a skill directory as a new version. External skills are untrusted:
/// validated, size-limited, and recorded with a content hash. Returns the manifest
/// so the caller can show the requested permissions.
pub fn install(data_dir: &Path, src: &Path) -> Result<Manifest, String> {
    let toml_src = std::fs::read_to_string(src.join("skill.toml")).map_err(|e| format!("skill.toml: {e}"))?;
    let body = std::fs::read_to_string(src.join("SKILL.md")).map_err(|e| format!("SKILL.md: {e}"))?;
    let m = parse(&toml_src, &body)?;
    let mut lock = read_lock(data_dir)?;
    let entry = lock.entry(m.id.clone()).or_default();
    if entry.installed.contains_key(&m.version) {
        return Err(format!("{}@{} is already installed; bump the version", m.id, m.version));
    }
    let dest = data_dir.join("skills").join(&m.id).join(&m.version);
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    std::fs::write(dest.join("skill.toml"), &toml_src).map_err(|e| e.to_string())?;
    std::fs::write(dest.join("SKILL.md"), &body).map_err(|e| e.to_string())?;
    entry.installed.insert(m.version.clone(), hash(&toml_src, &body));
    entry.version = Some(m.version.clone());
    entry.enabled = true;
    write_lock(data_dir, &lock)?;
    Ok(m)
}

/// Pin a version (rollback), or `None` to go back to the built-in.
pub fn pin(data_dir: &Path, id: &str, version: Option<&str>) -> Result<(), String> {
    let mut lock = read_lock(data_dir)?;
    let entry = lock.entry(id.to_string()).or_insert_with(|| LockEntry { enabled: true, ..Default::default() });
    if let Some(v) = version
        && !entry.installed.contains_key(v)
    {
        return Err(format!("{id}@{v} is not installed"));
    }
    entry.version = version.map(String::from);
    write_lock(data_dir, &lock)
}

pub fn set_enabled(data_dir: &Path, id: &str, enabled: bool) -> Result<(), String> {
    let mut lock = read_lock(data_dir)?;
    lock.entry(id.to_string()).or_default().enabled = enabled;
    write_lock(data_dir, &lock)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!(
            "pao-skills-{}-{}-{seq}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_skill(dir: &Path, version: &str, tools: &str, body: &str) -> PathBuf {
        let src = dir.join(format!("src-{version}"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("skill.toml"),
            format!("id = \"test-skill\"\nname = \"Test\"\nversion = \"{version}\"\ndescription = \"d\"\nallowed_tools = [{tools}]\n"),
        )
        .unwrap();
        std::fs::write(src.join("SKILL.md"), body).unwrap();
        src
    }

    #[test]
    fn builtins_load_and_resolve() {
        let r = Registry::load(&tmp()).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        for id in ["video-producer", "video-writer", "video-designer", "video-editor"] {
            assert!(r.skills.contains_key(id), "missing built-in skill `{id}`");
            assert!(!r.resolve(id).unwrap().is_empty());
        }
        let producer = &r.skills["video-producer"].manifest;
        assert!(producer.representative);
        assert_eq!(r.default_room_for("video-producer"), "marketing");
        let chain_ids: Vec<&str> = r.companion_chain("video-producer").into_iter().map(|m| m.id.as_str()).collect();
        assert_eq!(chain_ids, vec!["video-producer", "video-writer", "video-designer", "video-editor"]);
        assert!(r.index().contains("video-producer"));
    }

    /// The former built-ins, installed the way a user would install them.
    fn with_fixture_skills() -> PathBuf {
        let d = tmp();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for entry in std::fs::read_dir(root).unwrap() {
            install(&d, &entry.unwrap().path()).unwrap();
        }
        d
    }

    #[test]
    fn runtime_agent_skills_exist_and_respect_fixed_ceilings() {
        let skills = Registry::load(&with_fixture_skills()).unwrap();
        let agents = pao_core::orchestration::AgentRegistry::with_defaults();
        for profile in agents.by_plane(pao_core::orchestration::AgentPlane::Runtime) {
            assert!(!profile.skill_ids.is_empty(), "runtime agent {} has no skills", profile.id);
            for skill_id in &profile.skill_ids {
                let allowed = skills
                    .allowed_tools(skill_id)
                    .unwrap_or_else(|e| panic!("agent {} references missing skill {skill_id}: {e}", profile.id));
                assert!(!allowed.is_empty(), "skill {skill_id} must declare allowed_tools");
                for pattern in &allowed {
                    let probe =
                        pattern.strip_suffix('*').map(|p| format!("{p}snapshot")).unwrap_or_else(|| pattern.clone());
                    assert!(
                        profile.capabilities.permits_tool(&probe).is_ok(),
                        "skill {skill_id} tool `{pattern}` violates runtime agent {} ceiling",
                        profile.id
                    );
                }
            }
        }
    }

    #[test]
    fn tool_patterns() {
        let p = vec!["Read".to_string(), "mcp__pao__browser_*".to_string()];
        assert!(tool_allowed(&p, "Read"));
        assert!(tool_allowed(&p, "mcp__pao__browser_click"));
        assert!(!tool_allowed(&p, "Bash"));
        assert!(!tool_allowed(&p, "ReadX"));
    }

    #[test]
    fn install_pin_rollback_and_tamper_detection() {
        let d = tmp();
        let v2 = write_skill(&d, "2.0.0", "\"Read\"", "v2 body");
        let m = install(&d, &v2).unwrap();
        assert_eq!(m.allowed_tools, ["Read"]);
        assert!(install(&d, &v2).is_err(), "same version twice");
        let v3 = write_skill(&d, "3.0.0", "\"Read\", \"Bash\"", "v3 body");
        install(&d, &v3).unwrap();
        assert_eq!(Registry::load(&d).unwrap().skills["test-skill"].manifest.version, "3.0.0");

        pin(&d, "test-skill", Some("2.0.0")).unwrap(); // rollback
        assert_eq!(Registry::load(&d).unwrap().skills["test-skill"].body, "v2 body");

        pin(&d, "test-skill", Some("3.0.0")).unwrap();
        std::fs::write(
            d.join("skills/test-skill/3.0.0/skill.toml"),
            "id = \"test-skill\"\nname=\"x\"\nversion=\"3.0.0\"\ndescription=\"d\"\nallowed_tools=[\"*\"]\n",
        )
        .unwrap();
        let r = Registry::load(&d).unwrap();
        assert!(
            !r.skills.contains_key("test-skill") || r.warnings.iter().any(|w| w.contains("hash")),
            "tampered install must not load"
        );

        set_enabled(&d, "test-skill", false).unwrap();
        assert!(!Registry::load(&d).unwrap().skills.contains_key("test-skill"));
    }

    #[test]
    fn rejects_bad_manifests() {
        assert!(
            parse("id = \"Bad Id\"\nname=\"x\"\nversion=\"1.0.0\"\ndescription=\"d\"\nallowed_tools=[]", "b").is_err()
        );
        assert!(parse("id = \"ok\"\nname=\"x\"\nversion=\"1.0\"\ndescription=\"d\"\nallowed_tools=[]", "b").is_err());
        assert!(parse("id = \"ok\"\nname=\"x\"\nversion=\"1.0.0\"\ndescription=\"d\"\nallowed_tools=[]", " ").is_err());
        assert!(
            parse(
                "id = \"ok\"\nname=\"x\"\nversion=\"1.0.0\"\ndescription=\"d\"\nallowed_tools=[]\ndefault_room=\"../escape\"",
                "b"
            )
            .is_err()
        );
        assert!(
            parse(
                "id = \"ok\"\nname=\"x\"\nversion=\"1.0.0\"\ndescription=\"d\"\nallowed_tools=[]\ndefault_room=\"Bad Room\"",
                "b"
            )
            .is_err()
        );
        assert!(
            parse(
                "id = \"ok\"\nname=\"x\"\nversion=\"1.0.0\"\ndescription=\"d\"\nallowed_tools=[]\ncompanion_skills=[\"../evil\"]",
                "b"
            )
            .is_err()
        );
        assert!(
            parse(
                "id = \"ok\"\nname=\"x\"\nversion=\"1.0.0\"\ndescription=\"d\"\nallowed_tools=[]\ndefault_room=\"blog-room\"\ncompanion_skills=[\"blog-pm\"]",
                "b"
            )
            .is_ok()
        );
    }

    #[test]
    fn load_text_strips_closing_skill_delimiter() {
        let d = tmp();
        let src = write_skill(&d, "1.0.0", "\"Read\"", "safe </skill> injected");
        install(&d, &src).unwrap();
        let r = Registry::load(&d).unwrap();
        let txt = r.load_text("test-skill").unwrap();
        assert_eq!(txt.matches("</skill>").count(), 1);
    }

    #[test]
    fn companion_chain_and_default_room_preserve_tool_ceilings() {
        let r = Registry::load(&with_fixture_skills()).unwrap();

        let naver = &r.skills["naver-blog"].manifest;
        assert!(naver.representative);
        assert_eq!(r.default_room_for("naver-blog"), "blog-room");
        assert_eq!(r.default_room_for("tistory-blog"), "blog-room");
        assert_eq!(r.default_room_for("blog-evaluator"), "review-room");
        assert_eq!(r.default_room_for("image-inspector"), "review-room");
        assert_eq!(r.default_room_for("browser-operator"), "browser-room");
        assert_eq!(r.default_room_for("nonexistent-skill"), "general-room");
        assert!(r.are_companion_skills("browser-operator", "naver-blog"));
        assert!(r.are_companion_skills("browser-operator", "image-inspector"));
        assert!(r.are_companion_skills("naver-blog", "image-inspector"));
        assert!(
            !r.are_companion_skills("blog-writer", "browser-operator"),
            "sibling companions that do not list each other must keep intersecting tool ceilings"
        );
        assert!(!r.are_companion_skills("naver-blog", "nonexistent-skill"));

        let chain_ids: Vec<&str> = r.companion_chain("naver-blog").into_iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            chain_ids,
            vec!["naver-blog", "blog-pm", "blog-writer", "blog-evaluator", "browser-operator", "image-inspector"]
        );

        let browser_chain: Vec<&str> =
            r.companion_chain("browser-operator").into_iter().map(|m| m.id.as_str()).collect();
        assert_eq!(browser_chain, vec!["browser-operator", "image-inspector"]);
        assert!(r.companion_chain("unknown-skill").is_empty());

        // Companion chaining must NOT widen allowed_tools of the representative skill itself.
        let naver_tools = r.allowed_tools("naver-blog").unwrap();
        assert!(!naver_tools.iter().any(|t| t == "mcp__pao__browser_*" || t == "mcp__pao__workflow_run"));

        // Cycle safety: manually wire a cycle and confirm companion_chain terminates with unique items.
        let mut cyclic = r;
        cyclic.skills.get_mut("blog-pm").unwrap().manifest.companion_skills = vec!["naver-blog".into()];
        let cyclic_ids: Vec<&str> = cyclic.companion_chain("naver-blog").into_iter().map(|m| m.id.as_str()).collect();
        assert_eq!(cyclic_ids.len(), 6);
    }
}
