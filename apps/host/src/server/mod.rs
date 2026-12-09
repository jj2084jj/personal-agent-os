//! WebSocket gateway: auth + version handshake, backlog replay, live stream, commands.

mod auth;
mod media_grant;
mod query;

pub use auth::{DeviceIdentity, DeviceSessions};
use auth::{Role, ct_eq, device_local_cli_control, device_office_access, lookup_device_session};
use query::query_result;

use crate::engine::{
    EngineHandle, OwnershipScope, device_id_from_workspace, resolve_device_workspace, resolve_local_cli_workspace,
};
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use axum::{Router, routing::get};
use pao_protocol::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::broadcast::error::RecvError;

pub const MAX_FRAME: usize = 1 << 20;
const IDLE_LIMIT: Duration = Duration::from_secs(45);

/// Everything the gateway needs. Two roles: the owner token (file, local clients)
/// may pair/revoke devices and mutate accounts/skills; remote devices act with
/// per-connection ephemeral tokens in [`DeviceSessions`] (or the legacy static
/// `device_token` fallback).
pub struct Gateway {
    pub engine: EngineHandle,
    pub owner_token: String,
    pub device_token: Option<String>,
    pub data_dir: std::path::PathBuf,
    pub relay_url: Option<String>,
    /// ego-browser for the live view; `None` reports no browser tab.
    pub ego_bin: Option<std::path::PathBuf>,
}

impl Gateway {
    /// Local-only gateway (tests, no relay).
    pub fn local(engine: EngineHandle, owner_token: String, data_dir: std::path::PathBuf) -> Self {
        Self { engine, owner_token, device_token: None, data_dir, relay_url: None, ego_bin: None }
    }
}

pub(super) struct Ctx {
    gateway: Gateway,
    device_sessions: DeviceSessions,
    kicked_devices: tokio::sync::broadcast::Sender<String>,
    quota_cache: std::sync::Mutex<HashMap<String, ProviderQuotaStatusWire>>,
}

pub async fn serve(listener: TcpListener, gateway: Gateway) -> std::io::Result<()> {
    serve_with_sessions(listener, gateway, DeviceSessions::default()).await
}

pub async fn serve_with_sessions(
    listener: TcpListener,
    gateway: Gateway,
    device_sessions: DeviceSessions,
) -> std::io::Result<()> {
    let (kicked_devices, _) = tokio::sync::broadcast::channel(64);
    let app = Router::new().route("/ws", get(upgrade)).with_state(Arc::new(Ctx {
        gateway,
        device_sessions,
        kicked_devices,
        quota_cache: std::sync::Mutex::new(HashMap::new()),
    }));
    axum::serve(listener, app).await
}

async fn upgrade(ws: WebSocketUpgrade, State(ctx): State<Arc<Ctx>>) -> Response {
    ws.max_message_size(MAX_FRAME).on_upgrade(move |socket| connection(socket, ctx))
}

async fn send(socket: &mut WebSocket, msg: &HostMsg) -> bool {
    let text = serde_json::to_string(msg).expect("HostMsg always serializes");
    socket.send(Message::Text(text.into())).await.is_ok()
}

async fn fail(mut socket: WebSocket, code: ErrorCode, message: &str) {
    send(&mut socket, &HostMsg::Error { code, message: message.into() }).await;
    let _ = socket.send(Message::Close(None)).await;
}

fn parse(msg: Message) -> Option<ClientMsg> {
    match msg {
        Message::Text(t) => serde_json::from_str(t.as_str()).ok(),
        _ => None,
    }
}

