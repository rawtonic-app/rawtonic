//! A display frame that waits for its variant gives way to a newer request
//! (G76/SUPS). Under a compile limit a frame can wait for a compile for
//! most of a minute: the first Halation frame on a cold Radeon 680M waited
//! ~53 s for its variant in a helper, a Contrast edit 18.6 s for the
//! planned one (G76/COLD2, WCOLD2C). The processor renders one frame at a
//! time, so turning Halation off again or opening another photo showed only
//! after that compile ended. Lightroom and Capture One always show the
//! latest state: here a caller that can drop a frame (the Develop view's
//! preview worker) renders it inside [`supersedable`], and while the frame
//! waits for a compile it ends as soon as the caller's check says a newer
//! request is waiting, with [`FRAME_SUPERSEDED`]. Only the wait ends; the
//! compile goes on (a helper's job moves to idle time, `idle_compiles`).
//! Renders outside [`supersedable`] (exports, thumbnails) never skip.

use std::cell::RefCell;
use std::sync::Arc;

/// The error of a frame a newer request replaced while it waited
/// ([`supersedable`]); [`is_superseded`] tells it apart from failures.
pub const FRAME_SUPERSEDED: &str =
    "Frame superseded by a newer request while it waited for graphics";

/// Whether a render's `error` is [`FRAME_SUPERSEDED`] (also wrapped in
/// another message).
pub fn is_superseded(error: &str) -> bool {
    error.contains(FRAME_SUPERSEDED)
}

type Check = Box<dyn Fn() -> bool>;

thread_local! {
    static CHECK: RefCell<Option<Check>> = const { RefCell::new(None) };
}

/// Runs `render` on this thread so that a frame of it that waits for a
/// compile ends with [`FRAME_SUPERSEDED`] once `superseded` holds (asked
/// during a shader wait and between expensive native region stages). Nested calls
/// keep the outer check afterwards.
pub fn supersedable<T>(superseded: impl Fn() -> bool + 'static, render: impl FnOnce() -> T) -> T {
    struct Restore(Option<Check>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let outer = self.0.take();
            CHECK.with(|check| *check.borrow_mut() = outer);
        }
    }
    let outer = CHECK.with(|check| check.borrow_mut().replace(Box::new(superseded)));
    let _restore = Restore(outer);
    render()
}

/// Whether the render running on this thread was replaced by a newer
/// request (`supersedable`); false outside one.
pub fn superseded() -> bool {
    CHECK.with(|check| check.borrow().as_ref().is_some_and(|check| check()))
}

/// A pass compiled on first use (effect passes, Clarity's base passes),
/// which a frame waits for as for its display variant (G24/EDA4). Outside
/// [`supersedable`] (exports, thumbnails) the caller compiles it as before.
/// Inside, the compile runs on a thread of its own and the frame waits for
/// it, ending with [`FRAME_SUPERSEDED`] as soon as its check says so: a
/// secondary cell's live frame between the primary's visible region and the
/// whole frame beneath it (checked with `|| true`) gives way at once
/// instead of holding that whole frame for the compile (the first Glow
/// terms pass, notes: benchmark-results/eda2-2026-11-30). The compile goes
/// on; the next frame that needs the pass finds it. The pipeline is the
/// same either way, so no pixel changes.
pub(super) struct LazyPass<T> {
    value: std::sync::OnceLock<T>,
    /// The state of a frame's compile thread (`IDLE`, `COMPILING`, `ENDED`).
    thread: std::sync::atomic::AtomicU8,
}

/// Tests: while a test holds it for writing, frames' compile threads
/// (`LazyPass::get_or_make`) wait before they compile.
#[cfg(test)]
pub(super) static COMPILE_GATE: std::sync::RwLock<()> = std::sync::RwLock::new(());

const IDLE: u8 = 0;
const COMPILING: u8 = 1;
const ENDED: u8 = 2;

impl<T> Default for LazyPass<T> {
    fn default() -> Self {
        Self {
            value: std::sync::OnceLock::new(),
            thread: std::sync::atomic::AtomicU8::new(IDLE),
        }
    }
}

