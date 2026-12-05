//! Per-connection browser live view (`UX-10@1`). Runs only while the connection watches;
//! frames go straight to that socket and are never stored, logged, or given to a model.

use crate::engine::{EngineHandle, OwnershipScope};
use pao_browser::live::{LiveFrame, capture};
use pao_protocol::HostMsg;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Stops capturing when dropped (view closed, unwatch, or connection gone).
pub(crate) struct Watch {
    task: JoinHandle<()>,
    pub(crate) frames: mpsc::Receiver<HostMsg>,
    /// Set by the client's `BrowserFrameAck`; a frame is sent only while set.
    ready: Arc<AtomicBool>,
}

impl Watch {
    pub(crate) fn ack(&self) {
        self.ready.store(true, Ordering::Relaxed);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) fn start(engine: EngineHandle, ego_bin: Option<PathBuf>, scope: OwnershipScope) -> Watch {
    let (tx, frames) = mpsc::channel(2);
    let ready = Arc::new(AtomicBool::new(true));
    let can_send = ready.clone();
    let task = tokio::spawn(async move {
        let Some(ego) = ego_bin else {
            let _ = tx.send(HostMsg::BrowserIdle).await;
            return;
        };
        loop {
            let spaces = engine.browser_spaces(&scope);
            let names: Vec<String> = spaces.keys().cloned().collect();
            let (ftx, mut frx) = mpsc::channel(2);
            let cap = capture(&ego, &names, ftx);
            tokio::pin!(cap);
            // New sessions change which spaces this scope may see; restart the script then.
            let mut recheck = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    res = &mut cap => {
                        if let Err(e) = res {
                            tracing::debug!("live view: {e}");
                        }
                        if tx.send(HostMsg::BrowserIdle).await.is_err() { return }
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        break;
                    }
                    Some(f) = frx.recv() => {
                        let msg = match f {
                            LiveFrame::Idle => HostMsg::BrowserIdle,
                            LiveFrame::Frame { space, title, url, jpeg_base64 } => {
                                let Some(&session_id) = spaces.get(&space) else { continue };
                                // The previous frame isn't acked yet: drop this one.
                                if !can_send.swap(false, Ordering::Relaxed) { continue }
                                HostMsg::BrowserFrame { session_id, title, url, jpeg_base64 }
                            }
                        };
                        if tx.send(msg).await.is_err() { return }
                    }
                    _ = recheck.tick() => if engine.browser_spaces(&scope) != spaces { break },
                }
            }
        }
    });
    Watch { task, frames, ready }
}

pub(crate) type Spaces = BTreeMap<String, pao_protocol::SessionId>;
