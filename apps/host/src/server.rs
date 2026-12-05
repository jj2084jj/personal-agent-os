//! WebSocket gateway: auth + version handshake, backlog replay, live stream, commands.

use crate::engine::{EngineHandle, OwnershipScope, is_forbidden_host_data_path, resolve_device_workspace};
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

/// Identity of a paired remote device authenticated via the relay bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub id: String,
    pub name: String,
}

/// Per-connection ephemeral tokens minted by the relay bridge, mapped to the
/// paired device that authenticated over Noise.
pub type DeviceSessions = Arc<std::sync::RwLock<HashMap<String, DeviceIdentity>>>;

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

#[derive(Clone, PartialEq, Eq, Debug)]
enum Role {
    Owner,
    Device(Option<DeviceIdentity>),
}

impl Role {
    fn scope(&self) -> OwnershipScope {
        match self {
            Self::Owner => OwnershipScope::Owner,
            Self::Device(Some(identity)) => OwnershipScope::device(identity.id.clone()),
            Self::Device(None) => OwnershipScope::device("_legacy_device"),
        }
    }

    fn has_paired_identity(&self) -> bool {
        matches!(self, Self::Device(Some(_)))
    }
}

fn device_office_access(data_dir: &std::path::Path, role: &Role) -> OfficeAccessLevel {
    match role {
        Role::Owner => OfficeAccessLevel::Manage,
        Role::Device(Some(identity)) => crate::devices::office_access(data_dir, &identity.id),
        Role::Device(None) => OfficeAccessLevel::Off,
    }
}

