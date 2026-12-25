//! Who waits for a shader compile: the notice "Preparing graphics for this
//! computer" shows while something the photographer asked for does.
//!
//! A compile alone says nothing about that. Most run beside a frame another
//! pipeline renders already (without a compile limit every new combination
//! of edits compiles its own display variant while the all-enabled one
//! serves it), ahead of use, or for a grid tile. So the threads that wait
//! are counted here, not the compiles (those: `compiles_pending`):
//!
//! - A render or measurement the photographer asked for runs inside
//!   [`asked_for`] (the viewer's frames, Auto, exports). Where such a thread
//!   stands still for a compile, its own or another thread's, it holds a
//!   [`CompileWait`].
//! - Work nobody waits for (thumbnails, measurements beside a frame that is
//!   shown already, compile threads) is not inside it, and its waits count
//!   only while it holds the processor ([`HoldsProcessor`]) and asked-for
//!   work waits for that turn ([`TurnWait`]).

use std::cell::Cell;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

thread_local! {
    /// This thread does something the photographer asked for.
    static ASKED: Cell<bool> = const { Cell::new(false) };
    /// How many turns at the processor this thread holds.
    static HOLDS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// The waits of asked-for work this thread made: the shared counts also
    /// hold those of tests running beside it.
    pub(super) static ASKED_WAITS: Cell<usize> = const { Cell::new(0) };
}

struct Waits {
    /// Asked-for work waiting for a compile.
    asked: usize,
    /// Other work waiting for a compile while it holds the processor.
    holder: usize,
    /// Asked-for work waiting for the processor.
    turns: usize,
}

impl Waits {
    fn awaited(&self) -> bool {
        self.asked > 0 || (self.holder > 0 && self.turns > 0)
    }
}

static WAITS: Mutex<Waits> = Mutex::new(Waits {
    asked: 0,
    holder: 0,
    turns: 0,
});
static CALLBACK: OnceLock<Box<dyn Fn(bool) + Send + Sync>> = OnceLock::new();

/// Calls `callback(true)` when something the photographer asked for starts
/// to wait for a shader compile while nothing did, and `callback(false)`
/// when nothing does any more: a frame, Auto or an export can wait minutes
/// on some drivers (WFQ), and the window then says why. Set once.
pub fn on_compile_awaited(callback: impl Fn(bool) + Send + Sync + 'static) {
    let _ = CALLBACK.set(Box::new(callback));
}

/// Whether something the photographer asked for waits for a compile now.
pub fn compile_awaited() -> bool {
    WAITS.lock().unwrap_or_else(|e| e.into_inner()).awaited()
}

/// The callback runs under the counts' lock, so its calls never arrive out
/// of order.
fn change(change: impl FnOnce(&mut Waits)) {
    let mut waits = WAITS.lock().unwrap_or_else(|e| e.into_inner());
    let before = waits.awaited();
    change(&mut waits);
    let now = waits.awaited();
    if now != before
        && let Some(callback) = CALLBACK.get()
    {
        callback(now);
    }
}

/// Runs `work` as something the photographer asked for (`asked`), or as
/// work nobody waits for.
pub(super) fn asked_for<T>(asked: bool, work: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            ASKED.with(|here| here.set(self.0));
        }
    }
    let _restore = Restore(ASKED.with(|here| here.replace(asked)));
    work()
}

#[derive(Clone, Copy)]
enum Kind {
    Asked,
    Holder,
    Unseen,
}

/// A wait of asked-for work this long is told in the log.
const LOGGED_AFTER: Duration = Duration::from_secs(1);

/// This thread stands still for a compile while it lives.
pub(super) struct CompileWait(Kind, Instant);

impl CompileWait {
    pub(super) fn new() -> Self {
        let kind = if ASKED.with(Cell::get) {
            Kind::Asked
        } else if HOLDS.with(Cell::get) > 0 {
            Kind::Holder
        } else {
            Kind::Unseen
        };
        match kind {
            Kind::Asked => {
                #[cfg(test)]
                ASKED_WAITS.with(|waits| waits.set(waits.get() + 1));
                change(|waits| waits.asked += 1);
            }
            Kind::Holder => change(|waits| waits.holder += 1),
            Kind::Unseen => {}
        }
        Self(kind, Instant::now())
    }
}

impl Drop for CompileWait {
    fn drop(&mut self) {
        match self.0 {
            Kind::Asked => {
                change(|waits| waits.asked -= 1);
                let waited = self.1.elapsed();
                if waited >= LOGGED_AFTER {
                    log::info!(
                        "GPU: a frame, Auto or an export waited {:.1} s for a shader compile",
                        waited.as_secs_f64()
                    );
                }
            }
            Kind::Holder => change(|waits| waits.holder -= 1),
            Kind::Unseen => {}
        }
    }
}

/// This thread waits for its turn at the processor while it lives.
pub(super) struct TurnWait(bool);

impl TurnWait {
    pub(super) fn new() -> Self {
        let asked = ASKED.with(Cell::get);
        if asked {
            change(|waits| waits.turns += 1);
        }
        Self(asked)
    }
}

impl Drop for TurnWait {
    fn drop(&mut self) {
        if self.0 {
            change(|waits| waits.turns -= 1);
        }
    }
}

/// This thread holds the processor the viewer's frames take turns at, while
/// it lives (also the app's making of a new processor, outside the turns).
pub(super) struct HoldsProcessor(std::marker::PhantomData<*const ()>);

impl HoldsProcessor {
    pub(super) fn new() -> Self {
        HOLDS.with(|holds| holds.set(holds.get() + 1));
        Self(std::marker::PhantomData)
    }
}

impl Drop for HoldsProcessor {
    fn drop(&mut self) {
        HOLDS.with(|holds| holds.set(holds.get() - 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_of(wait: &CompileWait) -> &'static str {
        match wait.0 {
            Kind::Asked => "asked",
            Kind::Holder => "holder",
            Kind::Unseen => "unseen",
        }
    }

    #[test]
    fn only_a_wait_of_asked_for_work_or_of_the_processors_holder_counts() {
        assert_eq!(kind_of(&CompileWait::new()), "unseen");
        asked_for(true, || {
            assert_eq!(kind_of(&CompileWait::new()), "asked");
            asked_for(false, || {
                assert_eq!(kind_of(&CompileWait::new()), "unseen");
                let _holds = HoldsProcessor::new();
                assert_eq!(kind_of(&CompileWait::new()), "holder");
            });
            assert_eq!(kind_of(&CompileWait::new()), "asked");
            // A compile thread it starts is not what the photographer asked for.
            let other = std::thread::spawn(|| kind_of(&CompileWait::new()));
            assert_eq!(other.join().unwrap(), "unseen");
        });
        assert_eq!(kind_of(&CompileWait::new()), "unseen");
    }

    #[test]
    fn a_holders_compile_is_awaited_only_while_asked_for_work_waits_for_its_turn() {
        let waits = |asked, holder, turns| {
            Waits {
                asked,
                holder,
                turns,
            }
            .awaited()
        };
        assert!(!waits(0, 0, 0));
        assert!(waits(1, 0, 0));
        assert!(!waits(0, 1, 0), "a tile's compile, nobody waits");
        assert!(!waits(0, 0, 1), "a turn without a compile");
        assert!(waits(0, 1, 1), "a frame waits behind a tile's compile");
    }
}
