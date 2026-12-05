use tauri::{Runtime, Webview, plugin::Plugin};

pub struct PinchZoomDisablePlugin;

#[cfg(target_os = "macos")]
const MACOS_WINDOW_RADIUS: f64 = 14.0;

#[cfg(target_os = "macos")]
unsafe fn apply_macos_window_rounding(ns_view: *mut objc::runtime::Object) {
    use objc::{msg_send, sel, sel_impl};

    if ns_view.is_null() {
        return;
    }

    let ns_window: *mut objc::runtime::Object = msg_send![ns_view, window];
    if ns_window.is_null() {
        return;
    }

    let () = msg_send![ns_window, setOpaque: false];
    let () = msg_send![ns_window, setHasShadow: true];

    let content_view: *mut objc::runtime::Object = msg_send![ns_window, contentView];
    if !content_view.is_null() {
        let () = msg_send![content_view, setWantsLayer: true];
        let content_layer: *mut objc::runtime::Object = msg_send![content_view, layer];
        if !content_layer.is_null() {
            let () = msg_send![content_layer, setCornerRadius: MACOS_WINDOW_RADIUS];
            let () = msg_send![content_layer, setMasksToBounds: true];
        }
    }

    let () = msg_send![ns_view, setWantsLayer: true];
    let webview_layer: *mut objc::runtime::Object = msg_send![ns_view, layer];
    if !webview_layer.is_null() {
        let () = msg_send![webview_layer, setCornerRadius: MACOS_WINDOW_RADIUS];
        let () = msg_send![webview_layer, setMasksToBounds: true];
    }

    let () = msg_send![ns_window, invalidateShadow];
}

impl Default for PinchZoomDisablePlugin {
    fn default() -> Self {
        Self
    }
}

impl<R: Runtime> Plugin<R> for PinchZoomDisablePlugin {
    fn name(&self) -> &'static str {
        "Does not matter here"
    }

    fn webview_created(&mut self, webview: Webview<R>) {
        let _ = webview.with_webview(|_webview| {
            #[cfg(target_os = "macos")]
            unsafe {
                apply_macos_window_rounding(_webview.inner().cast());
                let view: *mut objc::runtime::Object = _webview.inner().cast();
                if !view.is_null() {
                    use objc::{msg_send, sel, sel_impl};
                    let window: *mut objc::runtime::Object = msg_send![view, window];
                    if !window.is_null() {
                        full_screen::observe(window);
                        animated_frames::install(window);
                    }
                    precise_scroll::install(view);
                }
            }

            #[cfg(target_os = "linux")]
            unsafe {
                use gtk::GestureZoom;
                use gtk::glib::ObjectExt;
                use webkit2gtk::glib::gobject_ffi;

                if let Some(data) = _webview.inner().data::<GestureZoom>("wk-view-zoom-gesture") {
                    gobject_ffi::g_signal_handlers_destroy(data.as_ptr().cast());
                }
            }
        });
    }
}

