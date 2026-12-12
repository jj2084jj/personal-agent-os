//! Session ownership scoping, device/local workspace path resolution, and device session cleanup.

use super::*;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum OwnershipScope {
    Owner,
    Device { device_id: String, author_id: String },
}

impl OwnershipScope {
    pub(crate) fn device(device_id: impl Into<String>) -> Self {
        let id = device_id.into();
        Self::Device { author_id: id.clone(), device_id: id }
    }
}

pub(super) type SessionOwners = Arc<RwLock<HashMap<SessionId, OwnershipScope>>>;

pub(crate) fn is_safe_device_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id != "."
        && id != ".."
        && !id.contains(['/', '\\', '\0'])
        && Path::new(id).components().count() == 1
}

pub(crate) fn device_id_from_workspace(path: &Path, data_dir: &Path) -> Option<String> {
    let expanded = expand_tilde_path(path, &host_home_dir());
    let canon_data = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    for candidate in [path, expanded.as_path()] {
        for base in [data_dir, canon_data.as_path()] {
            let root = base.join("device-workspaces");
            let Ok(rel) = candidate.strip_prefix(&root) else { continue };
            let Some(Component::Normal(first)) = rel.components().next() else { continue };
            if let Some(s) = first.to_str().filter(|s| is_safe_device_id(s)) {
                return Some(s.to_string());
            }
        }
    }
    None
}

pub(crate) fn is_forbidden_host_data_path(real: &Path, data_dir: &Path) -> bool {
    let canon_data = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    let in_data = real.starts_with(data_dir) || real.starts_with(&canon_data);
    in_data && device_id_from_workspace(real, data_dir).is_none()
}

pub(crate) fn resolve_device_workspace(
    data_dir: &Path,
    device_id: &str,
    requested: &Path,
    strict_external: bool,
) -> Result<PathBuf, Outcome> {
    if !is_safe_device_id(device_id) {
        return Err(err(ErrorCode::Unauthorized, "invalid device identity"));
    }
    if requested.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(err(ErrorCode::Unauthorized, "device workspace cannot traverse parent directories"));
    }
    let container = data_dir.join("device-workspaces");
    let raw_root = container.join(device_id);
    std::fs::create_dir_all(&raw_root).map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&container, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(&raw_root, std::fs::Permissions::from_mode(0o700));
    }
    let canon_root = raw_root.canonicalize().map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
    if requested.as_os_str().is_empty() || requested == Path::new(".") {
        return Ok(canon_root);
    }
    let rel = if requested.is_relative() {
        requested.to_path_buf()
    } else if let Ok(r) = requested.strip_prefix(&raw_root) {
        r.to_path_buf()
    } else if let Ok(r) = requested.strip_prefix(&canon_root) {
        r.to_path_buf()
    } else if !strict_external && requested.is_dir() {
        return Ok(canon_root);
    } else {
        return Err(err(
            ErrorCode::Unauthorized,
            "device sessions can only use workspaces under their assigned device-workspaces directory",
        ));
    };
    if rel.as_os_str().is_empty() {
        return Ok(canon_root);
    }
    let target = canon_root.join(&rel);
    if !pao_core::resolves_inside_dir(&target, &canon_root) {
        return Err(err(ErrorCode::Unauthorized, "device workspace escapes its assigned directory"));
    }
    std::fs::create_dir_all(&target).map_err(|e| err(ErrorCode::BadRequest, e.to_string()))?;
    let canon_target = target.canonicalize().map_err(|e| err(ErrorCode::BadRequest, e.to_string()))?;
    if !canon_target.is_dir() || !canon_target.starts_with(&canon_root) {
        return Err(err(ErrorCode::Unauthorized, "device workspace must resolve inside its assigned directory"));
    }
    Ok(canon_target)
}

pub(super) fn host_home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub(crate) fn expand_tilde_path(requested: &Path, home: &Path) -> PathBuf {
    let raw = requested.to_string_lossy();
    if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else if requested.is_relative() {
        home.join(requested)
    } else {
        requested.to_path_buf()
    }
}

