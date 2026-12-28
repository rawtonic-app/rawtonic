// SPDX-License-Identifier: AGPL-3.0-or-later
//! The GPU start's crash guard (task WSF). While a device starts (adapter
//! pick, device creation, the first processor's compile) a flag file names
//! the backends being tried and the step; a crash leaves it for the next
//! start, which then leaves those backends out for one start and says so.
//! The start after that tries the user's choice again, once; if it crashes
//! again, the fallback is kept until the user turns it back in Preferences
//! ("Use automatic again"). A fallback backend that crashes too is left out
//! as well, with a new notice. The processing backend preference itself is
//! never changed: what is left out lives in `gpu-start.json` beside it, so
//! Preferences can show it and nothing changes without the user knowing.
//!
//! When the previous run ended while the first processor compiled
//! (`COMPILE_STAGE`) and another usable backend is left, the fallback is
//! kept at once, without that retry: the retry meets the same shader and
//! driver, so it risks a second crash at start, and keeping the backend
//! that started keeps exports on one backend (issue #1168: one crash in
//! Intel's Windows Vulkan driver, igvk64.dll, in the start's shader
//! compile; notes: parity-gaps/
//! G76-windows-installer-feedback.md). The flag only says where the run
//! ended: a kill in that step (Task Manager) counts the same. A state an
//! earlier version saved after such a crash is kept the same way. If a
//! later windowed start does succeed on Vulkan, that backend is cleared
//! from the saved fallback.
//!
//! After the device started, the flag names the compile step whenever a
//! driver compile runs in the window's process (`FlagKeeper`), not only the
//! first processor's: the pipelines that compile right after the first
//! display variant, and a photo's own variants later, meet the same shader
//! and driver again too (issue #1403: Mesa's Vulkan driver on an
//! Intel Iris Xe, Linux, ended the app twice right after the first display
//! variant, when the flag was already gone, so the guard never saw it). Any
//! end of the run during such a compile counts the same as at start. The
//! start's own compiles (`rawtonic_runtime::driver_compile::Origin::Start`:
//! the start thread's and the compile threads it starts) are named
//! `COMPILE_STAGE`, every other one (a photo's own variant, also one opened
//! with the app within the start's first seconds) `LATER_COMPILE_STAGE`.
//! OpenGL is Linux's last resort (a driver with too few texture units does
//! not start at all, `repeats_at_every_start`), so it is never
//! kept at once: on Linux a crash in the start's compiles gets one start on
//! OpenGL, the retry, and OpenGL after a second one (no crash at every
//! start); a crash in a later compile never keeps OpenGL
//! (`only_open_gl_left`), so one photo does not move every photo to it.
//!
//! A start where the guard left backends out and no backend started
//! (`note_fallback_failed`) releases the exclusion: the next start tries
//! the left-out backends again, once, rather than staying without a GPU.
//!
//! A window's start does not wait for that next start when it can help it
//! (GPURETRY1: a run killed during the first compile on NVIDIA under Linux
//! left the next start with OpenGL only, which did not start there, so no
//! photo could be developed): it tries the left-out backends itself, right
//! after the others failed (`begin_retry_in_start`). That is the
//! `Retrying` step brought forward, with the flag written as at any start,
//! and `retried_in_start` saved before it: while that stands, no start does
//! it again, so after a crash in it the next start runs without a GPU, with
//! its message and the way out, instead of crashing once more. The mark goes
//! at the first start after a run with nothing left out ended without a
//! crash, not once the first display variant is ready: a driver may crash in
//! a compile after it, at every start (issue #1403). The user's own reset or
//! choice removes it too; a quit during the attempt is no crash.
//!
//! Earlier versions switched the preference to OpenGL silently after such a
//! crash; a start that finds OpenGL set says so once.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use rawtonic_runtime::driver_compile::Origin;
use serde::{Deserialize, Serialize};
use wgpu::Backends;

pub(crate) const FLAG_FILE: &str = ".gpu_init_crash_flag";
pub(crate) const STATE_FILE: &str = "gpu-start.json";
/// The flag's step while the start compiles its own pipelines: the first
/// processor, and the pipelines it holds for its first display variant
/// (`Origin::Start`).
pub(crate) const COMPILE_STAGE: &str = "compile";
/// The flag's step while another driver compile runs (a photo's own
/// variant, an export's pipelines; `Origin::Later`), also beside the
/// start's: then the crash may be that photo's.
pub(crate) const LATER_COMPILE_STAGE: &str = "compile-later";

/// What the flag holds while a device starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Flag {
    pid: u32,
    /// The backends being tried, as `WGPU_BACKEND` lists them.
    backends: String,
    /// "adapter", "device" or "compile".
    stage: String,
}

/// A start that crashed while starting the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StartCrash {
    /// The backends it was trying (empty: not known, an older version's flag).
    pub backends: Backends,
    pub stage: String,
}

/// The flag left by an earlier start.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FlagCheck {
    Clean,
    /// The flag belongs to a process that is still running (a concurrent
    /// launch or headless export), not to a crashed one.
    InProgressElsewhere,
    Crashed(StartCrash),
}

/// Backends as a comma list ("vulkan,dx12"), in wgpu's order.
pub(crate) fn names(backends: Backends) -> String {
    wgpu::Backend::ALL
        .into_iter()
        .filter(|backend| backends.contains((*backend).into()))
        .map(wgpu::Backend::to_str)
        .collect::<Vec<_>>()
        .join(",")
}

fn parse(list: &str) -> Backends {
    if list.trim().is_empty() {
        Backends::empty()
    } else {
        Backends::from_comma_list(list) - Backends::NOOP
    }
}

/// Reads the flag; `alive` tells whether a process id still runs.
pub(crate) fn check_flag(path: &Path, alive: impl Fn(u32) -> bool) -> FlagCheck {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return FlagCheck::Clean;
    };
    let flag: Option<Flag> = serde_json::from_str(&contents).ok();
    // Earlier versions wrote the process id only.
    let owner = flag
        .as_ref()
        .map(|f| f.pid)
        .or_else(|| contents.trim().parse::<u32>().ok());
    if owner.is_some_and(|pid| pid != std::process::id() && alive(pid)) {
        return FlagCheck::InProgressElsewhere;
    }
    FlagCheck::Crashed(StartCrash {
        backends: flag
            .as_ref()
            .map_or(Backends::empty(), |f| parse(&f.backends)),
        stage: flag.map_or_else(|| "unknown".to_string(), |f| f.stage),
    })
}

/// What our flag on disk names, and why: the device start's step, or a
/// driver compile running in this process.
#[derive(Debug)]
struct FlagState {
    /// The app ends cleanly: no flag is written again (a quit during a
    /// compile is not a crash).
    exiting: bool,
    /// The quit request the user made, while it lasts (`quit_requested`):
    /// no flag meanwhile; a cancelled quit (`quit_cancelled`) brings it back.
    quitting: Option<u64>,
    /// The device start's step and the backends it tries, while it runs.
    start: Option<(Backends, String)>,
    /// The driver compiles running in this process (`rawtonic_runtime::
    /// driver_compile`): the start's own only, or another one too.
    compiling: Option<Origin>,
    /// The backend this process's device runs on, which the compiles use.
    device: Backends,
    /// What our flag on disk says now (none: no flag of ours).
    written: Option<(Backends, String)>,
}

impl FlagState {
    /// What the flag names now: the start's step first, else a running
    /// compile on the device's backend, else nothing. While the start's
    /// own compile step waits for its first display variant, a photo's
    /// compile beside it (a RAW opened with the app: its X-Trans demosaic,
    /// its own variant) makes it a later compile: the crash may be the
    /// photo's.
    fn wanted(&self) -> Option<(Backends, String)> {
        if self.exiting || self.quitting.is_some() {
            return None;
        }
        if let Some((backends, stage)) = &self.start
            && stage == COMPILE_STAGE
            && self.compiling == Some(Origin::Later)
        {
            return Some((*backends, LATER_COMPILE_STAGE.to_string()));
        }
        self.start.clone().or_else(|| {
            let stage = match self.compiling? {
                Origin::Start => COMPILE_STAGE,
                Origin::Later => LATER_COMPILE_STAGE,
            };
            (!self.device.is_empty()).then(|| (self.device, stage.to_string()))
        })
    }

    /// Quit request `id` ended without quitting: unless a newer request
    /// took its place, the flag names what runs again.
    fn quit_cancelled(&mut self, id: u64) {
        if self.quitting == Some(id) {
            self.quitting = None;
        }
    }
}

/// Keeps a window run's flag on disk while the device starts and while any
/// driver compile runs, so a driver that aborts compiling a pipeline after
/// the first display variant is left out at the next start too
/// (issue #1403: Mesa's Vulkan driver on an Intel Iris Xe, Linux,
/// ended the app twice right after that variant; the flag was gone, so both
/// starts tried Vulkan again). Such a compile meets the same shader and
/// driver at the next start or photo, as the first processor's does.
struct FlagKeeper(Mutex<FlagState>);

impl FlagKeeper {
    const fn new() -> Self {
        Self(Mutex::new(FlagState {
            exiting: false,
            quitting: None,
            start: None,
            compiling: None,
            device: Backends::empty(),
            written: None,
        }))
    }

