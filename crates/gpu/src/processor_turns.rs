//! Turns at the GPU processor: renders the user watches (the Develop view)
//! before background renders (exports, thumbnails).
//!
//! Export workers take the processor one after another, each for a whole
//! photo's render. A Develop frame that queued behind them waited for
//! several, up to 1.9 s during a batch export (notes: parity-gaps/G44). Now
//! a background render does not take the processor while a foreground render
//! waits for it, nor, while frames follow one another, within
//! [`FOREGROUND_PAUSE`] after one ends, so a drag keeps the processor until
//! it stops; a background render already running still finishes first. After
//! a single frame it goes on at once: the open photo's one frame after a
//! paste held every grid tile back for the pause (notes:
//! benchmark-results/copytile1-2026-12-26).
//!
//! A background render that already runs kept the processor for the whole
//! photo: on an M4 Pro a 45 MP export render takes ~0.9 s on the GPU, and
//! the first frame of a drag waited for it. Exports therefore render on a
//! processor of their own ([`ProcessorSlot::background`]): they take no
//! turn, so foreground renders never wait for them, and they pause between
//! their tiles while foreground renders run (notes: parity-gaps/G44).

use super::compile_waits::{Held, Holds};
use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, LockResult, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// How long background renders wait after a foreground render of a run of
/// them ([`FRAMES_FOLLOW`]) ends: longer than the gap between two frames of
/// a drag, so that no export render starts between them.
pub(super) const FOREGROUND_PAUSE: Duration = Duration::from_millis(250);

/// A foreground render asked for within this time after the one before
/// ended follows it (a drag, the frames of a photo switch): more are likely
/// to come.
const FRAMES_FOLLOW: Duration = Duration::from_millis(500);

/// How long background renders wait at most for a foreground frame being
/// prepared ([`ProcessorTurns::prepare`]). The preparation may itself wait
/// for something a background render holds (memory), so the wait must end.
const PREPARATION_LIMIT: Duration = Duration::from_secs(1);