/// Validates and (if missing) creates a Mac local project subdirectory workspace
/// for Owner or `local_cli_control`-enabled trusted devices (`ORCH-19`, `UX-13`).
pub(crate) fn resolve_local_cli_workspace(data_dir: &Path, requested: &Path) -> Result<PathBuf, Outcome> {
    if requested.as_os_str().is_empty() || requested == Path::new(".") {
        return Err(err(ErrorCode::BadRequest, "project subfolder path is required"));
    }
    if requested.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(err(ErrorCode::Unauthorized, "workspace path cannot contain parent directory traversal (..)"));
    }
    let home = host_home_dir();
    let expanded = expand_tilde_path(requested, &home);
    if let Some(reason) = pao_core::is_forbidden_local_workspace_path(&expanded, &home, data_dir) {
        return Err(err(ErrorCode::Unauthorized, reason));
    }
    std::fs::create_dir_all(&expanded).map_err(|e| err(ErrorCode::BadRequest, e.to_string()))?;
    let canon = expanded.canonicalize().map_err(|e| err(ErrorCode::BadRequest, e.to_string()))?;
    if !canon.is_dir() {
        return Err(err(ErrorCode::BadRequest, "workspace path must resolve to a directory"));
    }
    if let Some(reason) = pao_core::is_forbidden_local_workspace_path(&canon, &home, data_dir) {
        return Err(err(ErrorCode::Unauthorized, reason));
    }
    Ok(canon)
}

pub(super) fn can_access_map(
    owners: &SessionOwners,
    data_dir: &Path,
    scope: &OwnershipScope,
    session_id: SessionId,
) -> bool {
    match scope {
        OwnershipScope::Owner => true,
        OwnershipScope::Device { device_id, .. } => {
            let map = owners.read().unwrap_or_else(|e| e.into_inner());
            match map.get(&session_id) {
                Some(OwnershipScope::Device { device_id: id, .. }) => id == device_id,
                Some(OwnershipScope::Owner) | None => {
                    crate::devices::local_cli_control(data_dir, device_id)
                        || crate::devices::office_access(data_dir, device_id) == OfficeAccessLevel::Manage
                }
            }
        }
    }
}

impl Engine {
    pub(super) fn load_owners(data_dir: &Path) -> HashMap<SessionId, OwnershipScope> {
        let raw: HashMap<String, OwnershipScope> =
            pao_vault::read_json_or_default(&data_dir.join("session_owners.json")).unwrap_or_default();
        raw.into_iter().filter_map(|(k, v)| Uuid::parse_str(&k).ok().map(|id| (id, v))).collect()
    }

    pub(super) fn record_owner(&self, id: SessionId, scope: OwnershipScope) {
        let snapshot: HashMap<String, OwnershipScope> = {
            let mut map = self.owners.write().unwrap_or_else(|e| e.into_inner());
            map.insert(id, scope);
            map.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
        };
        if self.cfg.data_dir.is_dir() {
            let _ = pao_vault::write_json_atomic(&self.cfg.data_dir.join("session_owners.json"), &snapshot);
        }
    }

    pub(super) fn ensure_inferred_owner(&self, id: SessionId, workspace: &Path) {
        let mut map = self.owners.write().unwrap_or_else(|e| e.into_inner());
        map.entry(id).or_insert_with(|| {
            device_id_from_workspace(workspace, &self.cfg.data_dir)
                .map(OwnershipScope::device)
                .unwrap_or(OwnershipScope::Owner)
        });
    }

    pub(super) fn owner_of(&self, id: SessionId) -> OwnershipScope {
        self.owners.read().unwrap_or_else(|e| e.into_inner()).get(&id).cloned().unwrap_or(OwnershipScope::Owner)
    }

    pub(super) fn has_access(&self, scope: &OwnershipScope, session_id: SessionId) -> bool {
        can_access_map(&self.owners, &self.cfg.data_dir, scope, session_id)
    }

