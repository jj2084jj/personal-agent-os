//! UI-independent client: a self-healing connection to the host and the view
//! state derived from host messages. Shared by the desktop (GPUI) and mobile apps,
//! and kept free of UI types so a SwiftUI fallback could reuse it (ADR-007).

pub mod cache;
pub mod facade;
pub mod media_upload;

pub use pao_vault::{pao_home, zeroize_bytes, zeroize_string};

/// Normalizes user-entered origin/URL text (`naver.com/login` → `https://naver.com`).
/// Falls back to trimmed lowercase text so the host can return a descriptive error.
pub fn normalize_origin_input(s: &str) -> String {
    pao_core::extract_origin(s, true).unwrap_or_else(|| s.trim().to_ascii_lowercase())
}

use futures_util::{SinkExt, StreamExt};
use pao_protocol::*;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;

// ponytail: HostMsg is ~240 bytes; boxing it isn't worth it at chat message rates.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    Connected,
    Disconnected(String),
    Host(HostMsg),
}

/// Where the host is.
pub enum Target {
    /// Same machine / private network: WebSocket + host token.
    Direct { url: String, token: String },
    /// Through the relay, end-to-end encrypted (Noise IK) to the host's key.
    Relay {
        relay: String,
        host_public: Vec<u8>,
        device: pao_e2e::Keypair,
        device_name: String,
        /// One-time code from the pairing QR; dropped after the first successful handshake.
        pair_code: Option<String>,
    },
}

/// Commands are queued while offline and re-sent with the same `cmd_id` until the
/// host answers; the host deduplicates by `cmd_id`, so a resend never runs twice.
pub struct Connection {
    tx: UnboundedSender<Outgoing>,
    rt: tokio::runtime::Handle,
    cache_key: String,
}

enum Outgoing {
    Command(CommandId, Command),
    /// Not queued across reconnects: the answer is only useful now.
    Query(Uuid, Query),
}

impl Connection {
    pub fn spawn(rt: &tokio::runtime::Handle, url: String, token: String) -> (Self, UnboundedReceiver<ClientEvent>) {
        Self::spawn_target(rt, Target::Direct { url, token })
    }

    pub fn spawn_target(rt: &tokio::runtime::Handle, target: Target) -> (Self, UnboundedReceiver<ClientEvent>) {
        Self::spawn_target_from(rt, target, 0)
    }

    /// Spawns a connection starting from a persisted `initial_last_seq` so reconnects
    /// after app restart request only incremental deltas (`resume_from: Some(initial_last_seq)`).
    pub fn spawn_target_from(
        rt: &tokio::runtime::Handle,
        target: Target,
        initial_last_seq: u64,
    ) -> (Self, UnboundedReceiver<ClientEvent>) {
        let cache_key = cache::target_cache_key(&target);
        let (tx, cmd_rx) = unbounded_channel();
        let (ev_tx, ev_rx) = unbounded_channel();
        rt.spawn(run(target, cmd_rx, ev_tx, initial_last_seq));
        (Self { tx, rt: rt.clone(), cache_key }, ev_rx)
    }

    pub fn cache_key(&self) -> &str {
        &self.cache_key
    }

    pub fn runtime_handle(&self) -> tokio::runtime::Handle {
        self.rt.clone()
    }

    pub fn send(&self, cmd: Command) -> CommandId {
        let id = Uuid::now_v7();
        let _ = self.tx.send(Outgoing::Command(id, cmd));
        id
    }

    pub fn query(&self, query: Query) -> Uuid {
        let id = Uuid::now_v7();
        let _ = self.tx.send(Outgoing::Query(id, query));
        id
    }
}

/// This device's long-term Noise key for a host room, persisted in the given `KeyStore`.
pub fn device_keypair_with(store: &dyn pao_vault::KeyStore, room: &str) -> Result<pao_e2e::Keypair, String> {
    const SERVICE: &str = "dev.pao.device";
    if let Some(mut s) = store.get(SERVICE, room)? {
        let decoded =
            s.split_once(':').and_then(|(priv_hex, pub_hex)| hex::decode(priv_hex).ok().zip(hex::decode(pub_hex).ok()));
        pao_vault::zeroize_string(&mut s);
        if let Some((private, public)) = decoded {
            return Ok(pao_e2e::Keypair { private, public });
        }
    }
    let kp = pao_e2e::generate();
    let mut encoded = format!("{}:{}", hex::encode(&kp.private), hex::encode(&kp.public));
    let res = store.set(SERVICE, room, &encoded);
    pao_vault::zeroize_string(&mut encoded);
    res?;
    Ok(kp)
}

/// This device's long-term Noise key for a host room, kept in the Keychain.
pub fn device_keypair(room: &str) -> Result<pao_e2e::Keypair, String> {
    device_keypair_with(&pao_vault::AppleKeychainStore, room)
}

/// Target for a pairing invite (the QR's JSON) using the given `KeyStore`.
/// The code is ignored once paired.
pub fn target_from_invite_with(
    store: &dyn pao_vault::KeyStore,
    json: &str,
    device_name: &str,
) -> Result<Target, String> {
    let inv: pao_e2e::Invite = serde_json::from_str(json).map_err(|e| format!("invite: {e}"))?;
    let host_public = hex::decode(&inv.host_public).map_err(|e| format!("invite: {e}"))?;
    if host_public.len() < 16 {
        return Err("invite host key is too short".into());
    }
    if pao_e2e::room_of(&host_public) != inv.room {
        return Err("invite room does not match the host key".into());
    }
    let code = (!inv.code.is_empty()).then_some(inv.code);
    Ok(Target::Relay {
        relay: inv.relay,
        device: device_keypair_with(store, &inv.room)?,
        host_public,
        device_name: device_name.into(),
        pair_code: code,
    })
}

/// Persists a pairing invite for the next launch with its one-time `code` removed (POL-SEC-01).
/// The code is spent after the first handshake, so it must never reach the `KeyStore` or disk;
/// a paired device reconnects with the room + host key alone.
pub fn save_invite_with(
    store: &dyn pao_vault::KeyStore,
    service: &str,
    account: &str,
    json: &str,
) -> Result<(), String> {
    let mut inv: pao_e2e::Invite = serde_json::from_str(json).map_err(|e| format!("invite: {e}"))?;
    pao_vault::zeroize_string(&mut inv.code);
    store.set(service, account, &serde_json::to_string(&inv).map_err(|e| format!("invite: {e}"))?)
}

