//! Live view of the agent's work tab (`UX-10@1`): one long-lived `ego-browser nodejs`
//! process captures JPEG frames while a viewer has the browser view open. Frames only
//! pass through memory to the caller; nothing is written to disk or sent to a model.

use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::sync::mpsc;

/// Frame period: 250 ms ≈ 4 frames/s (`UX-10@1`: 3~5 per second).
const PERIOD_MS: u64 = 250;
/// Frames are scaled down to this CSS width (≈100 KB base64 per frame at JPEG q55).
const MAX_WIDTH: u32 = 960;

/// A frame line is ~100–200 KB; anything past this is not ego talking.
const MAX_LINE: u64 = 2 << 20;

/// Task space name ego-browser uses for a PAO session (shared by the MCP server and live view).
/// The full id: a UUIDv7 prefix is only its millisecond timestamp, so two sessions created in
/// the same millisecond would share a space (and a device could watch the other's tab).
pub fn space_name(session_id: &str) -> String {
    format!("pao {session_id}")
}

#[derive(Debug, Clone, PartialEq)]
pub enum LiveFrame {
    Frame {
        space: String,
        title: String,
        url: String,
        jpeg_base64: String,
    },
    /// No agent work tab among `spaces` right now.
    Idle,
}

/// Captures until the receiver or the future is dropped (the child is killed on drop and the
/// script exits once its socket closes). Only agent-controlled task spaces named in `spaces`
/// are watched; the newest one wins.
///
/// ego buffers a script's console output until it exits, so frames come back over a
/// loopback socket instead, opened with a one-time token.
pub async fn capture(bin: &Path, spaces: &[String], tx: mpsc::Sender<LiveFrame>) -> Result<(), String> {
    let err = |e: std::io::Error| e.to_string();
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(err)?;
    let port = listener.local_addr().map_err(err)?.port();
    let token = uuid::Uuid::new_v4().simple().to_string();
    let mut child = Command::new(bin)
        .arg("nodejs")
        .arg("-e")
        .arg(script(spaces, port, &token))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot start ego-browser ({}): {e}", bin.display()))?;
    let (sock, _) = tokio::select! {
        a = tokio::time::timeout(Duration::from_secs(10), listener.accept()) => {
            a.map_err(|_| "ego-browser live view did not connect".to_string())?.map_err(err)?
        }
        s = child.wait() => return Err(format!("ego-browser live view exited: {s:?}")),
    };
    drop(listener);
    let mut sock = BufReader::new(sock);
    let mut line = Vec::new();
    let first = tokio::time::timeout(Duration::from_secs(5), read_line(&mut sock, &mut line)).await;
    if !matches!(first, Ok(Ok(true))) || line.trim_ascii() != token.as_bytes() {
        return Err("ego-browser live view sent a bad token".into());
    }
    while read_line(&mut sock, &mut line).await.map_err(err)? {
        let Some(frame) = parse(&String::from_utf8_lossy(&line)) else { continue };
        // A slow viewer drops frames instead of queueing them.
        if let Err(mpsc::error::TrySendError::Closed(_)) = tx.try_send(frame) {
            return Ok(());
        }
    }
    Err("ego-browser live view exited".into())
}

/// One `\n`-terminated line of at most `MAX_LINE` bytes; `false` at end of stream.
async fn read_line<R: AsyncBufRead + Unpin>(r: &mut R, buf: &mut Vec<u8>) -> std::io::Result<bool> {
    buf.clear();
    let n = (&mut *r).take(MAX_LINE).read_until(b'\n', buf).await?;
    if n as u64 == MAX_LINE && buf.last() != Some(&b'\n') {
        return Err(std::io::Error::other("live view line too long"));
    }
    Ok(n > 0)
}

fn parse(line: &str) -> Option<LiveFrame> {
    if line.trim() == "@@IDLE" {
        return Some(LiveFrame::Idle);
    }
    let v: Value = serde_json::from_str(line.strip_prefix("@@FRAME ")?).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    Some(LiveFrame::Frame { space: s("space"), title: s("title"), url: s("url"), jpeg_base64: s("data") })
}