struct Ctx {
    gateway: Gateway,
    device_sessions: DeviceSessions,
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
    let app = Router::new().route("/ws", get(upgrade)).with_state(Arc::new(Ctx {
        gateway,
        device_sessions,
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

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn lookup_device_session(sessions: &DeviceSessions, token: &str) -> Option<DeviceIdentity> {
    sessions.read().unwrap_or_else(|e| e.into_inner()).get(token).cloned()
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
    let Some(mut sub) = ctx.gateway.engine.subscribe(resume_from.unwrap_or(0)).await else { return };
    if !send(
        &mut socket,
        &HostMsg::Welcome {
            protocol: version,
            latest_seq: sub.latest_seq,
            is_owner: matches!(role, Role::Owner),
            office_access: device_office_access(&ctx.gateway.data_dir, &role),
        },
    )
    .await
    {
        return;
    }
    for ev in sub.backlog.drain(..) {
        if !ctx.gateway.engine.can_access(&scope, ev.session_id) {
            continue;
        }
        if !send(&mut socket, &HostMsg::Event(ev)).await {
            return;
        }
    }

    let mut last_seen = Instant::now();
    let mut idle = tokio::time::interval(Duration::from_secs(15));
    let mut watch: Option<crate::live_view::Watch> = None;
    loop {
        tokio::select! {
            Some(frame) = async {
                match watch.as_mut() {
                    Some(w) => w.frames.recv().await,
                    None => std::future::pending().await,
                }
            } => if !send(&mut socket, &frame).await { return },
            live = sub.live.recv() => match live {
                Ok(m) => {
                    let visible = match &m {
                        HostMsg::Event(ev) => match &ev.body {
                            EventBody::DeviceOfficeAccessChanged { device_id, .. } => {
                                matches!(&role, Role::Device(Some(identity)) if identity.id == *device_id)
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
            incoming = socket.recv() => {
                let Some(Ok(m)) = incoming else { return };
                last_seen = Instant::now();
                if matches!(m, Message::Close(_)) { return }
                if matches!(m, Message::Ping(_) | Message::Pong(_)) { continue }
                let reply = match parse(m) {
                    Some(ClientMsg::Command { cmd_id, cmd }) => {
                        let outcome = dispatch_command(&ctx.gateway, &role, &scope, cmd_id, cmd).await;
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
            | Command::RunOfficeScheduleNow { .. }),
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
            let ws = match resolve_device_workspace(&gateway.data_dir, device_id, &workspace, strict) {
                Ok(ws) => ws,
                Err(e) => return e,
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
            let ws = match resolve_device_workspace(&gateway.data_dir, device_id, &workflow.workspace, strict) {
                Ok(ws) => ws,
                Err(e) => return e,
            };
            workflow.workspace = ws;
            Command::RunWorkflow { workflow }
        }
        (OwnershipScope::Device { .. }, other) => other,
    };
    gateway.engine.command_scoped(cmd_id, cmd, scope.clone()).await
}

async fn query_result(state: &Ctx, role: &Role, scope: &OwnershipScope, query: Query) -> QueryResult {
    let ctx = &state.gateway;
    let err = |m: String| QueryResult::Error { message: m };
    match query {
        // Handled per connection in `connection`.
        Query::WatchBrowser { .. } | Query::BrowserFrameAck => QueryResult::Done,
        Query::Devices => match crate::devices::list(&ctx.data_dir) {
            Ok(list) => QueryResult::Devices {
                devices: list
                    .into_iter()
                    .filter(|d| match scope {
                        OwnershipScope::Owner => true,
                        OwnershipScope::Device { device_id, .. } => &d.id == device_id,
                    })
                    .map(|d| DeviceInfo {
                        id: d.id,
                        name: d.name,
                        paired_at: d.paired_at,
                        office_access: d.office_access,
                    })
                    .collect(),
            },
            Err(e) => err(e),
        },
        Query::SetDeviceOfficeAccess { .. } if *role != Role::Owner => {
            err("only the Mac owner can update device AI Office permissions".into())
        }
        Query::SetDeviceOfficeAccess { id, access } => {
            let target_id = id.trim();
            match crate::devices::set_office_access(&ctx.data_dir, target_id, access) {
                Ok(_) => {
                    ctx.engine
                        .broadcast_live_event(EventBody::DeviceOfficeAccessChanged {
                            device_id: target_id.to_string(),
                            access,
                        })
                        .await;
                    QueryResult::Done
                }
                Err(e) => err(e),
            }
        }
        Query::CreateInvite | Query::RevokeDevice { .. } if *role != Role::Owner => {
            err("only the Mac itself can pair or revoke devices".into())
        }
        Query::SaveAccount { .. }
        | Query::DeleteAccount { .. }
        | Query::InstallSkill { .. }
        | Query::SetSkillEnabled { .. }
            if *role != Role::Owner =>
        {
            err("this action can only be done on the Mac itself".into())
        }
        Query::SaveAccount { account, username, password } => {
            let reg = pao_vault::Registry::new(&ctx.data_dir);
            let saved = reg.upsert(pao_vault::Account {
                id: account.id.clone(),
                service: account.service,
                alias: account.alias,
                purpose: account.purpose,
                allowed_origins: account.allowed_origins,
                username,
            });
            let stored = saved.and_then(|_| match password {
                Some(p) if !p.is_empty() => pao_vault::set_secret(&ctx.data_dir, &account.id, &p),
                _ => Ok(()),
            });
            match stored {
                Ok(()) => QueryResult::Done,
                Err(e) => err(e),
            }
        }
        Query::DeleteAccount { id } => match pao_vault::Registry::new(&ctx.data_dir).remove(&id) {
            Ok(()) => QueryResult::Done,
            Err(e) => err(e),
        },
        Query::CreateInvite => {
            let Some(relay) = ctx.relay_url.clone() else {
                return err("no relay configured (start the host with PAO_RELAY_URL)".into());
            };
            let host = match crate::devices::host_keypair() {
                Ok(k) => k,
                Err(e) => return err(e),
            };
            match crate::devices::new_pairing_code(&ctx.data_dir) {
                Ok(code) => QueryResult::Invite {
                    json: serde_json::to_string(&pao_e2e::Invite {
                        room: pao_e2e::room_of(&host.public),
                        relay,
                        host_public: hex::encode(&host.public),
                        code,
                    })
                    .expect("serializable"),
                },
                Err(e) => err(e),
            }
        }
        Query::RevokeDevice { id } => match crate::devices::revoke(&ctx.data_dir, &id) {
            Ok(true) => QueryResult::Done,
            Ok(false) => err("no such device".into()),
            Err(e) => err(e),
        },
        Query::Skills => match pao_skills::Registry::load(&ctx.data_dir) {
            Ok(r) => QueryResult::Skills { skills: crate::engine::skill_infos_from_registry(&r) },
            Err(e) => err(e),
        },
        Query::InstallSkill { path } => match pao_skills::install(&ctx.data_dir, &path) {
            Ok(_) => QueryResult::Done,
            Err(e) => err(e),
        },
        Query::SetSkillEnabled { id, enabled } => match pao_skills::set_enabled(&ctx.data_dir, &id, enabled) {
            Ok(()) => QueryResult::Done,
            Err(e) => err(e),
        },
        Query::Accounts => match pao_vault::Registry::new(&ctx.data_dir).list() {
            Ok(list) => {
                let grants: HashMap<String, Vec<String>> =
                    pao_vault::read_json_or_default(&ctx.data_dir.join("device_accounts.json")).unwrap_or_default();
                QueryResult::Accounts {
                    accounts: list
                        .iter()
                        .filter(|a| match scope {
                            OwnershipScope::Owner => true,
                            OwnershipScope::Device { device_id, author_id } => {
                                let by_author =
                                    grants.get(author_id).is_some_and(|ids| ids.iter().any(|id| id == &a.id));
                                let by_device =
                                    grants.get(device_id).is_some_and(|ids| ids.iter().any(|id| id == &a.id));
                                let prefixed = a.id.starts_with(&format!("{author_id}:"))
                                    || a.id.starts_with(&format!("{author_id}-"));
                                by_author || by_device || prefixed
                            }
                        })
                        .map(|a| AccountInfo {
                            id: a.id.clone(),
                            service: a.service.clone(),
                            alias: a.alias.clone(),
                            purpose: a.purpose.clone(),
                            allowed_origins: a.allowed_origins.clone(),
                        })
                        .collect(),
                }
            }
            Err(e) => err(e),
        },
        Query::ReadArtifact { session_id, path } => {
            if !ctx.engine.can_access(scope, session_id) {
                return err("unauthorized: session belongs to another principal".into());
            }
            match read_artifact(ctx, session_id, &path).await {
                Ok(artifact) => QueryResult::Artifact { artifact },
                Err(e) => err(e),
            }
        }
        Query::Stats => match ctx.engine.subscribe(0).await {
            Some(sub) => {
                let scoped: Vec<Event>;
                let events: &[Event] = match scope {
                    OwnershipScope::Owner => &sub.backlog,
                    OwnershipScope::Device { .. } => {
                        scoped =
                            sub.backlog.into_iter().filter(|e| ctx.engine.can_access(scope, e.session_id)).collect();
                        &scoped
                    }
                };
                let s = crate::stats::compute(events);
                QueryResult::Stats {
                    stats: StatsInfo {
                        tasks: s.tasks,
                        completed: s.completed,
                        failed: s.failed,
                        cancelled: s.cancelled,
                        interrupted: s.interrupted,
                        tool_calls: s.tool_calls,
                        approvals_asked: s.approvals_asked,
                        approvals_rejected: s.approvals_rejected,
                        policy_denials: s.policy_denials,
                        cost_usd: s.cost_usd,
                        mean_latency_ms: s.mean_latency_ms,
                    },
                }
            }
            None => err("engine stopped".into()),
        },
        Query::PromptFavorites => {
            let author_id = scope_author_id(scope);
            match ctx.engine.memory().list_prompt_favorites(author_id, None) {
                Ok(list) => QueryResult::PromptFavorites {
                    favorites: list
                        .into_iter()
                        .map(|rec| PromptFavoriteWire {
                            id: rec.id,
                            label: rec.label,
                            body: rec.body,
                            mode: rec.task_mode.as_str().to_string(),
                            pinned: rec.pinned,
                            shared: rec.scope == pao_memory::PromptScope::OwnerShared,
                        })
                        .collect(),
                },
                Err(e) => err(e.to_string()),
            }
        }
        Query::SavePromptFavorite { id, label, body, mode, pinned } => {
            let author_id = scope_author_id(scope);
            let is_owner = *role == Role::Owner;
            let record = pao_memory::PromptFavoriteRecord {
                id,
                author_id: Some(author_id.to_string()),
                scope: pao_memory::PromptScope::Personal,
                task_mode: pao_memory::SessionTaskMode::parse(&mode)
                    .unwrap_or(pao_memory::SessionTaskMode::GeneralChat),
                label,
                body,
                default_url: None,
                pinned,
                sort_order: 0,
            };
            match ctx.engine.memory().save_prompt_favorite(Some(author_id), is_owner, &record) {
                Ok(_) => QueryResult::Done,
                Err(e) => err(e.to_string()),
            }
        }
        Query::DeletePromptFavorite { id } => {
            let author_id = scope_author_id(scope);
            let is_owner = *role == Role::Owner;
            let db_path = ctx.data_dir.join("memory.db");
            match pao_memory::MemoryStore::open(&db_path)
                .and_then(|mut store| store.delete_prompt_favorite(Some(author_id), is_owner, &id))
            {
                Ok(()) => QueryResult::Done,
                Err(e) => err(e.to_string()),
            }
        }
        Query::Providers => query_providers(state, scope, false).await,
        Query::RefreshProviderQuotas => {
            if !matches!(scope, OwnershipScope::Owner) {
                err("only the Mac owner can refresh live provider quotas".to_string())
            } else {
                query_providers(state, scope, true).await
            }
        }
        Query::RoutingPreferences => {
            QueryResult::RoutingPreferences { preferences: crate::engine::load_routing_preferences(&ctx.data_dir) }
        }
        Query::UncertainPublishes => match list_uncertain_publishes(ctx, scope) {
            Ok(publishes) => QueryResult::UncertainPublishes { publishes },
            Err(e) => err(e),
        },
        Query::OfficeState => {
            if !device_office_access(&ctx.data_dir, role).can_read() {
                err("AI Office permission required".into())
            } else {
                match ctx.engine.office_snapshot().await {
                    Ok(snapshot) => QueryResult::OfficeState { snapshot },
                    Err(e) => err(e),
                }
            }
        }
    }
}

async fn query_providers(state: &Ctx, scope: &OwnershipScope, include_live_quota: bool) -> QueryResult {
    let ctx = &state.gateway;
    let reg = crate::engine::load_provider_registry(&ctx.data_dir);
    let profiles: Vec<pao_agents::ConnectionProfile> = reg.list().into_iter().cloned().collect();

    let mut probes = tokio::task::JoinSet::new();
    for profile in &profiles {
        let p = profile.clone();
        probes.spawn(async move {
            let res = pao_agents::probe::probe_provider(&p, include_live_quota).await;
            (p.id, res)
        });
    }
    let mut probe_results: HashMap<String, pao_agents::ProviderProbeResult> = HashMap::new();
    while let Some(joined) = probes.join_next().await {
        if let Ok((id, res)) = joined {
            probe_results.insert(id, res);
        }
    }

    if include_live_quota {
        let mut cache = state.quota_cache.lock().unwrap_or_else(|e| e.into_inner());
        for (id, res) in &probe_results {
            if let Some(q) = &res.quota {
                cache.insert(id.clone(), q.clone());
            }
        }
    }
    let cached_quotas: HashMap<String, ProviderQuotaStatusWire> = if matches!(scope, OwnershipScope::Owner) {
        state.quota_cache.lock().unwrap_or_else(|e| e.into_inner()).clone()
    } else {
        HashMap::new()
    };

    let usage_by_profile = match ctx.engine.subscribe(0).await {
        Some(sub) => {
            let scoped: Vec<Event>;
            let events: &[Event] = match scope {
                OwnershipScope::Owner => &sub.backlog,
                OwnershipScope::Device { .. } => {
                    scoped = sub.backlog.into_iter().filter(|e| ctx.engine.can_access(scope, e.session_id)).collect();
                    &scoped
                }
            };
            crate::stats::compute_provider_usage(events)
        }
        None => HashMap::new(),
    };

    let req = pao_agents::providers::ProviderSelectionRequest {
        role_id: "default".into(),
        allows_side_effects: false,
        requires_tools: false,
        requires_vision: false,
        requires_structured_output: false,
        requires_strict_hard_cap: false,
        data_egress_policy: pao_agents::providers::DataEgressPolicy::AnyCloud,
        approved_providers: None,
        preferred_profile_id: None,
        requested_model: None,
        estimated_tokens: 0,
        estimated_usd: 0.0,
        author_quota: None,
    };

    let providers = profiles
        .iter()
        .map(|profile| {
            let (gate_ready, gate_reason) = match profile.check_eligibility(&req) {
                Ok(_) => (true, None),
                Err(reason) => (false, Some(format!("{reason:?}"))),
            };
            let egress = match profile.data_egress {
                pao_agents::providers::DataEgressPolicy::LocalOnly => "local_only",
                pao_agents::providers::DataEgressPolicy::ApprovedCloud => "approved_cloud",
                pao_agents::providers::DataEgressPolicy::AnyCloud => "any_cloud",
            };
            let models = profile
                .models
                .iter()
                .map(|m| {
                    let (verification, failure_reason) = match &m.verification {
                        pao_agents::ModelVerificationState::Candidate => ("candidate".to_string(), None),
                        pao_agents::ModelVerificationState::Verified => ("verified".to_string(), None),
                        pao_agents::ModelVerificationState::Failed { reason } => {
                            ("failed".to_string(), Some(reason.clone()))
                        }
                    };
                    ProviderModelWire {
                        model_id: m.model_id.clone(),
                        label: m.model_id.clone(),
                        verification,
                        failure_reason,
                    }
                })
                .collect();

            let probe = probe_results.get(&profile.id);
            let connected = probe.is_some_and(|p| p.connected);
            let connection_reason = probe.and_then(|p| p.reason.clone());
            let usage = usage_by_profile.get(&profile.id).copied();
            let base_quota = probe.and_then(|p| p.quota.clone()).or_else(|| cached_quotas.get(&profile.id).cloned());
            let quota = match (base_quota, usage) {
                (Some(mut q), Some(u)) => {
                    q.pao_input_tokens = u.input_tokens;
                    q.pao_output_tokens = u.output_tokens;
                    q.pao_cost_micros = u.cost_micros;
                    Some(q)
                }
                (Some(q), None) => Some(q),
                (None, Some(u)) if u.input_tokens > 0 || u.output_tokens > 0 || u.cost_micros > 0 => {
                    Some(ProviderQuotaStatusWire {
                        supported: false,
                        summary: "PAO 누적 사용량".into(),
                        buckets: Vec::new(),
                        pao_input_tokens: u.input_tokens,
                        pao_output_tokens: u.output_tokens,
                        pao_cost_micros: u.cost_micros,
                        note: Some("PAO에서 기록된 누적 사용량입니다.".into()),
                    })
                }
                (None, _) => None,
            };

            ProviderStatusWire {
                id: profile.id.clone(),
                provider: profile.provider.as_str().to_string(),
                runtime: profile.runtime.as_str().to_string(),
                billing: profile.billing_mode.ledger_cost_label().to_string(),
                egress: egress.to_string(),
                gate_ready,
                gate_reason,
                display_name: profile.display_name.clone(),
                default_model: profile.default_model.clone(),
                models,
                connected,
                connection_reason,
                quota,
            }
        })
        .collect();
    QueryResult::Providers { providers }
}

fn scope_author_id(scope: &OwnershipScope) -> &str {
    match scope {
        OwnershipScope::Owner => "owner",
        OwnershipScope::Device { device_id, author_id } => {
            let trimmed = author_id.trim();
            if trimmed.is_empty() { device_id.as_str() } else { trimmed }
        }
    }
}

fn list_uncertain_publishes(ctx: &Gateway, scope: &OwnershipScope) -> Result<Vec<UncertainPublishWire>, String> {
    let events_db = ctx.data_dir.join("events.db");
    if !events_db.is_file() {
        return Ok(Vec::new());
    }
    let store = pao_store::Store::open(&events_db).map_err(|e| e.to_string())?;
    let accounts = pao_vault::Registry::new(&ctx.data_dir).list().unwrap_or_default();
    let caller_author = scope_author_id(scope);
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for account in accounts {
        let lower_service = account.service.to_ascii_lowercase();
        let candidates = [account.service.as_str(), lower_service.as_str()];
        for channel in candidates {
            if let Some(rec) =
                store.active_publish_intent_for_target(channel, &account.alias).map_err(|e| e.to_string())?
                && rec.state == pao_store::PublishIntentState::Uncertain
            {
                let allowed = match scope {
                    OwnershipScope::Owner => true,
                    OwnershipScope::Device { .. } => rec.author_id == caller_author,
                };
                if allowed && seen.insert(rec.publish_intent_id.clone()) {
                    out.push(UncertainPublishWire {
                        id: rec.publish_intent_id,
                        channel: rec.channel,
                        account_alias: rec.account_alias,
                        revision_hash: rec.content_sha256,
                    });
                }
            }
        }
    }
    Ok(out)
}

const TEXT_LIMIT: usize = 256 * 1024;
const IMAGE_LIMIT: u64 = 700 * 1024;

/// Reads a file only if it resolves (symlinks included) inside the session's
/// workspace and outside the host data dir.
async fn read_artifact(
    ctx: &Gateway,
    session_id: SessionId,
    path: &std::path::Path,
) -> Result<ArtifactContent, String> {
    let backlog = ctx.engine.subscribe(0).await.ok_or("engine stopped")?.backlog;
    let workspace = backlog
        .iter()
        .find_map(|e| match &e.body {
            EventBody::SessionCreated { workspace, .. } if e.session_id == session_id => Some(workspace.clone()),
            _ => None,
        })
        .ok_or("unknown session")?;
    let full = if path.is_absolute() { path.to_path_buf() } else { workspace.join(path) };
    let real = full.canonicalize().map_err(|e| format!("{}: {e}", full.display()))?;
    if !real.starts_with(&workspace) || is_forbidden_host_data_path(&real, &ctx.data_dir) {
        return Err("only files inside the session's workspace can be viewed".into());
    }
    let meta = std::fs::metadata(&real).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    let ext = real.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp");
    let mut out =
        ArtifactContent { path: real.clone(), size: meta.len(), text: None, image_base64: None, truncated: false };
    if is_image {
        if meta.len() > IMAGE_LIMIT {
            out.truncated = true;
        } else {
            use base64::Engine as _;
            let bytes = std::fs::read(&real).map_err(|e| e.to_string())?;
            out.image_base64 = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
        }
        return Ok(out);
    }
    let bytes = std::fs::read(&real).map_err(|e| e.to_string())?;
    let shown = &bytes[..bytes.len().min(TEXT_LIMIT)];
    match std::str::from_utf8(shown) {
        Ok(t) => out.text = Some(t.to_string()),
        // Cut in the middle of a character: keep the valid prefix.
        Err(e) if e.error_len().is_none() => out.text = Some(String::from_utf8_lossy(&shown[..e.valid_up_to()]).into()),
        Err(_) => return Err("binary file (not shown)".into()),
    }
    out.truncated = bytes.len() > TEXT_LIMIT;
    Ok(out)
}
