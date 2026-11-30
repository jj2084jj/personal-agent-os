//! iOS app. Connects to the host through the relay, end-to-end encrypted. The
//! invite comes from (in order): the iPhone Keychain (saved after the first
//! successful pairing), a build-time `PAO_INVITE`, or the onboarding screen
//! (paste the invite copied on the Mac). The device key also lives in the Keychain.

#[cfg(target_os = "ios")]
fn main() {
    use gpui::WindowOptions;

    const BAKED_INVITE: Option<&str> = option_env!("PAO_INVITE");
    const WORKSPACE: Option<&str> = option_env!("PAO_WORKSPACE");
    const INVITE_SERVICE: &str = "dev.pao.invite";

    let rt: &'static tokio::runtime::Runtime = Box::leak(Box::new(
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio"),
    ));
    let connect = move |invite: &str| {
        let target = pao_client::target_from_invite(invite, "iPhone")?;
        // Remember the host so the next launch connects directly (the one-time code
        // inside is spent; a paired device needs none).
        pao_vault::keychain_set(INVITE_SERVICE, "default", invite)?;
        Ok(pao_client::Connection::spawn_target(rt.handle(), target))
    };
    let saved = pao_vault::keychain_get(INVITE_SERVICE, "default").ok().flatten();
    let initial = saved.as_deref().or(BAKED_INVITE).and_then(|i| connect(i).ok());
    gpui_platform::application().run(move |cx| {
        pao_ui::open(
            cx,
            WindowOptions::default(),
            initial,
            Some(Box::new(connect)),
            WORKSPACE.unwrap_or("/").to_string(),
        );
        cx.activate(true);
    });
}

#[cfg(not(target_os = "ios"))]
fn main() {
    eprintln!("Build for iOS: scripts/ios-sim.sh or scripts/ios-device.sh");
}