/// How long a full screen change may animate before a request is no longer
/// held for it. macOS sends no notification when a change fails to start.
#[cfg(any(target_os = "macos", test))]
const TRANSITION_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Full screen requests while macOS animates a change (F, F11, ⌃⌘F or the
/// green button): a request then waits and is applied when the change is
/// over, as Tao's own full screen does; `toggleFullScreen:` during the
/// animation would be dropped. Only the last request counts.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Default)]
struct FullScreenRequests {
    transition_since: Option<std::time::Instant>,
    pending: Option<bool>,
}

#[cfg(any(target_os = "macos", test))]
impl FullScreenRequests {
    fn in_transition(&self, now: std::time::Instant) -> bool {
        self.transition_since
            .is_some_and(|since| now.duration_since(since) < TRANSITION_LIMIT)
    }

    /// A request for `on` with the window now `current`: true to toggle now.
    fn request(&mut self, now: std::time::Instant, current: bool, on: bool) -> bool {
        if self.in_transition(now) {
            self.pending = Some(on);
            return false;
        }
        self.pending = None;
        if current == on {
            return false;
        }
        self.transition_since = Some(now);
        true
    }

    /// The window began entering or leaving full screen.
    fn started(&mut self, now: std::time::Instant) {
        self.transition_since = Some(now);
    }

    /// The change is over with the window `current`: true to toggle again
    /// for a request made meanwhile.
    fn finished(&mut self, now: std::time::Instant, current: bool) -> bool {
        self.transition_since = None;
        match self.pending.take() {
            Some(on) if on != current => {
                self.transition_since = Some(now);
                true
            }
            _ => false,
        }
    }
}

/// Called on the main thread when a window becomes visible again (macOS:
/// its occlusion state turned visible, as when a full screen animation
/// ends); set once at startup (lib.rs: draws a placement dropped while the
/// window was hidden, FSZ2).
#[cfg(target_os = "macos")]
pub static WINDOW_VISIBLE: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> =
    std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
static FULL_SCREEN_REQUESTS: std::sync::Mutex<FullScreenRequests> =
    std::sync::Mutex::new(FullScreenRequests {
        transition_since: None,
        pending: None,
    });

#[cfg(target_os = "macos")]
mod full_screen {
    use super::FULL_SCREEN_REQUESTS;
    use objc::declare::ClassDecl;
    use objc::runtime::{Class, Object, Sel};
    use objc::{class, msg_send, sel, sel_impl};
    use std::sync::Once;
    use std::time::Instant;

    /// NSWindowStyleMaskFullScreen.
    const FULL_SCREEN: usize = 1 << 14;

    /// Whether `window` is in full screen. Main thread, live NSWindow.
    pub unsafe fn is_full_screen(window: *mut Object) -> bool {
        let mask: usize = unsafe { msg_send![window, styleMask] };
        mask & FULL_SCREEN != 0
    }

    /// `toggleFullScreen:`, as ⌃⌘F. Main thread, live NSWindow.
    pub unsafe fn toggle(window: *mut Object) {
        let () = unsafe { msg_send![window, toggleFullScreen: std::ptr::null_mut::<Object>()] };
    }

    extern "C" fn will_change(_: &Object, _: Sel, _: *mut Object) {
        let mut requests = FULL_SCREEN_REQUESTS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        requests.started(Instant::now());
    }

    extern "C" fn did_change(_: &Object, _: Sel, notification: *mut Object) {
        // SAFETY: AppKit posts these on the main thread with the window.
        unsafe {
            let window: *mut Object = msg_send![notification, object];
            if window.is_null() {
                return;
            }
            let again = FULL_SCREEN_REQUESTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .finished(Instant::now(), is_full_screen(window));
            // AppKit ignores a toggle from inside its own did-enter/exit
            // notification (FSZ1: leaving the photo-only F during the enter
            // animation left the window in full screen): toggle once the
            // run loop has finished the change.
            if again {
                let () = msg_send![window, performSelector: sel!(toggleFullScreen:)
                                                 withObject: std::ptr::null_mut::<Object>()
                                                 afterDelay: 0.0f64];
            }
        }
    }

    /// NSWindowOcclusionStateVisible.
    const OCCLUSION_VISIBLE: usize = 1 << 1;

    extern "C" fn occlusion_changed(_: &Object, _: Sel, notification: *mut Object) {
        // SAFETY: AppKit posts this on the main thread with the window.
        let visible = unsafe {
            let window: *mut Object = msg_send![notification, object];
            if window.is_null() {
                return;
            }
            let state: usize = msg_send![window, occlusionState];
            state & OCCLUSION_VISIBLE != 0
        };
        if visible && let Some(hook) = super::WINDOW_VISIBLE.get() {
            hook();
        }
    }

    /// Follows the window's full screen changes, whoever started them, and
    /// tells `WINDOW_VISIBLE` when it becomes visible again.
    /// Main thread, live NSWindow; the observer lives as long as the app.
    pub unsafe fn observe(window: *mut Object) {
        static REGISTER: Once = Once::new();
        REGISTER.call_once(|| {
            if let Some(mut decl) = ClassDecl::new("RawtonicFullScreenRequests", class!(NSObject)) {
                // SAFETY: both take one object argument, as the selectors say.
                unsafe {
                    decl.add_method(
                        sel!(willChange:),
                        will_change as extern "C" fn(&Object, Sel, *mut Object),
                    );
                    decl.add_method(
                        sel!(didChange:),
                        did_change as extern "C" fn(&Object, Sel, *mut Object),
                    );
                    decl.add_method(
                        sel!(occlusionChanged:),
                        occlusion_changed as extern "C" fn(&Object, Sel, *mut Object),
                    );
                }
                decl.register();
            }
        });
        let Some(class) = Class::get("RawtonicFullScreenRequests") else {
            return;
        };
        unsafe {
            let observer: *mut Object = msg_send![class, new];
            let center: *mut Object = msg_send![class!(NSNotificationCenter), defaultCenter];
            for (name, selector) in [
                ("NSWindowWillEnterFullScreenNotification", sel!(willChange:)),
                ("NSWindowWillExitFullScreenNotification", sel!(willChange:)),
                ("NSWindowDidEnterFullScreenNotification", sel!(didChange:)),
                ("NSWindowDidExitFullScreenNotification", sel!(didChange:)),
                (
                    "NSWindowDidChangeOcclusionStateNotification",
                    sel!(occlusionChanged:),
                ),
            ] {
                let name = objc2_foundation::NSString::from_str(name);
                let name = objc2::rc::Retained::as_ptr(&name)
                    .cast_mut()
                    .cast::<Object>();
                let () = msg_send![center, addObserver: observer
                                             selector: selector
                                                 name: name
                                               object: window];
            }
        }
    }
}

/// Animated frame changes of the window — Zoom by a double click on the
/// title bar, Window > Zoom, ⌥ + the green button — as a non-blocking
/// animation. AppKit's own `setFrame:display:animate:` runs a blocking loop
/// for its ~0.2 s in which the web view gets no answer from its web process:
/// the page stayed laid out for the old size while the window grew or
/// shrank, then snapped to the new layout in one frame (measured
/// 2026-10-28, screen recordings in notes: benchmark-results/wz-window-zoom-2026-10-28).
/// The window's animator sets the frame step by step from the run loop
/// instead, so the page lays out on each step as during a drag resize.
#[cfg(target_os = "macos")]
mod animated_frames {
    use objc::runtime::{BOOL, Class, NO, Object, Sel, class_addMethod, object_getClass};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::{CStr, c_char};
    use std::sync::OnceLock;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    unsafe extern "C" {
        fn method_getTypeEncoding(method: *const objc::runtime::Method) -> *const c_char;
    }

    /// NSWindowStyleMaskFullScreen.
    const FULL_SCREEN: usize = 1 << 14;

    /// The superclass whose `setFrame:display:animate:` the override calls
    /// for frame changes it leaves to AppKit.
    static SUPERCLASS: OnceLock<usize> = OnceLock::new();

    extern "C" fn set_frame(this: &Object, _: Sel, frame: Rect, display: BOOL, animate: BOOL) {
        let Some(&superclass) = SUPERCLASS.get() else {
            return;
        };
        // SAFETY: AppKit calls this on the main thread with a live window;
        // `superclass` is a registered class (set before the method exists).
        unsafe {
            let superclass = &*(superclass as *const Class);
            let mask: usize = msg_send![this, styleMask];
            let in_live_resize: BOOL = msg_send![this, inLiveResize];
            if animate == NO || mask & FULL_SCREEN != 0 || in_live_resize != NO {
                let () = msg_send![super(this, superclass), setFrame: frame display: display animate: animate];
                return;
            }
            let duration: f64 = msg_send![this, animationResizeTime: frame];
            let context_class = class!(NSAnimationContext);
            let () = msg_send![context_class, beginGrouping];
            let context: *mut Object = msg_send![context_class, currentContext];
            let () = msg_send![context, setDuration: duration];
            if let Some(timing) = Class::get("CAMediaTimingFunction") {
                let name = objc2_foundation::NSString::from_str("easeInEaseOut");
                let name = objc2::rc::Retained::as_ptr(&name)
                    .cast_mut()
                    .cast::<Object>();
                let function: *mut Object = msg_send![timing, functionWithName: name];
                let () = msg_send![context, setTimingFunction: function];
            }
            let animator: *mut Object = msg_send![this, animator];
            let () = msg_send![animator, setFrame: frame display: display];
            let () = msg_send![context_class, endGrouping];
        }
    }

    /// Overrides `setFrame:display:animate:` on the window's class (Tao's
    /// NSWindow subclass, only this app's windows). Main thread, live NSWindow.
    pub unsafe fn install(window: *mut Object) {
        unsafe {
            let mut class = object_getClass(window);
            // A key-value observed window has a runtime subclass in front.
            while !class.is_null() && (*class).name().starts_with("NSKVONotifying_") {
                class = objc::runtime::class_getSuperclass(class);
            }
            if class.is_null() || SUPERCLASS.get().is_some() {
                return;
            }
            let selector = sel!(setFrame:display:animate:);
            let superclass = objc::runtime::class_getSuperclass(class);
            if superclass.is_null() {
                return;
            }
            let inherited = objc::runtime::class_getInstanceMethod(superclass, selector);
            if inherited.is_null() {
                return;
            }
            let types = method_getTypeEncoding(inherited);
            // `Rect` and the two BOOLs must be what AppKit passes.
            if types.is_null()
                || !CStr::from_ptr(types)
                    .to_bytes()
                    .windows(6)
                    .any(|w| w == b"CGRect")
            {
                return;
            }
            let _ = SUPERCLASS.set(superclass as usize);
            let imp: extern "C" fn(&Object, Sel, Rect, BOOL, BOOL) = set_frame;
            if class_addMethod(
                class as *mut Class,
                selector,
                std::mem::transmute::<
                    extern "C" fn(&Object, Sel, Rect, BOOL, BOOL),
                    objc::runtime::Imp,
                >(imp),
                types,
            ) == NO
            {
                log::warn!(
                    "Window frame animations stay blocking: the window class already overrides them"
                );
            }
        }
    }
}

/// Tells the page which kind of device sent the scroll events: AppKit's
/// `hasPreciseScrollingDeltas` (trackpad, Magic Mouse) or not (a mouse
/// wheel). WKWebView's wheel events carry no such signal (measured
/// 2026-11-16, notes: reference/ux-macos-review-2026-11-16 UXR4M-01), and
/// the viewer pans for the one and zooms for the other
/// (src/utils/viewerWheel.ts). The web view's `scrollWheel:` sets
/// `window.__rawtonicScrollPrecise` before handing the event on: when the
/// kind or the web view changes, at the start of every trackpad gesture and
/// at least every `RESEND` otherwise. A page that lost the report (reloaded,
/// or a script dropped while it loaded) would else read every trackpad
/// scroll as a mouse wheel until the device changed (MSMOKE1 2026-11-16,
/// notes: parity-gaps/G62; UXF5). The page may still see a change one
/// event late.
#[cfg(target_os = "macos")]
mod precise_scroll {
    use objc::runtime::{BOOL, Class, NO, Object, Sel, class_addMethod, object_getClass};
    use objc::{msg_send, sel, sel_impl};
    use std::cell::RefCell;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    /// The web view class's superclass, whose `scrollWheel:` handles the event.
    static SUPERCLASS: OnceLock<usize> = OnceLock::new();
    /// A mouse wheel's report is repeated after this long without one.
    pub(super) const RESEND: Duration = Duration::from_millis(500);
    /// `NSEventPhaseBegan` and `NSEventPhaseMayBegin`: fingers on the trackpad.
    const GESTURE_START: usize = 1 | 32;

    thread_local! {
        /// What the page was last told (AppKit calls on the main thread).
        static REPORTS: RefCell<Reports> = RefCell::new(Reports::default());
    }

    /// The last report: to which web view, which kind, when.
    #[derive(Default)]
    pub(super) struct Reports {
        view: usize,
        precise: Option<bool>,
        at: Option<Instant>,
    }

    impl Reports {
        /// The script for this event, if the page is to be told now.
        pub(super) fn script_for(
            &mut self,
            view: usize,
            precise: bool,
            phase: usize,
            now: Instant,
        ) -> Option<&'static str> {
            let gesture_start = precise && phase & GESTURE_START != 0;
            let due = self
                .at
                .is_none_or(|at| now.saturating_duration_since(at) >= RESEND);
            let tell = self.view != view || self.precise != Some(precise) || gesture_start || due;
            if !tell {
                return None;
            }
            *self = Self {
                view,
                precise: Some(precise),
                at: Some(now),
            };
            Some(if precise {
                "window.__rawtonicScrollPrecise=true"
            } else {
                "window.__rawtonicScrollPrecise=false"
            })
        }
    }

    extern "C" fn scroll_wheel(this: &Object, _: Sel, event: *mut Object) {
        let Some(&superclass) = SUPERCLASS.get() else {
            return;
        };
        // SAFETY: AppKit calls this on the main thread with a live web view
        // and event; `superclass` is a registered class.
        unsafe {
            if !event.is_null() {
                let precise: BOOL = msg_send![event, hasPreciseScrollingDeltas];
                let view = this as *const Object as usize;
                let phase: usize = msg_send![event, phase];
                // QA builds: what AppKit delivered, to set beside what the
                // page received (`ui.wheel_log`, docs/testing/qa-control.md).
                #[cfg(feature = "qa-control")]
                {
                    let momentum: usize = msg_send![event, momentumPhase];
                    let dx: f64 = msg_send![event, scrollingDeltaX];
                    let dy: f64 = msg_send![event, scrollingDeltaY];
                    log::info!(
                        "[QA] scrollWheel precise={} phase={phase} momentum={momentum} dx={dx} dy={dy}",
                        precise != NO
                    );
                }
                let script = REPORTS.with(|reports| {
                    reports
                        .borrow_mut()
                        .script_for(view, precise != NO, phase, Instant::now())
                });
                if let Some(script) = script {
                    let source = objc2_foundation::NSString::from_str(script);
                    let source = objc2::rc::Retained::as_ptr(&source)
                        .cast_mut()
                        .cast::<Object>();
                    let nil: *mut Object = std::ptr::null_mut();
                    let () = msg_send![this, evaluateJavaScript: source completionHandler: nil];
                }
            }
            let superclass = &*(superclass as *const Class);
            let () = msg_send![super(this, superclass), scrollWheel: event];
        }
    }

    /// Overrides `scrollWheel:` on the web view's class (Wry's WKWebView
    /// subclass). Main thread, live web view.
    pub unsafe fn install(view: *mut Object) {
        unsafe {
            if view.is_null() || SUPERCLASS.get().is_some() {
                return;
            }
            let class = object_getClass(view);
            if class.is_null() {
                return;
            }
            let selector = sel!(scrollWheel:);
            let superclass = objc::runtime::class_getSuperclass(class);
            if superclass.is_null() {
                return;
            }
            let inherited = objc::runtime::class_getInstanceMethod(superclass, selector);
            if inherited.is_null() {
                return;
            }
            let _ = SUPERCLASS.set(superclass as usize);
            let imp: extern "C" fn(&Object, Sel, *mut Object) = scroll_wheel;
            if class_addMethod(
                class as *mut Class,
                selector,
                std::mem::transmute::<extern "C" fn(&Object, Sel, *mut Object), objc::runtime::Imp>(
                    imp,
                ),
                c"v@:@".as_ptr(),
            ) == NO
            {
                log::warn!(
                    "Trackpad scrolling over the photo zooms: the web view class already overrides scrollWheel:"
                );
            }
        }
    }
}

