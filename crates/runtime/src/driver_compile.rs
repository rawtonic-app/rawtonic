// SPDX-License-Identifier: AGPL-3.0-or-later
//! Graphics driver compiles running in this process (task INTEL2): every
//! pipeline creation of the engine layers (where wgpu's Vulkan, DX12 and
//! Metal backends have the driver compile) and the GPU crate's shader
//! modules count while they run (`running`), and one listener hears when
//! the first starts and the last ends (`on_running`). The app's GPU start
//! guard keeps its crash flag on disk while any runs: a driver that aborts
//! compiling a pipeline after the start's first display variant (issue
//! #1403, Mesa on an Intel Iris Xe, twice in a row) is noticed at the next
//! start like one that aborts compiling that variant.

use std::sync::{Mutex, OnceLock, PoisonError};

/// Compiles running now.
static RUNNING: Mutex<usize> = Mutex::new(0);
static LISTENER: OnceLock<Box<dyn Fn(bool) + Send + Sync>> = OnceLock::new();

/// Calls `listener(true)` before a driver compile starts while none runs
/// and `listener(false)` when the last one ended. It runs under the count's
/// lock: its calls arrive in order, and the `true` call has returned before
/// the compile begins. Set once; false when a listener was set already.
pub fn on_running(listener: impl Fn(bool) + Send + Sync + 'static) -> bool {
    LISTENER.set(Box::new(listener)).is_ok()
}

/// One driver compile, counted while it lives (`running`).
#[must_use = "the compile counts only while this lives"]
pub struct Running(());

/// Counts a driver compile until the returned value is dropped: hold it
/// across the creation call.
pub fn running() -> Running {
    let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    *running += 1;
    if *running == 1
        && let Some(listener) = LISTENER.get()
    {
        listener(true);
    }
    Running(())
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        *running -= 1;
        if *running == 0
            && let Some(listener) = LISTENER.get()
        {
            listener(false);
        }
    }
}

/// Whether a driver compile runs in this process now.
pub fn any_running() -> bool {
    *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn the_listener_hears_the_first_start_and_the_last_end_in_order() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let (seen, counted) = (Arc::clone(&heard), Arc::clone(&calls));
        assert!(on_running(move |running| {
            counted.fetch_add(1, Ordering::SeqCst);
            seen.lock().unwrap().push(running);
        }));
        assert!(!on_running(|_| {}), "set once");
        assert!(!any_running());

        let first = running();
        assert!(any_running());
        let second = running();
        drop(first);
        assert!(any_running(), "one still runs");
        drop(second);
        assert!(!any_running());
        let again = running();
        drop(again);

        assert_eq!(*heard.lock().unwrap(), [true, false, true, false]);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }
}