thread_local! {
    static PREVIEW_JOB: Cell<Option<usize>> = const { Cell::new(None) };

    /// The slot with turns (address) whose `scoped` render this thread runs,
    /// and how many of its turns that render has ended without the result
    /// being known yet.
    static SHARED_SCOPE: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

/// One preview job can take several foreground turns, for example for
/// tone measurements before the display pass. Only its first turn decides
/// whether it follows another frame. Live cells between passes take their
/// own turns outside this scope.
pub struct PreviewJobTurns(usize);

impl Default for PreviewJobTurns {
    fn default() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl PreviewJobTurns {
    pub fn run<R>(&self, render: impl FnOnce() -> R) -> R {
        struct Restore(Option<usize>);
        impl Drop for Restore {
            fn drop(&mut self) {
                PREVIEW_JOB.set(self.0);
            }
        }
        let _restore = Restore(PREVIEW_JOB.replace(Some(self.0)));
        render()
    }
}

#[cfg(test)]
thread_local! {
    /// How many turns this thread holds; lets tests tell what a render does
    /// while others wait for the processor.
    pub(super) static HELD: Cell<usize> = const { Cell::new(0) };
}

#[derive(Default)]
struct State {
    /// A render holds its turn (it has or is about to lock the slot).
    taken: bool,
    /// The render holding the turn is a foreground render.
    foreground_runs: bool,
    /// Foreground renders waiting for a turn.
    waiting: usize,
    /// Foreground frames being prepared, and when the latest began.
    preparing: usize,
    prepares_since: Option<Instant>,
    /// When the last foreground render or preparation ended.
    ended: Option<Instant>,
    /// When the last foreground render ended.
    frame_ended: Option<Instant>,
    /// None for independent turns outside the preview worker.
    preview_job: Option<usize>,
    /// The foreground render under way, or the last one, followed another.
    follows: bool,
    /// A frame was prepared and has not ended yet: its preparation decided
    /// `follows` (it may take longer than `FRAMES_FOLLOW`).
    prepared: bool,
    /// Background renders wait the pause after `ended`.
    pauses: bool,
    /// Background renders blocked in `wait_for_foreground`; lets tests
    /// release a foreground render only once a waiter is really waiting.
    #[cfg(test)]
    background_waiting: usize,
}

impl State {
    /// A foreground render is asked for, or its preparation begins.
    fn frame_begins(&mut self) {
        let job = PREVIEW_JOB.get();
        if job.is_some() && job == self.preview_job {
            return;
        }
        self.preview_job = job;
        if !self.prepared {
            self.follows = self.foreground_runs
                || self.waiting > 0
                || self
                    .frame_ended
                    .is_some_and(|ended| ended.elapsed() < FRAMES_FOLLOW);
        }
    }

    fn frame_ends(&mut self) {
        let now = Some(Instant::now());
        (self.ended, self.frame_ended) = (now, now);
        self.prepared = false;
        self.pauses = self.follows;
    }

    /// The prepared frame is still to come: the pause holds until it does.
    fn preparation_ends(&mut self) {
        self.ended = Some(Instant::now());
        self.pauses = true;
    }

    /// How long a foreground frame's preparation still holds background
    /// renders back.
    fn preparation_left(&self) -> Duration {
        self.prepares_since
            .filter(|_| self.preparing > 0)
            .map_or(Duration::ZERO, |since| {
                PREPARATION_LIMIT.saturating_sub(since.elapsed())
            })
    }
}

/// A GPU processor slot and whether foreground renders use it.
pub struct ProcessorSlot<T> {
    slot: Mutex<T>,
    background_only: bool,
    /// A render on it ran out of graphics memory (`scoped`).
    discard: AtomicBool,
    /// Renders on a slot with turns that ended their turn inside `scoped`
    /// and have not yet set the discard mark: background renders do not
    /// take a turn meanwhile, foreground renders never wait for it.
    unresolved: AtomicUsize,
    /// Signals `unresolved` reaching zero (with `scoping`'s lock).
    resolved: Condvar,
    /// The thread whose scoped render is under way (`scoped`) and the
    /// others waiting for it.
    scoping: Mutex<Option<ThreadId>>,
    scoping_ended: Condvar,
}

impl<T> ProcessorSlot<T> {
    /// The slot of the Develop view's renders and of the background
    /// renders that share its processor (thumbnails): they take turns.
    pub const fn new(value: T) -> Self {
        Self {
            slot: Mutex::new(value),
            background_only: false,
            discard: AtomicBool::new(false),
            unresolved: AtomicUsize::new(0),
            resolved: Condvar::new(),
            scoping: Mutex::new(None),
            scoping_ended: Condvar::new(),
        }
    }

    /// A slot only background renders use (exports): a render
    /// on it takes no turn and pauses between its tiles for foreground
    /// renders, which it cannot hold up.
    pub const fn background(value: T) -> Self {
        Self {
            slot: Mutex::new(value),
            background_only: true,
            discard: AtomicBool::new(false),
            unresolved: AtomicUsize::new(0),
            resolved: Condvar::new(),
            scoping: Mutex::new(None),
            scoping_ended: Condvar::new(),
        }
    }
}

impl<T> ProcessorSlot<T> {
    /// Whether only background renders (exports) use this slot.
    pub fn background_only(&self) -> bool {
        self.background_only
    }

    /// Runs a render on this slot's processor, `work` returning its result
    /// once the GPU's error scopes are read (`gpu_scoped`), and one at a
    /// time per background-only slot (the exports') until the result is
    /// known; on a slot with turns (the Develop view's, thumbnails) the
    /// background renders take no turn until it is, the foreground ones
    /// never wait. When the render ran out of
    /// graphics memory the processor may hold a texture or pipeline it could
    /// not allocate (wgpu hands out an invalid object and keeps it), which
    /// would fail every later render on it even once memory is free: the
    /// next render that locks the slot builds a new processor
    /// (`take_discarded`). The scopes are read only after the render
    /// released the processor, so another render must not take it before
    /// the mark is set: it would reuse the invalid object and fail with a
    /// validation error nobody retries (notes: parity-gaps/G66). A render
    /// nested in one of its own thread goes on at once.
    pub fn scoped<R>(&self, work: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
        if !self.background_only {
            return self.scoped_with_turns(work);
        }
        let me = std::thread::current().id();
        let mut scoping = self.scoping.lock().unwrap_or_else(PoisonError::into_inner);
        if *scoping == Some(me) {
            drop(scoping);
            return work();
        }
        while scoping.is_some() {
            scoping = self
                .scoping_ended
                .wait(scoping)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *scoping = Some(me);
        drop(scoping);
        /// Hands the slot on, also when `work` panics.
        struct Handoff<'a, T>(&'a ProcessorSlot<T>);
        impl<T> Drop for Handoff<'_, T> {
            fn drop(&mut self) {
                *self
                    .0
                    .scoping
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
                self.0.scoping_ended.notify_all();
            }
        }
        let _handoff = Handoff(self);
        self.mark_discard(work())
    }

    /// A slot with turns: a gate in front of them would let a background
    /// render hold up a frame, so the turns carry it: a render that ends
    /// its turn here counts as unresolved until its mark is set, and
    /// background renders take no turn meanwhile (`TURNS.lock`); foreground
    /// renders never wait for it. (Notes: parity-gaps/G66.)
    fn scoped_with_turns<R>(&self, work: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
        let addr = std::ptr::from_ref(self) as usize;
        if SHARED_SCOPE.with(Cell::get).is_some() {
            return self.mark_discard(work());
        }
        SHARED_SCOPE.with(|scope| scope.set(Some((addr, 0))));
        /// Marks the renders resolved, also when `work` panics.
        struct Resolve<'a, T>(&'a ProcessorSlot<T>);
        impl<T> Drop for Resolve<'_, T> {
            fn drop(&mut self) {
                let registered = SHARED_SCOPE
                    .with(Cell::take)
                    .map_or(0, |(_, registered)| registered);
                if registered > 0 {
                    let held = self
                        .0
                        .scoping
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    self.0.unresolved.fetch_sub(registered, Ordering::SeqCst);
                    drop(held);
                    self.0.resolved.notify_all();
                }
            }
        }
        let resolve = Resolve(self);
        let result = self.mark_discard(work());
        drop(resolve);
        result
    }

    fn mark_discard<R>(&self, result: Result<R, String>) -> Result<R, String> {
        if let Err(error) = &result
            && rawtonic_runtime::gpu_memory::is_gpu_out_of_memory(error)
        {
            self.discard.store(true, Ordering::SeqCst);
        }
        result
    }

    /// Waits until no render that ended its turn in `scoped` is unresolved.
    fn wait_resolved(&self) {
        let mut held = self.scoping.lock().unwrap_or_else(PoisonError::into_inner);
        while self.unresolved.load(Ordering::SeqCst) > 0 {
            held = self
                .resolved
                .wait(held)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Whether the processor is to be built anew (`scoped`); once.
    pub(super) fn take_discarded(&self) -> bool {
        self.discard.swap(false, Ordering::SeqCst)
    }
}

impl<T> ProcessorSlot<Option<T>> {
    /// Empties the slot unless a render holds it; what it held.
    pub fn take_if_idle(&self) -> Option<T> {
        self.slot.try_lock().ok()?.take()
    }
}

impl<T> Deref for ProcessorSlot<T> {
    type Target = Mutex<T>;

    fn deref(&self) -> &Mutex<T> {
        &self.slot
    }
}

pub(super) struct ProcessorTurns {
    state: Mutex<State>,
    changed: Condvar,
}

/// The app's Develop processor slot takes its turns here.
pub(super) static TURNS: ProcessorTurns = ProcessorTurns::new();

impl ProcessorTurns {
    pub(super) const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                taken: false,
                foreground_runs: false,
                waiting: 0,
                preparing: 0,
                prepares_since: None,
                ended: None,
                frame_ended: None,
                preview_job: None,
                follows: false,
                prepared: false,
                pauses: false,
                #[cfg(test)]
                background_waiting: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Locks `slot` in turn: a foreground render once no render holds a
    /// turn, a background render once, besides, no foreground render waits,
    /// is prepared or has ended as one of a run within [`FOREGROUND_PAUSE`]. Every waiter
    /// checks again when a turn ends, so one queued earlier gets no
    /// precedence. A render on a background-only slot takes no turn: it
    /// waits only for the foreground renders, and for the slot.
    pub(super) fn lock<'a, T>(
        &'a self,
        slot: &'a ProcessorSlot<T>,
        foreground: bool,
    ) -> LockResult<TurnGuard<'a, T>> {
        debug_assert!(
            !(foreground && slot.background_only),
            "foreground renders do not use a background-only processor"
        );
        let mut state = self.state();
        if foreground {
            state.frame_begins();
            state.waiting += 1;
            while state.taken {
                state = self
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            state.waiting -= 1;
        } else {
            loop {
                if !slot.background_only {
                    // Holding nothing: a render that ended its turn in
                    // `scoped` sets its mark in a moment.
                    drop(state);
                    slot.wait_resolved();
                    state = self.state();
                }
                state = self
                    .wait_for_foreground(state, !slot.background_only, Some(&slot.unresolved))
                    .0;
                // Ended a turn meanwhile: wait for its mark as well.
                if slot.background_only || slot.unresolved.load(Ordering::SeqCst) == 0 {
                    break;
                }
            }
        }
        let takes_turn = !slot.background_only;
        #[cfg(test)]
        if takes_turn {
            HELD.with(|held| held.set(held.get() + 1));
        }
        state.taken |= takes_turn;
        state.foreground_runs |= foreground;
        drop(state);
        // Uncontended but for callers outside the turns (the app's
        // pipeline prewarm) and, on a background-only slot, other
        // background renders.
        let pending = SHARED_SCOPE
            .with(Cell::get)
            .is_some_and(|(addr, _)| addr == std::ptr::from_ref(slot) as usize)
            .then_some(&slot.unresolved);
        let turn = |guard| TurnGuard {
            guard,
            turns: self,
            foreground,
            takes_turn,
            pending,
            _holds: (
                Holds::new(Held::processor(slot.background_only)),
                foreground.then(|| Holds::new(Held::Foreground)),
            ),
        };
        match slot.lock() {
            Ok(guard) => Ok(turn(guard)),
            Err(poisoned) => Err(PoisonError::new(turn(poisoned.into_inner()))),
        }
    }

    /// Waits until no foreground render runs, waits, is prepared
    /// ([`Self::prepare`]) or has ended as one of a run within
    /// [`FOREGROUND_PAUSE`] (and, with `for_turn`, no render holds a turn);
    /// true if it had to.
    fn wait_for_foreground<'a>(
        &self,
        mut state: MutexGuard<'a, State>,
        for_turn: bool,
        unresolved: Option<&AtomicUsize>,
    ) -> (MutexGuard<'a, State>, bool) {
        let mut waited = false;
        loop {
            let pause = state
                .ended
                .filter(|_| state.pauses)
                .map_or(Duration::ZERO, |ended| {
                    FOREGROUND_PAUSE.saturating_sub(ended.elapsed())
                })
                .max(state.preparation_left());
            if unresolved.is_some_and(|count| count.load(Ordering::SeqCst) > 0) {
                return (state, true);
            }
            let taken = state.foreground_runs || (for_turn && state.taken);
            if !taken && state.waiting == 0 && pause.is_zero() {
                return (state, waited);
            }
            waited = true;
            #[cfg(test)]
            {
                state.background_waiting += 1;
            }
            state = if taken || state.waiting > 0 {
                self.changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner)
            } else {
                self.changed
                    .wait_timeout(state, pause)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            };
            #[cfg(test)]
            {
                state.background_waiting -= 1;
            }
        }
    }
}