/// Puts the window into macOS full screen or takes it out, as ⌃⌘F and the
/// green button do (`toggleFullScreen:`). Leaving through Tauri's
/// `setFullscreen(false)` left the page without keyboard focus — the next F
/// went nowhere until a click (measured 2026-10-25 in a QA build:
/// `document.hasFocus()` false after leaving that way, true after
/// `toggleFullScreen:`). A request during the animation waits for its end
/// (`FullScreenRequests`). Elsewhere the window's own full screen is used.
#[tauri::command]
pub fn set_window_full_screen(window: tauri::WebviewWindow, on: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let target = window.clone();
        window
            .run_on_main_thread(move || {
                use objc::runtime::Object;
                let Ok(ns_window) = target.ns_window() else {
                    return;
                };
                let ns_window = ns_window.cast::<Object>();
                if ns_window.is_null() {
                    return;
                }
                // SAFETY: on the main thread with the live NSWindow.
                unsafe {
                    let now = full_screen::is_full_screen(ns_window);
                    let toggle = FULL_SCREEN_REQUESTS
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .request(std::time::Instant::now(), now, on);
                    if toggle {
                        full_screen::toggle(ns_window);
                    }
                }
            })
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    window.set_fullscreen(on).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::{FullScreenRequests, TRANSITION_LIMIT};
    use std::time::{Duration, Instant};

    #[test]
    fn a_request_during_the_animation_waits_for_its_end() {
        let t = Instant::now();
        let mut requests = FullScreenRequests::default();
        // F: into full screen, animated.
        assert!(requests.request(t, false, true));
        // F again 50 ms later, while the window already reports full screen.
        assert!(!requests.request(t + Duration::from_millis(50), true, false));
        // The entry ends: the waiting request takes the window out again.
        assert!(requests.finished(t + Duration::from_millis(700), true));
        // That exit ends with nothing left to do.
        assert!(!requests.finished(t + Duration::from_millis(1400), false));
        assert!(!requests.request(t + Duration::from_millis(1500), false, false));
    }

    #[test]
    fn only_the_last_request_during_an_animation_counts() {
        let t = Instant::now();
        let mut requests = FullScreenRequests::default();
        assert!(requests.request(t, false, true));
        assert!(!requests.request(t + Duration::from_millis(50), true, false));
        assert!(!requests.request(t + Duration::from_millis(80), true, true));
        // In full screen as last asked: no second change.
        assert!(!requests.finished(t + Duration::from_millis(700), true));
    }

    #[test]
    fn a_change_started_elsewhere_also_holds_requests() {
        let t = Instant::now();
        let mut requests = FullScreenRequests::default();
        // ⌃⌘F or the green button: only the notifications are seen.
        requests.started(t);
        assert!(!requests.request(t + Duration::from_millis(100), true, false));
        assert!(requests.finished(t + Duration::from_millis(700), true));
    }

    #[test]
    fn a_change_that_never_ends_stops_holding_requests() {
        let t = Instant::now();
        let mut requests = FullScreenRequests::default();
        assert!(requests.request(t, false, true));
        // No notification came (the change failed to start).
        assert!(requests.request(t + TRANSITION_LIMIT, false, true));
    }

    #[test]
    fn a_request_for_the_current_state_does_nothing() {
        let mut requests = FullScreenRequests::default();
        assert!(!requests.request(Instant::now(), true, true));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_page_hears_of_a_scroll_device_when_it_changes_and_at_each_gesture() {
        use super::precise_scroll::{RESEND, Reports};
        const TRUE: Option<&str> = Some("window.__rawtonicScrollPrecise=true");
        const FALSE: Option<&str> = Some("window.__rawtonicScrollPrecise=false");
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);
        let mut reports = Reports::default();
        // A trackpad gesture as AppKit sends it (MSMOKE1 recording):
        // began, changed ×3, ended, then momentum without a phase.
        assert_eq!(reports.script_for(7, true, 1, ms(0)), TRUE);
        assert_eq!(reports.script_for(7, true, 4, ms(16)), None);
        assert_eq!(reports.script_for(7, true, 4, ms(32)), None);
        assert_eq!(reports.script_for(7, true, 8, ms(48)), None);
        assert_eq!(reports.script_for(7, true, 0, ms(64)), None);
        // The next gesture tells the page again: a page that reloaded
        // since, or dropped the script while loading, learns it at once.
        assert_eq!(reports.script_for(7, true, 32, ms(100)), TRUE);
        assert_eq!(reports.script_for(7, true, 1, ms(110)), TRUE);
        // A mouse wheel: at the change, then again after `RESEND`.
        assert_eq!(reports.script_for(7, false, 0, ms(200)), FALSE);
        assert_eq!(reports.script_for(7, false, 0, ms(230)), None);
        let later = 200 + RESEND.as_millis() as u64;
        assert_eq!(reports.script_for(7, false, 0, ms(later)), FALSE);
        // Another web view's page has not been told yet.
        assert_eq!(reports.script_for(9, false, 0, ms(later + 1)), FALSE);
    }
}
