//! iOS app. Connects to the host through the relay, end-to-end encrypted. The
//! invite comes from (in order): the iPhone Keychain (saved after the first
//! successful pairing), a build-time `PAO_INVITE`, or the onboarding screen
//! (paste the invite copied on the Mac). The device key also lives in the Keychain.

/// Default workspace sent by iOS/remote device clients (`Role::Device`).
/// Empty path tells `pao-host` to assign `device-workspaces/<device_id>` automatically.
#[cfg(any(target_os = "ios", test))]
fn default_device_workspace(configured: Option<&str>) -> String {
    match configured.map(str::trim) {
        Some(path) if !path.is_empty() && !path.starts_with('/') => path.to_string(),
        _ => String::new(),
    }
}
/// Trims whitespace/newlines and strips accidental matching surrounding quotes
/// (e.g., from shell snippets or iPhone clipboard copy/paste).
#[cfg(any(target_os = "ios", test))]
fn sanitize_invite(raw: &str) -> &str {
    let mut s = raw.trim();
    loop {
        let next = s
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .or_else(|| s.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
            .or_else(|| s.strip_prefix('\u{201c}').and_then(|t| t.strip_suffix('\u{201d}')))
            .or_else(|| s.strip_prefix('\u{2018}').and_then(|t| t.strip_suffix('\u{2019}')))
            .or_else(|| s.strip_prefix('`').and_then(|t| t.strip_suffix('`')));
        match next {
            Some(inner) => s = inner.trim(),
            None => return s,
        }
    }
}

#[cfg(target_os = "ios")]
fn main() {
    use gpui::WindowOptions;
    use pao_vault::KeyStore;

    const BAKED_INVITE: Option<&str> = option_env!("PAO_INVITE");
    const WORKSPACE: Option<&str> = option_env!("PAO_WORKSPACE");
    const INVITE_SERVICE: &str = "dev.pao.invite.v2";

    let rt: &'static tokio::runtime::Runtime = Box::leak(Box::new(
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio"),
    ));
    let store = pao_vault::AppleKeychainStore;
    let connect = move |invite: &str| {
        let cleaned = sanitize_invite(invite);
        if cleaned.is_empty() {
            return Err("invite is empty".to_string());
        }
        let target = pao_client::target_from_invite_with(&store, cleaned, "iPhone")?;
        // Remember the host so the next launch connects directly (the one-time code
        // inside is spent; a paired device needs none).
        // `save_invite_with` strips the one-time pair code before it touches the Keychain.
        pao_client::save_invite_with(&store, INVITE_SERVICE, "default", cleaned)?;
        Ok(pao_client::Connection::spawn_target(rt.handle(), target))
    };

    let initial = match store.get(INVITE_SERVICE, "default") {
        Ok(Some(mut saved)) if !sanitize_invite(&saved).is_empty() => {
            let res = connect(&saved);
            pao_vault::zeroize_string(&mut saved);
            match res {
                Ok(conn) => Some(conn),
                Err(err) => {
                    eprintln!("saved invite failed ({err}); falling back to onboarding");
                    // Clear corrupted invite JSON so future launches don't retry it,
                    // while preserving the entry on transient Keychain access errors.
                    if err.starts_with("invite") {
                        let _ = store.set(INVITE_SERVICE, "default", "");
                    }
                    BAKED_INVITE.and_then(|i| connect(i).ok())
                }
            }
        }
        Ok(saved) => {
            if let Some(mut s) = saved {
                pao_vault::zeroize_string(&mut s);
            }
            BAKED_INVITE.and_then(|i| connect(i).ok())
        }
        Err(err) => {
            eprintln!("could not read saved invite from Keychain ({err})");
            BAKED_INVITE.and_then(|i| connect(i).ok())
        }
    };

    gpui_platform::application().run(move |cx| {
        pao_ui::open(
            cx,
            WindowOptions::default(),
            initial,
            Some(Box::new(connect)),
            default_device_workspace(WORKSPACE),
        );
        cx.activate(true);
    });
}

#[cfg(not(target_os = "ios"))]
fn main() {
    eprintln!("Build for iOS: scripts/ios-sim.sh or scripts/ios-device.sh");
}

#[cfg(test)]
mod tests {
    use super::{default_device_workspace, sanitize_invite};

    #[test]
    fn default_device_workspace_avoids_forbidden_absolute_paths() {
        assert_eq!(default_device_workspace(None), "");
        assert_eq!(default_device_workspace(Some("/")), "");
        assert_eq!(default_device_workspace(Some("/Users/joeun/Desktop/work")), "");
        assert_eq!(default_device_workspace(Some("  ")), "");
        assert_eq!(default_device_workspace(Some("work")), "work");
        assert_eq!(default_device_workspace(Some(" blog/drafts ")), "blog/drafts");
    }

    #[test]
    fn sanitize_invite_trims_whitespace_and_surrounding_quotes() {
        let raw = r#"{"relay":"wss://r","room":"aa","host_public":"bb","code":"cc"}"#;
        assert_eq!(sanitize_invite(raw), raw);
        assert_eq!(sanitize_invite(&format!("  \n\t{raw}\r\n  ")), raw);
        assert_eq!(sanitize_invite(&format!("'{raw}'")), raw);
        assert_eq!(sanitize_invite(&format!("\"{raw}\"")), raw);
        assert_eq!(sanitize_invite(&format!("  \u{201c} {raw} \u{201d}\n")), raw);
        assert_eq!(sanitize_invite(&format!("`{raw}`")), raw);
        assert_eq!(sanitize_invite("   \n\t  "), "");
        assert_eq!(sanitize_invite("\"\""), "");
    }
}