    /// Applies `change`, then writes or removes the flag at `path` when what
    /// it should name changed (atomic: a crash while writing leaves the
    /// previous flag, or none), and tells `note` the GPU phase for the crash
    /// records (none: no phase any more; not at a clean exit). All under
    /// the keeper's lock, so flag and phase never arrive out of order.
    fn update(
        &self,
        path: &Path,
        change: impl FnOnce(&mut FlagState),
        note: impl FnOnce(Option<String>),
    ) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut state);
        let wanted = state.wanted();
        if wanted == state.written {
            return;
        }
        match &wanted {
            Some((backends, stage)) => {
                let flag = Flag {
                    pid: std::process::id(),
                    backends: names(*backends),
                    stage: stage.clone(),
                };
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(bytes) = serde_json::to_vec(&flag) {
                    let _ = rawtonic_fs::atomic_write(path, bytes);
                }
            }
            None => remove_own_flag(path),
        }
        state.written = wanted.clone();
        if !state.exiting {
            note(wanted.map(|(backends, stage)| format!("{stage} on {}", names(backends))));
        }
    }
}

/// Removes the flag when it is this process's (another process starting
/// its GPU at the same time may have written its own).
fn remove_own_flag(path: &Path) {
    let ours = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Flag>(&text).ok())
        .is_some_and(|flag| flag.pid == std::process::id());
    if ours {
        let _ = std::fs::remove_file(path);
    }
}

/// The window run's flag keeper.
static KEEPER: FlagKeeper = FlagKeeper::new();
/// This run's flag file (set at start-up), removed by a clean exit.
static FLAG_PATH: OnceLock<PathBuf> = OnceLock::new();

/// A window's run: its flag file, and driver compiles keep the flag while
/// they run (headless runs never call this and write no flag).
pub(crate) fn set_flag_path(path: PathBuf) {
    let _ = FLAG_PATH.set(path);
    rawtonic_runtime::driver_compile::on_running(|running| {
        if let Some(path) = FLAG_PATH.get() {
            update(path, |state| state.compiling = running);
        }
    });
}

/// `KEEPER.update` with the crash records told the new GPU phase.
fn update(path: &Path, change: impl FnOnce(&mut FlagState)) {
    KEEPER.update(path, change, crate::contribute::note_gpu_phase);
    // QA: a driver that aborts in a compile after the first display variant
    // (issue #1403): once the start's own step has ended and a compile runs,
    // whichever comes last, so only the compiles' flag covers it.
    #[cfg(feature = "qa-control")]
    {
        let after_start = {
            let state = KEEPER.0.lock().unwrap_or_else(PoisonError::into_inner);
            state.start.is_none() && state.compiling.is_some() && state.written.is_some()
        };
        if after_start
            && rawtonic_gpu::gpu_processing::wait_for_first_display_variant(
                std::time::Duration::ZERO,
            )
        {
            crate::qa_crash::at("gpu-compile-after-start");
        }
    }
}

/// A clean exit: this process's flag goes and none is written again.
pub(crate) fn clean_exit() {
    if let Some(path) = FLAG_PATH.get() {
        update(path, |state| state.exiting = true);
    }
}

/// The user asked to quit (request `id`): the flag goes, and none is
/// written while the request lasts, so a process that ends during its first
/// compile after the window was closed (G76: a close 60 s into a 62–69 s
/// cold compile left a fallback) is not taken for a crash.
pub(crate) fn quit_requested(id: u64) {
    if let Some(path) = FLAG_PATH.get() {
        if path.exists() {
            log::info!(
                "Quit requested while the GPU starts or compiles: not a GPU crash if it ends now."
            );
        }
        update(path, |state| state.quitting = Some(id));
    }
}

/// Quit request `id` ended without quitting (the user cancelled it, a save
/// failed, the editor did not answer): the app goes on, and its compiles
/// keep the flag again, the one running now too. A newer request's own
/// quit stays (`quit_requested`).
pub(crate) fn quit_cancelled(id: u64) {
    if let Some(path) = FLAG_PATH.get() {
        update(path, |state| state.quit_cancelled(id));
    }
}

/// The device start's step about to run: the flag names it (nothing after
/// a clean exit began).
pub(crate) fn write_flag(path: &Path, backends: Backends, stage: &str) {
    update(path, |state| {
        state.start = Some((backends, stage.to_string()))
    });
}

/// The device start's step ended (or the start failed): the flag goes,
/// unless a driver compile runs, which it then names.
pub(crate) fn clear_flag(path: &Path) {
    update(path, |state| state.start = None);
}

/// The device started on `backend`: its step ends, and the compiles that
/// follow are named with this backend.
pub(crate) fn device_started(path: &Path, backend: Backends) {
    update(path, |state| {
        state.start = None;
        state.device = backend;
    });
}

/// Where the guard stands across starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Step {
    /// Nothing left out.
    #[default]
    Clean,
    /// A start crashed; this start leaves its backends out, the next one
    /// tries the user's choice again.
    FellBack,
    /// This start tries the user's choice again after a fallback.
    Retrying,
    /// The user's choice crashed again, or crashed compiling the first
    /// processor: left out until the user turns it back (Preferences).
    Kept,
}

/// `gpu-start.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GuardState {
    #[serde(default)]
    pub step: Step,
    /// The backends left out (comma list).
    #[serde(default)]
    pub avoid: String,
    /// The backends of the newest crash.
    #[serde(default)]
    pub crashed: String,
    /// The step the newest crash happened in.
    #[serde(default)]
    pub crashed_stage: String,
    /// UTC date of the newest crash.
    #[serde(default)]
    pub crashed_on: Option<String>,
    /// Kept at the first crash, without a retry (a crash compiling the
    /// first processor), so nothing crashed "again".
    #[serde(default)]
    pub kept_at_once: bool,
    /// A start that left backends out could start none of the others: the
    /// next start tries the left-out ones again (`note_fallback_failed`).
    #[serde(default)]
    pub fallback_failed: bool,
    /// The backends (comma list) a start tried again itself after the
    /// others failed (`begin_retry_in_start`), until a run with nothing left
    /// out ended without a crash: no start does so again meanwhile.
    #[serde(default)]
    pub retried_in_start: String,
    /// The processing backend preference when the fallback began: a
    /// different choice made since ends it.
    #[serde(default)]
    pub preference: Option<String>,
    /// An OpenGL preference was looked at once (an earlier version may
    /// have set it after a crash).
    #[serde(default)]
    pub gl_checked: bool,
}

/// What a start shows about the guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub(crate) enum Notice {
    /// The previous start crashed on `crashed`; this start leaves `avoid`
    /// out. `kept`: it is kept until the user turns it back; else the next
    /// start tries the user's choice again. `kept_at_once`: kept without a
    /// retry (`GuardState::kept_at_once`).
    FellBack {
        crashed: String,
        stage: String,
        avoid: String,
        kept: bool,
        // `rename_all` on the enum renames the variants, not their fields.
        #[serde(rename = "keptAtOnce")]
        kept_at_once: bool,
    },
    /// OpenGL is the preference, perhaps from an earlier version's silent
    /// switch after a crash.
    OpenGlPreference,
    /// OpenGL was the preference where it is not used (Windows, macOS):
    /// this start changed it to Automatic.
    OpenGlUnavailable,
}

/// The outcome for this start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decision {
    /// Left out of this start's device start.
    pub avoid: Backends,
    pub notice: Option<Notice>,
    /// To be saved, when it changed.
    pub next: GuardState,
}

fn normalized(preference: Option<&str>) -> Option<String> {
    preference.filter(|p| *p != "auto").map(str::to_string)
}

/// The guard's step for this start: `crash` is what the flag says about the
/// previous start, `preference` the processing backend preference, `usable`
/// the backends a device may start on here.
///
/// It never leaves out every usable backend: that start would have no GPU
/// for certain, worse than the risk of another crash. When the left-out set
/// covers them all, this start leaves out only the newest crash's backends
/// (G76: a kill during a start had left out Vulkan, a second one DX12, and
/// the start after fell to a backend that cannot work).
pub(crate) fn decide(
    state: &GuardState,
    crash: Option<&StartCrash>,
    preference: Option<&str>,
    gl_compiled: bool,
    usable: Backends,
    today: &str,
) -> Decision {
    let preference = normalized(preference);
    let mut next = state.clone();
    // A choice made in Preferences since the fallback began ends it.
    if next.step != Step::Clean && next.preference != preference {
        next = GuardState {
            gl_checked: next.gl_checked,
            ..GuardState::default()
        };
    }
    let mut notice = None;
    let avoided = parse(&next.avoid);
    let fallback_failed = std::mem::take(&mut next.fallback_failed);
    // The previous run left nothing out, and tried nothing again.
    let was_clean = next.step == Step::Clean;
    match crash {
        Some(crash) => {
            let left_out = avoided | crash.backends;
            let repeats = repeats_at_every_start(&crash.stage, crash.backends, left_out, usable);
            let open_gl_only = only_open_gl_left(&crash.stage, crash.backends, left_out, usable);
            (next.step, next.kept_at_once) = match next.step {
                // A crash compiling the first processor: kept at once.
                Step::Clean | Step::FellBack if repeats => (Step::Kept, true),
                // A first crash, or a fallback backend that crashed too:
                // the next start tries the user's choice again.
                Step::Clean | Step::FellBack => (Step::FellBack, false),
                // A later compile crashed again where only OpenGL is left:
                // one start on it, never kept (the last resort, and
                // the crash may belong to one photo's own variant).
                Step::Retrying if open_gl_only => (Step::FellBack, false),
                // The user's choice crashed again: kept.
                Step::Retrying => (Step::Kept, false),
                // The kept fallback crashed too: still kept.
                Step::Kept => (Step::Kept, next.kept_at_once),
            };
            next.avoid = names(left_out);
            next.crashed = names(crash.backends);
            next.crashed_stage = crash.stage.clone();
            next.crashed_on = Some(today.to_string());
            next.preference = preference.clone();
            notice = Some(Notice::FellBack {
                crashed: next.crashed.clone(),
                stage: crash.stage.clone(),
                avoid: String::new(),
                kept: next.step == Step::Kept,
                kept_at_once: next.kept_at_once,
            });
        }
        None => {
            (next.step, next.kept_at_once) = match next.step {
                // The fallback could not start: the left-out backends are
                // tried again, once.
                Step::FellBack | Step::Kept if fallback_failed => (Step::Retrying, false),
                // An earlier version saved this after a crash compiling the
                // first processor and would retry it now: kept instead.
                Step::FellBack
                    if repeats_at_every_start(
                        &next.crashed_stage,
                        parse(&next.crashed),
                        avoided,
                        usable,
                    ) =>
                {
                    (Step::Kept, true)
                }
                Step::FellBack => (Step::Retrying, false),
                // The retry started: the crash was a one-off.
                Step::Retrying | Step::Clean => (Step::Clean, false),
                Step::Kept => (Step::Kept, next.kept_at_once),
            };
            if next.step == Step::Clean {
                next = GuardState {
                    gl_checked: next.gl_checked,
                    retried_in_start: if was_clean {
                        String::new()
                    } else {
                        next.retried_in_start
                    },
                    ..GuardState::default()
                };
            }
        }
    }
    let avoid = never_all(current_avoid(&next), &next, usable);
    if let Some(Notice::FellBack { avoid: shown, .. }) = &mut notice {
        *shown = names(avoid);
    }
    if !next.gl_checked {
        next.gl_checked = true;
        if notice.is_none() && gl_compiled && preference.as_deref() == Some("gl") {
            notice = Some(Notice::OpenGlPreference);
        }
    }
    Decision {
        avoid,
        notice,
        next,
    }
}