async fn connection(mut socket: WebSocket, ctx: Arc<Ctx>) {
    let hello = match tokio::time::timeout(Duration::from_secs(10), socket.recv()).await {
        Ok(Some(Ok(m))) => parse(m),
        _ => None,
    };
    let Some(ClientMsg::Hello { protocol, min_protocol, token, resume_from }) = hello else {
        return fail(socket, ErrorCode::BadRequest, "first message must be hello").await;
    };
    let role = if ct_eq(token.as_bytes(), ctx.gateway.owner_token.as_bytes()) {
        Role::Owner
    } else if let Some(identity) = lookup_device_session(&ctx.device_sessions, &token) {
        Role::Device(Some(identity))
    } else if ctx.gateway.device_token.as_ref().is_some_and(|d| ct_eq(token.as_bytes(), d.as_bytes())) {
        Role::Device(None)
    } else {
        return fail(socket, ErrorCode::Unauthorized, "bad token").await;
    };
    if let Role::Device(Some(ref identity)) = role {
        tracing::info!("device connected to gateway: {} ({})", identity.name, identity.id);
    }
    let version = protocol.min(PROTOCOL_VERSION);
    if version < min_protocol.max(MIN_PROTOCOL_VERSION) {
        return fail(
            socket,
            ErrorCode::UnsupportedProtocol,
            &format!("host speaks {MIN_PROTOCOL_VERSION}..={PROTOCOL_VERSION}"),
        )
        .await;
    }
    let scope = role.scope();
    let mut kicked = ctx.kicked_devices.subscribe();
    let Some(mut sub) = ctx.gateway.engine.subscribe(resume_from.unwrap_or(0)).await else { return };
    let mut backlog: std::collections::VecDeque<Event> =
        sub.backlog.into_iter().filter(|ev| ctx.gateway.engine.can_access(&scope, ev.session_id)).collect();
    let visible_latest_seq =
        backlog.back().map(|e| e.seq).unwrap_or_else(|| resume_from.unwrap_or(0).min(sub.latest_seq));
    if !send(
        &mut socket,
        &HostMsg::Welcome {
            protocol: version,
            latest_seq: visible_latest_seq,
            is_owner: matches!(role, Role::Owner),
            office_access: device_office_access(&ctx.gateway.data_dir, &role),
            local_cli_control: device_local_cli_control(&ctx.gateway.data_dir, &role),
        },
    )
    .await
    {
        return;
    }

    let mut last_seen = Instant::now();
    let mut idle = tokio::time::interval(Duration::from_secs(15));
    let mut watch: Option<crate::live_view::Watch> = None;
    loop {
        tokio::select! {
            biased;
            revoked = kicked.recv() => {
                if let Ok(revoked_id) = revoked
                    && matches!(&role, Role::Device(Some(identity)) if identity.id == revoked_id)
                {
                    fail(socket, ErrorCode::Unauthorized, "device access revoked").await;
                    return;
                }
            }
            incoming = socket.recv() => {
                let Some(Ok(m)) = incoming else { return };
                last_seen = Instant::now();
                if matches!(m, Message::Close(_)) { return }
                if matches!(m, Message::Ping(_) | Message::Pong(_)) { continue }
                let reply = match parse(m) {
                    Some(ClientMsg::Command { cmd_id, cmd }) => {
                        let outcome = dispatch_command(&ctx.gateway, &role, &scope, cmd_id, cmd).await;
                        if let Outcome::Err { code, ref message } = outcome {
                            tracing::warn!(?role, ?code, %message, "gateway command rejected");
                        }
                        HostMsg::CommandResult { cmd_id, outcome }
                    }
                    Some(ClientMsg::Query { query: Query::BrowserFrameAck, .. }) => {
                        if let Some(w) = &watch { w.ack() }
                        continue;
                    }
                    // No reply: frames (or `BrowserIdle`) are the answer.
                    Some(ClientMsg::Query { query: Query::WatchBrowser { on }, .. }) => {
                        let engine = ctx.gateway.engine.clone();
                        watch = on.then(|| crate::live_view::start(engine, ctx.gateway.ego_bin.clone(), scope.clone()));
                        continue;
                    }
                    Some(ClientMsg::Query { query_id, query }) => {
                        let result = query_result(&ctx, &role, &scope, query).await;
                        HostMsg::QueryResult { query_id, result }
                    }
                    Some(ClientMsg::Ping) => HostMsg::Pong,
                    _ => HostMsg::Error { code: ErrorCode::BadRequest, message: "unparseable message".into() },
                };
                if !send(&mut socket, &reply).await { return }
            }
            Some(ev) = std::future::ready(backlog.pop_front()), if !backlog.is_empty() => {
                if !send(&mut socket, &HostMsg::Event(ev)).await {
                    return;
                }
            }
            Some(frame) = async {
                match watch.as_mut() {
                    Some(w) => w.frames.recv().await,
                    None => std::future::pending().await,
                }
            }, if backlog.is_empty() => if !send(&mut socket, &frame).await { return },
            live = sub.live.recv(), if backlog.is_empty() => match live {
                Ok(m) => {
                    let visible = match &m {
                        HostMsg::Event(ev) => match &ev.body {
                            EventBody::DeviceOfficeAccessChanged { device_id, .. }
                            | EventBody::DeviceLocalCliControlChanged { device_id, .. }
                            | EventBody::DeviceAccountAccessChanged { device_id, .. } => {
                                matches!(&role, Role::Owner)
                                    || matches!(&role, Role::Device(Some(identity)) if identity.id == *device_id)
                            }
                            EventBody::OfficeStateUpdated { .. } => {
                                device_office_access(&ctx.gateway.data_dir, &role).can_read()
                            }
                            _ => ctx.gateway.engine.can_access(&scope, ev.session_id),
                        },
                        HostMsg::Delta { session_id, .. } => ctx.gateway.engine.can_access(&scope, *session_id),
                        _ => true,
                    };
                    if visible && !send(&mut socket, &m).await { return }
                }
                // Too slow: drop the connection; the client reconnects with resume_from.
                Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => return,
            },
            _ = idle.tick() => if last_seen.elapsed() > IDLE_LIMIT { return },
        }
    }
}

