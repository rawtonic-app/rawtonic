//! Turns between an idle compile, an export and an AI network run on the
//! CPU (G76/COLD2).
//!
//! Under a compile limit (AMD's Windows Vulkan driver) one display variant's
//! compile commits about 4.4 GB in its helper process, and a Subject mask on
//! the CPU about 2.2–2.5 GB above its model in the app. On an integrated
//! GPU both come out of the same 14–16 GB: together with the app they
//! reached 8.25–8.5 GB on a Radeon 680M laptop (G76/WSMOKE20), each alone
//! stays within 6.6 GB. So the two take turns there (`enable`):
//!
//! - a run the photographer asked for (a click on Subject) goes before an
//!   idle compile nobody waits for: the helper stops and compiles again
//!   afterwards;
//! - an idle compile goes before a run made ahead (the masks computed when
//!   a photo opens, a warm-up): the run waits until the compile is done;
//! - a compile a frame or an export waits for and a run asked for are both
//!   what the photographer waits for: whichever came later waits;
//! - a compile a frame or an export waits for does not wait for a run made
//!   ahead that is in progress: it starts beside it, and the runs made
//!   ahead are told to stop (`on_awaited_compile`). WMV8/DVL5: after a lost
//!   GPU device the shown photograph's display variant had to compile again
//!   while the Subject mask computed ahead held its turn with a model load
//!   that did not end, and the multi view stayed soft for 35 s and more;
//! - an export and a run do not overlap either (the app alone reached
//!   7.6 GB with a mask computed ahead beside a JPEG export, WSMOKE20): the
//!   export waits for the run in progress (the app stops one made ahead),
//!   and runs made ahead wait for the export. A run asked for waits only
//!   for the export's photos in flight (`try_export_photo`), and the export's
//!   next photo waits for it (`asked_run_comes_first`; the app's memory
//!   budget holds it back too): the photographer's click comes before the
//!   rest of a batch, a photo already running is not stopped (G74/AISUB1:
//!   a Subject click waited 31 s for an eight-photo export on a Radeon
//!   680M, AICPU2).
//! - an export does not wait for a model load nobody asked for
//!   (`AiRun::Load`: a warm-up's optimized-graph build, a preload; no
//!   network run): the load is not stopped (its native initialization
//!   cannot be), the export starts beside it and the app's memory budget
//!   admits its photos beside the load's reservation; the load waits for an
//!   export in progress or waiting before it starts, and the app's next
//!   step made ahead waits for the export (G74/AILP1 should_fix (b): an
//!   export asked for during the build-ahead's 13-15 s low-peak graph load
//!   on a Radeon 680M waited for it).
//!
//! Exports and compiles keep out of each other's way elsewhere
//! (`gpu_processing::wait_for_running_compiles`, the app's memory guard).
//!
//! Nothing is held where `enable` was not called (every other computer).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Who asked for an AI network run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiRun {
    /// The photographer, and they wait for it.
    Asked,
    /// The app, ahead of a click.
    Ahead,
    /// The app, for work the memory budget granted as the photographer's
    /// (a pending AI layer of the open photo, a P1 grant held before the
    /// turn): toward compiles a run made ahead, toward exports a run asked
    /// for. It waits only for an export's photos in flight and the next
    /// photo waits for it, as the budget holds that photo back for its
    /// grant anyway; waiting for the whole export with the grant held left
    /// a click behind it and the export behind the click (G74/AISUB1
    /// review r1).
    Pending,
    /// The app loads a model nobody asked for, without running it (a
    /// warm-up that builds the optimized CPU graph, a preload): toward
    /// compiles a run made ahead; an export does not wait for it, and it
    /// does not start while an export runs or waits (see the module).
    Load,
}

impl AiRun {
    /// Toward exports it comes before the next photo.
    fn before_photos(self) -> bool {
        matches!(self, AiRun::Asked | AiRun::Pending)
    }
}

/// How long a compile that found a run in its way counts as waiting: runs
/// made ahead do not start in that time (the idle worker asks again every
/// 250 ms).
const COMPILE_WAITS: Duration = Duration::from_secs(1);

