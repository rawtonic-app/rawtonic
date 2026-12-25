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
//!   only while it holds the processor ([`Holds`]) and asked-for
//!   work waits for that turn ([`TurnWait`]).

use std::cell::Cell;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

thread_local! {
    /// Whether this thread does something the photographer asked for; `None`
    /// until someone says.
    static ASKED: Cell<Option<bool>> = const { Cell::new(None) };
    /// How many times this thread holds each [`Held`].
    static HOLDS: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
}

#[cfg(test)]
thread_local! {
    /// The waits of asked-for work this thread made: the shared counts also
    /// hold those of tests running beside it.
    pub(super) static ASKED_WAITS: Cell<usize> = const { Cell::new(0) };
}

/// What one render holds and others wait for.
#[derive(Clone, Copy)]
pub(super) enum Held {
    /// The processor the viewer's frames take turns at.
    Viewer,
    /// The exports' (`ProcessorSlot::background`).
    Exports,
    /// A foreground turn: exports wait for its end too, at their processor
    /// and between their tiles.
    Foreground,
}

impl Held {
    pub(super) fn processor(exports: bool) -> Self {
        if exports { Self::Exports } else { Self::Viewer }
    }
}

struct Waits {
    /// Asked-for work waiting for a compile.
    asked: usize,
    /// Other work waiting for a compile while it holds a [`Held`].
    holder: [usize; 3],
    /// Asked-for work waiting for that.
    turns: [usize; 3],
}

impl Waits {
    fn awaited(&self) -> bool {
        self.asked > 0 || (0..3).any(|held| self.holder[held] > 0 && self.turns[held] > 0)
    }
}

static WAITS: Mutex<Waits> = Mutex::new(Waits {
    asked: 0,
    holder: [0; 3],
    turns: [0; 3],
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
/// work nobody waits for: then nothing inside it is asked for either (a
/// hidden frame renders as the viewer's do).
pub fn asked_for<T>(asked: bool, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ASKED.with(|here| here.set(self.0));
        }
    }
    let outer = ASKED.with(Cell::get);
    let _restore = Restore(outer);
    ASKED.with(|here| here.set(Some(asked && outer != Some(false))));
    work()
}

#[derive(Clone, Copy)]
enum Kind {
    Asked,
    Holder([bool; 3]),
    Unseen,
}

/// A wait of asked-for work this long is told in the log.
const LOGGED_AFTER: Duration = Duration::from_secs(1);

/// This thread stands still for a compile while it lives.
pub(super) struct CompileWait(Kind, Instant);

impl CompileWait {
    pub(super) fn new() -> Self {
        let holds = HOLDS.with(Cell::get).map(|held| held > 0);
        let kind = if ASKED.with(Cell::get) == Some(true) {
            Kind::Asked
        } else if holds.contains(&true) {
            Kind::Holder(holds)
        } else {
            Kind::Unseen
        };
        match kind {
            Kind::Asked => {
                #[cfg(test)]
                ASKED_WAITS.with(|waits| waits.set(waits.get() + 1));
                change(|waits| waits.asked += 1);
            }
            Kind::Holder(holds) => change(|waits| {
                for (count, held) in waits.holder.iter_mut().zip(holds) {
                    *count += usize::from(held);
                }
            }),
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
            Kind::Holder(holds) => change(|waits| {
                for (count, held) in waits.holder.iter_mut().zip(holds) {
                    *count -= usize::from(held);
                }
            }),
            Kind::Unseen => {}
        }
    }
}

/// This thread waits for a processor or a turn while it lives.
pub(super) struct TurnWait(bool, &'static [Held]);

impl TurnWait {
    /// A render waiting for the exports' processor or the viewer's.
    pub(super) fn new(exports: bool) -> Self {
        Self::for_all(if exports {
            &[Held::Exports, Held::Foreground]
        } else {
            &[Held::Viewer]
        })
    }

    /// An export pausing between two tiles while foreground renders run.
    pub(super) fn between_tiles() -> Self {
        Self::for_all(&[Held::Foreground])
    }

    fn for_all(held: &'static [Held]) -> Self {
        let asked = ASKED.with(Cell::get) == Some(true);
        if asked {
            change(|waits| {
                for held in held {
                    waits.turns[*held as usize] += 1;
                }
            });
        }
        Self(asked, held)
    }
}

impl Drop for TurnWait {
    fn drop(&mut self) {
        if self.0 {
            change(|waits| {
                for held in self.1 {
                    waits.turns[*held as usize] -= 1;
                }
            });
        }
    }
}

/// This thread holds a processor (also while the app makes one, outside the
/// turns) or a foreground turn while it lives.
pub(super) struct Holds(Held, std::marker::PhantomData<*const ()>);

fn hold(held: Held, change: impl FnOnce(usize) -> usize) {
    HOLDS.with(|holds| {
        let mut now = holds.get();
        now[held as usize] = change(now[held as usize]);
        holds.set(now);
    });
}

impl Holds {
    pub(super) fn new(held: Held) -> Self {
        hold(held, |times| times + 1);
        Self(held, std::marker::PhantomData)
    }
}

impl Drop for Holds {
    fn drop(&mut self) {
        hold(self.0, |times| times - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_of(wait: &CompileWait) -> &'static str {
        match wait.0 {
            Kind::Asked => "asked",
            Kind::Holder([true, false, false]) => "viewer's holder",
            Kind::Holder([false, true, false]) => "exports' holder",
            Kind::Holder(_) => "a foreground turn's holder",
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
                {
                    let _holds = Holds::new(Held::Viewer);
                    assert_eq!(kind_of(&CompileWait::new()), "viewer's holder");
                }
                // An export run's prewarm (review r1).
                let _holds = Holds::new(Held::Exports);
                assert_eq!(kind_of(&CompileWait::new()), "exports' holder");
                // A hidden frame renders as the viewer's do (Linux's drag
                // draft made ahead, review r1).
                asked_for(true, || {
                    assert_eq!(kind_of(&CompileWait::new()), "exports' holder");
                });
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
        assert!(!waits(0, [0, 0, 0], [0, 0, 0]));
        assert!(waits(1, [0, 0, 0], [0, 0, 0]));
        assert!(!waits(0, [1, 0, 0], [0, 0, 0]), "a tile's, nobody waits");
        assert!(!waits(0, [0, 0, 0], [1, 0, 0]), "a turn without a compile");
        assert!(waits(0, [1, 0, 0], [1, 0, 0]), "a frame behind a tile's");
        assert!(
            waits(0, [0, 1, 0], [0, 1, 1]),
            "an export behind its prewarm"
        );
        assert!(
            !waits(0, [0, 1, 0], [1, 0, 0]),
            "a frame beside that prewarm"
        );
        assert!(
            waits(0, [1, 0, 1], [0, 1, 1]),
            "an export behind a hidden frame's foreground turn (review r2)"
        );
        assert!(!waits(0, [1, 0, 0], [0, 1, 1]), "an export beside a tile's");
    }
}