    pub(super) fn require_session_access(&self, scope: &OwnershipScope, session_id: SessionId) -> Result<(), Outcome> {
        if self.has_access(scope, session_id) {
            Ok(())
        } else {
            Err(err(ErrorCode::Unauthorized, "session belongs to another principal"))
        }
    }

    pub(super) fn workspace_matches_device(&self, workspace: &Path, device_id: &str) -> bool {
        if device_id_from_workspace(workspace, &self.cfg.data_dir).as_deref() == Some(device_id) {
            return true;
        }
        self.cfg
            .data_dir
            .parent()
            .and_then(|p| device_id_from_workspace(workspace, p))
            .is_some_and(|id| id == device_id)
    }

    pub(super) fn terminate_device_sessions(&mut self, device_id: &str, local_cli_only: bool) -> usize {
        let target_sessions: Vec<SessionId> = self
            .sessions
            .iter()
            .filter_map(|(&sid, s)| {
                let owned = matches!(
                    self.owner_of(sid),
                    OwnershipScope::Device { device_id: ref owner_dev, .. } if owner_dev == device_id
                );
                if !owned {
                    return None;
                }
                if local_cli_only && device_id_from_workspace(&s.workspace, &self.cfg.data_dir).is_some() {
                    return None;
                }
                Some(sid)
            })
            .collect();

        for &sid in &target_sessions {
            let task_opt = if let Some(s) = self.sessions.get_mut(&sid) {
                s.agent_handle = None;
                s.active_fallback_queue.clear();
                s.active_prompt_text = None;
                s.active_route = None;
                s.clear_plan_state();
                s.current_task.take()
            } else {
                None
            };
            if let Some(tid) = task_opt {
                let _ = self.abandon_pending(tid);
                let _ = self.cleanup_employee_run_on_session(sid, "기기 접근 권한 회수로 실행이 종료되었습니다.");
                let _ = self.set_state(tid, TaskState::Cancelled);
            }
        }
        target_sessions.len()
    }

    pub(super) fn collect_local_workspaces(&self) -> (Vec<LocalWorkspaceEntry>, Vec<LocalWorkspaceEntry>, String) {
        let home = host_home_dir();
        let mut presets = Vec::new();
        for (label, rel) in [
            ("바탕화면", "Desktop"),
            ("문서", "Documents"),
            ("다운로드", "Downloads"),
            ("프로젝트", "Projects"),
            ("개발", "Developer"),
        ] {
            let path = home.join(rel);
            if path.is_dir() && pao_core::is_forbidden_local_workspace_path(&path, &home, &self.cfg.data_dir).is_none()
            {
                let canon = path.canonicalize().unwrap_or(path);
                presets.push(LocalWorkspaceEntry {
                    label: label.to_string(),
                    path: canon.to_string_lossy().into_owned(),
                    kind: "preset".to_string(),
                });
            }
        }

        let mut seen = std::collections::HashSet::new();
        let mut recent = Vec::new();
        for s in self.sessions.values() {
            if s.closed || !s.workspace.is_dir() {
                continue;
            }
            if device_id_from_workspace(&s.workspace, &self.cfg.data_dir).is_some() {
                continue;
            }
            if pao_core::is_forbidden_local_workspace_path(&s.workspace, &home, &self.cfg.data_dir).is_some() {
                continue;
            }
            let canon = s.workspace.canonicalize().unwrap_or_else(|_| s.workspace.clone());
            let path_str = canon.to_string_lossy().into_owned();
            if !seen.insert(path_str.clone()) {
                continue;
            }
            let label = canon
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| path_str.clone());
            recent.push(LocalWorkspaceEntry { label, path: path_str, kind: "recent".to_string() });
            if recent.len() >= 10 {
                break;
            }
        }
        recent.sort_by(|a, b| a.label.cmp(&b.label));
        (recent, presets, home.to_string_lossy().into_owned())
    }
}