/// The locked slot; gives the turn back when dropped (a foreground render's
/// also records when it ended).
pub(super) struct TurnGuard<'a, T> {
    guard: MutexGuard<'a, T>,
    turns: &'a ProcessorTurns,
    foreground: bool,
    /// Off on a background-only slot.
    takes_turn: bool,
    /// Set on a render inside `ProcessorSlot::scoped` of a slot with turns:
    /// its result is unknown until the turn has ended.
    pending: Option<&'a AtomicUsize>,
    /// A compile this render waits for keeps the others waiting too.
    _holds: (Holds, Option<Holds>),
}

impl<T> TurnGuard<'_, T> {
    /// Whether the render may pause in its course for foreground renders:
    /// it holds no turn they wait for.
    pub(super) fn pauses_for_foreground(&self) -> bool {
        !self.takes_turn
    }
}

impl ProcessorTurns {
    /// A background render on a background-only slot, between two of its
    /// tiles: waits while foreground renders run; true if it did.
    pub(super) fn pause_for_foreground(&self) -> bool {
        self.wait_for_foreground(self.state(), false, None).1
    }
}

impl ProcessorTurns {
    /// A foreground frame's GPU work before it asks for its turn begins (the
    /// warp of a new preview base): background renders start nothing beside
    /// it, for [`PREPARATION_LIMIT`] at most, nor between it and the frame.
    pub(super) fn prepare(&self) -> Preparation<'_> {
        let mut state = self.state();
        state.frame_begins();
        state.prepared = true;
        state.preparing += 1;
        state.prepares_since = Some(Instant::now());
        Preparation(self)
    }
}

