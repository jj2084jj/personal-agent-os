//! Relay: forwards opaque (Noise-encrypted) frames between one host and its devices.
//! It never sees plaintext or keys. Rooms are named by a prefix of the host's public
//! key. Frames to/from the host carry a header: [kind: 0 data | 1 open | 2 close][conn id: u64 BE].

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::{Router, routing::get};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub const DATA: u8 = 0;
pub const OPEN: u8 = 1;
pub const CLOSE: u8 = 2;
pub const MAX_FRAME: usize = 70_000;
const MAX_CLIENTS: usize = 16;

pub fn header(kind: u8, conn: u64) -> Vec<u8> {
    let mut h = vec![kind];
    h.extend_from_slice(&conn.to_be_bytes());
    h
}

pub fn parse(frame: &[u8]) -> Option<(u8, u64, &[u8])> {
    let kind = *frame.first()?;
    let id = u64::from_be_bytes(frame.get(1..9)?.try_into().ok()?);
    Some((kind, id, &frame[9..]))
}

struct Room {
    host: mpsc::UnboundedSender<Vec<u8>>,
    clients: HashMap<u64, mpsc::UnboundedSender<Vec<u8>>>,
}

#[derive(Default)]
struct Relay {
    rooms: Mutex<HashMap<String, Room>>,
    next: AtomicU64,
    /// Test hook: every frame that passes through.
    tap: Option<mpsc::UnboundedSender<Vec<u8>>>,
}

pub async fn serve(
    listener: tokio::net::TcpListener,
    tap: Option<mpsc::UnboundedSender<Vec<u8>>>,
) -> std::io::Result<()> {
    let relay = Arc::new(Relay { tap, ..Default::default() });
    let app =
        Router::new().route("/host/{room}", get(host_ws)).route("/client/{room}", get(client_ws)).with_state(relay);
    axum::serve(listener, app).await
}

fn room_ok(room: &str) -> bool {
    room.len() == 32 && room.chars().all(|c| c.is_ascii_hexdigit())
}

async fn host_ws(ws: WebSocketUpgrade, Path(room): Path<String>, State(r): State<Arc<Relay>>) -> Response {
    if !room_ok(&room) {
        return (axum::http::StatusCode::BAD_REQUEST, "bad room").into_response();
    }
    ws.max_message_size(MAX_FRAME).on_upgrade(move |s| host_conn(s, room, r))
}

async fn client_ws(ws: WebSocketUpgrade, Path(room): Path<String>, State(r): State<Arc<Relay>>) -> Response {
    if !room_ok(&room) {
        return (axum::http::StatusCode::BAD_REQUEST, "bad room").into_response();
    }
    ws.max_message_size(MAX_FRAME).on_upgrade(move |s| client_conn(s, room, r))
}

async fn host_conn(socket: WebSocket, room: String, r: Arc<Relay>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    {
        let mut rooms = r.rooms.lock().unwrap();
        // ponytail: first host wins. A squatter can only deny service: without the
        // host's private key it can't complete a handshake. Add host proof-of-key if needed.
        if rooms.contains_key(&room) {
            return;
        }
        rooms.insert(room.clone(), Room { host: tx, clients: HashMap::new() });
    }
    let (mut sink, mut stream) = socket.split();
    let writer = tokio::spawn(async move {
        while let Some(f) = rx.recv().await {
            if sink.send(Message::Binary(f.into())).await.is_err() {
                break;
            }
        }
    });
    while let Some(Ok(Message::Binary(f))) = stream.next().await {
        if let Some(tap) = &r.tap {
            let _ = tap.send(f.to_vec());
        }
        let Some((kind, id, payload)) = parse(&f) else { continue };
        let rooms = r.rooms.lock().unwrap();
        let Some(client) = rooms.get(&room).and_then(|rm| rm.clients.get(&id)) else { continue };
        match kind {
            DATA => {
                let _ = client.send(payload.to_vec());
            }
            CLOSE => {
                let _ = client.send(vec![]); // empty = close
            }
            _ => {}
        }
    }
    writer.abort();
    // Host gone: drop the room; clients see their channel close.
    r.rooms.lock().unwrap().remove(&room);
}

async fn client_conn(socket: WebSocket, room: String, r: Arc<Relay>) {
    let id = r.next.fetch_add(1, Ordering::Relaxed) + 1;
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let host = {
        let mut rooms = r.rooms.lock().unwrap();
        let Some(rm) = rooms.get_mut(&room) else { return };
        if rm.clients.len() >= MAX_CLIENTS {
            return;
        }
        rm.clients.insert(id, tx);
        rm.host.clone()
    };
    let _ = host.send(header(OPEN, id));
    let (mut sink, mut stream) = socket.split();
    let writer = tokio::spawn(async move {
        while let Some(f) = rx.recv().await {
            if f.is_empty() || sink.send(Message::Binary(f.into())).await.is_err() {
                break;
            }
        }
        let _ = sink.send(Message::Close(None)).await;
    });
    while let Some(Ok(m)) = stream.next().await {
        let Message::Binary(f) = m else { continue };
        if let Some(tap) = &r.tap {
            let _ = tap.send(f.to_vec());
        }
        let mut out = header(DATA, id);
        out.extend_from_slice(&f);
        if host.send(out).is_err() {
            break;
        }
    }
    writer.abort();
    let _ = host.send(header(CLOSE, id));
    if let Some(rm) = r.rooms.lock().unwrap().get_mut(&room) {
        rm.clients.remove(&id);
    }
}
