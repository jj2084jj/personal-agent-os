//! WebSocket gateway role authorization and device session token helpers.

use crate::engine::OwnershipScope;
use pao_protocol::OfficeAccessLevel;
use std::collections::HashMap;
use std::sync::Arc;

/// Identity of a paired remote device authenticated via the relay bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub id: String,
    pub name: String,
}

/// Per-connection ephemeral tokens minted by the relay bridge, mapped to the
/// paired device that authenticated over Noise.
pub type DeviceSessions = Arc<std::sync::RwLock<HashMap<String, DeviceIdentity>>>;

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Role {
    Owner,
    Device(Option<DeviceIdentity>),
}

impl Role {
    pub(super) fn scope(&self) -> OwnershipScope {
        match self {
            Self::Owner => OwnershipScope::Owner,
            Self::Device(Some(identity)) => OwnershipScope::device(identity.id.clone()),
            Self::Device(None) => OwnershipScope::device("_legacy_device"),
        }
    }

    pub(super) fn has_paired_identity(&self) -> bool {
        matches!(self, Self::Device(Some(_)))
    }
}

pub(super) fn device_office_access(data_dir: &std::path::Path, role: &Role) -> OfficeAccessLevel {
    match role {
        Role::Owner => OfficeAccessLevel::Manage,
        Role::Device(Some(identity)) => crate::devices::office_access(data_dir, &identity.id),
        Role::Device(None) => OfficeAccessLevel::Off,
    }
}

pub(super) fn device_local_cli_control(data_dir: &std::path::Path, role: &Role) -> bool {
    match role {
        Role::Owner => true,
        Role::Device(Some(identity)) => crate::devices::local_cli_control(data_dir, &identity.id),
        Role::Device(None) => false,
    }
}

pub(super) fn kick_device_tokens(sessions: &DeviceSessions, device_id: &str) {
    sessions.write().unwrap_or_else(|e| e.into_inner()).retain(|_, ident| ident.id != device_id);
}

pub(super) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub(super) fn lookup_device_session(sessions: &DeviceSessions, token: &str) -> Option<DeviceIdentity> {
    sessions.read().unwrap_or_else(|e| e.into_inner()).get(token).cloned()
}