#[derive(Default)]
struct State {
    /// AI runs in progress.
    runs: usize,
    /// Of `runs`, those made ahead (`AiRun::Ahead`, `AiRun::Pending`,
    /// `AiRun::Load`).
    ahead_runs: usize,
    /// Of `runs`, the model loads nobody asked for (`AiRun::Load`), which
    /// an export does not wait for.
    loads: usize,
    /// Of `runs`, those an export's next photo waits for
    /// (`AiRun::before_photos`).
    first_runs: usize,
    /// Runs an export's next photo waits for that wait for their turn.
    first_waiting: usize,
    /// Asked runs waiting for a compile to end.
    asked_waiting: usize,
    /// An idle compile is in progress.
    compiling: bool,
    /// When a compile last found a run in its way.
    compile_waited: Option<Instant>,
    /// Exports in progress.
    exports: usize,
    /// Exports waiting for the runs in progress to end.
    exports_waiting: usize,
    /// Photos of exports in flight (`try_export_photo`).
    export_photos: usize,
}

/// The turns of one process (`TURNS`); tests make their own.
#[derive(Default)]
struct Turns {
    state: Mutex<State>,
    changed: Condvar,
}

static TURNS: Turns = Turns {
    state: Mutex::new(State {
        runs: 0,
        ahead_runs: 0,
        loads: 0,
        first_runs: 0,
        first_waiting: 0,
        asked_waiting: 0,
        compiling: false,
        compile_waited: None,
        exports: 0,
        exports_waiting: 0,
        export_photos: 0,
    }),
    changed: Condvar::new(),
};
static ENABLED: AtomicBool = AtomicBool::new(false);

/// From now on idle compiles and AI network runs take turns in this
/// process: for an integrated GPU under a compile limit whose AI models run
/// on the CPU.
pub fn enable() {
    if !ENABLED.swap(true, Ordering::SeqCst) {
        log::info!("GPU idle compiles and AI runs on the CPU take turns");
    }
}

fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

/// Whether `enable` was called: `ai_run` may wait.
pub fn takes_turns() -> bool {
    enabled()
}