impl<T: Send + Sync + 'static> LazyPass<T> {
    /// The pass if it is made, without waiting.
    pub(super) fn get(&self) -> Option<&T> {
        self.value.get()
    }

    /// The pass, made by `make` if no one has made it: here outside
    /// [`supersedable`], else on a compile thread the frame waits for.
    pub(super) fn get_or_make(
        self: &Arc<Self>,
        make: impl FnOnce() -> T + Send + 'static,
    ) -> Result<&T, String> {
        use std::sync::atomic::Ordering::SeqCst;
        if let Some(value) = self.value.get() {
            return Ok(value);
        }
        // Also behind another thread that makes it already.
        let _waits = super::compile_waits::CompileWait::new();
        if !CHECK.with(|check| check.borrow().is_some()) {
            return Ok(self.value.get_or_init(make));
        }
        if self
            .thread
            .compare_exchange(IDLE, COMPILING, SeqCst, SeqCst)
            .is_ok()
        {
            let this = Arc::clone(self);
            // The compile settings of this thread (a helper's cache, a
            // background or small compile) go with it.
            let context = super::tone_split::CompileContext::here();
            super::spawn_device_thread("pipeline-compile", move || {
                context.enter();
                #[cfg(test)]
                let _gate = COMPILE_GATE.read();
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    this.value.get_or_init(make);
                }));
                this.thread.store(ENDED, SeqCst);
            });
        }
        loop {
            if let Some(value) = self.value.get() {
                return Ok(value);
            }
            if self.thread.load(SeqCst) == ENDED {
                // Published just before it ended.
                if let Some(value) = self.value.get() {
                    return Ok(value);
                }
                // It panicked: the next frame tries again.
                let _ = self.thread.compare_exchange(ENDED, IDLE, SeqCst, SeqCst);
                return Err("A pass's compile ended without the pass".to_string());
            }
            if superseded() {
                return Err(FRAME_SUPERSEDED.to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn only_renders_inside_supersedable_can_be_superseded() {
        assert!(!superseded(), "an export or thumbnail never skips");
        let newer = Rc::new(Cell::new(false));
        // The check stays on this thread: it need not be `Send`.
        let flag = Rc::clone(&newer);
        let outcome = supersedable(
            move || flag.get(),
            || {
                assert!(!superseded());
                newer.set(true);
                superseded()
            },
        );
        assert!(outcome);
        assert!(!superseded(), "the check ends with the render");
    }

    #[test]
    fn a_nested_render_restores_the_outer_check() {
        supersedable(
            || true,
            || {
                supersedable(|| false, || assert!(!superseded()));
                assert!(superseded());
            },
        );
        assert!(!superseded());
    }

    /// A cold pass outside a frame that may give way (an export) compiles
    /// on the caller's thread, as before.
    #[test]
    fn an_export_compiles_a_cold_pass_itself() {
        let pass: Arc<LazyPass<std::thread::ThreadId>> = Arc::default();
        let here = std::thread::current().id();
        assert_eq!(
            *pass.get_or_make(|| std::thread::current().id()).unwrap(),
            here
        );
        assert_eq!(pass.thread.load(std::sync::atomic::Ordering::SeqCst), IDLE);
    }

    /// G24/EDA4: a frame that may give way does not hold its thread for a
    /// cold pass's compile. Checked with `|| true` (a secondary cell between
    /// the primary's visible region and its whole frame) it gives way while
    /// the compile runs on its own thread; the compile goes on, once, and a
    /// later frame finds the pass. A frame whose check stays false waits for
    /// that same compile.
    #[test]
    fn a_frame_gives_way_while_a_cold_pass_compiles() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};
        let pass: Arc<LazyPass<u32>> = Arc::default();
        let compiles = Arc::new(AtomicUsize::new(0));
        let (release, released) = std::sync::mpsc::channel::<()>();
        let make = {
            let compiles = Arc::clone(&compiles);
            move || {
                compiles.fetch_add(1, Ordering::SeqCst);
                released.recv_timeout(Duration::from_secs(30)).unwrap();
                7
            }
        };
        let started = Instant::now();
        let error = supersedable(|| true, || pass.get_or_make(make).copied())
            .expect_err("the frame gave way");
        assert!(is_superseded(&error), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "it waited {:?} for the compile",
            started.elapsed()
        );
        // The next frame that may give way: it starts no second compile.
        let again = supersedable(|| true, || pass.get_or_make(|| 99).copied());
        assert!(again.is_err_and(|e| is_superseded(&e)));
        release.send(()).unwrap();
        // A frame that is not superseded waits for the same compile.
        let waited = supersedable(|| false, || pass.get_or_make(|| 99).copied());
        assert_eq!(waited, Ok(7));
        assert_eq!(compiles.load(Ordering::SeqCst), 1);
        assert_eq!(*pass.get_or_make(|| 99).unwrap(), 7);
    }

    /// A frame's compile that panics leaves no frame waiting for ever: the
    /// waiting frame fails, and the next one compiles again.
    #[test]
    fn a_failed_compile_thread_ends_the_wait() {
        let pass: Arc<LazyPass<u32>> = Arc::default();
        let failed = supersedable(
            || false,
            || pass.get_or_make(|| panic!("the compile panicked")).copied(),
        );
        assert!(failed.is_err_and(|e| !is_superseded(&e)));
        let next = supersedable(|| false, || pass.get_or_make(|| 3).copied());
        assert_eq!(next, Ok(3));
    }

    #[test]
    fn the_error_is_recognised_also_when_wrapped() {
        assert!(is_superseded(FRAME_SUPERSEDED));
        assert!(is_superseded(&format!("Render failed: {FRAME_SUPERSEDED}")));
        assert!(!is_superseded("Preview rendering failed: out of memory"));
    }
}
