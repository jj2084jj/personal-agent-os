//! Relay bridge: the host dials out to the relay, terminates each device's Noise
//! channel, authorizes the device, and forwards plaintext to the host's own local
//! WebSocket (so the gateway logic is identical for local and remote clients).
//! The device's Hello carries no token; the bridge fills in the local one after
//! the device key has been checked.

use crate::server::{DeviceIdentity, DeviceSessions};
use futures_util::{SinkExt, StreamExt};
use pao_e2e::Keypair;
use pao_protocol::ClientMsg;
use pao_relay::{CLOSE, DATA, OPEN, header, parse};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone)]
pub struct BridgeConfig {
    pub relay_url: String,
    pub host: Keypair,
    pub data_dir: PathBuf,
    pub local_ws: String,
    pub token: String,
}

/// Runs forever, reconnecting to the relay with backoff.
pub async fn run(cfg: BridgeConfig) {
    run_with_sessions(cfg, None).await;
}

/// Runs forever, reconnecting to the relay with backoff. When `device_sessions`
/// is provided, each authorized device connection receives a unique ephemeral
/// token bound to its [`DeviceIdentity`] (falling back to `cfg.token` if `None`).
pub async fn run_with_sessions(cfg: BridgeConfig, device_sessions: Option<DeviceSessions>) {
    let mut backoff = Duration::from_millis(500);
    loop {
        match session(&cfg, device_sessions.as_ref()).await {
            Ok(()) => backoff = Duration::from_millis(500),
            Err(e) => tracing::warn!("relay: {e}"),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

async fn session(cfg: &BridgeConfig, device_sessions: Option<&DeviceSessions>) -> anyhow::Result<()> {
    let url = format!("{}/host/{}", cfg.relay_url.trim_end_matches('/'), pao_e2e::room_of(&cfg.host.public));
    let (ws, _) = tokio_tungstenite::connect_async(&url).await?;
    tracing::info!("relay connected: {url}");
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let writer = tokio::spawn(async move {
        while let Some(f) = out_rx.recv().await {
            if sink.send(Message::Binary(f.into())).await.is_err() {
                break;
            }
        }
    });
    let mut conns: HashMap<u64, mpsc::UnboundedSender<Vec<u8>>> = HashMap::new();
    while let Some(Ok(m)) = stream.next().await {
        let Message::Binary(f) = m else { continue };
        let Some((kind, id, payload)) = parse(&f) else { continue };
        match kind {
            OPEN => {
                let (tx, rx) = mpsc::unbounded_channel();
                conns.insert(id, tx);
                tokio::spawn(device(cfg.clone(), device_sessions.cloned(), id, rx, out_tx.clone()));
            }
            DATA => {
                if let Some(tx) = conns.get(&id) {
                    let _ = tx.send(payload.to_vec());
                }
            }
            CLOSE => {
                conns.remove(&id);
            }
            _ => {}
        }
    }
    writer.abort();
    Ok(())
}

fn data(id: u64, payload: &[u8]) -> Vec<u8> {
    let mut f = header(DATA, id);
    f.extend_from_slice(payload);
    f
}

struct SessionGuard {
    sessions: DeviceSessions,
    token: String,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.sessions.write().unwrap_or_else(|e| e.into_inner()).remove(&self.token);
    }
}

async fn device(
    cfg: BridgeConfig,
    device_sessions: Option<DeviceSessions>,
    id: u64,
    mut rx: mpsc::UnboundedReceiver<Vec<u8>>,
    out: mpsc::UnboundedSender<Vec<u8>>,
) {
    let result = device_inner(&cfg, device_sessions.as_ref(), id, &mut rx, &out).await;
    if let Err(e) = result {
        tracing::info!("device conn {id}: {e}");
    }
    let _ = out.send(header(CLOSE, id));
}

async fn device_inner(
    cfg: &BridgeConfig,
    device_sessions: Option<&DeviceSessions>,
    id: u64,
    rx: &mut mpsc::UnboundedReceiver<Vec<u8>>,
    out: &mpsc::UnboundedSender<Vec<u8>>,
) -> anyhow::Result<()> {
    let first = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await?.ok_or(anyhow::anyhow!("closed"))?;
    let (hs, device_public, hello) = pao_e2e::host_accept(&cfg.host, &first)?;
    let auth = crate::devices::authorize(&cfg.data_dir, &device_public, &hello);
    let (reply, chan) = pao_e2e::host_reply(hs, auth.as_ref().map(|_| ()).map_err(Clone::clone))?;
    out.send(data(id, &reply))?;
    let device = auth.map_err(anyhow::Error::msg)?;
    let (mut seal, mut open) = chan.expect("accepted");
    tracing::info!("device connected: {} ({})", device.name, device.id);

    let (session_token, _session_guard) = match device_sessions {
        Some(sessions) => {
            let token = uuid::Uuid::new_v4().simple().to_string();
            let identity = DeviceIdentity { id: device.id.clone(), name: device.name.clone() };
            sessions.write().unwrap_or_else(|e| e.into_inner()).insert(token.clone(), identity);
            (token.clone(), Some(SessionGuard { sessions: sessions.clone(), token }))
        }
        None => (cfg.token.clone(), None),
    };

    let (local, _) = tokio_tungstenite::connect_async(&cfg.local_ws).await?;
    let (mut local_tx, mut local_rx) = local.split();
    let mut revoke_check = tokio::time::interval(Duration::from_secs(3));
    loop {
        tokio::select! {
            f = rx.recv() => {
                let Some(f) = f else { return Ok(()) };
                let Some(text) = open.open(&f)? else { continue };
                let text = match serde_json::from_str::<ClientMsg>(&text) {
                    Ok(ClientMsg::Hello { protocol, min_protocol, resume_from, .. }) => serde_json::to_string(
                        &ClientMsg::Hello { protocol, min_protocol, token: session_token.clone(), resume_from },
                    )?,
                    _ => text,
                };
                local_tx.send(Message::Text(text.into())).await?;
            }
            m = local_rx.next() => {
                let Some(Ok(Message::Text(t))) = m else { return Ok(()) };
                for frame in seal.seal(t.as_str())? {
                    out.send(data(id, &frame))?;
                }
            }
            _ = revoke_check.tick() => {
                if !crate::devices::is_paired(&cfg.data_dir, &device_public) {
                    anyhow::bail!("device {} revoked", device.id);
                }
            }
        }
    }
}