/// An AI network run's turn, held while it lives.
#[must_use = "the run's turn ends when this drops"]
pub struct AiRunTurn(Option<(&'static Turns, AiRun)>);

impl Drop for AiRunTurn {
    fn drop(&mut self) {
        if let Some((turns, kind)) = self.0 {
            turns.run_ended(kind);
        }
    }
}

/// An idle compile's turn, held while it lives.
#[must_use = "the compile's turn ends when this drops"]
pub(crate) struct CompileTurn(Option<&'static Turns>);

impl Drop for CompileTurn {
    fn drop(&mut self) {
        if let Some(turns) = self.0 {
            turns.compile_ended();
        }
    }
}

/// An export's turn, held while it lives.
#[must_use = "the export's turn ends when this drops"]
pub struct ExportTurn(Option<&'static Turns>);

impl Drop for ExportTurn {
    fn drop(&mut self) {
        if let Some(turns) = self.0 {
            turns.export_ended();
        }
    }
}

/// A photo of an export in flight, counted while it lives
/// (`try_export_photo`).
#[must_use = "the photo counts until this drops"]
pub struct ExportPhotoTurn(Option<&'static Turns>);

impl Drop for ExportPhotoTurn {
    fn drop(&mut self) {
        if let Some(turns) = self.0 {
            turns.export_photo_ended();
        }
    }
}

/// Counts a photo of an export as in flight from its admission until it is
/// written or failed: a run asked for waits for it, not for the export
/// between photos. Never waits: `None` when a run the next photo waits for
/// (`asked_run_comes_first`) got in first, checked and counted at once.
/// Always a (no-op) turn where turns are not enabled.
pub fn try_export_photo() -> Option<ExportPhotoTurn> {
    if !enabled() {
        return Some(ExportPhotoTurn(None));
    }
    TURNS.export_photo_turn()
}

/// Whether the next photo of an export waits: a run the photographer asked
/// for (or a pending one, `AiRun::Pending`) is in progress or waits for its
/// turn. False where turns are not enabled.
pub fn asked_run_comes_first() -> bool {
    enabled() && TURNS.asked_run_comes_first()
}

/// Whether a model load nobody asked for (`AiRun::Load`) is in progress,
/// which an export does not wait for: its memory stays held until it ends,
/// so an export's photo does not start beside it without its grant (the
/// app's memory budget). False where turns are not enabled.
pub fn model_load_in_progress() -> bool {
    enabled() && TURNS.lock().loads > 0
}

/// Waits until no AI network run is in progress (a model load nobody asked
/// for, `AiRun::Load`, does not count) and takes an export's turn: runs
/// made ahead and such loads wait while it lives, runs asked for only while
/// one of its photos is in flight (`try_export_photo`). Stop the runs made
/// ahead first (they can be stopped). Returns at once where turns are not
/// enabled.
pub fn export() -> ExportTurn {
    if !enabled() {
        return ExportTurn(None);
    }
    let started = Instant::now();
    TURNS.export();
    let waited = started.elapsed();
    if waited >= Duration::from_millis(250) {
        log::info!("Export waited {:.1} s for an AI run", waited.as_secs_f64());
    }
    ExportTurn(Some(&TURNS))
}

/// Waits for an AI network run's turn (see the module) and takes it. Call
/// on the thread that runs the network, right before the run. Returns at
/// once where turns are not enabled.
pub fn ai_run(kind: AiRun) -> AiRunTurn {
    if !enabled() {
        return AiRunTurn(None);
    }
    let started = Instant::now();
    TURNS.run(kind);
    let waited = started.elapsed();
    if waited >= Duration::from_millis(250) {
        log::info!(
            "AI run ({kind:?}) waited {:.1} s for an idle shader compile or an export",
            waited.as_secs_f64()
        );
    }
    AiRunTurn(Some((&TURNS, kind)))
}

/// Who is told that a compile a frame or an export waits for starts beside
/// runs made ahead (`on_awaited_compile`).
static AWAITED_COMPILE: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> =
    std::sync::OnceLock::new();

/// Calls `stop_ahead_runs` when a compile a frame or an export waits for
/// starts beside AI runs made ahead (see the module): the app stops them,
/// as it does for an export. Set once.
pub fn on_awaited_compile(stop_ahead_runs: impl Fn() + Send + Sync + 'static) {
    let _ = AWAITED_COMPILE.set(Box::new(stop_ahead_runs));
}

/// An idle compile's turn if no AI run is in progress, else `None` (the
/// compile asks again; runs made ahead wait for it meanwhile). `awaited`:
/// a frame or an export waits for the compile, which then is refused only
/// by runs asked for (in progress or waiting), not by runs made ahead.
/// Always a turn where turns are not enabled.
pub(crate) fn compile(awaited: bool) -> Option<CompileTurn> {
    if !enabled() {
        return Some(CompileTurn(None));
    }
    let (granted, beside_ahead) = TURNS.compile(awaited);
    if beside_ahead > 0 {
        log::warn!(
            "GPU idle compile a frame or an export waits for starts beside {beside_ahead} AI run(s) made ahead; they are told to stop"
        );
        if let Some(stop) = AWAITED_COMPILE.get() {
            stop();
        }
    }
    granted.then_some(CompileTurn(Some(&TURNS)))
}

/// An idle compile waits for its turn elsewhere (the start's first frame,
/// `idle_compiles::StartWindow`): runs made ahead do not start for
/// `COMPILE_WAITS`, as when a compile found a run in its way. Without it a
/// Subject mask made ahead took the CPUs and its turn while the start
/// window held the plan, and the Basic-panel variant's helper then waited
/// 12 s more for that run on a cold Radeon 680M (G76/WQA4, WCC6).
pub(crate) fn compile_waits() {
    if enabled() {
        TURNS.compile_waits();
    }
}

/// Whether a run of the photographer (asked for, or on their grant: a
/// pending layer) waits for its turn, for an export's photos in flight or a
/// compile. The app's export does not keep to few CPUs meanwhile: the run
/// waits for the export's photo to end (G74/OBJW7 review r1).
pub fn photographer_run_waits() -> bool {
    enabled() && TURNS.first_run_waits()
}

/// Whether a run the photographer asked for waits for the compile in
/// progress: an idle compile nobody waits for stops for it.
pub(crate) fn asked_run_waits() -> bool {
    enabled() && TURNS.lock().asked_waiting > 0
}

impl Turns {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn run(&self, kind: AiRun) {
        let mut state = self.lock();
        if kind == AiRun::Asked {
            state.asked_waiting += 1;
        }
        if kind.before_photos() {
            state.first_waiting += 1;
        }
        loop {
            let compile_waits = state
                .compile_waited
                .is_some_and(|at| at.elapsed() < COMPILE_WAITS);
            // Beside a run in progress the compile cannot start anyway, and
            // a computation that takes a turn inside another's (a mask that
            // needs a second network) must not wait for itself.
            // Likewise an export that waits goes before every run that
            // comes after it. A run asked for waits for an export's photos
            // in flight, not for the export between them.
            // A model load nobody asked for starts no turn inside
            // another's: it waits for an export that waits too.
            let export_holds = match kind {
                AiRun::Asked | AiRun::Pending => state.export_photos > 0,
                AiRun::Ahead => state.exports > 0,
                AiRun::Load => state.exports > 0 || state.exports_waiting > 0,
            };
            let wait = state.compiling
                || export_holds
                || (state.runs == state.loads
                    && (state.exports_waiting > 0 || (kind != AiRun::Asked && compile_waits)));
            if !wait {
                break;
            }
            // `compile_waited` runs out without a signal.
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if kind == AiRun::Asked {
            state.asked_waiting -= 1;
        }
        state.runs += 1;
        if kind != AiRun::Asked {
            state.ahead_runs += 1;
        }
        if kind == AiRun::Load {
            state.loads += 1;
        }
        if kind.before_photos() {
            state.first_waiting -= 1;
            state.first_runs += 1;
        }
    }

    fn run_ended(&self, kind: AiRun) {
        let mut state = self.lock();
        state.runs -= 1;
        if kind != AiRun::Asked {
            state.ahead_runs -= 1;
        }
        if kind == AiRun::Load {
            state.loads -= 1;
        }
        if kind.before_photos() {
            state.first_runs -= 1;
        }
        drop(state);
        self.changed.notify_all();
    }

    fn export(&self) {
        let mut state = self.lock();
        state.exports_waiting += 1;
        // A model load nobody asked for goes on beside the export.
        while state.runs > state.loads {
            state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        state.exports_waiting -= 1;
        state.exports += 1;
    }

    fn export_ended(&self) {
        let mut state = self.lock();
        state.exports -= 1;
        drop(state);
        self.changed.notify_all();
    }

    /// The guard of `try_export_photo`: built only when the photo was
    /// counted, so a refused photo's drop subtracts nothing (review r2).
    fn export_photo_turn(&'static self) -> Option<ExportPhotoTurn> {
        self.try_export_photo().then(|| ExportPhotoTurn(Some(self)))
    }

    fn try_export_photo(&self) -> bool {
        let mut state = self.lock();
        if state.first_runs > 0 || state.first_waiting > 0 {
            return false;
        }
        state.export_photos += 1;
        true
    }

    fn export_photo_ended(&self) {
        let mut state = self.lock();
        state.export_photos -= 1;
        drop(state);
        self.changed.notify_all();
    }

    fn first_run_waits(&self) -> bool {
        self.lock().first_waiting > 0
    }

    fn asked_run_comes_first(&self) -> bool {
        let state = self.lock();
        state.first_runs > 0 || state.first_waiting > 0
    }

    /// Whether the compile has its turn, and beside how many runs made
    /// ahead it starts (only an `awaited` one does).
    fn compile(&self, awaited: bool) -> (bool, usize) {
        let mut state = self.lock();
        // An asked run that waits goes first: the compile that stopped for
        // it must not start again before it took its turn. Runs made ahead
        // in progress refuse only a compile nobody waits for.
        let asked_runs = state.runs - state.ahead_runs;
        let refused = if awaited {
            asked_runs > 0
        } else {
            state.runs > 0
        };
        // An asked run that waits while an export holds its turn starts
        // only after that export, which may wait for this very compile (its
        // variant): it does not hold a compile somebody waits for (DVL5
        // review r3: an export and a pasted Landscape mask waited for each
        // other for good). An idle compile nobody waits for still gives way.
        let asked_holds = state.asked_waiting > 0 && !(awaited && state.exports > 0);
        if refused || asked_holds {
            state.compile_waited = Some(Instant::now());
            return (false, 0);
        }
        state.compiling = true;
        state.compile_waited = None;
        (true, state.ahead_runs)
    }

    fn compile_waits(&self) {
        let mut state = self.lock();
        if !state.compiling {
            state.compile_waited = Some(Instant::now());
        }
    }

    fn compile_ended(&self) {
        let mut state = self.lock();
        state.compiling = false;
        drop(state);
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn turns() -> Arc<Turns> {
        Arc::new(Turns::default())
    }

    /// Runs `kind` on a thread; `true` is sent when it has its turn.
    fn start_run(turns: &Arc<Turns>, kind: AiRun) -> std::sync::mpsc::Receiver<bool> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let turns = Arc::clone(turns);
        std::thread::spawn(move || {
            turns.run(kind);
            let _ = sender.send(true);
        });
        receiver
    }

    const SOON: Duration = Duration::from_secs(5);
    const NOT_YET: Duration = Duration::from_millis(300);

    /// A compile and a run never have their turns at the same time: the
    /// compile is refused while a run is in progress, and a run waits for
    /// the compile to end.
    #[test]
    fn a_compile_and_a_run_take_turns() {
        let turns = turns();
        turns.run(AiRun::Ahead);
        assert!(!turns.compile(false).0, "a run is in progress");
        turns.run_ended(AiRun::Ahead);
        assert!(turns.compile(false).0);
        let run = start_run(&turns, AiRun::Ahead);
        assert!(run.recv_timeout(NOT_YET).is_err(), "the compile runs");
        turns.compile_ended();
        assert_eq!(run.recv_timeout(SOON), Ok(true));
    }

    /// A run the photographer asked for is seen by the compile in progress
    /// (which stops when nobody waits for it), and that compile does not
    /// start again before the run had its turn.
    #[test]
    fn an_asked_run_goes_before_an_idle_compile() {
        let turns = turns();
        assert!(turns.compile(false).0);
        assert_eq!(turns.lock().asked_waiting, 0);
        let run = start_run(&turns, AiRun::Asked);
        let seen = Instant::now();
        while turns.lock().asked_waiting == 0 {
            assert!(seen.elapsed() < SOON);
            std::thread::sleep(Duration::from_millis(5));
        }
        // A run made ahead is not: the compile keeps its turn.
        let ahead = start_run(&turns, AiRun::Ahead);
        assert!(ahead.recv_timeout(NOT_YET).is_err());
        assert_eq!(turns.lock().asked_waiting, 1);
        // The helper stopped. Until the run took its turn the compile is
        // refused.
        turns.compile_ended();
        assert_eq!(run.recv_timeout(SOON), Ok(true));
        assert!(!turns.compile(false).0, "the asked run is in progress");
        turns.run_ended(AiRun::Asked);
        // The run made ahead got in with it (no compile was in progress).
        assert_eq!(ahead.recv_timeout(SOON), Ok(true));
        turns.run_ended(AiRun::Ahead);
        assert!(turns.compile(false).0);
    }

    /// An export waits for the run in progress, and runs made ahead wait
    /// for the export, also those that come while it still waits; a run
    /// asked for waits for the export's photos in flight only.
    #[test]
    fn an_export_and_a_run_take_turns() {
        let turns = turns();
        turns.run(AiRun::Asked);
        let (sender, export) = std::sync::mpsc::channel();
        let exporting = Arc::clone(&turns);
        std::thread::spawn(move || {
            exporting.export();
            let _ = sender.send(true);
        });
        assert!(
            export.recv_timeout(NOT_YET).is_err(),
            "a run is in progress"
        );
        turns.run_ended(AiRun::Asked);
        assert_eq!(export.recv_timeout(SOON), Ok(true));
        assert!(turns.try_export_photo());
        let asked = start_run(&turns, AiRun::Asked);
        let ahead = start_run(&turns, AiRun::Ahead);
        assert!(asked.recv_timeout(NOT_YET).is_err(), "a photo is in flight");
        assert!(ahead.recv_timeout(NOT_YET).is_err(), "the export runs");
        turns.export_photo_ended();
        assert_eq!(asked.recv_timeout(SOON), Ok(true));
        assert!(ahead.recv_timeout(NOT_YET).is_err(), "the export runs");
        turns.run_ended(AiRun::Asked);
        turns.export_ended();
        assert_eq!(ahead.recv_timeout(SOON), Ok(true));
    }

    /// G74/AILP1 should_fix (b): an export asked for while a model load
    /// nobody asked for is in progress (the build-ahead's low-peak graph
    /// load, 13-15 s on a Radeon 680M) takes its turn at once; the load is
    /// not stopped and keeps its turn. The next load and runs made ahead
    /// wait for the export, a run asked for still comes before its next
    /// photo, and the export still waits for runs that are not such loads.
    #[test]
    fn an_export_passes_a_model_load_nobody_asked_for() {
        let turns = turns();
        turns.run(AiRun::Load);
        let (sender, export) = std::sync::mpsc::channel();
        let exporting = Arc::clone(&turns);
        std::thread::spawn(move || {
            exporting.export();
            let _ = sender.send(true);
        });
        assert_eq!(
            export.recv_timeout(SOON),
            Ok(true),
            "the export waits for a load nobody asked for"
        );
        // The load goes on beside the export: nothing ended its turn.
        assert_eq!(turns.lock().loads, 1);
        assert_eq!(turns.lock().runs, 1);
        // What comes next made ahead waits for the export.
        let next_load = start_run(&turns, AiRun::Load);
        let ahead = start_run(&turns, AiRun::Ahead);
        assert!(next_load.recv_timeout(NOT_YET).is_err(), "the export runs");
        assert!(ahead.recv_timeout(NOT_YET).is_err(), "the export runs");
        // Its photos do not wait for the load; a click comes before the
        // next photo as without it.
        assert!(!turns.asked_run_comes_first());
        assert!(turns.try_export_photo());
        let asked = start_run(&turns, AiRun::Asked);
        assert!(asked.recv_timeout(NOT_YET).is_err(), "a photo is in flight");
        assert!(turns.asked_run_comes_first());
        turns.export_photo_ended();
        assert_eq!(asked.recv_timeout(SOON), Ok(true));
        turns.run_ended(AiRun::Asked);
        turns.run_ended(AiRun::Load);
        assert!(next_load.recv_timeout(NOT_YET).is_err(), "the export runs");
        turns.export_ended();
        assert_eq!(next_load.recv_timeout(SOON), Ok(true));
        assert_eq!(ahead.recv_timeout(SOON), Ok(true));
        turns.run_ended(AiRun::Ahead);
        turns.run_ended(AiRun::Load);
        // A second export still waits for a run made ahead or asked for in
        // progress beside the load.
        turns.run(AiRun::Ahead);
        let (sender, export) = std::sync::mpsc::channel();
        let exporting = Arc::clone(&turns);
        std::thread::spawn(move || {
            exporting.export();
            let _ = sender.send(true);
        });
        assert!(
            export.recv_timeout(NOT_YET).is_err(),
            "a run made ahead is in progress"
        );
        // A load that comes while the export waits goes after it.
        let late_load = start_run(&turns, AiRun::Load);
        assert!(late_load.recv_timeout(NOT_YET).is_err(), "an export waits");
        turns.run_ended(AiRun::Ahead);
        assert_eq!(export.recv_timeout(SOON), Ok(true));
        assert!(late_load.recv_timeout(NOT_YET).is_err(), "the export runs");
        turns.export_ended();
        assert_eq!(late_load.recv_timeout(SOON), Ok(true));
        turns.run_ended(AiRun::Load);
        let state = turns.lock();
        assert_eq!((state.runs, state.loads, state.ahead_runs), (0, 0, 0));
    }

    /// Toward compiles a model load nobody asked for is a run made ahead:
    /// it refuses an idle compile nobody waits for, a compile a frame or an
    /// export waits for starts beside it (and the app is told to stop it),
    /// and it waits for a compile in progress.
    #[test]
    fn a_model_load_nobody_asked_for_is_made_ahead_toward_compiles() {
        let turns = turns();
        turns.run(AiRun::Load);
        assert_eq!(turns.compile(false), (false, 0), "nobody waits for it");
        assert_eq!(turns.compile(true), (true, 1), "a frame waits for it");
        let load = start_run(&turns, AiRun::Load);
        assert!(load.recv_timeout(NOT_YET).is_err(), "the compile runs");
        turns.compile_ended();
        assert_eq!(load.recv_timeout(SOON), Ok(true));
        turns.run_ended(AiRun::Load);
        turns.run_ended(AiRun::Load);
    }

    /// G74/AISUB1: a run asked for during a batch export comes before the
    /// export's next photo. It waits for the photos in flight (never
    /// stopped), and while it waits or runs the next photo waits for it.
    #[test]
    fn an_asked_run_comes_before_the_next_photo_of_an_export() {
        let turns = turns();
        turns.export();
        assert!(!turns.asked_run_comes_first());
        // Two photos in flight (two export workers).
        assert!(turns.try_export_photo());
        assert!(turns.try_export_photo());
        let asked = start_run(&turns, AiRun::Asked);
        let seen = Instant::now();
        while turns.lock().asked_waiting == 0 {
            assert!(seen.elapsed() < SOON);
            std::thread::sleep(Duration::from_millis(5));
        }
        // The next photo waits for the click.
        assert!(turns.asked_run_comes_first());
        turns.export_photo_ended();
        assert!(asked.recv_timeout(NOT_YET).is_err(), "a photo is in flight");
        assert!(turns.asked_run_comes_first());
        turns.export_photo_ended();
        assert_eq!(asked.recv_timeout(SOON), Ok(true));
        // In progress: the next photo still waits; a run made ahead does
        // not hold it.
        assert!(turns.asked_run_comes_first());
        turns.run_ended(AiRun::Asked);
        assert!(!turns.asked_run_comes_first());
        turns.export_ended();
        turns.run(AiRun::Ahead);
        assert!(!turns.asked_run_comes_first());
        assert!(turns.try_export_photo());
        turns.export_photo_ended();
        turns.run_ended(AiRun::Ahead);
    }

    /// A pending run (a P1 grant held, made ahead) waits for an export's
    /// photos in flight only, and the next photo waits for it; toward a
    /// compile it is a run made ahead. A photo cannot count itself in
    /// flight once such a run got in first (AISUB1 review r1).
    #[test]
    fn a_pending_run_waits_for_the_photos_in_flight_not_the_export() {
        let turns = turns();
        turns.export();
        assert!(turns.try_export_photo());
        let pending = start_run(&turns, AiRun::Pending);
        let seen = Instant::now();
        while turns.lock().first_waiting == 0 {
            assert!(seen.elapsed() < SOON);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!turns.try_export_photo(), "the pending run comes first");
        assert!(turns.first_run_waits(), "it waits for the photo in flight");
        // The refused guard counts nothing, also when dropped (review r2).
        let leaked: &'static Turns = Box::leak(Box::new(Turns::default()));
        leaked.lock().first_waiting = 1;
        assert!(leaked.export_photo_turn().is_none());
        assert_eq!(leaked.lock().export_photos, 0);
        leaked.lock().first_waiting = 0;
        let counted = leaked.export_photo_turn().expect("nothing comes first");
        assert_eq!(leaked.lock().export_photos, 1);
        drop(counted);
        assert_eq!(leaked.lock().export_photos, 0);
        assert!(
            pending.recv_timeout(NOT_YET).is_err(),
            "a photo is in flight"
        );
        turns.export_photo_ended();
        assert_eq!(pending.recv_timeout(SOON), Ok(true));
        assert!(!turns.first_run_waits(), "it runs");
        assert!(turns.asked_run_comes_first());
        assert!(!turns.try_export_photo());
        // Toward a compile a frame waits for it is a run made ahead.
        assert_eq!(turns.compile(true), (true, 1));
        turns.compile_ended();
        turns.run_ended(AiRun::Pending);
        assert!(turns.try_export_photo());
        turns.export_photo_ended();
        turns.export_ended();
    }

    /// An idle compile held elsewhere (the start's first frame) keeps runs
    /// made ahead from starting while it says so, not runs asked for, and
    /// not after it stopped saying so; a run in progress is not held
    /// (G76/WQA4, WCC6).
    #[test]
    fn a_held_idle_compile_goes_before_runs_made_ahead() {
        let turns = turns();
        turns.compile_waits();
        let asked = start_run(&turns, AiRun::Asked);
        assert_eq!(asked.recv_timeout(SOON), Ok(true));
        turns.run_ended(AiRun::Asked);
        turns.compile_waits();
        let ahead = start_run(&turns, AiRun::Ahead);
        for _ in 0..4 {
            assert!(
                ahead.recv_timeout(COMPILE_WAITS / 2).is_err(),
                "a run made ahead started while an idle compile waits"
            );
            turns.compile_waits();
        }
        // The compile has its turn and ends: the run starts.
        assert!(turns.compile(false).0);
        turns.compile_ended();
        assert_eq!(ahead.recv_timeout(COMPILE_WAITS + SOON), Ok(true));
        // A run made ahead in progress goes on; the next waits again.
        turns.compile_waits();
        let next = start_run(&turns, AiRun::Ahead);
        assert_eq!(next.recv_timeout(SOON), Ok(true));
    }

    /// A compile that found a run in its way goes before the runs made
    /// ahead that come after: they wait until it had its turn. A run asked
    /// for does not wait for a compile that has not started.
    #[test]
    fn a_waiting_compile_goes_before_runs_made_ahead() {
        let turns = turns();
        turns.run(AiRun::Ahead);
        assert!(!turns.compile(false).0);
        // A turn taken inside the run's own is not held.
        let inner = start_run(&turns, AiRun::Ahead);
        assert_eq!(inner.recv_timeout(SOON), Ok(true));
        turns.run_ended(AiRun::Ahead);
        turns.run_ended(AiRun::Ahead);
        let ahead = start_run(&turns, AiRun::Ahead);
        assert!(ahead.recv_timeout(NOT_YET).is_err(), "the compile waits");
        assert!(turns.compile(false).0);
        assert!(ahead.recv_timeout(NOT_YET).is_err(), "the compile runs");
        turns.compile_ended();
        assert_eq!(ahead.recv_timeout(SOON), Ok(true));
        // The compile asks again while that run is in progress; a run
        // asked for starts all the same.
        assert!(!turns.compile(false).0);
        let asked = start_run(&turns, AiRun::Asked);
        assert_eq!(asked.recv_timeout(SOON), Ok(true));
        // A compile that stopped asking no longer holds runs made ahead.
        turns.run_ended(AiRun::Asked);
        turns.run_ended(AiRun::Ahead);
        std::thread::sleep(COMPILE_WAITS + Duration::from_millis(100));
        let later = start_run(&turns, AiRun::Ahead);
        assert_eq!(later.recv_timeout(SOON), Ok(true));
    }

    /// A compile a frame or an export waits for starts beside a run made
    /// ahead in progress (and the app is told to stop that run), never
    /// beside a run asked for, in progress or waiting; one nobody waits for
    /// is refused by both (WMV8/DVL5: the shown photograph's variant waited
    /// for a Subject mask computed ahead whose model load did not end).
    #[test]
    fn an_awaited_compile_does_not_wait_for_a_run_made_ahead() {
        let turns = turns();
        turns.run(AiRun::Ahead);
        assert_eq!(turns.compile(false), (false, 0), "nobody waits for it");
        assert_eq!(turns.compile(true), (true, 1), "a frame waits for it");
        // Runs that come now wait for the compile, as beside any other.
        let ahead = start_run(&turns, AiRun::Ahead);
        assert!(ahead.recv_timeout(NOT_YET).is_err(), "the compile runs");
        turns.compile_ended();
        assert_eq!(ahead.recv_timeout(SOON), Ok(true));
        turns.run_ended(AiRun::Ahead);
        turns.run_ended(AiRun::Ahead);
        // A run asked for is what the photographer waits for too.
        turns.run(AiRun::Asked);
        assert_eq!(
            turns.compile(true),
            (false, 0),
            "an asked run is in progress"
        );
        turns.run(AiRun::Ahead);
        assert_eq!(
            turns.compile(true),
            (false, 0),
            "an asked run is in progress"
        );
        turns.run_ended(AiRun::Asked);
        assert_eq!(turns.compile(true), (true, 1));
        turns.compile_ended();
        turns.run_ended(AiRun::Ahead);
        turns.lock().asked_waiting = 1;
        assert_eq!(turns.compile(true), (false, 0), "an asked run waits");
    }

    /// An asked run that waits for an export's photo does not hold the
    /// compile the export (or a frame) waits for: the run cannot start
    /// before the photo ends, and the photo may wait for that compile (DVL5
    /// review r3). A compile nobody waits for still gives way to it.
    #[test]
    fn an_asked_run_behind_an_export_does_not_hold_an_awaited_compile() {
        let turns = turns();
        turns.export();
        // A photo of the export is in flight: the run waits for it.
        assert!(turns.try_export_photo());
        let asked = start_run(&turns, AiRun::Asked);
        let seen = Instant::now();
        while turns.lock().asked_waiting == 0 {
            assert!(seen.elapsed() < SOON);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(turns.compile(false), (false, 0), "nobody waits for it");
        assert_eq!(turns.compile(true), (true, 0), "the export waits for it");
        turns.compile_ended();
        turns.export_photo_ended();
        turns.export_ended();
        assert_eq!(asked.recv_timeout(SOON), Ok(true));
        turns.run_ended(AiRun::Asked);
    }
}
