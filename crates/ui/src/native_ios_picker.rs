//! Native Apple `PHPickerViewController` bridge (`PhotosUI.framework`) via `objc2` + `block2`.
//!
//! Lets iPhone users pick multiple photos and videos from their Photos library, clones each
//! selected file into the app's temp directory (`$TMPDIR/pao-ios-uploads`, zero RAM buffering),
//! and sends the local path to `ChatApp` for O(1)-memory streaming upload via `AppFacade`.

#[cfg(target_os = "ios")]
mod ios {
    use block2::RcBlock;
    use objc2::rc::{Allocated, Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{AnyThread, ClassType, MainThreadMarker, class, define_class, extern_protocol, msg_send};
    use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
    use objc2_ui_kit::{UIApplication, UIBackgroundTaskInvalid, UIViewController, UIWindowScene};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};

    #[link(name = "PhotosUI", kind = "framework")]
    unsafe extern "C" {}

    extern_protocol!(
        unsafe trait PHPickerViewControllerDelegate: NSObjectProtocol {}
    );

    type PickCallback = Box<dyn Fn(Result<PathBuf, String>) + Send + Sync>;

    static ON_PICKED: OnceLock<Mutex<Option<PickCallback>>> = OnceLock::new();

    pub fn set_on_picked(f: impl Fn(Result<PathBuf, String>) + Send + Sync + 'static) {
        let slot = ON_PICKED.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(Box::new(f));
        }
    }

    fn emit_picked(res: Result<PathBuf, String>) {
        if let Some(slot) = ON_PICKED.get()
            && let Ok(guard) = slot.lock()
            && let Some(cb) = guard.as_ref()
        {
            cb(res);
        }
    }

    pub fn cleanup_stale_temp_files() {
        let dir = std::env::temp_dir().join("pao-ios-uploads");
        let _ = std::fs::remove_dir_all(dir);
    }

    struct BgTaskGuard {
        id: Arc<AtomicUsize>,
        invalid: usize,
    }

    impl BgTaskGuard {
        fn begin() -> Self {
            let invalid = unsafe { UIBackgroundTaskInvalid };
            let slot = Arc::new(AtomicUsize::new(invalid));
            let slot_exp = slot.clone();
            let exp_block = RcBlock::new(move || {
                let id = slot_exp.swap(invalid, Ordering::AcqRel);
                if id != invalid {
                    unsafe {
                        let app_cls: &AnyClass = class!(UIApplication);
                        let app: Option<Retained<AnyObject>> = msg_send![app_cls, sharedApplication];
                        if let Some(app) = app {
                            let _: () = msg_send![&*app, endBackgroundTask: id];
                        }
                    }
                }
            });
            let started: usize = unsafe {
                let app_cls: &AnyClass = class!(UIApplication);
                let app: Option<Retained<AnyObject>> = msg_send![app_cls, sharedApplication];
                if let Some(app) = app {
                    msg_send![&*app, beginBackgroundTaskWithExpirationHandler: &*exp_block]
                } else {
                    invalid
                }
            };
            slot.store(started, Ordering::Release);
            Self { id: slot, invalid }
        }
    }

    impl Drop for BgTaskGuard {
        fn drop(&mut self) {
            let id = self.id.swap(self.invalid, Ordering::AcqRel);
            if id != self.invalid {
                unsafe {
                    let app_cls: &AnyClass = class!(UIApplication);
                    let app: Option<Retained<AnyObject>> = msg_send![app_cls, sharedApplication];
                    if let Some(app) = app {
                        let _: () = msg_send![&*app, endBackgroundTask: id];
                    }
                }
            }
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = AnyThread]
        #[name = "PaoPhotoPickerDelegate"]
        struct PaoPhotoPickerDelegate;

        unsafe impl NSObjectProtocol for PaoPhotoPickerDelegate {}
        unsafe impl PHPickerViewControllerDelegate for PaoPhotoPickerDelegate {}

        impl PaoPhotoPickerDelegate {
            #[unsafe(method(picker:didFinishPicking:))]
            fn did_finish_picking(&self, picker: *mut AnyObject, results: *mut AnyObject) {
                unsafe {
                    let nil: *const AnyObject = std::ptr::null();
                    if !picker.is_null() {
                        let _: () = msg_send![picker, dismissViewControllerAnimated: Bool::YES, completion: nil];
                    }
                    if results.is_null() {
                        return;
                    }
                    let count: usize = msg_send![results, count];
                    let candidates = ["public.movie", "public.image", "public.audio", "public.item"];
                    for idx in 0..count {
                        let item: *mut AnyObject = msg_send![results, objectAtIndex: idx];
                        if item.is_null() {
                            continue;
                        }
                        let provider: *mut AnyObject = msg_send![item, itemProvider];
                        if provider.is_null() {
                            continue;
                        }

                        let mut chosen_type: Option<(&'static str, Retained<NSString>)> = None;
                        for uti in candidates {
                            let ns_uti = NSString::from_str(uti);
                            let conforms: Bool =
                                msg_send![provider, hasItemConformingToTypeIdentifier: &*ns_uti];
                            if conforms.as_bool() {
                                chosen_type = Some((uti, ns_uti));
                                break;
                            }
                        }
                        let (uti_str, type_id) =
                            chosen_type.unwrap_or_else(|| ("public.item", NSString::from_str("public.item")));
                        let fallback_ext: &'static str = match uti_str {
                            "public.movie" => "mov",
                            "public.image" => "jpg",
                            "public.audio" => "m4a",
                            _ => "bin",
                        };

                        let bg_guard = Mutex::new(Some(BgTaskGuard::begin()));
                        let block = RcBlock::new(move |url: *mut AnyObject, err: *mut AnyObject| {
                            autoreleasepool(|_| {
                                let _bg = bg_guard.lock().ok().and_then(|mut g| g.take());
                                if !err.is_null() || url.is_null() {
                                    emit_picked(Err("선택한 미디어 파일을 불러오지 못했습니다".into()));
                                    return;
                                }
                                let path_ns: Option<Retained<NSString>> = msg_send![url, path];
                                let Some(path_ns) = path_ns else {
                                    emit_picked(Err("미디어 파일 경로를 확인하지 못했습니다".into()));
                                    return;
                                };
                                let src = PathBuf::from(path_ns.to_string());
                                if src.is_dir() {
                                    emit_picked(Err("번들/디렉터리 형식은 직접 업로드할 수 없습니다".into()));
                                    return;
                                }
                                let raw_name = src.file_name().and_then(|s| s.to_str()).unwrap_or("media");
                                let name = if PathBuf::from(raw_name).extension().is_some() {
                                    raw_name.to_string()
                                } else {
                                    format!("{raw_name}.{fallback_ext}")
                                };
                                let dst_dir = std::env::temp_dir().join("pao-ios-uploads");
                                if let Err(e) = std::fs::create_dir_all(&dst_dir) {
                                    emit_picked(Err(format!("임시 업로드 폴더 생성 실패: {e}")));
                                    return;
                                }
                                let dst = dst_dir.join(format!("{}_{name}", uuid::Uuid::now_v7()));
                                match std::fs::copy(&src, &dst) {
                                    Ok(_) => emit_picked(Ok(dst)),
                                    Err(e) => {
                                        let _ = std::fs::remove_file(&dst);
                                        emit_picked(Err(format!("미디어 임시 복사 실패: {e}")));
                                    }
                                }
                            });
                        });
                        let _: *mut AnyObject = msg_send![
                            provider,
                            loadFileRepresentationForTypeIdentifier: &*type_id,
                            completionHandler: &*block
                        ];
                    }
                }
            }
        }
    );

    impl PaoPhotoPickerDelegate {
        fn new() -> Retained<Self> {
            let cls = Self::class();
            unsafe { msg_send![cls, new] }
        }
    }

    thread_local! {
        static PICKER_DELEGATE: RefCell<Option<Retained<PaoPhotoPickerDelegate>>> = const { RefCell::new(None) };
    }

    fn top_view_controller(mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
        let app = UIApplication::sharedApplication(mtm);
        for scene in app.connectedScenes() {
            if let Ok(window_scene) = scene.downcast::<UIWindowScene>() {
                let key_win = window_scene.keyWindow().or_else(|| window_scene.windows().firstObject());
                if let Some(win) = key_win
                    && let Some(mut vc) = win.rootViewController()
                {
                    while let Some(presented) = vc.presentedViewController() {
                        vc = presented;
                    }
                    return Some(vc);
                }
            }
        }
        None
    }

    pub fn present_media_picker() -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let Some(top_vc) = top_view_controller(mtm) else {
            return false;
        };
        let delegate =
            PICKER_DELEGATE.with(|slot| slot.borrow_mut().get_or_insert_with(PaoPhotoPickerDelegate::new).clone());
        unsafe {
            let vc_cls: &AnyClass = class!(PHPickerViewController);
            let already_picker: Bool = msg_send![&*top_vc, isKindOfClass: vc_cls];
            if already_picker.as_bool() {
                return false;
            }

            let cfg_cls: &AnyClass = class!(PHPickerConfiguration);
            let cfg: Retained<AnyObject> = msg_send![cfg_cls, new];
            // 0 = unlimited multi-select (photos + videos).
            let _: () = msg_send![&*cfg, setSelectionLimit: 0isize];
            // 2 = PHPickerConfigurationAssetRepresentationModeCurrent (avoid slow multi-GB HEVC transcodes).
            let _: () = msg_send![&*cfg, setPreferredAssetRepresentationMode: 2isize];

            let alloc: Allocated<AnyObject> = msg_send![vc_cls, alloc];
            let picker: Option<Retained<AnyObject>> = msg_send![alloc, initWithConfiguration: &*cfg];
            let Some(picker) = picker else {
                return false;
            };
            let _: () = msg_send![&*picker, setDelegate: &*delegate];
            let nil: *const AnyObject = std::ptr::null();
            let _: () = msg_send![&*top_vc, presentViewController: &*picker, animated: Bool::YES, completion: nil];
            true
        }
    }
}

#[cfg(target_os = "ios")]
pub use ios::{cleanup_stale_temp_files, present_media_picker, set_on_picked};

#[cfg(not(target_os = "ios"))]
pub fn set_on_picked(_f: impl Fn(Result<std::path::PathBuf, String>) + Send + Sync + 'static) {}

#[cfg(not(target_os = "ios"))]
pub fn present_media_picker() -> bool {
    false
}

#[cfg(not(target_os = "ios"))]
pub fn cleanup_stale_temp_files() {}
