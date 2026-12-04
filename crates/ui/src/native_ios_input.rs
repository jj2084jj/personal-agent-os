//! Native Apple UIKit `UITextView` overlay for the iOS chat composer.
//!
//! Renders a real `UITextView` directly over GPUI's Metal view at the exact bounds
//! measured by the GPUI composer placeholder so iOS users get native selection handles,
//! native `UIEditMenuInteraction` (오려두기 · 복사하기 · 붙여넣기), Korean IME composition,
//! dictation, and smooth multiline scrolling.

#[cfg(target_os = "ios")]
mod ios {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};

    use objc2::rc::Retained;
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
    use objc2_ui_kit::{
        UIApplication, UIColor, UIEdgeInsets, UIFont, UIKeyboardAppearance, UILabel, UIScrollViewDelegate,
        UITextInputTraits, UITextView, UITextViewDelegate, UIView, UIWindowScene,
    };

    static NATIVE_FOCUSED: AtomicBool = AtomicBool::new(false);

    struct DelegateIvars {
        placeholder: Retained<UILabel>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "PaoNativeComposerDelegate"]
        #[ivars = DelegateIvars]
        struct ComposerDelegate;

        unsafe impl NSObjectProtocol for ComposerDelegate {}
        unsafe impl UIScrollViewDelegate for ComposerDelegate {}

        unsafe impl UITextViewDelegate for ComposerDelegate {
            #[unsafe(method(textViewDidChange:))]
            fn text_view_did_change(&self, text_view: &UITextView) {
                let empty = text_view.text().to_string().is_empty();
                self.ivars().placeholder.setHidden(!empty);
            }

            #[unsafe(method(textViewDidBeginEditing:))]
            fn text_view_did_begin_editing(&self, _text_view: &UITextView) {
                NATIVE_FOCUSED.store(true, Ordering::SeqCst);
                notify_focus_change();
            }

            #[unsafe(method(textViewDidEndEditing:))]
            fn text_view_did_end_editing(&self, _text_view: &UITextView) {
                NATIVE_FOCUSED.store(false, Ordering::SeqCst);
                notify_focus_change();
            }
        }
    );

    impl ComposerDelegate {
        fn new(mtm: MainThreadMarker, placeholder: Retained<UILabel>) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(DelegateIvars { placeholder });
            unsafe { msg_send![super(this), init] }
        }
    }

    struct NativeComposer {
        text_view: Retained<UITextView>,
        placeholder: Retained<UILabel>,
        _delegate: Retained<ComposerDelegate>,
        last_dark: Option<bool>,
        last_placeholder: String,
    }

    thread_local! {
        static COMPOSER: RefCell<Option<NativeComposer>> = const { RefCell::new(None) };
        static ON_FOCUS_CHANGE: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    }

    fn notify_focus_change() {
        ON_FOCUS_CHANGE.with(|cb| {
            if let Some(f) = cb.borrow().as_ref() {
                f();
            }
        });
    }

    pub fn set_on_focus_change(f: impl Fn() + 'static) {
        ON_FOCUS_CHANGE.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(f));
        });
    }

    pub fn is_focused() -> bool {
        NATIVE_FOCUSED.load(Ordering::SeqCst)
    }

    pub fn blur() {
        COMPOSER.with(|slot| {
            if let Some(c) = slot.borrow().as_ref() {
                let _ = c.text_view.resignFirstResponder();
            }
        });
        if NATIVE_FOCUSED.swap(false, Ordering::SeqCst) {
            notify_focus_change();
        }
    }

    fn host_root_view(mtm: MainThreadMarker) -> Option<Retained<UIView>> {
        let app = UIApplication::sharedApplication(mtm);
        for scene in app.connectedScenes() {
            if let Ok(window_scene) = scene.downcast::<UIWindowScene>() {
                let key_win = window_scene.keyWindow().or_else(|| window_scene.windows().firstObject());
                if let Some(win) = key_win
                    && let Some(vc) = win.rootViewController()
                    && let Some(view) = vc.view()
                {
                    return Some(view);
                }
            }
        }
        None
    }

    fn ensure_composer(mtm: MainThreadMarker) -> bool {
        COMPOSER.with(|slot| {
            if slot.borrow().is_some() {
                return true;
            }
            let Some(root) = host_root_view(mtm) else {
                return false;
            };
            let zero = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0));
            let text_view = UITextView::initWithFrame(UITextView::alloc(mtm), zero);
            text_view.setBackgroundColor(Some(&UIColor::clearColor()));
            text_view.setFont(Some(&UIFont::systemFontOfSize(15.0)));
            text_view.setEditable(true);
            text_view.setSelectable(true);
            text_view.setScrollEnabled(true);
            text_view.setTextContainerInset(UIEdgeInsets { top: 6.0, left: 0.0, bottom: 6.0, right: 0.0 });
            text_view.setHidden(true);

            let placeholder = UILabel::initWithFrame(UILabel::alloc(mtm), zero);
            unsafe {
                placeholder.setFont(Some(&UIFont::systemFontOfSize(15.0)));
                placeholder.setTextColor(Some(&UIColor::placeholderTextColor()));
            }
            placeholder.setUserInteractionEnabled(false);
            text_view.addSubview(&placeholder);

            let delegate = ComposerDelegate::new(mtm, placeholder.clone());
            let proto: &objc2::runtime::ProtocolObject<dyn UITextViewDelegate> =
                objc2::runtime::ProtocolObject::from_ref(&*delegate);
            unsafe {
                text_view.setDelegate(Some(proto));
            }

            root.addSubview(&text_view);

            *slot.borrow_mut() = Some(NativeComposer {
                text_view,
                placeholder,
                _delegate: delegate,
                last_dark: None,
                last_placeholder: String::new(),
            });
            true
        })
    }

    pub fn sync(visible: bool, x: f64, y: f64, w: f64, h: f64, placeholder_text: &str, dark: bool) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if !visible || w < 20.0 || h < 20.0 {
            hide();
            return;
        }
        if !ensure_composer(mtm) {
            return;
        }
        COMPOSER.with(|slot| {
            let mut guard = slot.borrow_mut();
            let Some(c) = guard.as_mut() else {
                return;
            };
            c.text_view.setFrame(CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)));
            c.placeholder.setFrame(CGRect::new(CGPoint::new(5.0, 6.0), CGSize::new((w - 10.0).max(0.0), 22.0)));
            if c.last_placeholder != placeholder_text {
                let ns = NSString::from_str(placeholder_text);
                c.placeholder.setText(Some(&ns));
                c.last_placeholder = placeholder_text.to_string();
            }
            if c.last_dark != Some(dark) {
                let fg = if dark { UIColor::whiteColor() } else { UIColor::labelColor() };
                c.text_view.setTextColor(Some(&fg));
                unsafe {
                    c.text_view.setTintColor(Some(&UIColor::systemBlueColor()));
                }
                c.text_view.setKeyboardAppearance(if dark {
                    UIKeyboardAppearance::Dark
                } else {
                    UIKeyboardAppearance::Light
                });
                unsafe {
                    c.placeholder.setTextColor(Some(&UIColor::placeholderTextColor()));
                }
                c.last_dark = Some(dark);
            }
            let empty = c.text_view.text().to_string().is_empty();
            c.placeholder.setHidden(!empty);
            c.text_view.setHidden(false);
        });
    }

    pub fn hide() {
        COMPOSER.with(|slot| {
            if let Some(c) = slot.borrow().as_ref() {
                if !c.text_view.isHidden() {
                    c.text_view.setHidden(true);
                    let _ = c.text_view.resignFirstResponder();
                }
            }
        });
        NATIVE_FOCUSED.store(false, Ordering::SeqCst);
    }

    pub fn get_text() -> String {
        COMPOSER.with(|slot| slot.borrow().as_ref().map(|c| c.text_view.text().to_string()).unwrap_or_default())
    }

    pub fn take_text() -> String {
        COMPOSER.with(|slot| {
            let guard = slot.borrow();
            let Some(c) = guard.as_ref() else {
                return String::new();
            };
            let current = c.text_view.text().to_string();
            let empty = NSString::from_str("");
            c.text_view.setText(Some(&empty));
            c.placeholder.setHidden(false);
            current
        })
    }

    pub fn set_text(text: &str) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if !ensure_composer(mtm) {
            return;
        }
        COMPOSER.with(|slot| {
            if let Some(c) = slot.borrow().as_ref() {
                let ns = NSString::from_str(text);
                c.text_view.setText(Some(&ns));
                c.placeholder.setHidden(!text.is_empty());
                let _ = c.text_view.becomeFirstResponder();
            }
        });
    }
}

#[cfg(target_os = "ios")]
pub use ios::{blur, get_text, hide, is_focused, set_on_focus_change, set_text, sync, take_text};

#[cfg(not(target_os = "ios"))]
pub fn sync(_visible: bool, _x: f64, _y: f64, _w: f64, _h: f64, _placeholder: &str, _dark: bool) {}

#[cfg(not(target_os = "ios"))]
pub fn hide() {}

#[cfg(not(target_os = "ios"))]
pub fn blur() {}

#[cfg(not(target_os = "ios"))]
pub fn is_focused() -> bool {
    false
}

#[cfg(not(target_os = "ios"))]
pub fn set_on_focus_change(_f: impl Fn() + 'static) {}

#[cfg(not(target_os = "ios"))]
pub fn get_text() -> String {
    String::new()
}

#[cfg(not(target_os = "ios"))]
pub fn take_text() -> String {
    String::new()
}

#[cfg(not(target_os = "ios"))]
pub fn set_text(_text: &str) {}