/// A foreground frame is being prepared until this drops.
pub struct Preparation<'a>(&'a ProcessorTurns);

impl Drop for Preparation<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.preparing -= 1;
        state.preparation_ends();
        drop(state);
        self.0.changed.notify_all();
    }
}

impl ProcessorTurns {
    /// Whether a foreground render runs or waits, or ended within `window`.
    pub(super) fn foreground_within(&self, window: Duration) -> bool {
        let state = self.state();
        state.foreground_runs
            || state.waiting > 0
            || state.ended.is_some_and(|ended| ended.elapsed() < window)
    }
}

impl<T> Deref for TurnGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> DerefMut for TurnGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> Drop for TurnGuard<'_, T> {
    fn drop(&mut self) {
        if !self.takes_turn {
            return;
        }
        #[cfg(test)]
        HELD.with(|held| held.set(held.get() - 1));
        let mut state = self.turns.state();
        if let Some(unresolved) = self.pending {
            // Under the turns' lock: no background render sees the turn
            // free and the render unresolved at different times.
            unresolved.fetch_add(1, Ordering::SeqCst);
            SHARED_SCOPE
                .with(|scope| scope.set(scope.get().map(|(addr, count)| (addr, count + 1))));
        }
        state.taken = false;
        state.foreground_runs = false;
        if self.foreground {
            state.frame_ends();
        }
        drop(state);
        self.turns.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc::channel;

    fn turns() -> &'static ProcessorTurns {
        Box::leak(Box::new(ProcessorTurns::new()))
    }

    /// Waits until `turns` counts `n` waiting foreground renders.
    fn until_waiting(turns: &ProcessorTurns, n: usize) {
        while turns.state().waiting != n {
            std::thread::yield_now();
        }
    }

    /// The Develop view's frame goes before an export that asked first:
    /// with a plain mutex either could win.
    #[test]
    fn a_waiting_foreground_render_goes_before_background_renders() {
        let turns = turns();
        let slot: &'static ProcessorSlot<Vec<&str>> =
            Box::leak(Box::new(ProcessorSlot::new(Vec::new())));
        let running = turns.lock(slot, false).unwrap();
        let (sent, order) = channel();
        let foreground = std::thread::spawn({
            let sent = sent.clone();
            move || {
                turns.lock(slot, true).unwrap().push("foreground");
                sent.send(()).unwrap();
            }
        });
        until_waiting(turns, 1);
        let backgrounds: Vec<_> = (0..3)
            .map(|_| {
                let sent = sent.clone();
                std::thread::spawn(move || {
                    turns.lock(slot, false).unwrap().push("background");
                    sent.send(()).unwrap();
                })
            })
            .collect();
        // The background renders reach their wait.
        std::thread::sleep(Duration::from_millis(50));
        drop(running);
        foreground.join().unwrap();
        for background in backgrounds {
            background.join().unwrap();
        }
        assert_eq!(order.try_iter().count(), 4);
        let order = slot.lock().unwrap();
        assert_eq!(order[0], "foreground");
        assert_eq!(order.len(), 4);
    }

    /// Export renders that queued while another render ran do not get the
    /// processor before a Develop frame that asks after them.
    #[test]
    fn background_renders_queued_earlier_do_not_go_before_a_foreground_render() {
        // A plain mutex hands itself to any of its waiters: a few rounds.
        for _ in 0..5 {
            let turns = turns();
            let slot: &'static ProcessorSlot<Vec<&str>> =
                Box::leak(Box::new(ProcessorSlot::new(Vec::new())));
            let running = turns.lock(slot, false).unwrap();
            let backgrounds: Vec<_> = (0..6)
                .map(|_| {
                    std::thread::spawn(move || {
                        turns.lock(slot, false).unwrap().push("background");
                    })
                })
                .collect();
            // The background renders reach their wait.
            std::thread::sleep(Duration::from_millis(30));
            let foreground = std::thread::spawn(move || {
                turns.lock(slot, true).unwrap().push("foreground");
            });
            until_waiting(turns, 1);
            // The foreground render reaches its wait.
            std::thread::sleep(Duration::from_millis(10));
            drop(running);
            foreground.join().unwrap();
            for background in backgrounds {
                background.join().unwrap();
            }
            let order = slot.lock().unwrap();
            assert_eq!(order[0], "foreground");
            assert_eq!(order.len(), 7);
        }
    }

    /// An export render that queued during a Develop frame still waits out
    /// the pause after it.
    #[test]
    fn a_background_render_queued_during_a_foreground_render_waits_out_the_pause() {
        let turns = turns();
        let slot: &'static ProcessorSlot<()> = Box::leak(Box::new(ProcessorSlot::new(())));
        drop(turns.lock(slot, true).unwrap());
        let frame = turns.lock(slot, true).unwrap();
        let (sent, taken) = channel();
        let background = std::thread::spawn(move || {
            let _turn = turns.lock(slot, false).unwrap();
            sent.send(Instant::now()).unwrap();
        });
        // The background render reaches its wait.
        std::thread::sleep(Duration::from_millis(50));
        drop(frame);
        let ended = Instant::now();
        let taken = taken.recv().unwrap();
        background.join().unwrap();
        assert!(taken.duration_since(ended) >= FOREGROUND_PAUSE - Duration::from_millis(5));
    }

    /// A drag's next frame arrives after its previous one ended: background
    /// renders wait the pause after a foreground render that followed
    /// another, then go on.
    #[test]
    fn background_renders_wait_out_the_pause_after_a_foreground_render() {
        let turns = turns();
        let slot = Arc::new(ProcessorSlot::new(()));
        for _ in 0..2 {
            drop(turns.lock(&slot, true).unwrap());
        }
        let ended = Instant::now();
        drop(turns.lock(&slot, false).unwrap());
        assert!(ended.elapsed() >= FOREGROUND_PAUSE);
        // No foreground render since: at once.
        let start = Instant::now();
        drop(turns.lock(&slot, false).unwrap());
        assert!(start.elapsed() < FOREGROUND_PAUSE);
    }

    /// COPYTILE1: the open photo's one frame after a paste, its base
    /// prepared or not, holds no tile back once it has ended.
    #[test]
    fn a_background_render_goes_on_at_once_after_a_single_foreground_render() {
        for prepared in [false, true] {
            let turns = turns();
            let slot = ProcessorSlot::new(());
            if prepared {
                drop(turns.prepare());
            }
            drop(turns.lock(&slot, true).unwrap());
            let ended = Instant::now();
            drop(turns.lock(&slot, false).unwrap());
            assert!(ended.elapsed() < FOREGROUND_PAUSE / 2, "{prepared}");
        }
    }

    #[test]
    fn only_another_preview_job_starts_a_run_of_frames() {
        for prepared in [false, true] {
            let turns = turns();
            let slot = ProcessorSlot::new(());
            for follows in [false, true] {
                let job = PreviewJobTurns::default();
                if prepared {
                    job.run(|| drop(turns.prepare()));
                }
                for _ in 0..3 {
                    job.run(|| drop(turns.lock(&slot, true).unwrap()));
                    assert_eq!(turns.state().pauses, follows);
                }
            }
        }
    }

    #[test]
    fn a_live_cell_between_preview_passes_counts_as_another_frame() {
        let turns = turns();
        let slot = ProcessorSlot::new(());
        let job = PreviewJobTurns::default();
        job.run(|| drop(turns.lock(&slot, true).unwrap()));
        drop(turns.lock(&slot, true).unwrap());
        assert!(turns.state().pauses);
        job.run(|| drop(turns.lock(&slot, true).unwrap()));
        assert!(turns.state().pauses);
    }

    /// A frame whose base takes long to prepare still follows the one
    /// before its preparation.
    #[test]
    fn a_frame_prepared_for_long_still_follows_the_one_before() {
        let turns = turns();
        let slot = ProcessorSlot::new(());
        drop(turns.lock(&slot, true).unwrap());
        let base = turns.prepare();
        std::thread::sleep(FRAMES_FOLLOW);
        drop(base);
        drop(turns.lock(&slot, true).unwrap());
        let ended = Instant::now();
        drop(turns.lock(&slot, false).unwrap());
        assert!(ended.elapsed() >= FOREGROUND_PAUSE);
    }

    /// The warp of a new preview base runs before its frame asks for a turn:
    /// a thumbnail measuring beside it made it 11 to 29 ms (notes:
    /// benchmark-results/switch3-2026-12-23).
    #[test]
    fn a_background_render_starts_nothing_beside_a_frames_preparation() {
        let turns = turns();
        let slot: &'static ProcessorSlot<()> = Box::leak(Box::new(ProcessorSlot::new(())));
        let preparation = turns.prepare();
        let (sent, done) = channel();
        let thumbnail = std::thread::spawn(move || {
            drop(turns.lock(slot, false).unwrap());
            sent.send(()).unwrap();
        });
        assert!(done.recv_timeout(Duration::from_millis(100)).is_err());
        // Nor does the thumbnail slip in between the preparation and its
        // frame, which itself never waits.
        drop(preparation);
        assert!(done.recv_timeout(FOREGROUND_PAUSE / 2).is_err());
        drop(turns.lock(slot, true).unwrap());
        // It was a single frame: the thumbnail goes on.
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        thumbnail.join().unwrap();
    }

    /// LINREL1: a geometry drag announces each frame's new base within the
    /// pause after the frame before. The Crop panel's photo in a webview,
    /// which the user watches meanwhile, is rendered between them; a
    /// thumbnail still waits for the end of the drag.
    #[test]
    fn the_crop_panels_photo_is_rendered_during_a_geometry_drag_and_a_thumbnail_is_not() {
        use super::super::{THUMBNAIL_CALLER, UNCROPPED_PREVIEW_CALLER, foreground_turn};
        let turns = turns();
        let slot: &'static ProcessorSlot<()> = Box::leak(Box::new(ProcessorSlot::new(())));
        let first = turns.prepare();
        let renders = [UNCROPPED_PREVIEW_CALLER, THUMBNAIL_CALLER].map(|caller| {
            let (sent, done) = channel();
            let render = std::thread::spawn(move || {
                drop(turns.lock(slot, foreground_turn(caller, false)).unwrap());
                sent.send(Instant::now()).unwrap();
            });
            (render, done)
        });
        drop(first);
        for _ in 0..4 {
            let base = turns.prepare();
            std::thread::sleep(Duration::from_millis(50));
            drop(base);
            drop(turns.lock(slot, true).unwrap());
        }
        let ended = Instant::now();
        let [crop, thumbnail] = renders.map(|(render, done)| {
            let at = done.recv_timeout(Duration::from_secs(5)).unwrap();
            render.join().unwrap();
            at
        });
        assert!(crop < ended, "the Crop panel's photo waited out the drag");
        assert!(thumbnail > ended, "a thumbnail ran beside a new base");
    }

    /// A preparation waiting for memory a thumbnail holds must not keep that
    /// thumbnail waiting for it.
    #[test]
    fn a_background_render_waits_for_a_preparation_only_so_long() {
        let turns = turns();
        let slot = ProcessorSlot::new(());
        let started = Instant::now();
        let _preparation = turns.prepare();
        drop(turns.lock(&slot, false).unwrap());
        assert!(started.elapsed() >= PREPARATION_LIMIT);
        assert!(started.elapsed() < PREPARATION_LIMIT * 5);
    }

    /// The export's CPU share follows the Develop view's frames: while one
    /// runs and for the window after it ends, not before or later.
    #[test]
    fn foreground_within_covers_a_running_frame_and_the_window_after_it() {
        let turns = turns();
        let slot: &'static ProcessorSlot<()> = Box::leak(Box::new(ProcessorSlot::new(())));
        let window = Duration::from_millis(100);
        assert!(!turns.foreground_within(window));
        drop(turns.lock(slot, false).unwrap());
        assert!(!turns.foreground_within(window), "a background render");
        let frame = turns.lock(slot, true).unwrap();
        assert!(turns.foreground_within(window));
        drop(frame);
        assert!(turns.foreground_within(window));
        std::thread::sleep(window);
        assert!(!turns.foreground_within(window));
    }

    /// An export render on its own processor holds up no Develop frame:
    /// before, both took the one processor and the frame waited for the
    /// whole export render.
    #[test]
    fn a_foreground_render_does_not_wait_for_a_render_on_a_background_only_slot() {
        let turns = turns();
        let shared: &'static ProcessorSlot<()> = Box::leak(Box::new(ProcessorSlot::new(())));
        let exports: &'static ProcessorSlot<()> =
            Box::leak(Box::new(ProcessorSlot::background(())));
        let export = turns.lock(exports, false).unwrap();
        assert!(export.pauses_for_foreground());
        let (sent, done) = channel();
        let frame = std::thread::spawn(move || {
            drop(turns.lock(shared, true).unwrap());
            sent.send(()).unwrap();
        });
        done.recv_timeout(Duration::from_secs(5))
            .expect("the frame renders while the export render runs");
        frame.join().unwrap();
        drop(export);
        // Renders on the shared slot hold a turn and never pause in their course.
        assert!(!turns.lock(shared, false).unwrap().pauses_for_foreground());
    }

    /// Between two tiles, an export render on its own processor waits
    /// while a Develop frame renders and for the pause after it.
    #[test]
    fn a_background_only_render_pauses_between_tiles_for_foreground_renders() {
        let turns = turns();
        let shared: &'static ProcessorSlot<()> = Box::leak(Box::new(ProcessorSlot::new(())));
        let exports: &'static ProcessorSlot<()> =
            Box::leak(Box::new(ProcessorSlot::background(())));
        drop(turns.lock(shared, true).unwrap());
        let frame = turns.lock(shared, true).unwrap();
        let (sent, resumed) = channel();
        let export = std::thread::spawn(move || {
            let _render = turns.lock(exports, false).unwrap();
            sent.send(Instant::now()).unwrap();
        });
        // The export waits to start while the frame renders.
        assert!(resumed.recv_timeout(Duration::from_millis(50)).is_err());
        drop(frame);
        let ended = Instant::now();
        let started = resumed.recv().unwrap();
        export.join().unwrap();
        assert!(started.duration_since(ended) >= FOREGROUND_PAUSE - Duration::from_millis(5));

        // Started, it pauses at its next tile for a frame begun since.
        let render = turns.lock(exports, false).unwrap();
        let frame = turns.lock(shared, true).unwrap();
        let (sent, resumed) = channel();
        let tiles = std::thread::spawn(move || {
            assert!(turns.pause_for_foreground());
            sent.send(Instant::now()).unwrap();
        });
        // Release the frame only once the tile thread waits for it: on a
        // loaded machine the thread can start later than the pause after it.
        while turns.state().background_waiting == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(resumed.recv_timeout(Duration::from_millis(50)).is_err());
        drop(frame);
        let ended = Instant::now();
        let resumed = resumed.recv().unwrap();
        tiles.join().unwrap();
        assert!(resumed.duration_since(ended) >= FOREGROUND_PAUSE - Duration::from_millis(5));
        drop(render);
        // No frame since: it goes on at once.
        std::thread::sleep(FOREGROUND_PAUSE);
        assert!(!turns.pause_for_foreground());
    }

    /// A render that ran out of graphics memory has the next render build a
    /// new processor, once; other failures and successes keep it.
    #[test]
    fn a_render_out_of_graphics_memory_discards_its_processor() {
        let slot = ProcessorSlot::background(Some(1));
        let _ = slot.scoped::<()>(|| Err("The file is damaged".to_string()));
        let _ = slot.scoped(|| Ok(()));
        assert!(!slot.take_discarded());
        let error = rawtonic_runtime::gpu_memory::gpu_out_of_memory("render");
        assert_eq!(
            slot.scoped::<()>(|| Err(error.clone())),
            Err(error),
            "the error is passed on"
        );
        assert!(slot.take_discarded());
        assert!(!slot.take_discarded(), "once");
    }

    /// Another export worker does not take the processor between the failed
    /// render releasing it and the discard mark: it waits and then finds
    /// the processor to be built anew, never the invalid one.
    #[test]
    fn a_slot_with_turns_is_not_gated() {
        let slot = ProcessorSlot::new(Some(1));
        let _ = slot.scoped(|| {
            // A render nested from another thread is not held up.
            std::thread::scope(|scope| scope.spawn(|| slot.scoped(|| Ok(()))).join().unwrap())
        });
    }

    /// Thumbnails on the shared slot: a second one does not take the turn
    /// a failed render ended before its mark, while a Develop frame goes on.
    #[test]
    fn a_thumbnail_never_gets_the_processor_a_failed_thumbnail_left() {
        let turns = turns();
        let slot: &'static ProcessorSlot<Option<&str>> =
            Box::leak(Box::new(ProcessorSlot::new(Some("invalid"))));
        let (released, released_rx) = channel();
        let (go, go_rx) = channel::<()>();
        let first = std::thread::spawn(move || {
            slot.scoped::<()>(|| {
                drop(turns.lock(slot, false).unwrap());
                released.send(()).unwrap();
                go_rx.recv().unwrap();
                Err(rawtonic_runtime::gpu_memory::gpu_out_of_memory("render"))
            })
        });
        released_rx.recv().unwrap();
        let (got, got_rx) = channel();
        let second = std::thread::spawn(move || {
            slot.scoped(|| {
                let mut processor = turns.lock(slot, false).unwrap();
                if slot.take_discarded() {
                    processor.take();
                }
                got.send(*processor).unwrap();
                Ok(())
            })
        });
        assert!(
            got_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "the second thumbnail waits for the mark"
        );
        // The Develop frame is not held up by the window.
        let started = Instant::now();
        drop(turns.lock(slot, true).unwrap());
        assert!(started.elapsed() < Duration::from_millis(50));
        go.send(()).unwrap();
        assert!(first.join().unwrap().is_err());
        second.join().unwrap().unwrap();
        assert_eq!(got_rx.recv().unwrap(), None, "a fresh processor");
    }

    /// Several thumbnails at once, one failing: none deadlocks, none sees
    /// the processor the failed one left.
    #[test]
    fn concurrent_thumbnails_with_a_failure_never_reuse_the_discarded_processor() {
        let turns = turns();
        let slot: &'static ProcessorSlot<Option<u32>> =
            Box::leak(Box::new(ProcessorSlot::new(Some(0))));
        let seen_invalid = &*Box::leak(Box::new(AtomicBool::new(false)));
        let workers: Vec<_> = (0..8u32)
            .map(|n| {
                std::thread::spawn(move || {
                    for round in 0..20u32 {
                        let _ = slot.scoped(|| {
                            let mut processor = turns.lock(slot, false).unwrap();
                            if slot.take_discarded() {
                                *processor = Some(0);
                            }
                            // 99 = a processor that held an invalid object.
                            if *processor == Some(99) {
                                seen_invalid.store(true, Ordering::SeqCst);
                            }
                            if n == 3 && round % 5 == 0 {
                                *processor = Some(99);
                                drop(processor);
                                std::thread::sleep(Duration::from_millis(2));
                                return Err(rawtonic_runtime::gpu_memory::gpu_out_of_memory("r"));
                            }
                            Ok(())
                        });
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        assert!(!seen_invalid.load(Ordering::SeqCst));
    }

    #[test]
    fn a_second_worker_never_gets_the_processor_a_failed_render_left() {
        let turns = turns();
        let slot: &'static ProcessorSlot<Option<&str>> =
            Box::leak(Box::new(ProcessorSlot::background(Some("invalid"))));
        let (released, released_rx) = channel();
        let (go, go_rx) = channel::<()>();
        let first = std::thread::spawn(move || {
            slot.scoped::<()>(|| {
                drop(turns.lock(slot, false).unwrap());
                // The processor is free; the error scopes are not read yet.
                released.send(()).unwrap();
                go_rx.recv().unwrap();
                Err(rawtonic_runtime::gpu_memory::gpu_out_of_memory("render"))
            })
        });
        released_rx.recv().unwrap();
        let (got, got_rx) = channel();
        let second = std::thread::spawn(move || {
            slot.scoped(|| {
                let mut processor = turns.lock(slot, false).unwrap();
                if slot.take_discarded() {
                    processor.take();
                }
                got.send(*processor).unwrap();
                Ok(())
            })
        });
        assert!(
            got_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "the second worker waits for the mark"
        );
        go.send(()).unwrap();
        assert!(first.join().unwrap().is_err());
        second.join().unwrap().unwrap();
        assert_eq!(got_rx.recv().unwrap(), None, "a fresh processor");
    }

    /// Memory pressure frees an idle processor, never one a render holds.
    #[test]
    fn only_an_idle_slot_is_emptied() {
        let slot = ProcessorSlot::background(Some(1));
        let render = slot.lock().unwrap();
        assert_eq!(slot.take_if_idle(), None);
        drop(render);
        assert_eq!(slot.take_if_idle(), Some(1));
        assert_eq!(*slot.lock().unwrap(), None);
    }

    /// A poisoned slot is handed on (the caller resets it), and a
    /// foreground render that panicked still counts as ended.
    #[test]
    fn a_poisoned_slot_is_handed_on() {
        let turns = turns();
        let slot = Arc::new(ProcessorSlot::new(1));
        let poisoner = Arc::clone(&slot);
        let _ = std::thread::spawn(move || {
            let _guard = turns.lock(&poisoner, true);
            panic!("render failed");
        })
        .join();
        assert_eq!(turns.state().waiting, 0);
        let Err(poisoned) = turns.lock(&slot, false) else {
            panic!("the slot is poisoned");
        };
        assert_eq!(**poisoned.get_ref(), 1);
    }
}