/// Whether a crash at `stage` on `crashed` is kept at once: the run ended
/// while a driver compile ran on a known backend (the first processor's,
/// or one after it, `FlagKeeper`), and `left_out` still leaves a usable
/// backend. The shader and the driver are the same at the next start or
/// photo, so a retry risks a second crash there; a
/// crash picking the adapter or creating the device may be a one-off and
/// gets the retry, and with no other backend left there is nothing to keep.
/// A quit during the compile is no crash (`quit_requested`); a kill then
/// (Task Manager) looks the same as a crash, and the fallback stays until
/// Preferences → Use automatic again.
///
/// OpenGL does not count as such a backend: it is the last resort,
/// and the processor's main layout binds 21 sampled textures per shader
/// stage, which an OpenGL driver with fewer texture units cannot run
/// (Mesa's and NVIDIA's have 32; wgpu offered 16 on every driver until
/// GL16 patched it, `vendor/wgpu-hal`); such a driver is refused at device
/// start (`device_start::too_few_textures`), and the start that left the
/// crashed backend out then fails (`note_fallback_failed`). Where OpenGL is all that is left
/// (Linux), a crash in the start's compiles keeps its one retry and then
/// OpenGL, which does not crash at every start; a crash in a later compile
/// (a photo's own variant) never keeps it (`only_open_gl_left`).
fn repeats_at_every_start(
    stage: &str,
    crashed: Backends,
    left_out: Backends,
    usable: Backends,
) -> bool {
    (stage == COMPILE_STAGE || stage == LATER_COMPILE_STAGE)
        && !crashed.is_empty()
        && !(usable - left_out - Backends::GL).is_empty()
}

/// Whether a crash in a later compile on `crashed` leaves only OpenGL to
/// start on (Linux): OpenGL then serves one start after each such crash
/// and is never kept, so one photo whose own variant crashes the driver
/// does not take every photo away, and a kill during such a compile costs
/// one start.
fn only_open_gl_left(stage: &str, crashed: Backends, left_out: Backends, usable: Backends) -> bool {
    let left = usable - left_out;
    stage == LATER_COMPILE_STAGE
        && !crashed.is_empty()
        && !left.is_empty()
        && (left - Backends::GL).is_empty()
}

/// The start could start no backend while the guard left some out: the
/// next start tries them again (`GuardState::fallback_failed`). Returns the
/// state to save, if it changes.
pub(crate) fn fallback_failed(state: &GuardState) -> Option<GuardState> {
    let leaves_out = matches!(state.step, Step::FellBack | Step::Kept) && !state.avoid.is_empty();
    (leaves_out && !state.fallback_failed).then(|| GuardState {
        fallback_failed: true,
        ..state.clone()
    })
}

/// `fallback_failed` for the window's start: called when no backend started
/// although the guard left some out.
pub(crate) fn note_fallback_failed(config_dir: &Path) {
    let path = state_path(config_dir);
    let save = || -> Result<(), String> {
        let _lock = lock_state(&path)?;
        if let Some(next) = fallback_failed(&read_state(&path)) {
            write_state(&path, &next)?;
            log::warn!(
                "No GPU backend started with {} left out after a crash; the next start tries \
                 them again.",
                next.avoid
            );
        }
        Ok(())
    };
    if let Err(error) = save() {
        log::warn!("Could not save the GPU start state: {error}");
    }
}

/// The window's start could start no backend while the guard left
/// `left_out` out: whether it may try those now, in the same start. If so
/// that is saved first (`Step::Retrying`, `retried_in_start`), so a crash in
/// it is met by the next start as a crashed retry, which never tries again
/// by itself. An error (nothing could be saved) means no retry.
pub(crate) fn begin_retry_in_start(config_dir: &Path, left_out: Backends) -> Result<bool, String> {
    let path = state_path(config_dir);
    let _lock = lock_state(&path)?;
    let state = read_state(&path);
    let leaves_out = matches!(state.step, Step::FellBack | Step::Kept)
        && !left_out.is_empty()
        && parse(&state.avoid).contains(left_out);
    if !leaves_out || !state.retried_in_start.is_empty() {
        return Ok(false);
    }
    write_state(
        &path,
        &GuardState {
            step: Step::Retrying,
            kept_at_once: false,
            fallback_failed: false,
            retried_in_start: names(left_out),
            ..state
        },
    )?;
    Ok(true)
}

/// What is left out while another process starts its GPU (its flag is not
/// a crash): the state's current set, nothing advanced.
/// After a start whose fallback could not start (`fallback_failed`) nothing
/// is left out: the left-out backends are tried again, by a headless run
/// too, before the next window start moves the guard on.
pub(crate) fn current_avoid(state: &GuardState) -> Backends {
    match state.step {
        Step::FellBack | Step::Kept if state.fallback_failed => Backends::empty(),
        Step::FellBack | Step::Kept => parse(&state.avoid),
        Step::Clean | Step::Retrying => Backends::empty(),
    }
}

/// `avoid`, unless it leaves none of `usable`: then only the newest crash's
/// backends, or nothing when those are all of them too (`decide`).
pub(crate) fn never_all(avoid: Backends, state: &GuardState, usable: Backends) -> Backends {
    if usable.is_empty() || !(usable - avoid).is_empty() {
        return avoid;
    }
    let newest = parse(&state.crashed) & usable;
    if (usable - newest).is_empty() {
        Backends::empty()
    } else {
        newest
    }
}

/// What a headless run (an export from a script, the GPU warm-up) leaves
/// out: the guard's current set, read only. Such a run neither writes the
/// flag nor moves the guard on, so its caller ending it (a time limit,
/// Ctrl+C) never counts as a start crash, and it never uses up the window
/// start's notice or retry.
pub(crate) fn for_headless_run(config_dir: &Path, usable: Backends) -> Decision {
    let state = read_state(&state_path(config_dir));
    Decision {
        avoid: never_all(current_avoid(&state), &state, usable),
        notice: None,
        next: state,
    }
}

pub(crate) fn state_path(config_dir: &Path) -> PathBuf {
    config_dir.join(STATE_FILE)
}

pub(crate) fn read_state(path: &Path) -> GuardState {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

// Lock a separate, persistent file. An atomic replacement changes the
// identity of the JSON file, so locking the JSON itself would not work.
fn lock_state(path: &Path) -> Result<std::fs::File, String> {
    let lock = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("json.lock"))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    Ok(lock)
}

pub(crate) fn reset_state(path: &Path) -> Result<(), String> {
    let _lock = lock_state(path)?;
    write_state(
        path,
        &GuardState {
            gl_checked: true,
            ..GuardState::default()
        },
    )
}

fn write_state(path: &Path, state: &GuardState) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    rawtonic_fs::atomic_write(path, bytes).map_err(|e| e.to_string())
}

/// A usable Vulkan processor at window startup supersedes its crash record,
/// and so does one on any backend a start tried again itself
/// (`retried_in_start`; that mark stays, the run may still crash).
/// Keep exclusions for other backends if they have not recovered.
pub(crate) fn note_backend_started(
    path: &Path,
    backend: wgpu::Backend,
    ready: impl FnOnce() -> bool,
) -> Result<bool, String> {
    let state = read_state(path);
    let mut avoided = parse(&state.avoid);
    let started = Backends::from(backend);
    let recovers =
        backend == wgpu::Backend::Vulkan || parse(&state.retried_in_start).contains(started);
    if !recovers || !avoided.contains(started) || !ready() {
        return Ok(false);
    }
    // Shader compilation can take minutes. Lock only for the final
    // comparison and write, leaving any newer guard state in place.
    let _lock = lock_state(path)?;
    if read_state(path) != state {
        return Ok(false);
    }
    avoided.remove(started);
    let next = if avoided.is_empty() {
        GuardState {
            gl_checked: state.gl_checked,
            retried_in_start: state.retried_in_start,
            ..GuardState::default()
        }
    } else {
        GuardState {
            avoid: names(avoided),
            ..state
        }
    };
    write_state(path, &next)?;
    Ok(true)
}