/// Target for a pairing invite (the QR's JSON). The code is ignored once paired.
pub fn target_from_invite(json: &str, device_name: &str) -> Result<Target, String> {
    target_from_invite_with(&pao_vault::AppleKeychainStore, json, device_name)
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

enum LinkTx {
    Ws(futures_util::stream::SplitSink<Ws, Message>),
    Relay(futures_util::stream::SplitSink<Ws, Message>, pao_e2e::Sender),
}

enum LinkRx {
    Ws(futures_util::stream::SplitStream<Ws>),
    Relay(futures_util::stream::SplitStream<Ws>, pao_e2e::Receiver),
}

impl LinkTx {
    async fn send(&mut self, m: &ClientMsg) -> Result<(), String> {
        let text = serde_json::to_string(m).expect("ClientMsg always serializes");
        match self {
            LinkTx::Ws(sink) => sink.send(Message::Text(text.into())).await.map_err(|e| e.to_string()),
            LinkTx::Relay(sink, seal) => {
                for f in seal.seal(&text).map_err(|e| e.to_string())? {
                    sink.send(Message::Binary(f.into())).await.map_err(|e| e.to_string())?;
                }
                Ok(())
            }
        }
    }
}

impl LinkRx {
    /// Next text message; `None` when the link is gone.
    async fn recv(&mut self) -> Option<String> {
        loop {
            match self {
                LinkRx::Ws(stream) => match stream.next().await? {
                    Ok(Message::Text(t)) => return Some(t.to_string()),
                    Ok(_) => continue,
                    Err(_) => return None,
                },
                LinkRx::Relay(stream, open) => match stream.next().await? {
                    Ok(Message::Binary(f)) => match open.open(&f) {
                        Ok(Some(t)) => return Some(t),
                        Ok(None) => continue,
                        Err(_) => return None,
                    },
                    Ok(_) => continue,
                    Err(_) => return None,
                },
            }
        }
    }
}

/// Connects and returns the link plus the token to put in Hello.
async fn connect(target: &mut Target) -> Result<(LinkTx, LinkRx, String), String> {
    match target {
        Target::Direct { url, token } => {
            let (ws, _) = tokio_tungstenite::connect_async(url.as_str()).await.map_err(|e| e.to_string())?;
            let (sink, stream) = ws.split();
            Ok((LinkTx::Ws(sink), LinkRx::Ws(stream), token.clone()))
        }
        Target::Relay { relay, host_public, device, device_name, pair_code } => {
            let url = format!("{}/client/{}", relay.trim_end_matches('/'), pao_e2e::room_of(host_public));
            let (ws, _) = tokio_tungstenite::connect_async(&url).await.map_err(|e| e.to_string())?;
            let (mut sink, mut stream) = ws.split();
            let mut hello = pao_e2e::DeviceHello { pair_code: pair_code.clone(), device_name: device_name.clone() };
            let start = pao_e2e::device_start(device, host_public, &hello);
            if let Some(code) = hello.pair_code.as_mut() {
                pao_vault::zeroize_string(code);
            }
            let (hs, first) = start.map_err(|e| e.to_string())?;
            sink.send(Message::Binary(first.into())).await.map_err(|e| e.to_string())?;
            let reply = loop {
                match tokio::time::timeout(Duration::from_secs(10), stream.next()).await {
                    Ok(Some(Ok(Message::Binary(f)))) => break f,
                    Ok(Some(Ok(_))) => continue,
                    _ => return Err("host did not answer (offline, or relay room missing)".into()),
                }
            };
            let (seal, open) = pao_e2e::device_finish(hs, &reply).map_err(|e| e.to_string())?;
            if let Some(mut spent) = pair_code.take() {
                pao_vault::zeroize_string(&mut spent);
            }
            // The bridge fills in the host token after checking our device key.
            Ok((LinkTx::Relay(sink, seal), LinkRx::Relay(stream, open), String::new()))
        }
    }
}

async fn run(
    mut target: Target,
    mut cmds: UnboundedReceiver<Outgoing>,
    events: UnboundedSender<ClientEvent>,
    initial_last_seq: u64,
) {
    let mut last_seq = initial_last_seq;
    let mut inflight: Vec<(CommandId, Command)> = vec![];
    let mut backoff = Duration::from_millis(500);
    loop {
        while let Ok(c) = cmds.try_recv() {
            if let Outgoing::Command(id, cmd) = c {
                inflight.push((id, cmd));
            }
        }
        let reason = match connect(&mut target).await {
            Err(e) => e,
            Ok((mut tx, mut rx, token)) => {
                backoff = Duration::from_millis(500);
                let hello = ClientMsg::Hello {
                    protocol: PROTOCOL_VERSION,
                    min_protocol: MIN_PROTOCOL_VERSION,
                    token,
                    resume_from: Some(last_seq),
                };
                let mut out = vec![hello];
                out.extend(
                    inflight.iter().map(|(cmd_id, cmd)| ClientMsg::Command { cmd_id: *cmd_id, cmd: cmd.clone() }),
                );
                let mut ok = true;
                for m in &out {
                    ok &= tx.send(m).await.is_ok();
                }
                let mut ping = tokio::time::interval(Duration::from_secs(15));
                let mut reason = String::from(if ok { "connection closed" } else { "send failed" });
                // `ok` only gates entry; the loop exits via break/return.
                #[allow(clippy::while_immutable_condition)]
                while ok {
                    tokio::select! {
                        c = cmds.recv() => {
                            let msg = match c {
                                None => return,
                                Some(Outgoing::Command(cmd_id, cmd)) => {
                                    inflight.push((cmd_id, cmd.clone()));
                                    ClientMsg::Command { cmd_id, cmd }
                                }
                                Some(Outgoing::Query(query_id, query)) => ClientMsg::Query { query_id, query },
                            };
                            if tx.send(&msg).await.is_err() { break }
                        }
                        t = rx.recv() => {
                            let Some(t) = t else { break };
                            let Ok(msg) = serde_json::from_str::<HostMsg>(&t) else { continue };
                            let mut reset_and_resync = false;
                            match &msg {
                                HostMsg::Event(e) if e.seq > 0 && e.seq <= last_seq => continue,
                                HostMsg::Event(e) if e.seq > 0 => last_seq = e.seq,
                                HostMsg::CommandResult { cmd_id, .. } => inflight.retain(|(id, _)| id != cmd_id),
                                HostMsg::Welcome { latest_seq, .. } => {
                                    if *latest_seq < last_seq {
                                        // Host DB was reset/recreated; clear stale seq and resync from 0.
                                        last_seq = 0;
                                        reset_and_resync = true;
                                    }
                                    let _ = events.send(ClientEvent::Connected);
                                }
                                HostMsg::Error { message, .. } => reason = message.clone(),
                                _ => {}
                            }
                            if events.send(ClientEvent::Host(msg)).is_err() { return }
                            if reset_and_resync {
                                reason = "host history reset; resyncing".into();
                                break;
                            }
                        }
                        _ = ping.tick() => if tx.send(&ClientMsg::Ping).await.is_err() { break },
                    }
                }
                reason
            }
        };
        if events.send(ClientEvent::Disconnected(reason)).is_err() {
            return;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(10));
    }
}

// ---------------------------------------------------------------- view state

/// Per-turn latency and token usage attributed to an `Item::Assistant` message.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct TurnMetrics {
    pub elapsed_ms: Option<u64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Item {
    User(String),
    Assistant(String),
    Tool {
        call_id: String,
        name: String,
        input: String,
        result: Option<(bool, String)>,
    },
    Approval {
        req: ApprovalRequest,
        resolution: Option<Resolution>,
    },
    WorkflowPlan {
        plan_id: String,
        title: String,
        steps: Vec<PlannedStepWire>,
        requires_confirmation: bool,
        resolution: Option<bool>,
        batch_approval_notice: Option<String>,
        representative_skill: Option<String>,
    },
    Notice(String),
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub profile_id: Option<String>,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub workspace: PathBuf,
    pub parent_session_id: Option<SessionId>,
    pub hidden_from_sidebar: bool,
    pub office_room_id: Option<String>,
    pub items: Vec<Item>,
    /// Text streamed for the message in progress (cleared when it is saved).
    pub streaming: String,
    pub task: Option<(TaskId, TaskState)>,
    pub cost_usd: f64,
    /// Files the agent wrote or captured, most recent last.
    pub artifacts: Vec<PathBuf>,
    /// Active role/model/activity attribution while a turn is running (`ORCH-07`).
    pub active_route: Option<RouteAttributionWire>,
    /// Short human-readable summary of the currently executing tool (e.g. `"Read 실행 중"`).
    pub active_tool: Option<String>,
    /// Route attribution pending attachment to the next `Item::Assistant` pushed in this turn.
    pub pending_route: Option<RouteAttributionWire>,
    /// Attribution metadata indexed by `items` index for `Item::Assistant` entries.
    pub assistant_routes: std::collections::HashMap<usize, RouteAttributionWire>,
    /// Timestamp (`Event.at` in Unix ms) when the current turn's task was created.
    pub current_task_started_at: Option<i64>,
    /// Index in `items` of the latest `Item::Assistant` emitted in the current turn.
    pub last_assistant_idx: Option<usize>,
    /// Token counts accumulated from `EventBody::Usage` arriving before `AgentMessage`.
    pub pending_turn_tokens: (u64, u64),
    /// Per-turn latency and token usage indexed by `items` index for `Item::Assistant` entries.
    pub assistant_metrics: std::collections::HashMap<usize, TurnMetrics>,
}

/// Tools whose `file_path` input is a file the agent produced.
const WRITE_TOOLS: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

fn add_artifact(list: &mut Vec<PathBuf>, path: PathBuf) {
    list.retain(|p| p != &path);
    list.push(path);
}

impl Session {
    pub fn busy(&self) -> bool {
        self.task.as_ref().is_some_and(|(_, s)| !s.is_terminal() && *s != TaskState::Interrupted)
    }

    pub fn pending_approvals(&self) -> impl Iterator<Item = &ApprovalRequest> {
        self.items.iter().filter_map(|i| match i {
            Item::Approval { req, resolution: None } => Some(req),
            _ => None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct WorkflowStepMeta {
    pub role_id: Option<String>,
    pub step_title: Option<String>,
    pub summary: Option<String>,
    pub artifact_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorkflowView {
    pub id: WorkflowId,
    pub name: String,
    pub steps: Vec<(String, StepState)>,
    /// Per-step metadata keyed by `step_id`.
    pub step_meta: std::collections::HashMap<String, WorkflowStepMeta>,
    /// `Some((ok, reason))` once finished.
    pub finished: Option<(bool, Option<String>)>,
    pub parent_session_id: Option<SessionId>,
    pub batch_approved: bool,
    pub office_room_id: Option<String>,
    pub office_task_id: Option<String>,
    pub summary: Option<String>,
    pub awaiting_review: bool,
}

/// Answers to admin queries (filled as they arrive).
#[derive(Debug, Default)]
pub struct Admin {
    pub devices: Option<Vec<DeviceInfo>>,
    pub skills: Option<Vec<SkillInfo>>,
    pub accounts: Option<Vec<AccountInfo>>,
    pub mcp_integrations: Option<Vec<McpIntegrationInfo>>,
    pub host_policy: Option<HostPolicy>,
    pub stats: Option<StatsInfo>,
    pub invite: Option<String>,
    pub artifact: Option<ArtifactContent>,
    pub prompt_favorites: Option<Vec<PromptFavoriteWire>>,
    pub providers: Option<Vec<ProviderStatusWire>>,
    pub uncertain_publishes: Option<Vec<UncertainPublishWire>>,
    pub error: Option<String>,
}

const AUDIT_KEEP: usize = 500;

#[derive(Debug)]
pub struct State {
    pub connected: bool,
    pub is_owner: bool,
    pub office_access: OfficeAccessLevel,
    pub local_cli_control: bool,
    pub status: String,
    pub last_error: Option<String>,
    pub sessions: Vec<Session>,
    pub workflows: Vec<WorkflowView>,
    pub office: OfficeSnapshotWire,
    /// Most recent events, newest last (audit view).
    pub audit: std::collections::VecDeque<Event>,
    pub admin: Admin,
    pub routing_preferences: RoutingPreferencesWire,
    pub providers_loading: bool,
    pub last_seq: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            connected: false,
            is_owner: true,
            office_access: OfficeAccessLevel::Off,
            local_cli_control: false,
            status: String::new(),
            last_error: None,
            sessions: Vec::new(),
            workflows: Vec::new(),
            office: OfficeSnapshotWire::default(),
            audit: std::collections::VecDeque::new(),
            admin: Admin::default(),
            routing_preferences: RoutingPreferencesWire::default(),
            providers_loading: false,
            last_seq: 0,
        }
    }
}

impl State {
    /// Every unanswered approval across sessions (approval inbox).
    pub fn pending_approvals(&self) -> Vec<(SessionId, &ApprovalRequest)> {
        self.sessions.iter().flat_map(|s| s.pending_approvals().map(move |r| (s.id, r))).collect()
    }

    pub fn session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    pub fn apply(&mut self, ev: &ClientEvent) {
        match ev {
            ClientEvent::Connected => {
                self.connected = true;
                self.status = "connected".into();
            }
            ClientEvent::Disconnected(why) => {
                self.connected = false;
                self.status = format!("reconnecting… ({why})");
                self.providers_loading = false;
            }
            ClientEvent::Host(HostMsg::Welcome { latest_seq, is_owner, office_access, local_cli_control, .. }) => {
                if *latest_seq < self.last_seq {
                    // Host event log was reset; drop stale cached state before replaying from 0.
                    self.sessions.clear();
                    self.workflows.clear();
                    self.audit.clear();
                    self.last_seq = 0;
                }
                self.is_owner = *is_owner;
                self.office_access = if *is_owner { OfficeAccessLevel::Manage } else { *office_access };
                self.local_cli_control = if *is_owner { true } else { *local_cli_control };
                if !self.is_owner && !self.office_access.can_read() {
                    self.office = OfficeSnapshotWire::default();
                    self.audit.retain(|ev| !matches!(ev.body, EventBody::OfficeStateUpdated { .. }));
                }
            }
            ClientEvent::Host(HostMsg::Event(e)) => {
                if e.seq > self.last_seq {
                    self.last_seq = e.seq;
                }
                if !matches!(e.body, EventBody::OfficeStateUpdated { .. }) {
                    if self.audit.len() == AUDIT_KEEP {
                        self.audit.pop_front();
                    }
                    self.audit.push_back(e.clone());
                }
                self.apply_event(e)
            }
            ClientEvent::Host(HostMsg::QueryResult { result, .. }) => {
                self.admin.error = None;
                match result {
                    QueryResult::Devices { devices } => self.admin.devices = Some(devices.clone()),
                    QueryResult::Skills { skills } => self.admin.skills = Some(skills.clone()),
                    QueryResult::Accounts { accounts } => self.admin.accounts = Some(accounts.clone()),
                    QueryResult::McpIntegrations { integrations } => {
                        self.admin.mcp_integrations = Some(integrations.clone());
                    }
                    QueryResult::McpTestResult { integration } => {
                        let list = self.admin.mcp_integrations.get_or_insert_with(Vec::new);
                        if let Some(slot) = list.iter_mut().find(|item| item.id == integration.id) {
                            *slot = integration.clone();
                        } else {
                            list.push(integration.clone());
                            list.sort_by(|a, b| a.id.cmp(&b.id));
                        }
                    }
                    QueryResult::HostPolicy { policy } => {
                        self.admin.host_policy = Some(policy.clone());
                    }
                    QueryResult::Stats { stats } => self.admin.stats = Some(stats.clone()),
                    QueryResult::Invite { json } => self.admin.invite = Some(json.clone()),
                    QueryResult::Artifact { artifact } => self.admin.artifact = Some(artifact.clone()),
                    QueryResult::PromptFavorites { favorites } => self.admin.prompt_favorites = Some(favorites.clone()),
                    QueryResult::Providers { providers } => {
                        self.admin.providers = Some(providers.clone());
                        self.providers_loading = false;
                    }
                    QueryResult::RoutingPreferences { preferences } => {
                        self.routing_preferences = preferences.clone();
                    }
                    QueryResult::UncertainPublishes { publishes } => {
                        self.admin.uncertain_publishes = Some(publishes.clone());
                    }
                    QueryResult::OfficeState { snapshot } => {
                        if self.is_owner || self.office_access.can_read() {
                            self.office = snapshot.clone();
                        }
                    }
                    QueryResult::Done
                    | QueryResult::EmployeeDraft { .. }
                    | QueryResult::LocalWorkspaces { .. }
                    | QueryResult::MediaUploadGrant { .. }
                    | QueryResult::OfficeEmployeeEval { .. }
                    | QueryResult::ImpossibleEntries { .. } => {}
                    QueryResult::Error { message } => {
                        self.admin.error = Some(message.clone());
                        self.providers_loading = false;
                    }
                }
            }
            ClientEvent::Host(HostMsg::Delta { session_id, text, .. }) => {
                if let Some(s) = self.session_mut(*session_id) {
                    s.streaming.push_str(text);
                }
            }
            ClientEvent::Host(HostMsg::CommandResult { outcome: Outcome::Err { message, .. }, .. })
            | ClientEvent::Host(HostMsg::Error { message, .. }) => self.last_error = Some(message.clone()),
            ClientEvent::Host(_) => {}
        }
    }

    fn apply_event(&mut self, e: &Event) {
        match &e.body {
            EventBody::OfficeStateUpdated { snapshot } => {
                if self.is_owner || self.office_access.can_read() {
                    self.office = snapshot.clone();
                }
                return;
            }
            EventBody::DeviceOfficeAccessChanged { access, .. } => {
                self.office_access = if self.is_owner { OfficeAccessLevel::Manage } else { *access };
                if !self.is_owner && !self.office_access.can_read() {
                    self.office = OfficeSnapshotWire::default();
                    self.audit.retain(|ev| !matches!(ev.body, EventBody::OfficeStateUpdated { .. }));
                }
                return;
            }
            EventBody::DeviceLocalCliControlChanged { enabled, .. } => {
                self.local_cli_control = if self.is_owner { true } else { *enabled };
                return;
            }
            EventBody::WorkflowStarted { spec, parent_session_id, batch_approved, office_room_id, office_task_id } => {
                let step_meta = spec
                    .steps
                    .iter()
                    .map(|s| {
                        (
                            s.id.clone(),
                            WorkflowStepMeta {
                                role_id: s.role_id.clone(),
                                step_title: None,
                                summary: None,
                                artifact_ids: Vec::new(),
                            },
                        )
                    })
                    .collect();
                let view = WorkflowView {
                    id: e.session_id,
                    name: spec.name.clone(),
                    steps: spec.steps.iter().map(|s| (s.id.clone(), StepState::Pending)).collect(),
                    step_meta,
                    finished: None,
                    parent_session_id: parent_session_id.or(spec.parent_session_id),
                    batch_approved: *batch_approved || spec.batch_approved,
                    office_room_id: office_room_id.clone().or_else(|| spec.office_room_id.clone()),
                    office_task_id: office_task_id.clone().or_else(|| spec.office_task_id.clone()),
                    summary: None,
                    awaiting_review: false,
                };
                if let Some(existing) = self.workflows.iter_mut().find(|w| w.id == e.session_id) {
                    *existing = view;
                } else {
                    self.workflows.push(view);
                }
                return;
            }
            EventBody::WorkflowStepChanged { step_id, state, role_id, step_title, summary, artifact_ids } => {
                if let Some(w) = self.workflows.iter_mut().find(|w| w.id == e.session_id) {
                    if let Some(step) = w.steps.iter_mut().find(|(id, _)| id == step_id) {
                        step.1 = state.clone();
                    } else {
                        w.steps.push((step_id.clone(), state.clone()));
                    }
                    let meta = w.step_meta.entry(step_id.clone()).or_default();
                    if role_id.is_some() {
                        meta.role_id = role_id.clone();
                    }
                    if step_title.is_some() {
                        meta.step_title = step_title.clone();
                    }
                    if summary.is_some() {
                        meta.summary = summary.clone();
                    }
                    for artifact_id in artifact_ids {
                        if !meta.artifact_ids.contains(artifact_id) {
                            meta.artifact_ids.push(artifact_id.clone());
                        }
                    }
                }
                return;
            }
            EventBody::WorkflowFinished { ok, reason, summary, awaiting_review } => {
                if let Some(w) = self.workflows.iter_mut().find(|w| w.id == e.session_id) {
                    w.finished = Some((*ok, reason.clone()));
                    if summary.is_some() {
                        w.summary = summary.clone();
                    }
                    w.awaiting_review = *awaiting_review;
                }
                return;
            }
            _ => {}
        }
        if let EventBody::SessionCreated {
            agent,
            model,
            workspace,
            parent_session_id,
            hidden_from_sidebar,
            office_room_id,
        } = &e.body
        {
            if self.session(e.session_id).is_none() {
                self.sessions.push(Session {
                    id: e.session_id,
                    profile_id: None,
                    agent: *agent,
                    model: model.clone(),
                    workspace: workspace.clone(),
                    parent_session_id: *parent_session_id,
                    hidden_from_sidebar: *hidden_from_sidebar,
                    office_room_id: office_room_id.clone(),
                    items: vec![],
                    streaming: String::new(),
                    task: None,
                    cost_usd: 0.0,
                    artifacts: vec![],
                    active_route: None,
                    active_tool: None,
                    pending_route: None,
                    assistant_routes: std::collections::HashMap::new(),
                    current_task_started_at: None,
                    last_assistant_idx: None,
                    pending_turn_tokens: (0, 0),
                    assistant_metrics: std::collections::HashMap::new(),
                });
            }
            return;
        }
        if e.body == EventBody::SessionClosed {
            self.sessions.retain(|s| s.id != e.session_id);
            return;
        }
        if let EventBody::ModelChanged { model } = &e.body {
            if let Some(s) = self.session_mut(e.session_id) {
                s.model = model.clone();
            }
            return;
        }
        if let EventBody::ProviderChanged { profile_id, agent, model, handoff_messages } = &e.body {
            if let Some(s) = self.session_mut(e.session_id) {
                s.profile_id = Some(profile_id.clone());
                s.agent = *agent;
                s.model = model.clone();
                s.active_route = None;
                s.pending_route = None;
                let model_text = model.as_deref().unwrap_or("기본");
                let note = if *handoff_messages > 0 {
                    format!("런타임 전환됨 → {profile_id} ({model_text}, 이전 대화 {handoff_messages}건 이어받음)")
                } else {
                    format!("런타임 전환됨 → {profile_id} ({model_text})")
                };
                s.items.push(Item::Notice(note));
            }
            return;
        }
        if let EventBody::SessionCompacted {
            compacted_messages,
            retained_messages,
            original_chars,
            compacted_chars,
            ..
        } = &e.body
        {
            if let Some(s) = self.session_mut(e.session_id) {
                let reduction_pct = if *original_chars > 0 {
                    let saved = original_chars.saturating_sub(*compacted_chars) as u64;
                    ((saved * 100) / (*original_chars as u64)).min(99)
                } else {
                    70
                };
                s.items.push(Item::Notice(format!(
                    "대화 자동 압축 완료 ({reduction_pct}% 절감 · {compacted_messages}개 메시지 핵심 요약, 최근 {retained_messages}개 원문 유지)"
                )));
            }
            return;
        }
        let Some(s) = self.session_mut(e.session_id) else { return };
        match &e.body {
            EventBody::TaskCreated { text } => {
                s.items.push(Item::User(text.clone()));
                s.current_task_started_at = Some(e.at);
                s.last_assistant_idx = None;
                s.pending_turn_tokens = (0, 0);
            }
            EventBody::TaskStateChanged { state } => {
                if let Some(t) = e.task_id {
                    s.task = Some((t, state.clone()));
                }
                if matches!(state, TaskState::Completed)
                    && let (Some(idx), Some(started_at)) = (s.last_assistant_idx, s.current_task_started_at)
                {
                    let computed = (e.at - started_at).max(0) as u64;
                    let entry = s.assistant_metrics.entry(idx).or_default();
                    if entry.elapsed_ms.is_none() || (e.at >= started_at && computed > entry.elapsed_ms.unwrap_or(0)) {
                        entry.elapsed_ms = Some(computed);
                    }
                }
                match state {
                    TaskState::Failed { reason } => s.items.push(Item::Notice(format!("작업 실패: {reason}"))),
                    TaskState::Interrupted => {
                        s.items.push(Item::Notice("작업이 중단되었습니다 (Host 재시작 또는 에이전트 종료)".into()))
                    }
                    TaskState::Cancelled => s.items.push(Item::Notice("작업을 취소했습니다".into())),
                    _ => {}
                }
                if state.is_terminal() || *state == TaskState::Interrupted {
                    s.streaming.clear();
                    s.active_tool = None;
                    s.active_route = None;
                    s.pending_route = None;
                    s.current_task_started_at = None;
                    s.last_assistant_idx = None;
                    s.pending_turn_tokens = (0, 0);
                }
            }
            EventBody::RouteAssigned { attribution } => {
                s.active_route = Some(attribution.clone());
                s.pending_route = Some(attribution.clone());
            }
            EventBody::AgentMessage { text } => {
                s.streaming.clear();
                let idx = s.items.len();
                s.items.push(Item::Assistant(text.clone()));
                s.last_assistant_idx = Some(idx);
                if let Some(route) = s.pending_route.clone() {
                    s.assistant_routes.insert(idx, route);
                }
                let (in_tok, out_tok) = std::mem::take(&mut s.pending_turn_tokens);
                let elapsed_ms = s.current_task_started_at.map(|started| (e.at - started).max(0) as u64);
                let metrics = s.assistant_metrics.entry(idx).or_default();
                if elapsed_ms.is_some() {
                    metrics.elapsed_ms = elapsed_ms;
                }
                metrics.input_tokens = metrics.input_tokens.saturating_add(in_tok);
                metrics.output_tokens = metrics.output_tokens.saturating_add(out_tok);
            }
            EventBody::ToolStarted { call_id, name, input } => {
                s.active_tool = Some(summarize_tool_activity(name, input));
                if WRITE_TOOLS.contains(&name.as_str())
                    && let Some(p) = input.get("file_path").or(input.get("notebook_path")).and_then(|v| v.as_str())
                {
                    add_artifact(&mut s.artifacts, PathBuf::from(p));
                }
                s.items.push(Item::Tool {
                    call_id: call_id.clone(),
                    name: name.clone(),
                    input: summarize(input),
                    result: None,
                })
            }
            EventBody::ToolFinished { call_id, ok, output } => {
                s.active_tool = None;
                if let Some(Item::Tool { result, name, .. }) =
                    s.items.iter_mut().rev().find(|i| matches!(i, Item::Tool { call_id: c, .. } if c == call_id))
                {
                    *result = Some((*ok, output.clone()));
                    // Browser screenshots are saved into the workspace; the output is their path.
                    if *ok && name == "mcp__pao__browser_screenshot" {
                        add_artifact(&mut s.artifacts, PathBuf::from(output.trim()));
                    }
                }
            }
            EventBody::ApprovalRequested(req) => s.items.push(Item::Approval { req: req.clone(), resolution: None }),
            EventBody::ApprovalResolved { approval_id, resolution: r } => {
                if let Some(Item::Approval { resolution, .. }) = s
                    .items
                    .iter_mut()
                    .rev()
                    .find(|i| matches!(i, Item::Approval { req, .. } if req.approval_id == *approval_id))
                {
                    *resolution = Some(r.clone());
                }
            }
            EventBody::WorkflowPlanProposed {
                plan_id,
                title,
                steps,
                requires_confirmation,
                batch_approval_notice,
                representative_skill,
            } => {
                s.items.push(Item::WorkflowPlan {
                    plan_id: plan_id.clone(),
                    title: title.clone(),
                    steps: steps.clone(),
                    requires_confirmation: *requires_confirmation,
                    resolution: None,
                    batch_approval_notice: batch_approval_notice.clone(),
                    representative_skill: representative_skill.clone(),
                });
            }
            EventBody::WorkflowPlanResolved { plan_id, approved } => {
                if let Some(Item::WorkflowPlan { resolution, .. }) = s
                    .items
                    .iter_mut()
                    .rev()
                    .find(|i| matches!(i, Item::WorkflowPlan { plan_id: pid, .. } if pid == plan_id))
                {
                    *resolution = Some(*approved);
                }
            }
            EventBody::PolicyDecision { tool, allowed: false, reason } => {
                s.items.push(Item::Notice(format!("정책이 {tool} 실행을 차단했습니다: {reason}")))
            }
            EventBody::Usage { input_tokens, output_tokens, cost_usd } => {
                if let Some(c) = cost_usd {
                    s.cost_usd += c;
                }
                if let Some(idx) = s.last_assistant_idx {
                    let entry = s.assistant_metrics.entry(idx).or_default();
                    entry.input_tokens = entry.input_tokens.saturating_add(*input_tokens);
                    entry.output_tokens = entry.output_tokens.saturating_add(*output_tokens);
                } else {
                    s.pending_turn_tokens.0 = s.pending_turn_tokens.0.saturating_add(*input_tokens);
                    s.pending_turn_tokens.1 = s.pending_turn_tokens.1.saturating_add(*output_tokens);
                }
            }
            EventBody::ArtifactDeleted { requested, path } => s.artifacts.retain(|p| p != requested && p != path),
            _ => {}
        }
    }
}

/// One-line view of a tool input (`Bash` → its command).
pub fn summarize(input: &serde_json::Value) -> String {
    for key in ["command", "file_path", "path", "pattern", "url"] {
        if let Some(v) = input.get(key).and_then(|v| v.as_str()) {
            return v.to_string();
        }
    }
    input.to_string()
}

/// Short, secret-safe label describing an in-flight tool invocation (`"Read 실행 중"`).
pub fn summarize_tool_activity(name: &str, input: &serde_json::Value) -> String {
    let display_name = name.strip_prefix("mcp__pao__").unwrap_or(name);
    if let Some(file_name) = input
        .get("file_path")
        .or_else(|| input.get("notebook_path"))
        .or_else(|| input.get("path"))
        .and_then(|v| v.as_str())
        .and_then(|p| std::path::Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
    {
        return format!("{display_name} 실행 중 ({file_name})");
    }
    if let Some(url) = input.get("url").and_then(|v| v.as_str())
        && let Some(origin) = pao_core::extract_origin(url, false)
    {
        return format!("{display_name} 실행 중 ({origin})");
    }
    format!("{display_name} 실행 중")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pao_vault::KeyStore;
    use serde_json::json;

    fn ev(seq: u64, session_id: SessionId, task_id: Option<TaskId>, body: EventBody) -> ClientEvent {
        ClientEvent::Host(HostMsg::Event(Event { seq, id: Uuid::now_v7(), at: 0, session_id, task_id, body }))
    }

    #[test]
    fn builds_a_chat_transcript() {
        let (s, t, a) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let mut st = State::default();
        let req = ApprovalRequest {
            approval_id: a,
            task_id: t,
            tool: "Bash".into(),
            input: json!({"command": "ls"}),
            risk: Risk::High,
            action_hash: "h".into(),
            expires_at: 0,
            warning: None,
        };
        for e in [
            ev(
                1,
                s,
                None,
                EventBody::SessionCreated {
                    agent: AgentKind::Claude,
                    model: None,
                    workspace: "/w".into(),
                    parent_session_id: None,
                    hidden_from_sidebar: false,
                    office_room_id: None,
                },
            ),
            ev(2, s, Some(t), EventBody::TaskCreated { text: "안녕".into() }),
            ev(3, s, Some(t), EventBody::TaskStateChanged { state: TaskState::Running }),
            ClientEvent::Host(HostMsg::Delta { session_id: s, task_id: t, text: "반".into() }),
            ev(4, s, Some(t), EventBody::ApprovalRequested(req.clone())),
            ev(5, s, Some(t), EventBody::TaskStateChanged { state: TaskState::WaitingForApproval { approval_id: a } }),
        ] {
            st.apply(&e);
        }
        let sess = st.session(s).unwrap();
        assert_eq!(sess.streaming, "반");
        assert!(sess.busy());
        assert_eq!(sess.pending_approvals().count(), 1);

        for e in [
            ev(6, s, Some(t), EventBody::ApprovalResolved { approval_id: a, resolution: Resolution::Approved }),
            ev(
                7,
                s,
                Some(t),
                EventBody::ToolStarted { call_id: "c".into(), name: "Bash".into(), input: json!({"command":"ls"}) },
            ),
            ev(8, s, Some(t), EventBody::ToolFinished { call_id: "c".into(), ok: true, output: "a.txt".into() }),
            ev(9, s, Some(t), EventBody::AgentMessage { text: "반가워요".into() }),
            ev(10, s, Some(t), EventBody::Usage { input_tokens: 1, output_tokens: 1, cost_usd: Some(0.5) }),
            ev(11, s, Some(t), EventBody::TaskStateChanged { state: TaskState::Completed }),
        ] {
            st.apply(&e);
        }
        let sess = st.session(s).unwrap();
        assert_eq!(sess.pending_approvals().count(), 0);
        assert!(!sess.busy());
        assert_eq!(sess.streaming, "");
        assert_eq!(sess.cost_usd, 0.5);
        assert_eq!(
            sess.items,
            vec![
                Item::User("안녕".into()),
                Item::Approval { req, resolution: Some(Resolution::Approved) },
                Item::Tool {
                    call_id: "c".into(),
                    name: "Bash".into(),
                    input: "ls".into(),
                    result: Some((true, "a.txt".into()))
                },
                Item::Assistant("반가워요".into()),
            ]
        );
    }

    #[test]
    fn device_keypair_with_persists_stable_keypair_per_room() {
        let store = pao_vault::MemoryKeyStore::new();
        let kp1 = device_keypair_with(&store, "room-1").unwrap();
        let kp2 = device_keypair_with(&store, "room-1").unwrap();
        assert_eq!(kp1.private, kp2.private);
        assert_eq!(kp1.public, kp2.public);

        let kp_other = device_keypair_with(&store, "room-2").unwrap();
        assert_ne!(kp1.public, kp_other.public);
    }

    #[test]
    fn invite_pair_code_is_never_stored_in_keystore() {
        let store = pao_vault::MemoryKeyStore::new();
        let host = pao_e2e::generate();
        let room = pao_e2e::room_of(&host.public);
        let secret_code = "one-time-pair-code-9f8e7d6c";
        let invite = pao_e2e::Invite {
            relay: "wss://relay.example".into(),
            room: room.clone(),
            host_public: hex::encode(&host.public),
            code: secret_code.into(),
        };
        let json = serde_json::to_string(&invite).unwrap();

        let target = target_from_invite_with(&store, &json, "iPhone").unwrap();
        match target {
            Target::Relay { pair_code, .. } => assert_eq!(pair_code.as_deref(), Some(secret_code)),
            Target::Direct { .. } => panic!("expected relay target"),
        }

        // Only the device Noise keypair for `room` may be persisted by `target_from_invite_with`;
        // no KeyStore entry (service, account, or secret value) may contain the one-time pair code.
        let entries = store.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "dev.pao.device");
        assert_eq!(entries[0].1, room);
        for (svc, acc, val) in &entries {
            assert!(!svc.contains(secret_code), "pair_code leaked into service name: {svc}");
            assert!(!acc.contains(secret_code), "pair_code leaked into account name: {acc}");
            assert!(!val.contains(secret_code), "pair_code leaked into stored value: {val}");
        }

        // Even after explicitly persisting the invite for reconnects, the pair code never enters KeyStore.
        save_invite_with(&store, "dev.pao.invite.v2", "default", &json).unwrap();
        for (svc, acc, val) in store.entries() {
            assert!(!svc.contains(secret_code));
            assert!(!acc.contains(secret_code));
            assert!(!val.contains(secret_code), "pair_code leaked into KeyStore: {val}");
        }
    }

    #[test]
    fn saved_invite_never_contains_the_pair_code() {
        let store = pao_vault::MemoryKeyStore::new();
        let host = pao_e2e::generate();
        let room = pao_e2e::room_of(&host.public);
        let invite = pao_e2e::Invite {
            relay: "wss://relay.example".into(),
            room: room.clone(),
            host_public: hex::encode(&host.public),
            code: "s3cr3t-pair-code".into(),
        };
        let json = serde_json::to_string(&invite).unwrap();
        // Pairing connects with the code, but persisting the invite drops it.
        assert!(matches!(
            target_from_invite_with(&store, &json, "P").unwrap(),
            Target::Relay { pair_code: Some(c), .. } if c == "s3cr3t-pair-code"
        ));
        save_invite_with(&store, "dev.pao.invite.v2", "default", &json).unwrap();
        let saved = store.get("dev.pao.invite.v2", "default").unwrap().unwrap();
        assert!(!saved.contains("s3cr3t-pair-code"), "pair_code leaked into the KeyStore: {saved}");
        // The redacted invite still reconnects (paired device needs no code).
        match target_from_invite_with(&store, &saved, "P").unwrap() {
            Target::Relay { pair_code, .. } => assert_eq!(pair_code, None),
            Target::Direct { .. } => panic!("expected relay target"),
        }
        assert!(save_invite_with(&store, "s", "a", "not json").is_err());
    }

    #[test]
    fn target_from_invite_with_verifies_room_and_rejects_tampering() {
        let store = pao_vault::MemoryKeyStore::new();
        let host = pao_e2e::generate();
        let room = pao_e2e::room_of(&host.public);
        let valid = pao_e2e::Invite {
            relay: "wss://relay.example".into(),
            room: room.clone(),
            host_public: hex::encode(&host.public),
            code: "deadbeef".into(),
        };
        let valid_json = serde_json::to_string(&valid).unwrap();
        let target = target_from_invite_with(&store, &valid_json, "TestPhone").unwrap();
        match target {
            Target::Relay { relay, host_public, device, device_name, pair_code } => {
                assert_eq!(relay, "wss://relay.example");
                assert_eq!(host_public, host.public);
                assert_eq!(pao_e2e::room_of(&host_public), room);
                assert_eq!(device_name, "TestPhone");
                assert_eq!(pair_code.as_deref(), Some("deadbeef"));
                let persisted = device_keypair_with(&store, &room).unwrap();
                assert_eq!(device.public, persisted.public);
            }
            Target::Direct { .. } => panic!("expected relay target"),
        }

        let tampered = pao_e2e::Invite { room: "00000000000000000000000000000000".into(), ..valid.clone() };
        let err = match target_from_invite_with(&store, &serde_json::to_string(&tampered).unwrap(), "TestPhone") {
            Err(e) => e,
            Ok(_) => panic!("tampered room should fail"),
        };
        assert!(err.contains("room"), "unexpected error: {err}");

        let short_key = pao_e2e::Invite { host_public: "abcd".into(), ..valid };
        assert!(target_from_invite_with(&store, &serde_json::to_string(&short_key).unwrap(), "TestPhone").is_err());
    }
}

#[cfg(test)]
mod admin_tests {
    use super::*;

    #[test]
    fn workflows_audit_and_query_results() {
        let wf = Uuid::now_v7();
        let ev = |seq, body| {
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id: Uuid::now_v7(),
                at: 0,
                session_id: wf,
                task_id: None,
                body,
            }))
        };
        let spec = WorkflowSpec {
            name: "build".into(),
            workspace: "/w".into(),
            steps: vec![StepSpec {
                id: "a".into(),
                prompt: "p".into(),
                depends_on: vec![],
                isolate: false,
                timeout_secs: None,
                role_id: None,
                profile_id: None,
                model: None,
                agent: None,
            }],
            max_parallel: 1,
            budget_usd: None,
            model: None,
            agent: AgentKind::Mock,
            parent_session_id: None,
            batch_approved: false,
            office_room_id: None,
            office_task_id: None,
        };
        let mut st = State::default();
        st.apply(&ev(
            1,
            EventBody::WorkflowStarted {
                spec,
                parent_session_id: None,
                batch_approved: false,
                office_room_id: None,
                office_task_id: None,
            },
        ));
        st.apply(&ev(
            2,
            EventBody::WorkflowStepChanged {
                step_id: "a".into(),
                state: StepState::Done,
                role_id: None,
                step_title: None,
                summary: None,
                artifact_ids: vec![],
            },
        ));
        st.apply(&ev(3, EventBody::WorkflowFinished { ok: true, reason: None, summary: None, awaiting_review: false }));
        assert_eq!(st.workflows[0].steps, vec![("a".to_string(), StepState::Done)]);
        assert_eq!(st.workflows[0].finished, Some((true, None)));
        assert_eq!(st.audit.len(), 3);

        st.apply(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::Invite { json: "{}".into() },
        }));
        assert_eq!(st.admin.invite.as_deref(), Some("{}"));
        st.apply(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::Error { message: "no".into() },
        }));
        assert_eq!(st.admin.error.as_deref(), Some("no"));
    }
}

