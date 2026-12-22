//! Draws a zoom animation at the screen's refresh (`ZoomMotion`): the
//! webview sends where the zoom ends, a thread of its own places the
//! photograph until it is there. macOS only; elsewhere the webview places
//! every frame.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{CGDirectDisplayID, CGError, CGGetDisplaysWithPoint};
use objc2_core_video::{
    CVDisplayLink, CVGetHostClockFrequency, CVOptionFlags, CVReturn, CVTimeStamp, kCVReturnSuccess,
};

use crate::image_processing::GpuContext;

/// Without a refresh by then the next frame is drawn anyway (the display
/// went to sleep, no display link): the zoom always arrives.
const REFRESH_TIMEOUT: Duration = Duration::from_millis(25);

/// Draws the display's zoom `serial` until it has ended or another placement
/// replaced it. `screen_point` lies on the window's display (points, from
/// the main display's top left).
pub(crate) fn run(context: GpuContext, serial: u64, screen_point: [f64; 2]) {
    let started = std::thread::Builder::new()
        .name("zoom-motion".into())
        .spawn({
            let context = context.clone();
            move || {
                keep_up_with_the_screen();
                let link = RefreshLink::start(screen_point);
                let mut seen = refreshes().count;
                let mut at = Instant::now();
                while draw(&context, serial, at) {
                    if link.is_some() {
                        (seen, at) = RefreshLink::wait(seen);
                    } else {
                        std::thread::sleep(Duration::from_millis(8));
                        at = Instant::now();
                    }
                }
            }
        });
    if let Err(error) = started {
        log::warn!("No thread for the zoom animation, showing its end: {error}");
        let mut display = context.display.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(display) = display.as_mut() {
            display.finish_zoom(&context.device, &context.queue);
        }
    }
}

/// The frames of a movement come before the photo's decode and development,
/// which keep every core busy with many threads.
fn keep_up_with_the_screen() {
    // SAFETY: changes the calling thread's own class only.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
    };
}

/// Draws the zoom where it is at `at`; whether it goes on.
fn draw(context: &GpuContext, serial: u64, at: Instant) -> bool {
    let mut display = context.display.lock().unwrap_or_else(|e| e.into_inner());
    display
        .as_mut()
        .is_some_and(|display| display.step_zoom(&context.device, &context.queue, serial, at))
}

/// The refreshes seen so far, of any display link.
struct Refreshes {
    count: u64,
    /// When a frame drawn for the last one is on screen.
    shown_at: Option<Instant>,
}

/// Static, so that a callback still running while its link stops reads
/// nothing freed.
static REFRESHES: Mutex<Refreshes> = Mutex::new(Refreshes {
    count: 0,
    shown_at: None,
});
static REFRESHED: Condvar = Condvar::new();

fn refreshes() -> std::sync::MutexGuard<'static, Refreshes> {
    REFRESHES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The refreshes of one display.
struct RefreshLink(CFRetained<CVDisplayLink>);

impl RefreshLink {
    // The display links of NSView, NSWindow and NSScreen need the main
    // thread's run loop, whose delays this thread exists to avoid.
    #[allow(deprecated)]
    fn start([x, y]: [f64; 2]) -> Option<Self> {
        let mut id: CGDirectDisplayID = 0;
        let mut found = 0;
        // SAFETY: both pointers are to live variables, room for one display.
        let error = unsafe { CGGetDisplaysWithPoint(CGPoint { x, y }, 1, &mut id, &mut found) };
        let mut link: *mut CVDisplayLink = std::ptr::null_mut();
        // SAFETY: `link` is a live variable the call stores the new link in.
        let made = unsafe {
            if error == CGError::Success && found > 0 {
                CVDisplayLink::create_with_cg_display(id, (&mut link).into())
            } else {
                CVDisplayLink::create_with_active_cg_displays((&mut link).into())
            }
        };
        if made != kCVReturnSuccess {
            return None;
        }
        // SAFETY: a created link comes with one reference, taken over here.
        let link = Self(unsafe { CFRetained::from_raw(std::ptr::NonNull::new(link)?) });
        // SAFETY: `refreshed` uses statics only.
        let set = unsafe {
            link.0
                .set_output_callback(Some(refreshed), std::ptr::null_mut())
        };
        (set == kCVReturnSuccess && link.0.start() == kCVReturnSuccess).then_some(link)
    }

    /// Waits for the next refresh after `seen`, at most [`REFRESH_TIMEOUT`]:
    /// the refreshes seen then, and the time to draw the movement for.
    fn wait(seen: u64) -> (u64, Instant) {
        let (now, waited) = REFRESHED
            .wait_timeout_while(refreshes(), REFRESH_TIMEOUT, |now| now.count == seen)
            .unwrap_or_else(|e| e.into_inner());
        let shown_at = now.shown_at.filter(|_| !waited.timed_out());
        (now.count, shown_at.unwrap_or_else(Instant::now))
    }
}

impl Drop for RefreshLink {
    #[allow(deprecated)]
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// On the display link's thread; `REFRESHES` is never held during a draw.
unsafe extern "C-unwind" fn refreshed(
    _link: std::ptr::NonNull<CVDisplayLink>,
    now: std::ptr::NonNull<CVTimeStamp>,
    output: std::ptr::NonNull<CVTimeStamp>,
    _flags: CVOptionFlags,
    _flags_out: std::ptr::NonNull<CVOptionFlags>,
    _context: *mut std::ffi::c_void,
) -> CVReturn {
    // SAFETY: Core Video passes two time stamps alive for the call.
    let ticks = unsafe {
        output
            .as_ref()
            .hostTime
            .saturating_sub(now.as_ref().hostTime)
    };
    let ahead = Duration::from_secs_f64(ticks as f64 / CVGetHostClockFrequency());
    let mut refreshes = refreshes();
    refreshes.count += 1;
    // At most a few refreshes ahead, whatever the time stamps say.
    refreshes.shown_at = Some(Instant::now() + ahead.min(Duration::from_millis(50)));
    drop(refreshes);
    REFRESHED.notify_all();
    kCVReturnSuccess
}