/// The guard at this start: reads the flag and the state, decides, saves
/// and clears the flag. Returns the decision and what to log once the
/// logger exists.
pub(crate) fn at_start(
    config_dir: &Path,
    preference: Option<&str>,
    gl_compiled: bool,
    usable: Backends,
    today: &str,
    alive: impl Fn(u32) -> bool,
) -> (Decision, Vec<String>) {
    let flag = config_dir.join(FLAG_FILE);
    let state_file = state_path(config_dir);
    let lock = lock_state(&state_file);
    let state = read_state(&state_file);
    let mut log = Vec::new();
    if let Err(error) = &lock {
        log.push(format!("Could not lock the GPU start state: {error}"));
    }
    let decision = match check_flag(&flag, alive) {
        FlagCheck::InProgressElsewhere => {
            log.push(
                "Another Rawtonic process is starting the GPU; not treated as a crash.".into(),
            );
            return (
                Decision {
                    avoid: never_all(current_avoid(&state), &state, usable),
                    notice: None,
                    next: state,
                },
                log,
            );
        }
        FlagCheck::Clean => decide(&state, None, preference, gl_compiled, usable, today),
        FlagCheck::Crashed(crash) => {
            // Still use the crash for this start if locking failed. Leave
            // the flag in place when we cannot persist the decision.
            if lock.is_ok() {
                let _ = std::fs::remove_file(&flag);
            }
            log.push(format!(
                "The previous run ended while {} ({} step, backends: {}).",
                if crash.stage == LATER_COMPILE_STAGE {
                    "the GPU compiled for a photo or an export"
                } else {
                    "starting the GPU"
                },
                crash.stage,
                if crash.backends.is_empty() {
                    "not known".to_string()
                } else {
                    names(crash.backends)
                }
            ));
            decide(&state, Some(&crash), preference, gl_compiled, usable, today)
        }
    };
    if lock.is_ok()
        && decision.next != state
        && let Err(error) = write_state(&state_file, &decision.next)
    {
        log.push(format!("Could not save the GPU start state: {error}"));
    }
    match decision.next.step {
        Step::FellBack | Step::Kept if decision.avoid != parse(&decision.next.avoid) => {
            log.push(format!(
                "GPU backends left out after crashes: {}, which is every usable one; this start \
                 leaves out only {} (the newest crash)",
                decision.next.avoid,
                if decision.avoid.is_empty() {
                    "none".to_string()
                } else {
                    names(decision.avoid)
                }
            ))
        }
        Step::FellBack | Step::Kept => log.push(format!(
            "GPU backends left out at this start after a crash: {} ({})",
            decision.next.avoid,
            if decision.next.step == Step::Kept {
                "kept until Preferences → Processing → Use automatic again"
            } else {
                "the next start tries the chosen backend again"
            }
        )),
        Step::Retrying => log.push(format!(
            "Trying the chosen GPU backend again after a crash on {}.",
            decision.next.crashed
        )),
        Step::Clean => {}
    }
    (decision, log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_usable_vulkan_processor_clears_its_saved_exclusion() {
        let dir = tempfile::tempdir().unwrap();
        let path = state_path(dir.path());
        let clean = GuardState {
            gl_checked: true,
            ..GuardState::default()
        };
        let state = GuardState {
            step: Step::Kept,
            avoid: "vulkan,dx12".into(),
            crashed: "vulkan".into(),
            ..clean.clone()
        };
        write_state(&path, &state).unwrap();
        assert!(!note_backend_started(&path, wgpu::Backend::Dx12, || true).unwrap());
        assert!(!note_backend_started(&path, wgpu::Backend::Vulkan, || false).unwrap());
        assert_eq!(read_state(&path), state);
        assert!(note_backend_started(&path, wgpu::Backend::Vulkan, || true).unwrap());
        assert_eq!(current_avoid(&read_state(&path)), Backends::DX12);
        assert!(!note_backend_started(&path, wgpu::Backend::Vulkan, || true).unwrap());

        write_state(
            &path,
            &GuardState {
                avoid: "vulkan".into(),
                ..state
            },
        )
        .unwrap();
        assert!(note_backend_started(&path, wgpu::Backend::Vulkan, || true).unwrap());
        assert_eq!(read_state(&path), clean);
    }

    #[test]
    fn a_start_during_vulkan_compilation_keeps_its_new_crash_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = state_path(dir.path());
        let flag = dir.path().join(FLAG_FILE);
        rawtonic_fs::atomic_write(
            &flag,
            r#"{"pid":4242,"backends":"vulkan","stage":"compile"}"#,
        )
        .unwrap();
        assert_eq!(
            at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false)
                .0
                .avoid,
            Backends::VULKAN
        );

        let recovered = note_backend_started(&path, wgpu::Backend::Vulkan, || {
            // Model a second process recording a crash while the first
            // process is still waiting on its display shader.
            rawtonic_fs::atomic_write(&flag, r#"{"pid":4242,"backends":"dx12","stage":"device"}"#)
                .unwrap();
            at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
            true
        })
        .unwrap();
        assert!(!recovered);
        let state = read_state(&path);
        assert_eq!(parse(&state.avoid), WINDOWS);
        assert_eq!(state.crashed, "dx12");
    }

    #[test]
    fn a_lock_error_still_protects_the_current_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = state_path(dir.path());
        std::fs::create_dir(path.with_extension("json.lock")).unwrap();
        let flag = dir.path().join(FLAG_FILE);
        rawtonic_fs::atomic_write(
            &flag,
            r#"{"pid":4242,"backends":"vulkan","stage":"compile"}"#,
        )
        .unwrap();
        let (decision, log) = at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
        assert_eq!(decision.avoid, Backends::VULKAN);
        assert!(log[0].contains("Could not lock"));
        assert!(flag.exists());
        assert!(!path.exists());
    }

    #[test]
    fn state_lock_survives_atomic_replacement() {
        use std::fs::File;
        use std::fs::TryLockError;

        let dir = tempfile::tempdir().unwrap();
        let path = state_path(dir.path());
        let lock = lock_state(&path).unwrap();
        let other = File::options()
            .write(true)
            .open(path.with_extension("json.lock"))
            .unwrap();
        write_state(&path, &GuardState::default()).unwrap();
        assert!(matches!(other.try_lock(), Err(TryLockError::WouldBlock)));
        drop(lock);
        other.try_lock().unwrap();
    }

    const TODAY: &str = "2026-11-06";

    fn crash(backends: Backends) -> StartCrash {
        StartCrash {
            backends,
            stage: "device".into(),
        }
    }

    /// Runs one start: the flag's crash (if any) against the saved state.
    fn start(state: &GuardState, crashed: Option<Backends>, preference: Option<&str>) -> Decision {
        decide(
            state,
            crashed.map(crash).as_ref(),
            preference,
            true,
            Backends::all() - Backends::NOOP,
            TODAY,
        )
    }

    #[test]
    fn a_crash_falls_back_once_then_the_choice_is_tried_again() {
        let clean = GuardState {
            gl_checked: true,
            ..GuardState::default()
        };
        // Vulkan crashed: this start leaves it out and says so.
        let first = start(&clean, Some(Backends::VULKAN), None);
        assert_eq!(first.avoid, Backends::VULKAN);
        assert_eq!(first.next.step, Step::FellBack);
        assert_eq!(
            first.notice,
            Some(Notice::FellBack {
                crashed: "vulkan".into(),
                stage: "device".into(),
                avoid: "vulkan".into(),
                kept: false,
                kept_at_once: false
            })
        );
        assert_eq!(first.next.crashed_on.as_deref(), Some(TODAY));
        // The next start tries the automatic choice again, quietly.
        let retry = start(&first.next, None, None);
        assert_eq!(retry.avoid, Backends::empty());
        assert_eq!(retry.next.step, Step::Retrying);
        assert_eq!(retry.notice, None);
        // It started: the crash was a one-off, nothing is left out.
        let after = start(&retry.next, None, None);
        assert_eq!(after.next, clean);
        assert_eq!(after.avoid, Backends::empty());
    }

    #[test]
    fn a_second_crash_of_the_choice_keeps_the_fallback_until_the_user_turns_it_back() {
        let s = GuardState::default();
        let first = start(&s, Some(Backends::VULKAN), None);
        let retry = start(&first.next, None, None);
        let again = start(&retry.next, Some(Backends::VULKAN), None);
        assert_eq!(again.next.step, Step::Kept);
        assert_eq!(again.avoid, Backends::VULKAN);
        assert!(matches!(
            again.notice,
            Some(Notice::FellBack { kept: true, .. })
        ));
        // Kept across starts, shown once.
        let later = start(&again.next, None, None);
        assert_eq!(later.next.step, Step::Kept);
        assert_eq!(later.avoid, Backends::VULKAN);
        assert_eq!(later.notice, None);
        // A choice made in Preferences ends it (Use automatic again resets
        // the state file; choosing a backend does too).
        let chosen = start(&later.next, None, Some("dx12"));
        assert_eq!(chosen.next.step, Step::Clean);
        assert_eq!(chosen.avoid, Backends::empty());
    }

    #[test]
    fn a_fallback_backend_that_crashes_too_is_never_kept_silently() {
        let first = start(&GuardState::default(), Some(Backends::VULKAN), None);
        // DX12, used instead, crashed too: both are left out, with a notice.
        let second = start(&first.next, Some(Backends::DX12), None);
        assert_eq!(second.avoid, Backends::VULKAN | Backends::DX12);
        assert_eq!(second.next.step, Step::FellBack);
        assert_eq!(
            second.notice,
            Some(Notice::FellBack {
                crashed: "dx12".into(),
                stage: "device".into(),
                avoid: "vulkan,dx12".into(),
                kept: false,
                kept_at_once: false
            })
        );
        // And when the kept fallback crashes, it is left out as well.
        let retry = start(&second.next, None, None);
        let kept = start(&retry.next, Some(Backends::VULKAN), None);
        assert_eq!(kept.next.step, Step::Kept);
        let kept_too = start(&kept.next, Some(Backends::GL), None);
        assert_eq!(kept_too.next.step, Step::Kept);
        assert_eq!(
            kept_too.avoid,
            Backends::VULKAN | Backends::DX12 | Backends::GL
        );
        assert!(matches!(
            kept_too.notice,
            Some(Notice::FellBack { kept: true, .. })
        ));
    }

    #[test]
    fn an_explicit_choice_that_crashed_is_left_out_but_not_changed() {
        let first = start(&GuardState::default(), Some(Backends::DX12), Some("dx12"));
        assert_eq!(first.avoid, Backends::DX12);
        assert_eq!(first.next.preference.as_deref(), Some("dx12"));
        // The same choice: the retry follows.
        let retry = start(&first.next, None, Some("dx12"));
        assert_eq!(retry.next.step, Step::Retrying);
        // "auto" and no preference are the same choice.
        let auto = start(&GuardState::default(), Some(Backends::VULKAN), Some("auto"));
        assert_eq!(start(&auto.next, None, None).next.step, Step::Retrying);
    }

    #[test]
    fn an_open_gl_preference_is_mentioned_once() {
        let first = start(&GuardState::default(), None, Some("gl"));
        assert_eq!(first.notice, Some(Notice::OpenGlPreference));
        assert!(first.next.gl_checked);
        assert_eq!(start(&first.next, None, Some("gl")).notice, None);
        // Not where OpenGL is not built in, and not for another choice.
        let mac = decide(
            &GuardState::default(),
            None,
            Some("gl"),
            false,
            Backends::METAL,
            TODAY,
        );
        assert_eq!(mac.notice, None);
        let other = start(&GuardState::default(), None, Some("vulkan"));
        assert_eq!(other.notice, None);
        assert!(other.next.gl_checked);
    }

    #[test]
    fn a_crash_with_unknown_backends_is_shown_and_leaves_nothing_out() {
        let first = start(&GuardState::default(), Some(Backends::empty()), None);
        assert_eq!(first.avoid, Backends::empty());
        assert!(
            matches!(first.notice, Some(Notice::FellBack { ref crashed, .. }) if crashed.is_empty())
        );
    }

    /// The keeper of one test: its own state, the phases it told in order.
    fn keeper() -> (FlagKeeper, Mutex<Vec<Option<String>>>) {
        (FlagKeeper::new(), Mutex::new(Vec::new()))
    }

    fn on(
        keeper: &(FlagKeeper, Mutex<Vec<Option<String>>>),
        path: &Path,
        change: impl FnOnce(&mut FlagState),
    ) {
        keeper
            .0
            .update(path, change, |phase| keeper.1.lock().unwrap().push(phase));
    }

    fn phases(keeper: &(FlagKeeper, Mutex<Vec<Option<String>>>)) -> Vec<Option<String>> {
        keeper.1.lock().unwrap().clone()
    }

    fn crashed_in(stage: &str, backends: Backends) -> FlagCheck {
        FlagCheck::Crashed(StartCrash {
            backends,
            stage: stage.into(),
        })
    }

    #[test]
    fn the_flag_names_the_backends_and_step_and_the_start_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join(FLAG_FILE);
        let keeper = keeper();
        assert_eq!(check_flag(&flag, |_| false), FlagCheck::Clean);

        on(&keeper, &flag, |s| {
            s.start = Some((Backends::VULKAN | Backends::DX12, "adapter".into()))
        });
        // This process's own flag is a crash once it is gone.
        assert_eq!(
            check_flag(&flag, |_| true),
            crashed_in("adapter", Backends::VULKAN | Backends::DX12)
        );
        assert_eq!(phases(&keeper), [Some("adapter on vulkan,dx12".into())]);
        // Another process's flag while it runs is not.
        std::fs::write(&flag, r#"{"pid":4242,"backends":"gl","stage":"device"}"#).unwrap();
        assert_eq!(
            check_flag(&flag, |pid| pid == 4242),
            FlagCheck::InProgressElsewhere
        );
        // An earlier version's flag: the process id only, backends unknown.
        std::fs::write(&flag, "4242").unwrap();
        assert_eq!(
            check_flag(&flag, |_| false),
            crashed_in("unknown", Backends::empty())
        );
        // The end of the step removes only this process's own flag.
        on(&keeper, &flag, |s| s.start = None);
        assert!(flag.exists(), "another process's flag stays");
        on(&keeper, &flag, |s| {
            s.start = Some((Backends::VULKAN, "device".into()))
        });
        on(&keeper, &flag, |s| s.start = None);
        assert!(!flag.exists());
        assert_eq!(phases(&keeper).last(), Some(&None));
    }

    /// A quit while a driver compiles is a clean exit: the flag goes and
    /// nothing after it writes one, so the next start sees no crash.
    #[test]
    fn a_clean_exit_during_the_start_leaves_no_flag() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join(FLAG_FILE);
        let keeper = keeper();
        on(&keeper, &flag, |s| {
            s.start = Some((Backends::VULKAN, COMPILE_STAGE.into()))
        });
        on(&keeper, &flag, |s| s.exiting = true);
        assert!(!flag.exists());
        on(&keeper, &flag, |s| {
            s.start = Some((Backends::VULKAN, "device".into()))
        });
        on(&keeper, &flag, |s| {
            s.start = None;
            s.device = Backends::VULKAN;
            s.compiling = Some(Origin::Later);
        });
        assert_eq!(check_flag(&flag, |_| false), FlagCheck::Clean);
        // The exit tells the crash records nothing more.
        assert_eq!(phases(&keeper), [Some("compile on vulkan".into())]);
        // Another process's flag is left alone.
        let other = self::keeper();
        on(&other, &flag, |s| {
            s.start = Some((Backends::GL, "adapter".into()))
        });
        std::fs::write(&flag, r#"{"pid":4242,"backends":"gl","stage":"device"}"#).unwrap();
        on(&other, &flag, |s| s.exiting = true);
        assert!(flag.exists());
    }

    /// One window run that ends inside a driver compile, with its own
    /// keeper (each run has one): the device start, the first processor's
    /// compile, the first display variant settling while the pipelines held
    /// for it compile, and, for `later`, a photo's own variant compiling
    /// beside them (a RAW opened with the app, a moment after the first
    /// display variant). Returns the phases told.
    fn run_ending_in_compile(config: &Path, later: bool) -> Vec<Option<String>> {
        let flag = config.join(FLAG_FILE);
        let keeper = keeper();
        on(&keeper, &flag, |s| {
            s.start = Some((Backends::VULKAN, "adapter".into()))
        });
        on(&keeper, &flag, |s| {
            s.start = Some((Backends::VULKAN, "device".into()))
        });
        on(&keeper, &flag, |s| {
            s.start = None;
            s.device = Backends::VULKAN;
        });
        assert!(!flag.exists(), "no compile runs yet");
        on(&keeper, &flag, |s| {
            s.start = Some((Backends::VULKAN, COMPILE_STAGE.into()))
        });
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Start));
        on(&keeper, &flag, |s| s.compiling = None);
        // The first display variant settled: the start thread ends its step
        // a moment before the held pipelines begin (they wake together).
        on(&keeper, &flag, |s| s.start = None);
        assert!(!flag.exists());
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Start));
        assert_eq!(
            check_flag(&flag, |_| false),
            crashed_in(COMPILE_STAGE, Backends::VULKAN),
            "the start's compiles"
        );
        if later {
            // The photo's own variant begins while the held pipelines still
            // compile: a crash now may be the photo's.
            on(&keeper, &flag, |s| s.compiling = Some(Origin::Later));
            assert_eq!(
                check_flag(&flag, |_| false),
                crashed_in(LATER_COMPILE_STAGE, Backends::VULKAN)
            );
        }
        phases(&keeper)
    }

    /// The start's own compiles and the others are told apart by whose they
    /// are, not by the time since the start: a RAW opened with the app
    /// ("Open with", a file handed over at launch) compiles its own variant
    /// within the start's first seconds, and a driver crash there must not
    /// count as a start crash (on Linux that would keep OpenGL for every
    /// photo after the retry). The start's pipelines stay start compiles
    /// however late they run (under a compile limit they wait until a
    /// render needs them).
    #[test]
    fn a_photo_opened_with_the_app_compiles_as_a_later_compile() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join(FLAG_FILE);
        let keeper = keeper();
        on(&keeper, &flag, |s| {
            s.start = None;
            s.device = Backends::VULKAN;
        });
        on(&keeper, &flag, |s| {
            s.start = Some((Backends::VULKAN, COMPILE_STAGE.into()))
        });
        // While the start's step still waits for its first display variant
        // (up to 30 s), the photo's own compile begins (an X-Trans RAW's
        // demosaic, review r1): the photo's.
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Later));
        assert_eq!(
            check_flag(&flag, |_| false),
            crashed_in(LATER_COMPILE_STAGE, Backends::VULKAN)
        );
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Start));
        assert_eq!(
            check_flag(&flag, |_| false),
            crashed_in(COMPILE_STAGE, Backends::VULKAN)
        );
        on(&keeper, &flag, |s| s.compiling = None);
        on(&keeper, &flag, |s| s.start = None);
        // The photo's variant, alone, at once after the start's step.
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Later));
        assert_eq!(
            check_flag(&flag, |_| false),
            crashed_in(LATER_COMPILE_STAGE, Backends::VULKAN)
        );
        on(&keeper, &flag, |s| s.compiling = None);
        assert_eq!(check_flag(&flag, |_| false), FlagCheck::Clean);
        // A held start pipeline after it is still the start's.
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Start));
        assert_eq!(
            check_flag(&flag, |_| false),
            crashed_in(COMPILE_STAGE, Backends::VULKAN)
        );
        assert_eq!(
            phases(&keeper),
            [
                Some("compile on vulkan".into()),
                Some("compile-later on vulkan".into()),
                Some("compile on vulkan".into()),
                None,
                Some("compile-later on vulkan".into()),
                None,
                Some("compile on vulkan".into()),
            ]
        );

        // On Linux the photo's crash never keeps OpenGL: the retry after
        // OpenGL's one start crashes in that photo again, and still only one
        // start goes to OpenGL.
        let config = tempfile::tempdir().unwrap();
        let linux = Backends::VULKAN | Backends::GL;
        run_ending_in_compile(config.path(), true);
        let (fell_back, _) = at_start(config.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert_eq!(fell_back.next.step, Step::FellBack);
        let (retry, _) = at_start(config.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert_eq!(retry.next.step, Step::Retrying);
        run_ending_in_compile(config.path(), true);
        let (again, _) = at_start(config.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert_eq!(again.next.step, Step::FellBack, "not kept");
    }

    /// A quit request that ends without quitting (cancelled, a save failed,
    /// the editor did not answer) gives the flag back: the compile running
    /// then is named again, and later ones are too. Only the request that
    /// took the flag away gives it back.
    #[test]
    fn a_cancelled_quit_keeps_naming_compiles() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join(FLAG_FILE);
        let keeper = keeper();
        on(&keeper, &flag, |s| s.device = Backends::VULKAN);
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Later));
        on(&keeper, &flag, |s| s.quitting = Some(1));
        assert!(!flag.exists(), "a quit during a compile is no crash");
        on(&keeper, &flag, |s| s.compiling = None);
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Later));
        assert!(!flag.exists());
        // Request 1 ends without quitting: the running compile counts again.
        on(&keeper, &flag, |s| s.quit_cancelled(1));
        assert_eq!(
            check_flag(&flag, |_| false),
            crashed_in(LATER_COMPILE_STAGE, Backends::VULKAN)
        );
        on(&keeper, &flag, |s| s.compiling = None);
        assert!(!flag.exists());
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Later));
        assert!(flag.exists(), "and every later one");
        // A newer request's quit is not ended by an older one's cancel.
        on(&keeper, &flag, |s| s.quitting = Some(2));
        assert!(!flag.exists());
        on(&keeper, &flag, |s| s.quit_cancelled(1));
        assert!(!flag.exists());
        // A clean exit after a cancelled quit still writes nothing again.
        on(&keeper, &flag, |s| s.quitting = None);
        on(&keeper, &flag, |s| s.exiting = true);
        on(&keeper, &flag, |s| s.compiling = Some(Origin::Start));
        assert!(!flag.exists());
    }

    /// issue #1403 (Linux, Mesa's Vulkan driver on an Intel Iris Xe,
    /// Vulkan chosen in Preferences): the app ended right after the first
    /// display variant compiled, twice, while the pipelines held for it
    /// compiled. The flag now names that compile. OpenGL, the last
    /// resort, is not kept at once, but after the retry crashed too it is:
    /// the app no longer ends at every second start.
    #[test]
    fn a_crash_in_the_start_compiles_after_the_first_display_variant_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join(FLAG_FILE);
        assert_eq!(
            run_ending_in_compile(dir.path(), false),
            [
                Some("adapter on vulkan".into()),
                Some("device on vulkan".into()),
                None,
                Some("compile on vulkan".into()),
                None,
                Some("compile on vulkan".into()),
            ]
        );
        // The next start (Linux: Vulkan and OpenGL; Vulkan chosen) leaves
        // Vulkan out although it is the choice, and says so.
        let linux = Backends::VULKAN | Backends::GL;
        let (decision, log) = at_start(dir.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert!(!flag.exists(), "the ended run's flag is read once");
        assert_eq!(decision.avoid, Backends::VULKAN);
        assert_eq!(decision.next.preference.as_deref(), Some("vulkan"));
        assert!(
            log.iter().any(
                |line| line.contains("while starting the GPU (compile step, backends: vulkan)")
            ),
            "{log:?}"
        );
        #[cfg(not(target_os = "windows"))]
        assert_eq!(
            rawtonic_gpu::device_start::backend_tiers(
                Some(Backends::VULKAN),
                linux - decision.avoid
            ),
            [Backends::GL]
        );
        assert_eq!(decision.next.step, Step::FellBack);
        assert_eq!(
            decision.notice,
            Some(Notice::FellBack {
                crashed: "vulkan".into(),
                stage: COMPILE_STAGE.into(),
                avoid: "vulkan".into(),
                kept: false,
                kept_at_once: false
            })
        );
        let (retry, _) = at_start(dir.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert_eq!(retry.avoid, Backends::empty());
        assert_eq!(retry.next.step, Step::Retrying);
        // The retry ends in the start's compiles again: OpenGL is kept.
        run_ending_in_compile(dir.path(), false);
        let (kept, _) = at_start(dir.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert_eq!(kept.avoid, Backends::VULKAN);
        assert_eq!(kept.next.step, Step::Kept);
        assert!(matches!(
            kept.notice,
            Some(Notice::FellBack {
                kept: true,
                kept_at_once: false,
                ..
            })
        ));
        let (later, _) = at_start(dir.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert_eq!(later.avoid, Backends::VULKAN);
        assert_eq!(later.next.step, Step::Kept);
        assert_eq!(later.notice, None);
        // Where a backend that develops photos is left (Windows: DX12), the
        // same run is kept at once.
        let windows = tempfile::tempdir().unwrap();
        run_ending_in_compile(windows.path(), false);
        let (dx12, _) = at_start(
            windows.path(),
            Some("vulkan"),
            false,
            WINDOWS,
            TODAY,
            |_| false,
        );
        assert_eq!(dx12.avoid, Backends::VULKAN);
        assert_eq!(dx12.next.step, Step::Kept);
        assert!(dx12.next.kept_at_once);
    }

    /// A photo whose own variant crashes the driver (not a compile of the
    /// start's own): on Linux one start on OpenGL after each crash,
    /// never kept, so that photo does not take every other photo away; on
    /// Windows DX12 is kept at once, as after a start compile.
    #[test]
    fn a_crash_in_a_later_compile_never_keeps_open_gl() {
        let dir = tempfile::tempdir().unwrap();
        let linux = Backends::VULKAN | Backends::GL;
        run_ending_in_compile(dir.path(), true);
        for round in 0..2 {
            let (decision, log) =
                at_start(dir.path(), Some("vulkan"), true, linux, TODAY, |_| false);
            assert_eq!(decision.avoid, Backends::VULKAN, "{round}");
            assert_eq!(decision.next.step, Step::FellBack, "{round}");
            assert!(
                log.iter().any(|line| line.contains("compiled for a photo")),
                "{log:?}"
            );
            let (retry, _) = at_start(dir.path(), Some("vulkan"), true, linux, TODAY, |_| false);
            assert_eq!(retry.avoid, Backends::empty(), "{round}");
            assert_eq!(retry.next.step, Step::Retrying, "{round}");
            // The photo is opened again on the retry.
            run_ending_in_compile(dir.path(), true);
        }
        let (again, _) = at_start(dir.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert_eq!(again.next.step, Step::FellBack);
        let (retry, _) = at_start(dir.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert_eq!(retry.next.step, Step::Retrying);
        // A retry without that photo works: nothing is left out any more.
        let (clean, _) = at_start(dir.path(), Some("vulkan"), true, linux, TODAY, |_| false);
        assert_eq!(clean.next.step, Step::Clean);
        assert_eq!(clean.avoid, Backends::empty());

        let windows = tempfile::tempdir().unwrap();
        run_ending_in_compile(windows.path(), true);
        let (dx12, _) = at_start(windows.path(), None, false, WINDOWS, TODAY, |_| false);
        assert_eq!(dx12.next.step, Step::Kept);
        assert!(dx12.next.kept_at_once);
    }

    /// OpenGL is never what a compile crash is kept on at once (the
    /// last resort); with DX12 or Vulkan left it is.
    #[test]
    fn open_gl_alone_is_no_backend_to_keep_at_once() {
        let all = Backends::VULKAN | Backends::GL | Backends::DX12;
        for stage in [COMPILE_STAGE, LATER_COMPILE_STAGE] {
            let compile = crash_in(stage, Backends::VULKAN);
            for (usable, at_once) in [
                (Backends::VULKAN | Backends::GL, false),
                (Backends::VULKAN | Backends::DX12, true),
                (all, true),
            ] {
                let decision = decide(
                    &GuardState::default(),
                    Some(&compile),
                    None,
                    true,
                    usable,
                    TODAY,
                );
                assert_eq!(decision.avoid, Backends::VULKAN, "{stage} {usable:?}");
                assert_eq!(decision.next.kept_at_once, at_once, "{stage} {usable:?}");
            }
        }
        // An earlier version's saved compile crash with only OpenGL left
        // keeps its retry too.
        let saved = GuardState {
            step: Step::FellBack,
            avoid: "vulkan".into(),
            crashed: "vulkan".into(),
            crashed_stage: COMPILE_STAGE.into(),
            ..GuardState::default()
        };
        let gl = Backends::VULKAN | Backends::GL;
        let linux = decide(&saved, None, None, true, gl, TODAY);
        assert_eq!(linux.next.step, Step::Retrying);
        // On the retry: a start compile or device crash keeps OpenGL (no
        // crash at every start), a later compile's never; with DX12 left
        // both keep it.
        let retrying = GuardState {
            step: Step::Retrying,
            ..saved.clone()
        };
        let start_compile = crash_in(COMPILE_STAGE, Backends::VULKAN);
        let later_compile = crash_in(LATER_COMPILE_STAGE, Backends::VULKAN);
        let on_linux = |crash: &StartCrash| {
            decide(&retrying, Some(crash), None, true, gl, TODAY)
                .next
                .step
        };
        assert_eq!(on_linux(&start_compile), Step::Kept);
        assert_eq!(on_linux(&crash(Backends::VULKAN)), Step::Kept);
        assert_eq!(on_linux(&later_compile), Step::FellBack);
        let windows_again = decide(&retrying, Some(&later_compile), None, false, WINDOWS, TODAY);
        assert_eq!(windows_again.next.step, Step::Kept);
    }

    /// A new device's steps (after a lost device) name the flag while they
    /// run, beside compiles still running on the old one; then the compiles
    /// are named with the new device's backend.
    #[test]
    fn the_device_start_step_wins_over_a_running_compile() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join(FLAG_FILE);
        let keeper = keeper();
        on(&keeper, &flag, |s| {
            s.device = Backends::VULKAN;
            s.compiling = Some(Origin::Start);
        });
        on(&keeper, &flag, |s| {
            s.start = Some((Backends::VULKAN | Backends::GL, "adapter".into()))
        });
        assert_eq!(
            check_flag(&flag, |_| false),
            crashed_in("adapter", Backends::VULKAN | Backends::GL)
        );
        on(&keeper, &flag, |s| {
            s.start = None;
            s.device = Backends::GL;
        });
        assert_eq!(
            check_flag(&flag, |_| false),
            crashed_in(COMPILE_STAGE, Backends::GL)
        );
        // Without a known backend a compile names nothing.
        let unknown = self::keeper();
        let other = dir.path().join("other-flag");
        on(&unknown, &other, |s| s.compiling = Some(Origin::Later));
        assert!(!other.exists());
    }

    /// Windows: Vulkan and DX12 are all a device may start on.
    const WINDOWS: Backends = Backends::VULKAN.union(Backends::DX12);

    fn windows_start(state: &GuardState, crashed: Option<Backends>) -> Decision {
        decide(
            state,
            crashed.map(crash).as_ref(),
            None,
            false,
            WINDOWS,
            TODAY,
        )
    }

    #[test]
    fn every_usable_backend_is_never_left_out() {
        // G76: a kill during a start left out Vulkan, a second one DX12.
        let first = windows_start(&GuardState::default(), Some(Backends::VULKAN));
        assert_eq!(first.avoid, Backends::VULKAN);
        let second = windows_start(&first.next, Some(Backends::DX12));
        // Both stay recorded, but this start leaves out only the newest crash.
        assert_eq!(second.next.avoid, "vulkan,dx12");
        assert_eq!(second.avoid, Backends::DX12);
        assert!(
            matches!(&second.notice, Some(Notice::FellBack { avoid, .. }) if avoid == "dx12"),
            "{:?}",
            second.notice
        );
        // A crash naming every usable backend (an adapter pick across both)
        // leaves nothing out rather than everything.
        let both = windows_start(&GuardState::default(), Some(WINDOWS));
        assert_eq!(both.avoid, Backends::empty());
        // Kept across starts, still never all.
        let retry = windows_start(&second.next, None);
        let kept = windows_start(&retry.next, Some(Backends::DX12));
        assert_eq!(kept.next.step, Step::Kept);
        assert_eq!(kept.avoid, Backends::DX12);
        assert_eq!(windows_start(&kept.next, None).avoid, Backends::DX12);
        // Elsewhere, with a backend left to start on, the whole set stays out.
        let linux = decide(
            &second.next,
            None,
            None,
            true,
            WINDOWS | Backends::GL,
            TODAY,
        );
        assert_eq!(linux.next.step, Step::Retrying);
        let linux_kept = decide(
            &linux.next,
            Some(&crash(Backends::DX12)),
            None,
            true,
            WINDOWS | Backends::GL,
            TODAY,
        );
        assert_eq!(linux_kept.avoid, WINDOWS);
    }

    #[test]
    fn a_headless_run_follows_the_guard_but_never_writes_or_advances_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = windows_start(&GuardState::default(), Some(Backends::VULKAN)).next;
        write_state(&state_path(dir.path()), &state).unwrap();
        let flag = dir.path().join(FLAG_FILE);
        std::fs::write(&flag, r#"{"pid":4242,"backends":"dx12","stage":"compile"}"#).unwrap();
        let before = std::fs::read(state_path(dir.path())).unwrap();

        let run = for_headless_run(dir.path(), WINDOWS);
        assert_eq!(run.avoid, Backends::VULKAN);
        assert_eq!(run.notice, None);
        // Neither the state nor another start's flag changed: the window's
        // next start still sees both.
        assert_eq!(std::fs::read(state_path(dir.path())).unwrap(), before);
        assert!(flag.exists());
        // Nothing recorded: nothing left out.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            for_headless_run(empty.path(), WINDOWS).avoid,
            Backends::empty()
        );
        assert!(!empty.path().join(STATE_FILE).exists());
    }

    #[test]
    fn the_g76_chain_starts_on_vulkan_again() {
        let dir = tempfile::tempdir().unwrap();
        // The state the Lenovo had: Vulkan left out after a kill, then a
        // start that ended while compiling on DX12.
        let state = windows_start(&GuardState::default(), Some(Backends::VULKAN)).next;
        write_state(&state_path(dir.path()), &state).unwrap();
        std::fs::write(
            dir.path().join(FLAG_FILE),
            r#"{"pid":4242,"backends":"dx12","stage":"compile"}"#,
        )
        .unwrap();
        let (decision, log) = at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
        assert_eq!(decision.avoid, Backends::DX12);
        assert!(
            log.iter().any(|line| line.contains("every usable one")),
            "{log:?}"
        );
    }

    #[test]
    fn at_start_saves_the_state_clears_the_flag_and_logs_what_happened() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FLAG_FILE),
            r#"{"pid":4242,"backends":"vulkan","stage":"device"}"#,
        )
        .unwrap();
        let (decision, log) = at_start(dir.path(), None, true, Backends::all(), TODAY, |_| false);
        assert_eq!(decision.avoid, Backends::VULKAN);
        assert!(!dir.path().join(FLAG_FILE).exists());
        assert_eq!(read_state(&state_path(dir.path())), decision.next);
        assert!(
            log.iter()
                .any(|line| line.contains("device step, backends: vulkan")),
            "{log:?}"
        );
        assert!(log.iter().any(|line| line.contains("left out")), "{log:?}");

        // The next start retries; a third clears the state.
        let (retry, _) = at_start(dir.path(), None, true, Backends::all(), TODAY, |_| false);
        assert_eq!(retry.avoid, Backends::empty());
        let (clean, _) = at_start(dir.path(), None, true, Backends::all(), TODAY, |_| false);
        assert_eq!(clean.next.step, Step::Clean);
        assert_eq!(read_state(&state_path(dir.path())).step, Step::Clean);
    }

    fn crash_in(stage: &str, backends: Backends) -> StartCrash {
        StartCrash {
            backends,
            stage: stage.into(),
        }
    }

    /// Issue #1168: Intel's Windows Vulkan driver crashed in the
    /// start's shader compile. The next start runs DX12 and keeps it: no
    /// second Vulkan crash on a retry.
    #[test]
    fn a_crash_compiling_the_first_processor_keeps_the_fallback_at_once() {
        let compile = crash_in(COMPILE_STAGE, Backends::VULKAN);
        let first = decide(
            &GuardState::default(),
            Some(&compile),
            None,
            false,
            WINDOWS,
            TODAY,
        );
        assert_eq!(first.avoid, Backends::VULKAN);
        assert_eq!(first.next.step, Step::Kept);
        assert!(first.next.kept_at_once);
        assert_eq!(
            first.notice,
            Some(Notice::FellBack {
                crashed: "vulkan".into(),
                stage: COMPILE_STAGE.into(),
                avoid: "vulkan".into(),
                kept: true,
                kept_at_once: true
            })
        );
        // The starts after it stay on DX12, quietly.
        let second = windows_start(&first.next, None);
        assert_eq!(second.avoid, Backends::VULKAN);
        assert_eq!(second.next, first.next);
        assert_eq!(second.notice, None);
        // A choice made in Preferences ends it, as for every kept fallback.
        let chosen = decide(&second.next, None, Some("vulkan"), false, WINDOWS, TODAY);
        assert_eq!(chosen.next.step, Step::Clean);
        assert_eq!(chosen.avoid, Backends::empty());

        // Picking the adapter or creating the device may be a one-off: the
        // next start retries, as before.
        for stage in ["adapter", "device", "unknown"] {
            let other = decide(
                &GuardState::default(),
                Some(&crash_in(stage, Backends::VULKAN)),
                None,
                false,
                WINDOWS,
                TODAY,
            );
            assert_eq!(other.next.step, Step::FellBack, "{stage}");
            assert!(!other.next.kept_at_once, "{stage}");
        }
        // A compile crash whose backend is not known leaves nothing out.
        let unknown = decide(
            &GuardState::default(),
            Some(&crash_in(COMPILE_STAGE, Backends::empty())),
            None,
            false,
            WINDOWS,
            TODAY,
        );
        assert_eq!(unknown.avoid, Backends::empty());
        assert_ne!(unknown.next.step, Step::Kept);
    }

    #[test]
    fn a_compile_crash_on_the_retry_is_a_crash_again() {
        let first = windows_start(&GuardState::default(), Some(Backends::VULKAN));
        let retry = windows_start(&first.next, None);
        let again = decide(
            &retry.next,
            Some(&crash_in(COMPILE_STAGE, Backends::VULKAN)),
            None,
            false,
            WINDOWS,
            TODAY,
        );
        assert_eq!(again.next.step, Step::Kept);
        assert!(!again.next.kept_at_once);
        assert!(matches!(
            again.notice,
            Some(Notice::FellBack {
                kept: true,
                kept_at_once: false,
                ..
            })
        ));
        // A fallback backend that crashes compiling too stays out with the
        // first; never every usable one (only the newest crash then).
        let at_once = decide(
            &GuardState::default(),
            Some(&crash_in(COMPILE_STAGE, Backends::VULKAN)),
            None,
            false,
            WINDOWS,
            TODAY,
        );
        let dx12_too = decide(
            &at_once.next,
            Some(&crash_in(COMPILE_STAGE, Backends::DX12)),
            None,
            false,
            WINDOWS,
            TODAY,
        );
        assert_eq!(dx12_too.next.step, Step::Kept);
        assert!(dx12_too.next.kept_at_once);
        assert_eq!(dx12_too.next.avoid, "vulkan,dx12");
        assert_eq!(dx12_too.avoid, Backends::DX12);
    }

    #[test]
    fn the_flag_of_a_compile_crash_keeps_the_fallback_across_starts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FLAG_FILE),
            r#"{"pid":4242,"backends":"vulkan","stage":"compile"}"#,
        )
        .unwrap();
        let (decision, log) = at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
        assert_eq!(decision.avoid, Backends::VULKAN);
        assert!(
            log.iter()
                .any(|line| line.contains("kept until Preferences")),
            "{log:?}"
        );
        let saved = read_state(&state_path(dir.path()));
        assert_eq!(saved.step, Step::Kept);
        assert!(saved.kept_at_once);
        for _ in 0..3 {
            let (later, _) = at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
            assert_eq!(later.avoid, Backends::VULKAN);
            assert_eq!(later.notice, None);
        }
        // A state saved by an earlier version reads as kept after a retry.
        let earlier: GuardState =
            serde_json::from_str(r#"{"step":"kept","avoid":"vulkan","crashed":"vulkan"}"#).unwrap();
        assert!(!earlier.kept_at_once);
    }

    /// The window reads `notice.keptAtOnce` (gpuBackend.ts): the field's
    /// name on the wire, not only the variant's.
    #[test]
    fn the_notice_reaches_the_window_in_camel_case() {
        let notice = Notice::FellBack {
            crashed: "vulkan".into(),
            stage: COMPILE_STAGE.into(),
            avoid: "vulkan".into(),
            kept: true,
            kept_at_once: true,
        };
        assert_eq!(
            serde_json::to_value(&notice).unwrap(),
            serde_json::json!({
                "kind": "fellBack",
                "crashed": "vulkan",
                "stage": "compile",
                "avoid": "vulkan",
                "kept": true,
                "keptAtOnce": true
            })
        );
        let state = serde_json::to_value(GuardState {
            kept_at_once: true,
            fallback_failed: true,
            ..GuardState::default()
        })
        .unwrap();
        assert_eq!(state["keptAtOnce"], true);
        assert_eq!(state["fallbackFailed"], true);
    }

    /// A compile crash under an earlier version: it saved `fellBack` with
    /// the compile step and ran on the fallback. The first start of this
    /// version keeps the fallback instead of retrying the crashed backend.
    #[test]
    fn an_upgrade_after_a_compile_crash_keeps_the_fallback() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            state_path(dir.path()),
            r#"{"step":"fellBack","avoid":"vulkan","crashed":"vulkan","crashedStage":"compile","crashedOn":"2026-11-29","preference":null,"glChecked":true}"#,
        )
        .unwrap();
        let (first, _) = at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
        assert_eq!(first.avoid, Backends::VULKAN);
        assert_eq!(first.next.step, Step::Kept);
        assert!(first.next.kept_at_once);
        let (second, _) = at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
        assert_eq!(second.avoid, Backends::VULKAN);
        // An earlier version's crash in another step keeps its retry.
        let device = GuardState {
            step: Step::FellBack,
            avoid: "vulkan".into(),
            crashed: "vulkan".into(),
            crashed_stage: "device".into(),
            ..GuardState::default()
        };
        assert_eq!(windows_start(&device, None).next.step, Step::Retrying);
    }

    /// The fallback kept after a compile crash cannot start (Vulkan works,
    /// DX12 does not): the next start tries Vulkan again instead of staying
    /// without a GPU.
    #[test]
    fn a_fallback_that_cannot_start_releases_the_exclusion() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FLAG_FILE),
            r#"{"pid":4242,"backends":"vulkan","stage":"compile"}"#,
        )
        .unwrap();
        let (kept, _) = at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
        assert_eq!(kept.next.step, Step::Kept);
        // DX12 did not start (a handled failure: no flag left).
        note_fallback_failed(dir.path());
        assert!(read_state(&state_path(dir.path())).fallback_failed);
        // A headless run meanwhile tries Vulkan too, and leaves the marker.
        assert_eq!(
            for_headless_run(dir.path(), WINDOWS).avoid,
            Backends::empty()
        );
        assert!(read_state(&state_path(dir.path())).fallback_failed);
        let (retry, log) = at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
        assert_eq!(retry.avoid, Backends::empty());
        assert_eq!(retry.next.step, Step::Retrying);
        assert!(!retry.next.fallback_failed);
        assert!(
            log.iter().any(|line| line.contains("again after a crash")),
            "{log:?}"
        );
        // Vulkan started: nothing is left out any more.
        let (clean, _) = at_start(dir.path(), None, false, WINDOWS, TODAY, |_| false);
        assert_eq!(clean.next.step, Step::Clean);
        assert_eq!(clean.avoid, Backends::empty());
        // A real crash on the retry keeps the fallback, as before.
        let retrying = windows_start(&kept.next, None);
        let state = GuardState {
            fallback_failed: true,
            ..kept.next.clone()
        };
        let retry = windows_start(&state, None);
        assert_eq!(retry.next.step, Step::Retrying);
        let again = decide(
            &retry.next,
            Some(&crash_in(COMPILE_STAGE, Backends::VULKAN)),
            None,
            false,
            WINDOWS,
            TODAY,
        );
        assert_eq!(again.next.step, Step::Kept);
        assert!(!again.next.kept_at_once);
        assert_eq!(retrying.next.step, Step::Kept);
        // Nothing left out: a failed start changes nothing.
        assert_eq!(fallback_failed(&GuardState::default()), None);
        let retry_state = GuardState {
            step: Step::Retrying,
            avoid: "vulkan".into(),
            ..GuardState::default()
        };
        assert_eq!(fallback_failed(&retry_state), None);
    }

    /// Windows, the kept fallback: DX12 was left out, Vulkan does not start.
    /// The retry in the same start clears DX12 once it started, unlike a
    /// DX12 start that was no such retry.
    #[test]
    fn a_retry_in_the_same_start_clears_the_backend_that_started() {
        let dir = tempfile::tempdir().unwrap();
        let path = state_path(dir.path());
        let kept = GuardState {
            step: Step::Kept,
            avoid: "dx12".into(),
            crashed: "dx12".into(),
            kept_at_once: true,
            gl_checked: true,
            ..GuardState::default()
        };
        write_state(&path, &kept).unwrap();
        assert!(!note_backend_started(&path, wgpu::Backend::Dx12, || true).unwrap());
        assert_eq!(begin_retry_in_start(dir.path(), Backends::DX12), Ok(true));
        assert_eq!(
            for_headless_run(dir.path(), WINDOWS).avoid,
            Backends::empty()
        );
        // Not a second time, and Vulkan starting says nothing about DX12.
        assert_eq!(begin_retry_in_start(dir.path(), Backends::DX12), Ok(false));
        assert!(!note_backend_started(&path, wgpu::Backend::Vulkan, || true).unwrap());
        assert!(!note_backend_started(&path, wgpu::Backend::Dx12, || false).unwrap());
        assert_eq!(read_state(&path).retried_in_start, "dx12");
        assert!(note_backend_started(&path, wgpu::Backend::Dx12, || true).unwrap());
        let started = GuardState {
            gl_checked: true,
            retried_in_start: "dx12".into(),
            ..GuardState::default()
        };
        assert_eq!(read_state(&path), started);
        // That run ended without a crash: forgotten at the next start.
        assert_eq!(
            windows_start(&started, None).next,
            GuardState {
                gl_checked: true,
                ..GuardState::default()
            }
        );
    }

    /// A state saved before `retried_in_start` existed reads as "not tried",
    /// everything else unchanged.
    #[test]
    fn an_earlier_versions_state_allows_the_retry_in_the_same_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = state_path(dir.path());
        std::fs::write(
            &path,
            r#"{"step":"kept","avoid":"vulkan","crashed":"vulkan","crashedStage":"compile","crashedOn":"2026-12-20","keptAtOnce":true,"fallbackFailed":false,"preference":null,"glChecked":true}"#,
        )
        .unwrap();
        let state = read_state(&path);
        assert_eq!(
            (state.step, state.retried_in_start.as_str()),
            (Step::Kept, "")
        );
        assert_eq!(windows_start(&state, None).avoid, Backends::VULKAN);
        assert_eq!(begin_retry_in_start(dir.path(), Backends::VULKAN), Ok(true));
    }

    /// With no other backend left (macOS: Metal only) there is nothing to
    /// keep: the next start tries the same backend again, as before.
    #[test]
    fn a_compile_crash_with_no_other_backend_keeps_its_retry() {
        let mac = decide(
            &GuardState::default(),
            Some(&crash_in(COMPILE_STAGE, Backends::METAL)),
            None,
            false,
            Backends::METAL,
            TODAY,
        );
        assert_eq!(mac.next.step, Step::FellBack);
        assert!(!mac.next.kept_at_once);
        assert_eq!(mac.avoid, Backends::empty());
        let next = decide(&mac.next, None, None, false, Backends::METAL, TODAY);
        assert_eq!(next.next.step, Step::Retrying);
    }
}