#[cfg(test)]
mod artifact_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn artifacts_follow_writes_screenshots_and_deletes() {
        let (s, t) = (Uuid::now_v7(), Uuid::now_v7());
        let ev = |seq, body| {
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id: Uuid::now_v7(),
                at: 0,
                session_id: s,
                task_id: Some(t),
                body,
            }))
        };
        let mut st = State::default();
        st.apply(&ev(
            1,
            EventBody::SessionCreated {
                agent: AgentKind::Mock,
                model: None,
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        st.apply(&ev(
            2,
            EventBody::ToolStarted {
                call_id: "a".into(),
                name: "Write".into(),
                input: json!({"file_path": "/w/r.md"}),
            },
        ));
        st.apply(&ev(
            3,
            EventBody::ToolStarted {
                call_id: "b".into(),
                name: "mcp__pao__browser_screenshot".into(),
                input: json!({}),
            },
        ));
        st.apply(&ev(
            4,
            EventBody::ToolFinished { call_id: "b".into(), ok: true, output: "/w/.pao-shots/1.png".into() },
        ));
        st.apply(&ev(
            5,
            EventBody::ToolStarted { call_id: "c".into(), name: "Edit".into(), input: json!({"file_path": "/w/r.md"}) },
        ));
        assert_eq!(st.session(s).unwrap().artifacts, [PathBuf::from("/w/.pao-shots/1.png"), PathBuf::from("/w/r.md")]);
        st.apply(&ev(6, EventBody::ArtifactDeleted { requested: "/w/r.md".into(), path: "/private/w/r.md".into() }));
        assert_eq!(st.session(s).unwrap().artifacts, [PathBuf::from("/w/.pao-shots/1.png")]);
    }

    #[test]
    fn route_attribution_tool_activity_workflow_plan_and_turn_metrics() {
        let (s, t1, t2) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let ev_at = |seq, at, task_id, body| {
            ClientEvent::Host(HostMsg::Event(Event { seq, id: Uuid::now_v7(), at, session_id: s, task_id, body }))
        };
        let mut st = State::default();
        st.apply(&ev_at(
            1,
            1_000,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some(AUTO_MODEL_ID.into()),
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        st.apply(&ev_at(2, 2_000, Some(t1), EventBody::TaskCreated { text: "설계해줘".into() }));
        let route = RouteAttributionWire {
            role_id: "architect".into(),
            role_label: "아키텍트".into(),
            tier: "high".into(),
            profile_id: "claude-cli".into(),
            model: "claude-opus-4-1".into(),
            mode: "auto".into(),
            activity: Some("구조 분석 중".into()),
            downgraded_from: None,
            cross_fallback_from: None,
        };
        st.apply(&ev_at(3, 2_050, Some(t1), EventBody::RouteAssigned { attribution: route.clone() }));
        st.apply(&ev_at(
            4,
            2_100,
            Some(t1),
            EventBody::ToolStarted {
                call_id: "c1".into(),
                name: "Read".into(),
                input: json!({"file_path": "/w/src/lib.rs"}),
            },
        ));
        assert_eq!(st.session(s).unwrap().active_tool.as_deref(), Some("Read 실행 중 (lib.rs)"));
        assert_eq!(st.session(s).unwrap().active_route.as_ref(), Some(&route));

        st.apply(&ev_at(
            5,
            2_250,
            Some(t1),
            EventBody::ToolFinished { call_id: "c1".into(), ok: true, output: "ok".into() },
        ));
        assert!(st.session(s).unwrap().active_tool.is_none());

        // Usage arriving before AgentMessage accumulates in pending_turn_tokens.
        st.apply(&ev_at(6, 2_400, Some(t1), EventBody::Usage { input_tokens: 100, output_tokens: 40, cost_usd: None }));
        st.apply(&ev_at(7, 3_500, Some(t1), EventBody::AgentMessage { text: "설계 완료".into() }));
        // Usage arriving after AgentMessage in the same turn adds to the same TurnMetrics.
        st.apply(&ev_at(
            8,
            3_600,
            Some(t1),
            EventBody::Usage { input_tokens: 50, output_tokens: 20, cost_usd: Some(0.12) },
        ));
        st.apply(&ev_at(9, 3_800, Some(t1), EventBody::TaskStateChanged { state: TaskState::Completed }));

        let sess = st.session(s).unwrap();
        let assistant_idx = sess.items.iter().position(|it| matches!(it, Item::Assistant(_))).unwrap();
        assert_eq!(sess.assistant_routes.get(&assistant_idx), Some(&route));
        assert_eq!(
            sess.assistant_metrics.get(&assistant_idx),
            Some(&TurnMetrics { elapsed_ms: Some(1_800), input_tokens: 150, output_tokens: 60 })
        );
        assert!(sess.active_route.is_none());
        assert!(sess.active_tool.is_none());
        assert!(sess.current_task_started_at.is_none());

        // Workflow plan proposal & resolution in turn 2.
        let step = PlannedStepWire {
            id: "s1".into(),
            role_id: "developer".into(),
            role_label: "개발자".into(),
            tier: "medium".into(),
            profile_id: "claude-cli".into(),
            model: "sonnet".into(),
            parallel_group: 0,
            summary: "모듈 구현".into(),
            depends_on: vec![],
        };
        st.apply(&ev_at(
            10,
            4_000,
            Some(t2),
            EventBody::WorkflowPlanProposed {
                plan_id: "plan-1".into(),
                title: "복합 작업 계획".into(),
                steps: vec![step.clone()],
                requires_confirmation: true,
                batch_approval_notice: None,
                representative_skill: None,
            },
        ));
        st.apply(&ev_at(
            11,
            4_100,
            Some(t2),
            EventBody::WorkflowPlanResolved { plan_id: "plan-1".into(), approved: true },
        ));
        assert!(st.session(s).unwrap().items.contains(&Item::WorkflowPlan {
            plan_id: "plan-1".into(),
            title: "복합 작업 계획".into(),
            steps: vec![step],
            requires_confirmation: true,
            resolution: Some(true),
            batch_approval_notice: None,
            representative_skill: None,
        }));
    }

    #[test]
    fn projects_welcome_is_owner_office_state_child_session_and_workflow_metadata() {
        let mut st = State::default();
        assert!(st.is_owner, "State::default should default is_owner to true");
        assert_eq!(st.office_access, OfficeAccessLevel::Off, "State::default should default office_access to Off");

        st.apply(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 10,
            is_owner: false,
            office_access: OfficeAccessLevel::Off,
            local_cli_control: false,
        }));
        assert!(!st.is_owner);
        assert_eq!(st.office_access, OfficeAccessLevel::Off);

        let parent_id = Uuid::now_v7();
        let child_id = Uuid::now_v7();
        let wf_id = Uuid::now_v7();
        let ev = |seq, session_id, body| {
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id: Uuid::now_v7(),
                at: 1_000,
                session_id,
                task_id: None,
                body,
            }))
        };

        st.apply(&ev(
            1,
            parent_id,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: Some("room-blog".into()),
            },
        ));
        st.apply(&ev(
            2,
            child_id,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: "/w".into(),
                parent_session_id: Some(parent_id),
                hidden_from_sidebar: true,
                office_room_id: Some("room-blog".into()),
            },
        ));
        let child = st.session(child_id).unwrap();
        assert_eq!(child.parent_session_id, Some(parent_id));
        assert!(child.hidden_from_sidebar);
        assert_eq!(child.office_room_id.as_deref(), Some("room-blog"));

        let spec = WorkflowSpec {
            name: "blog-pipeline".into(),
            workspace: "/w".into(),
            steps: vec![StepSpec {
                id: "draft".into(),
                prompt: "write".into(),
                depends_on: vec![],
                isolate: false,
                timeout_secs: None,
                role_id: Some("writer".into()),
                profile_id: None,
                model: None,
                agent: None,
            }],
            max_parallel: 2,
            budget_usd: None,
            model: None,
            agent: AgentKind::Claude,
            parent_session_id: Some(parent_id),
            batch_approved: true,
            office_room_id: Some("room-blog".into()),
            office_task_id: Some("task-1".into()),
        };
        st.apply(&ev(
            3,
            wf_id,
            EventBody::WorkflowStarted {
                spec,
                parent_session_id: Some(parent_id),
                batch_approved: true,
                office_room_id: Some("room-blog".into()),
                office_task_id: Some("task-1".into()),
            },
        ));
        st.apply(&ev(
            4,
            wf_id,
            EventBody::WorkflowStepChanged {
                step_id: "draft".into(),
                state: StepState::Done,
                role_id: Some("writer".into()),
                step_title: Some("초안 작성".into()),
                summary: Some("본문 1,200자 작성 완료".into()),
                artifact_ids: vec!["draft.md".into()],
            },
        ));
        st.apply(&ev(
            5,
            wf_id,
            EventBody::WorkflowFinished {
                ok: true,
                reason: None,
                summary: Some("검토 준비 완료".into()),
                awaiting_review: true,
            },
        ));

        let wf = &st.workflows[0];
        assert_eq!(wf.parent_session_id, Some(parent_id));
        assert!(wf.batch_approved);
        assert_eq!(wf.office_room_id.as_deref(), Some("room-blog"));
        assert_eq!(wf.office_task_id.as_deref(), Some("task-1"));
        assert_eq!(wf.summary.as_deref(), Some("검토 준비 완료"));
        assert!(wf.awaiting_review);
        let meta = wf.step_meta.get("draft").unwrap();
        assert_eq!(meta.role_id.as_deref(), Some("writer"));
        assert_eq!(meta.step_title.as_deref(), Some("초안 작성"));
        assert_eq!(meta.summary.as_deref(), Some("본문 1,200자 작성 완료"));
        assert_eq!(meta.artifact_ids, vec!["draft.md".to_string()]);

        // While office_access == Off (non-owner), OfficeState query/events MUST be ignored (F-04).
        let snap = OfficeSnapshotWire { total_pending_review: 2, ..Default::default() };
        st.apply(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::OfficeState { snapshot: snap.clone() },
        }));
        assert_eq!(st.office.total_pending_review, 0);

        let updated = OfficeSnapshotWire { total_pending_review: 4, ..Default::default() };
        st.apply(&ev(6, Uuid::nil(), EventBody::OfficeStateUpdated { snapshot: updated.clone() }));
        assert_eq!(st.office.total_pending_review, 0);

        // Live seq == 0 DeviceOfficeAccessChanged grants ReadOnly, enabling OfficeState projection without audit bloat.
        st.apply(&ev(
            0,
            Uuid::nil(),
            EventBody::DeviceOfficeAccessChanged { device_id: "dev-1".into(), access: OfficeAccessLevel::ReadOnly },
        ));
        assert_eq!(st.office_access, OfficeAccessLevel::ReadOnly);

        st.apply(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::OfficeState { snapshot: snap },
        }));
        assert_eq!(st.office.total_pending_review, 2);

        st.apply(&ev(0, Uuid::nil(), EventBody::OfficeStateUpdated { snapshot: updated }));
        assert_eq!(st.office.total_pending_review, 4);
        assert!(!st.audit.iter().any(|e| matches!(e.body, EventBody::OfficeStateUpdated { .. })));

        // Revoking to Off wipes cached office state immediately.
        st.apply(&ev(
            0,
            Uuid::nil(),
            EventBody::DeviceOfficeAccessChanged { device_id: "dev-1".into(), access: OfficeAccessLevel::Off },
        ));
        assert_eq!(st.office_access, OfficeAccessLevel::Off);
        assert_eq!(st.office, OfficeSnapshotWire::default());

        // Owner Welcome always normalizes office_access to Manage even if wire value is Off.
        st.apply(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 11,
            is_owner: true,
            office_access: OfficeAccessLevel::Off,
            local_cli_control: false,
        }));
        assert!(st.is_owner);
        assert_eq!(st.office_access, OfficeAccessLevel::Manage);
    }
}
