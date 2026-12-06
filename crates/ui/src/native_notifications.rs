//! Cross-platform OS local notification bridge (`UX-12`).
//!
//! - macOS: triggers AppleScript `display notification` on a detached background thread with argv escaping.
//! - iOS: uses `UNUserNotificationCenter` (`UserNotifications.framework`) via `objc2` + `block2` for foreground/short-lived background delivery.
//! - Other targets: no-op.

#[cfg(target_os = "macos")]
mod imp {
    use std::process::{Command, Stdio};

    pub fn request_permission_once() {}

    pub fn send_local_notification(title: &str, body: &str) {
        let title = title.trim().to_string();
        let body = body.trim().to_string();
        if title.is_empty() && body.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let _ = Command::new("osascript")
                .args([
                    "-e",
                    "on run argv",
                    "-e",
                    "display notification (item 2 of argv) with title (item 1 of argv) sound name \"default\"",
                    "-e",
                    "end run",
                    "--",
                    &title,
                    &body,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        });
    }
}

#[cfg(target_os = "ios")]
mod imp {
    use block2::{Block, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{AnyThread, ClassType, class, define_class, msg_send};
    use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    static REQUESTED: AtomicBool = AtomicBool::new(false);

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = AnyThread]
        #[name = "PaoNotificationDelegate"]
        struct PaoNotificationDelegate;

        unsafe impl NSObjectProtocol for PaoNotificationDelegate {}

        impl PaoNotificationDelegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: *mut AnyObject,
                _notification: *mut AnyObject,
                completion_handler: *const Block<dyn Fn(usize)>,
            ) {
                if !completion_handler.is_null() {
                    // Badge (1) | Sound (2) | List (8) | Banner (16) = 0x1B
                    unsafe { (*completion_handler).call((0x1Busize,)) };
                }
            }
        }
    );

    impl PaoNotificationDelegate {
        fn new() -> Retained<Self> {
            let cls = Self::class();
            unsafe { msg_send![cls, new] }
        }
    }

    thread_local! {
        static DELEGATE: RefCell<Option<Retained<PaoNotificationDelegate>>> = const { RefCell::new(None) };
    }

    fn center() -> Option<Retained<AnyObject>> {
        let cls: &AnyClass = class!(UNUserNotificationCenter);
        unsafe { msg_send![cls, currentNotificationCenter] }
    }

    fn ensure_delegate(center: &AnyObject) {
        DELEGATE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let delegate = slot.get_or_insert_with(PaoNotificationDelegate::new);
            unsafe {
                let _: () = msg_send![center, setDelegate: &**delegate];
            }
        });
    }

    pub fn request_permission_once() {
        let Some(c) = center() else { return };
        ensure_delegate(&c);
        if REQUESTED.swap(true, Ordering::Relaxed) {
            return;
        }
        // Badge (1) | Sound (2) | Alert (4) = 7
        let options: usize = 7;
        let block = RcBlock::new(|_granted: Bool, _err: *mut AnyObject| {});
        unsafe {
            let _: () = msg_send![&*c, requestAuthorizationWithOptions: options, completionHandler: &*block];
        }
    }

    pub fn send_local_notification(title: &str, body: &str) {
        request_permission_once();
        let Some(c) = center() else { return };
        let content_cls: &AnyClass = class!(UNMutableNotificationContent);
        let req_cls: &AnyClass = class!(UNNotificationRequest);
        let sound_cls: &AnyClass = class!(UNNotificationSound);
        unsafe {
            let content: Retained<AnyObject> = msg_send![content_cls, new];
            let ns_title = NSString::from_str(title.trim());
            let ns_body = NSString::from_str(body.trim());
            let _: () = msg_send![&*content, setTitle: &*ns_title];
            let _: () = msg_send![&*content, setBody: &*ns_body];
            let default_sound: Option<Retained<AnyObject>> = msg_send![sound_cls, defaultSound];
            if let Some(sound) = default_sound {
                let _: () = msg_send![&*content, setSound: &*sound];
            }
            let ident = NSString::from_str(&format!("pao-{}", uuid::Uuid::now_v7()));
            let trigger: *const AnyObject = std::ptr::null();
            let req: Option<Retained<AnyObject>> = msg_send![
                req_cls,
                requestWithIdentifier: &*ident,
                content: &*content,
                trigger: trigger
            ];
            if let Some(req) = req {
                let block = RcBlock::new(|_err: *mut AnyObject| {});
                let _: () = msg_send![&*c, addNotificationRequest: &*req, withCompletionHandler: &*block];
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
mod imp {
    pub fn request_permission_once() {}
    pub fn send_local_notification(_title: &str, _body: &str) {}
}

pub fn request_permission_once() {
    imp::request_permission_once();
}

pub fn send_local_notification(title: &str, body: &str) {
    imp::send_local_notification(title, body);
}
