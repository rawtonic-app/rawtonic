// SPDX-License-Identifier: AGPL-3.0-or-later
//! Graphics driver compiles running in this process (task INTEL2): every
//! pipeline creation of the engine layers (where wgpu's Vulkan, DX12 and
//! Metal backends have the driver compile) and the GPU crate's shader
//! modules count while they run (`running`), and one listener hears what
//! runs whenever that changes (`on_running`). The app's GPU start guard
//! keeps its crash flag on disk while any runs: a driver that aborts
//! compiling a pipeline after the start's first display variant (issue
//! #1403, Mesa on an Intel Iris Xe, twice in a row) is noticed at the next
//! start like one that aborts compiling that variant.
//!
//! Each compile is the start's or not (`Origin`): a thread doing the
//! start's own work says so (`start_work`), and the GPU crate's compile
//! threads take it over from the thread that planned them. Everything else
//! (a photo's own variant, an export's pipelines, a Fuji RAW's demosaic) is
//! `Later`, however soon after the start it runs: a photo opened with the
//! app ("Open with") compiles within the start's first seconds, and a
//! driver that crashes there crashes for that photo, not at every start.

use std::cell::Cell;
use std::sync::{Mutex, OnceLock, PoisonError};

/// Whose compile it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The start's own pipelines, compiled at every start whatever photo is
    /// shown (the first processor, the pipelines held for its first display
    /// variant).
    Start,
    /// Any other: a photo's, an export's.
    Later,
}

/// Compiles running now: the start's, the others.
static RUNNING: Mutex<(usize, usize)> = Mutex::new((0, 0));
type Listener = Box<dyn Fn(Option<Origin>) + Send + Sync>;
static LISTENER: OnceLock<Listener> = OnceLock::new();

thread_local! {
    /// This thread does the start's own work (`start_work`).
    static START_WORK: Cell<bool> = const { Cell::new(false) };
}

/// What runs, as the listener hears it: nothing, only the start's compiles,
/// or a later one (beside the start's or not: when both run, a crash may
/// be the later one's, which must not count as the start's).
fn heard((start, later): (usize, usize)) -> Option<Origin> {
    if later > 0 {
        Some(Origin::Later)
    } else if start > 0 {
        Some(Origin::Start)
    } else {
        None
    }
}

/// Calls `listener` with what runs (`None`: nothing) whenever that changes:
/// before a compile begins and after one ends. It runs under the count's
/// lock: its calls arrive in order, and the call has returned before the
/// compile begins. Set once; false when a listener was set already.
pub fn on_running(listener: impl Fn(Option<Origin>) + Send + Sync + 'static) -> bool {
    LISTENER.set(Box::new(listener)).is_ok()
}

/// One driver compile, counted while it lives (`running`).
#[must_use = "the compile counts only while this lives"]
pub struct Running(Origin);

fn count(change: impl FnOnce(&mut (usize, usize))) {
    let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    let before = heard(*running);
    change(&mut running);
    let after = heard(*running);
    if before != after
        && let Some(listener) = LISTENER.get()
    {
        listener(after);
    }
}

/// Counts a driver compile until the returned value is dropped: hold it
/// across the creation call. Its origin is this thread's (`start_work`).
pub fn running() -> Running {
    let origin = if in_start_work() {
        Origin::Start
    } else {
        Origin::Later
    };
    count(|(start, later)| match origin {
        Origin::Start => *start += 1,
        Origin::Later => *later += 1,
    });
    Running(origin)
}

impl Drop for Running {
    fn drop(&mut self) {
        let origin = self.0;
        count(|(start, later)| match origin {
            Origin::Start => *start -= 1,
            Origin::Later => *later -= 1,
        });
    }
}

/// Whether a driver compile runs in this process now.
pub fn any_running() -> bool {
    heard(*RUNNING.lock().unwrap_or_else(PoisonError::into_inner)).is_some()
}

/// This thread does the start's own work while the returned value lives:
/// its compiles are `Origin::Start`.
#[must_use = "the thread does the start's work only while this lives"]
pub struct StartWork(bool);

/// Marks this thread's work as the start's (`Origin::Start`) until the
/// returned value is dropped.
pub fn start_work() -> StartWork {
    StartWork(START_WORK.with(|work| work.replace(true)))
}

impl Drop for StartWork {
    fn drop(&mut self) {
        START_WORK.with(|work| work.set(self.0));
    }
}

/// Whether this thread does the start's work: a thread it starts to compile
/// a pipeline the start planned takes it over (`start_work`).
pub fn in_start_work() -> bool {
    START_WORK.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn the_listener_hears_what_runs_in_order() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&heard);
        assert!(on_running(move |running| {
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

        // The start's compiles, then a photo's beside them: the later one
        // is heard while it runs, the start's again after it.
        let start = {
            let _work = start_work();
            assert!(in_start_work());
            running()
        };
        assert!(!in_start_work(), "only while it lives");
        let photo = running();
        drop(photo);
        let nested = {
            let _outer = start_work();
            {
                let _inner = start_work();
            }
            assert!(in_start_work(), "an inner mark keeps the outer one");
            running()
        };
        drop(start);
        drop(nested);

        use Origin::{Later, Start};
        assert_eq!(
            *heard.lock().unwrap(),
            [
                Some(Later),
                None,
                Some(Start),
                Some(Later),
                Some(Start),
                None
            ]
        );
    }
}
