//! Desktop app: connects to the local host (token) or a relay (PAO_INVITE) and
//! opens the shared chat UI.

use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use std::path::PathBuf;

fn default_workspace(home: &std::path::Path, configured: Option<String>, is_remote_invite: bool) -> String {
    if let Some(ws) = configured {
        let trimmed = ws.trim();
        if !trimmed.is_empty() && (!is_remote_invite || !trimmed.starts_with('/')) {
            return trimmed.to_string();
        }
    }
    if is_remote_invite { String::new() } else { home.join("Desktop/work").display().to_string() }
}

fn main() {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let pao_home = pao_client::pao_home().unwrap_or_default();
    let invite = std::env::var("PAO_INVITE").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut token = match std::fs::read_to_string(pao_home.join("token")) {
        Ok(t) => t.trim().to_string(),
        Err(_) if invite.is_some() => String::new(),
        Err(e) => {
            eprintln!("cannot read {}: {e}\nstart the host first: pao-host serve", pao_home.join("token").display());
            std::process::exit(1);
        }
    };
    let addr = std::env::var("PAO_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());
    let default_ws = default_workspace(&home, std::env::var("PAO_WORKSPACE").ok(), invite.is_some());

    // The network runs on Tokio; GPUI has its own executor. Channels bridge them.
    // Leaked: it must outlive `run`'s closure, which GPUI drops right after launch.
    let rt: &'static tokio::runtime::Runtime = Box::leak(Box::new(
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio"),
    ));
    // PAO_INVITE (the pairing QR's JSON) → connect through the relay, end-to-end encrypted.
    let target = match invite {
        Some(mut invite) => {
            pao_client::zeroize_string(&mut token);
            let res = pao_client::target_from_invite(&invite, "Mac desktop");
            pao_client::zeroize_string(&mut invite);
            res.unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            })
        }
        None => pao_client::Target::Direct { url: format!("ws://{addr}/ws"), token },
    };
    let (conn, events) = pao_client::Connection::spawn_target(rt.handle(), target);

    gpui_platform::application().run(move |cx: &mut App| {
        // PAO_WINDOW_SIZE=WxH (e.g. 390x1800) — check phone-width layout on the Mac.
        let (w, h) = std::env::var("PAO_WINDOW_SIZE")
            .ok()
            .and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))))
            .unwrap_or((1100., 760.));
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Personal Agent OS".into()), ..Default::default() }),
            ..Default::default()
        };
        let window = pao_ui::open(cx, options, Some((conn, events)), None, default_ws);
        let _ = &window; // used by the snapshot feature
        #[cfg(feature = "snapshot")]
        if let Some(path) = std::env::var_os("PAO_SNAPSHOT") {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
                if let Ok(theme) = std::env::var("PAO_SNAPSHOT_THEME") {
                    let _ = window.update(cx, |app, window, cx| app.set_appearance_by_name(&theme, window, cx));
                }
                if let Ok(view) = std::env::var("PAO_SNAPSHOT_VIEW") {
                    let _ = window.update(cx, |app, _, cx| app.show(&view, cx));
                }
                if let Ok(draft) = std::env::var("PAO_SNAPSHOT_DRAFT") {
                    let _ = window.update(cx, |app, window, cx| app.set_draft(&draft, window, cx));
                }
                cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
                let _ = window.update(cx, |_, window, _| match window.render_to_image() {
                    Ok(img) => println!("snapshot: {:?}", img.save(&path)),
                    Err(e) => println!("snapshot failed: {e}"),
                });
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::default_workspace;
    use std::path::Path;

    #[test]
    fn remote_invite_defaults_to_empty_device_workspace() {
        let home = Path::new("/Users/test");
        assert_eq!(default_workspace(home, None, false), "/Users/test/Desktop/work");
        assert_eq!(default_workspace(home, None, true), "");
        assert_eq!(default_workspace(home, Some("/Users/test/Desktop/work".into()), true), "");
        assert_eq!(default_workspace(home, Some("notes".into()), true), "notes");
        assert_eq!(default_workspace(home, Some("/tmp/custom".into()), false), "/tmp/custom");
    }
}