async fn dispatch_command(
    gateway: &Gateway,
    role: &Role,
    scope: &OwnershipScope,
    cmd_id: CommandId,
    cmd: Command,
) -> Outcome {
    let cmd = match (scope, cmd) {
        (OwnershipScope::Owner, cmd) => cmd,
        (OwnershipScope::Device { .. }, Command::EmergencyStop) => {
            return Outcome::Err {
                code: ErrorCode::Unauthorized,
                message: "only the Mac owner can trigger global emergency stop".into(),
            };
        }
        (OwnershipScope::Device { .. }, Command::UpdateRoutingPreferences { .. }) => {
            return Outcome::Err {
                code: ErrorCode::Unauthorized,
                message: "only the Mac owner can update routing preferences".into(),
            };
        }
        (
            OwnershipScope::Device { .. },
            cmd @ (Command::SaveOfficeRoom { .. }
            | Command::DeleteOfficeRoom { .. }
            | Command::CreateOfficeTask { .. }
            | Command::UpdateOfficeTaskStatus { .. }
            | Command::AddOfficeSubtask { .. }
            | Command::ToggleOfficeSubtask { .. }
            | Command::DeleteOfficeSubtask { .. }
            | Command::SaveOfficeSchedule { .. }
            | Command::DeleteOfficeSchedule { .. }
            | Command::RunOfficeScheduleNow { .. }
            | Command::CancelEmployeeRun { .. }
            | Command::ProposeEmployeeImprovement { .. }
            | Command::ApplyEmployeeImprovement { .. }
            | Command::RollbackEmployeeRevision { .. }
            | Command::DismissEmployeeImprovement { .. }
            | Command::RecordImpossibleEntry { .. }
            | Command::RerunImpossibleEntry { .. }
            | Command::RetireExperimentalEmployee { .. }),
        ) => {
            if !device_office_access(&gateway.data_dir, role).can_manage() {
                return Outcome::Err {
                    code: ErrorCode::Unauthorized,
                    message: "AI Office manage permission required".into(),
                };
            }
            cmd
        }
        (OwnershipScope::Device { device_id, .. }, Command::CreateSession { agent, model, workspace }) => {
            let strict = role.has_paired_identity();
            let ws_owner_device = device_id_from_workspace(&workspace, &gateway.data_dir);
            if ws_owner_device.as_deref().is_some_and(|other| other != device_id) {
                return Outcome::Err {
                    code: ErrorCode::Unauthorized,
                    message: "workspace belongs to another device".into(),
                };
            }
            let is_ephemeral_office_ws = workspace.to_string_lossy().contains("pao-office-schedules");
            let is_own_device_ws = ws_owner_device.is_some() || is_ephemeral_office_ws;
            let ws = if device_local_cli_control(&gateway.data_dir, role)
                && !is_own_device_ws
                && !workspace.as_os_str().is_empty()
                && workspace != std::path::Path::new(".")
            {
                match resolve_local_cli_workspace(&gateway.data_dir, &workspace) {
                    Ok(ws) => ws,
                    Err(e) => return e,
                }
            } else {
                let req_ws = if is_own_device_ws { std::path::Path::new("") } else { workspace.as_path() };
                match resolve_device_workspace(&gateway.data_dir, device_id, req_ws, strict) {
                    Ok(ws) => ws,
                    Err(e) => return e,
                }
            };
            Command::CreateSession { agent, model, workspace: ws }
        }
        (OwnershipScope::Device { device_id, .. }, Command::RunWorkflow { mut workflow }) => {
            if workflow.batch_approved {
                return Outcome::Err {
                    code: ErrorCode::Unauthorized,
                    message: "only the Mac owner can run batch-approved workflows".into(),
                };
            }
            let strict = role.has_paired_identity();
            let ws_owner_device = device_id_from_workspace(&workflow.workspace, &gateway.data_dir);
            if ws_owner_device.as_deref().is_some_and(|other| other != device_id) {
                return Outcome::Err {
                    code: ErrorCode::Unauthorized,
                    message: "workspace belongs to another device".into(),
                };
            }
            let is_own_device_ws = ws_owner_device.is_some();
            let ws = if device_local_cli_control(&gateway.data_dir, role)
                && !is_own_device_ws
                && !workflow.workspace.as_os_str().is_empty()
                && workflow.workspace != std::path::Path::new(".")
            {
                match resolve_local_cli_workspace(&gateway.data_dir, &workflow.workspace) {
                    Ok(ws) => ws,
                    Err(e) => return e,
                }
            } else {
                let req_ws = if is_own_device_ws { std::path::Path::new("") } else { workflow.workspace.as_path() };
                match resolve_device_workspace(&gateway.data_dir, device_id, req_ws, strict) {
                    Ok(ws) => ws,
                    Err(e) => return e,
                }
            };
            workflow.workspace = ws;
            Command::RunWorkflow { workflow }
        }
        (OwnershipScope::Device { .. }, other) => other,
    };
    gateway.engine.command_scoped(cmd_id, cmd, scope.clone()).await
}