/// Read-only: lists spaces, attaches only to ones still under agent control, and captures
/// with `Page.captureScreenshot` (Q-01: ego blocks the screencast ack, so a screencast stalls).
fn script(spaces: &[String], port: u16, token: &str) -> String {
    format!(
        r#"const NAMES = {names};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const sock = (await import("node:net")).connect({port}, "127.0.0.1");
await new Promise((r, j) => {{ sock.once("connect", r); sock.once("error", j); }});
let open = true;
sock.on("close", () => {{ open = false; }});
sock.on("error", () => {{ open = false; }});
const emit = (line) => sock.write(line + "\n");
emit({token});
let id = null, page = null, meta = null, listedAt = 0;
while (open) {{
  const started = Date.now();
  try {{
    if (!page || started - listedAt > 2000) {{
      listedAt = started;
      const entry = (await listTaskSpaces())
        .filter((s) => s.createdBy === "agent" && s.ownership === "agent" && NAMES.includes(s.name))
        .sort((a, b) => b.id - a.id)[0];
      if (!entry) {{ id = null; page = null; emit("@@IDLE"); await sleep(1000); continue; }}
      if (entry.id !== id || !page) {{ id = entry.id; page = (await (await taskSpace(entry.id)).pages())[0] ?? null; }}
      if (!page) {{ emit("@@IDLE"); await sleep(1000); continue; }}
      const vp = (await page.cdp("Page.getLayoutMetrics")).cssVisualViewport;
      meta = {{ space: entry.name, title: await page.title(), url: await page.url(), vp }};
    }}
    const {{ vp }} = meta;
    const shot = await page.cdp("Page.captureScreenshot", {{
      format: "jpeg", quality: 55, optimizeForSpeed: true,
      clip: {{ x: vp.pageX, y: vp.pageY, width: vp.clientWidth, height: vp.clientHeight, scale: Math.min(1, {width} / vp.clientWidth) }},
    }});
    emit("@@FRAME " + JSON.stringify({{ space: meta.space, title: meta.title, url: meta.url, data: shot.data }}));
  }} catch {{
    page = null;
  }}
  await sleep(Math.max(0, {period} - (Date.now() - started)));
}}
sock.destroy();
"#,
        names = json!(spaces),
        token = json!(token),
        width = MAX_WIDTH,
        period = PERIOD_MS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_names_enter_the_script_only_as_json() {
        let evil = r#""]; require("fs"); ["#.to_string();
        let s = script(std::slice::from_ref(&evil), 1, "t");
        assert!(s.contains(&json!([evil]).to_string()));
        assert!(!s.contains(r#"[""]; require"#));
    }

    #[test]
    fn parses_frames_and_idle_and_ignores_noise() {
        assert_eq!(parse("@@IDLE"), Some(LiveFrame::Idle));
        assert_eq!(
            parse(r#"@@FRAME {"space":"pao 1","title":"T","url":"https://a","data":"AAAA"}"#),
            Some(LiveFrame::Frame {
                space: "pao 1".into(),
                title: "T".into(),
                url: "https://a".into(),
                jpeg_base64: "AAAA".into()
            })
        );
        assert_eq!(parse("[ego-browser:notice] update"), None);
        assert_eq!(parse("@@FRAME not json"), None);
    }

    #[tokio::test]
    async fn read_line_caps_length_and_reports_eof() {
        let mut buf = Vec::new();
        let mut ok = BufReader::new(&b"a\nb"[..]);
        assert!(read_line(&mut ok, &mut buf).await.unwrap());
        assert_eq!(buf, b"a\n");
        assert!(read_line(&mut ok, &mut buf).await.unwrap());
        assert!(!read_line(&mut ok, &mut buf).await.unwrap());
        let big = vec![b'x'; MAX_LINE as usize + 1];
        assert!(read_line(&mut BufReader::new(&big[..]), &mut buf).await.is_err());
    }

    #[test]
    fn space_name_matches_the_mcp_session_naming() {
        let a = "01a246ae-003c-7000-8000-000000000001";
        let b = "01a246ae-003c-7000-8000-000000000002";
        assert_eq!(space_name(a), format!("pao {a}"));
        assert_ne!(space_name(a), space_name(b), "same-millisecond sessions must not share a space");
    }
}
