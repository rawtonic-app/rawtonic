// SPDX-License-Identifier: AGPL-3.0-or-later
//! How long the masking models stay in memory (user decision 2026-10-10).
//!
//! Subject (BiRefNet; on Core ML about 0.5 GB, 1.6 GB more once it has run)
//! and Sky, SAM 2.1, depth, MI-GAN and the face models are loaded when a photo opens in
//! Develop for someone who used the masking tools before (the webview asks,
//! `useAiMasking`; not while memory is short), or on first use. For
//! someone who has not masked, Subject and Sky are loaded once per install
//! and macOS build only to build Core ML's GPU kernels, then dropped
//! (`warm_up_ai_mask_models`). They are
//! dropped again, with what was computed from them (SAM's embedding, the
//! depth map, the faces found):
//! - after `IDLE_UNLOAD` without masking use while the masking tools are
//!   open, after `IDLE_UNLOAD_TOOLS_CLOSED` while they are not (WINMEM1:
//!   on a 15 GB Windows laptop the models held 0.5–0.7 GB, on the
//!   Linux CPU runtime about 2 GB, for five minutes after the photographer
//!   had left the masks or had not opened them at all), when no
//!   computation runs; the finished Subject/Sky masks stay;
//! - when the Library is shown (the webview asks: `unload_ai_models`);
//! - at once on memory pressure (`memory_pressure`), then also the tagging
//!   models and the finished Subject/Sky masks, and background runs are
//!   cancelled.
//!
//! Unloading only drops the app's references: a computation that holds a
//! model finishes with it, and the model is freed when it ends. A load that
//! finishes after an unload hands its model to its caller but does not keep
//! it (`Lifecycle::keep`), so the next use loads again. AI Denoise's
//! denoisers have their own, shorter idle time (`ai_denoise::IDLE_UNLOAD`,
//! checked here) and go on memory pressure too, unless an export keeps
//! them (`ai_denoise::unload`).

use crate::state::ai::AiState;
use crate::state::lock::lock_recover;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

use crate::ai_processing::AiModels;

/// Models unused this long while the masking tools are open are dropped.
pub const IDLE_UNLOAD: Duration = Duration::from_secs(5 * 60);
/// Models unused this long while the masking tools are closed (the
/// photographer left them, or loaded ahead on a photo's opening without
/// opening them) are dropped: a mask made after that loads its model again
/// (WINMEM1, Linux CPU runtime: the Subject model ~1.9 s from its saved
/// graph beside a ~15 s run), while Subject and Sky masks already computed
/// for the photo still answer at once.
pub const IDLE_UNLOAD_TOOLS_CLOSED: Duration = Duration::from_secs(60);
/// How often the idle time is checked.
const IDLE_CHECK: Duration = Duration::from_secs(15);
/// Event sent to the webview after an unload, with the `UnloadReason`.
pub const UNLOADED_EVENT: &str = "ai-models-unloaded";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UnloadReason {
    /// `IDLE_UNLOAD` without masking use.
    Idle,
    /// The Library was shown.
    Library,
    /// The system is short of memory.
    MemoryPressure,
}

#[derive(Default)]
struct Usage {
    /// Last masking use, or when the models were loaded; `None` after an
    /// unload until the next use or load.
    last_use: Option<Instant>,
    /// Computations running with a model.
    busy: usize,
    /// Counts unloads; a load that started before one is not kept.
    generation: u64,
    /// Counts memory-pressure unloads, the only ones that drop the tagging
    /// models (`take_unloaded`).
    pressure_unloads: u64,
    /// Counts masking uses (`touch`).
    uses: u64,
    /// The masking tools are open in the webview (`note_ai_masking_tools`).
    tools_open: bool,
}

/// Use, running computations and unloads of the masking models.
pub struct Lifecycle {
    usage: Mutex<Usage>,
}

/// A computation with a model is running while this lives (no idle unload).
/// Owns its handle, so a computation can take it into a blocking task.
pub struct Running {
    lifecycle: Arc<Lifecycle>,
    generation: u64,
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut usage = self.lifecycle.usage();
        usage.busy = usage.busy.saturating_sub(1);
        if usage.generation == self.generation {
            // Ending a run restarts the idle clock without counting as a
            // new user action (the warm-up checks the user action count).
            usage.last_use = Some(Instant::now());
        }
    }
}

impl Lifecycle {
    pub const fn new() -> Self {
        Self {
            usage: Mutex::new(Usage {
                last_use: None,
                busy: 0,
                generation: 0,
                pressure_unloads: 0,
                uses: 0,
                tools_open: false,
            }),
        }
    }

    fn usage(&self) -> std::sync::MutexGuard<'_, Usage> {
        self.usage.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The user used the masking tools: the idle time starts again.
    pub fn touch(&self) {
        log::info!("MASKUN1 touch");
        self.touch_at(Instant::now());
    }

    fn touch_at(&self, now: Instant) {
        let mut usage = self.usage();
        usage.last_use = Some(now);
        usage.uses += 1;
    }

    /// Counts masking uses: equal before and after a background job when the
    /// user did not use the masking tools meanwhile.
    pub fn uses(&self) -> u64 {
        self.usage().uses
    }

    /// Read before loading a model; pass to `keep` afterwards.
    pub fn generation(&self) -> u64 {
        self.usage().generation
    }

    /// Whether a model whose load started at `generation` may be kept (no
    /// unload since). Call under the lock of the state that will hold it,
    /// as `unload` takes the models under that lock after counting.
    /// Starts the idle time if it is not running.
    pub fn keep(&self, generation: u64) -> bool {
        self.keep_at(generation, Instant::now())
    }

    fn keep_at(&self, generation: u64, now: Instant) -> bool {
        let mut usage = self.usage();
        if usage.generation != generation {
            return false;
        }
        usage.last_use.get_or_insert(now);
        true
    }

    /// Read before loading the tagging models; pass to `keep_tag_models`.
    pub fn pressure_generation(&self) -> u64 {
        self.usage().pressure_unloads
    }

    /// Whether tagging models whose load started at `pressure_generation`
    /// may be kept: no memory-pressure unload since (other unloads keep
    /// them). Call under the lock of the state that will hold them.
    pub fn keep_tag_models(&self, pressure_generation: u64) -> bool {
        self.usage().pressure_unloads == pressure_generation
    }

    /// Marks a computation with a model as running until the guard drops.
    pub fn run(self: &Arc<Self>) -> Running {
        let mut usage = self.usage();
        usage.busy += 1;
        Running {
            lifecycle: Arc::clone(self),
            generation: usage.generation,
        }
    }

    /// The masking tools opened or closed in the webview. Closing them
    /// restarts the idle time of models kept (`IDLE_UNLOAD_TOOLS_CLOSED`
    /// from now) without counting as masking use.
    pub fn set_tools_open(&self, open: bool) {
        self.set_tools_open_at(open, Instant::now());
    }

    fn set_tools_open_at(&self, open: bool, now: Instant) {
        let mut usage = self.usage();
        if usage.tools_open && !open && usage.last_use.is_some() {
            usage.last_use = Some(now);
        }
        usage.tools_open = open;
    }

    /// Whether the models are due for the idle unload: unused for
    /// `IDLE_UNLOAD` while the masking tools are open, else for
    /// `IDLE_UNLOAD_TOOLS_CLOSED`, and nothing runs.
    fn due_at(&self, now: Instant) -> bool {
        let idle = if self.usage().tools_open {
            IDLE_UNLOAD
        } else {
            IDLE_UNLOAD_TOOLS_CLOSED
        };
        self.idle_at(now, idle)
    }

    /// Whether the models have been unused for `idle` and nothing runs.
    fn idle_at(&self, now: Instant, idle: Duration) -> bool {
        let usage = self.usage();
        usage.busy == 0
            && usage
                .last_use
                .is_some_and(|t| now.saturating_duration_since(t) >= idle)
    }

    /// DIAGNOSTIC (MASKUN1, to be removed): the idle state for the log.
    fn snapshot(&self) -> String {
        let usage = self.usage();
        format!(
            "tools_open={} busy={} uses={} idle_s={:?}",
            usage.tools_open,
            usage.busy,
            usage.uses,
            usage.last_use.map(|t| t.elapsed().as_secs())
        )
    }

    /// Stops the idle time until the next use or load.
    fn forget_use(&self) {
        self.usage().last_use = None;
    }

    /// Counts an unload: loads that started before it are not kept, and the
    /// idle time stops until the next use or load.
    fn unloaded(&self, reason: UnloadReason) {
        let mut usage = self.usage();
        usage.generation += 1;
        if reason == UnloadReason::MemoryPressure {
            usage.pressure_unloads += 1;
        }
        usage.last_use = None;
    }
}

/// Takes from `ai` what `reason` unloads; the rest stays. Finished Subject
/// and Sky masks (a few MB, they answer a click without a model) and the
/// tagging models (used in the Library) go only under memory pressure.
fn take_unloaded(ai: &mut AiModels, reason: UnloadReason) -> AiModels {
    let mut taken = std::mem::take(ai);
    if reason != UnloadReason::MemoryPressure {
        ai.subject_masks = std::mem::take(&mut taken.subject_masks);
        ai.sky_masks = std::mem::take(&mut taken.sky_masks);
        ai.landscape_runs = std::mem::take(&mut taken.landscape_runs);
        ai.tag_models = taken.tag_models.take();
    }
    taken
}

/// Names of the models and caches in `taken`, for the log.
fn names(taken: &AiModels) -> Vec<&'static str> {
    [
        ("subject", taken.subject_model.is_some()),
        ("sky", taken.sky_model.is_some()),
        ("landscape", taken.landscape_model.is_some()),
        ("SAM 2.1", taken.sam_models.is_some()),
        ("SAM embedding", taken.embeddings.is_some()),
        ("depth", taken.depth_model.is_some()),
        ("relight", taken.relight_model.is_some()),
        ("people normals", taken.people_normals_model.is_some()),
        ("depth map", taken.depth_map.is_some()),
        ("MI-GAN", taken.inpaint_model.is_some()),
        ("Moebius", taken.moebius.is_some()),
        ("tagging", taken.tag_models.is_some()),
        ("subject masks", !taken.subject_masks.is_empty()),
        ("sky masks", !taken.sky_masks.is_empty()),
        ("landscape parts", !taken.landscape_runs.is_empty()),
    ]
    .into_iter()
    .filter_map(|(name, present)| present.then_some(name))
    .collect()
}

/// Whether any model `unload` drops is loaded.
fn models_loaded(ai_state: &AiState) -> bool {
    let ai = lock_recover(&ai_state.models);
    let ai_models = ai.as_ref().is_some_and(|ai| {
        ai.subject_model.is_some()
            || ai.sky_model.is_some()
            || ai.landscape_model.is_some()
            || ai.sam_models.is_some()
            || ai.depth_model.is_some()
            || ai.relight_model.is_some()
            || ai.people_normals_model.is_some()
            || ai.inpaint_model.is_some()
            || ai.moebius.is_some()
    });
    drop(ai);
    ai_models || lock_recover(&ai_state.faces).has_models()
}

/// Drops the masking models and their caches (see the module), returns
/// what was dropped.
pub fn unload(ai_state: &AiState, reason: UnloadReason) -> Vec<&'static str> {
    ai_state.lifecycle.unloaded(reason);
    let taken = {
        let mut ai = lock_recover(&ai_state.models);
        ai.as_mut().map(|ai| take_unloaded(ai, reason))
    };
    let mut dropped = taken.as_ref().map(names).unwrap_or_default();
    let faces = lock_recover(&ai_state.faces).unload();
    if faces {
        dropped.push("faces");
    }
    // Content search's text model has its own idle time; short of memory
    // it goes too (loaded again by the next query).
    if reason == UnloadReason::MemoryPressure && crate::content_search::unload_text() {
        dropped.push("content-search-text");
    }
    if reason == UnloadReason::MemoryPressure && crate::ai_denoise::unload(ai_state, None) > 0 {
        dropped.push("AI Denoise");
    }
    // Freed here, outside the locks (Core ML and ONNX Runtime release GPU
    // and CPU memory); models a computation still holds go when it ends.
    drop(taken);
    if !dropped.is_empty() {
        rawtonic_runtime::allocator::release_freed_memory();
    }
    dropped
}

/// Background runs the webview started ahead of a click (`useAiMasking`'s
/// task ids), stopped on memory pressure and when the Library is shown.
/// Cancels the background runs: with `warm_up` also the warm-up that builds
/// the models' GPU kernels (`cancelled_for`).
fn cancel_background_runs(ai_state: &AiState, warm_up: bool) {
    let tasks = lock_recover(&ai_state.tasks);
    for (id, token) in tasks.iter() {
        if cancelled_for(id, warm_up) {
            token.cancel();
        }
    }
}

/// Whether the background task `id` is cancelled: the masks computed ahead
/// for the open photo always; the warm-up that builds the models' GPU
/// kernels (`warm_up_ai_mask_models`) only with `warm_up` (memory pressure,
/// an export's turn, a compile a frame waits for), not when the Library
/// shows: it is asked for at launch, mostly while the Library shows, keeps
/// no model, and a first Subject click waits 20-30 s for what it builds
/// when it did not run (AIMF1).
fn cancelled_for(id: &str, warm_up: bool) -> bool {
    if id.starts_with("mask-warm-up-") {
        return warm_up;
    }
    ["subject-precompute-", "sky-precompute-", "sam-precompute-"]
        .iter()
        .any(|prefix| id.starts_with(prefix))
}

/// Unloads for `reason`, logs and tells the webview.
pub fn unload_and_notify(app: &tauri::AppHandle, reason: UnloadReason) -> Vec<&'static str> {
    let ai_state = app.state::<AiState>();
    if reason != UnloadReason::Idle {
        cancel_background_runs(&ai_state, reason != UnloadReason::Library);
    }
    let footprint_before = footprint_mb();
    let dropped = unload(&ai_state, reason);
    if dropped.is_empty() && reason == UnloadReason::Idle {
        return dropped;
    }
    log::info!(
        "AI models unloaded ({reason:?}): {}{}",
        if dropped.is_empty() {
            "nothing was loaded".to_string()
        } else {
            dropped.join(", ")
        },
        footprint_before
            .zip(footprint_mb())
            .map(|(a, b)| format!("; footprint {a:.0} → {b:.0} MB"))
            .unwrap_or_default()
    );
    let _ = app.emit(UNLOADED_EVENT, reason);
    dropped
}

/// The process's physical footprint in MB (macOS), for the log.
pub(crate) fn footprint_mb() -> Option<f64> {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: `rusage_info_v4` is plain data, filled by the kernel for
        // this process when the flavour matches the struct.
        let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::proc_pid_rusage(
                std::process::id() as libc::c_int,
                libc::RUSAGE_INFO_V4,
                (&mut info as *mut libc::rusage_info_v4).cast(),
            )
        };
        (result == 0).then(|| info.ri_phys_footprint as f64 / 1e6)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Masking models unused this long are dropped before an idle shader
/// compile (`before_idle_compile`; 60 s never fired in G76/WSMOKE15,
/// coordinator decision WCC11 D6).
const IDLE_COMPILE_UNLOAD: Duration = Duration::from_secs(20);

/// Before an idle shader compile under a compile limit (AMD's Windows
/// Vulkan driver, `memory_pressure::guard_idle_compiles`): masking models
/// that none ran or used for `IDLE_COMPILE_UNLOAD` stay loaded when the compile
/// runs in a helper process and the memory covers that helper's peak
/// beside them (`keeps_models_beside_helper`); else they go, as an idle
/// unload does (opening photos then loads them only after the next masking
/// use). One compile there commits 4–5 GB; with the Subject model loaded
/// the export dialog's compile in the app peaked at 7.6 GB on a 15 GB
/// Radeon 680M laptop (G76/WSMOKE14; coordinator decisions WCC11 D4, D6).
/// The next masking use loads them again (7–9 s there), which made every
/// later Subject mask take 21 s instead of 12 s (G76/WAIW1; AIW3).
/// `in_helper`: the compile runs in a helper process and may start, the
/// rebuildable caches already released.
pub fn before_idle_compile(app: &tauri::AppHandle, in_helper: bool) {
    unload_unused_before_compile(app, true, in_helper);
}

/// Before the compile an export of the shown photo waits for
/// (`rawtonic_gpu::gpu_processing::set_before_export_compile`): masking
/// models unused for `IDLE_COMPILE_UNLOAD` go (G76/WCOLD2: the app held
/// 2.45 GB beside that helper's 4.44 GB).
pub fn before_export_compile(app: &tauri::AppHandle) {
    unload_unused_before_compile(app, false, false);
}

fn unload_unused_before_compile(app: &tauri::AppHandle, may_keep: bool, in_helper: bool) {
    let ai_state = app.state::<AiState>();
    if !(ai_state
        .lifecycle
        .idle_at(Instant::now(), IDLE_COMPILE_UNLOAD)
        && models_loaded(&ai_state))
    {
        return;
    }
    let when = "before an idle shader compile";
    if memory_may_keep(may_keep, in_helper, export_runs(app)) {
        if keeps_models_beside_helper(None, when) {
            return;
        }
    } else {
        log::info!(
            "AI models unused for {} s: unloading them {when}",
            IDLE_COMPILE_UNLOAD.as_secs()
        );
    }
    unload_and_notify(app, UnloadReason::Idle);
    if in_helper {
        // The release ran before the decision: the models' freed pages go
        // back to the system too.
        crate::memory_pressure::release_rebuildable_memory(app);
    }
}

/// Whether the memory decides if loaded masking models stay beside a
/// compile (`keeps_models_beside_helper`): only for an idle compile
/// (`idle`: not the compile an export waits for) in a helper process while
/// no export runs. A compile in the app commits its 4–5 GB in the app's own
/// memory, and exports keep the earlier rule (AIW3).
fn memory_may_keep(idle: bool, in_helper: bool, export_runs: bool) -> bool {
    idle && in_helper && !export_runs
}

fn export_runs(app: &tauri::AppHandle) -> bool {
    app.state::<crate::state::export::ExportState>().running()
}

/// When the last "kept" line was logged: the memory guard asks before
/// every idle compile and every 2 s while it holds one, a cold helper every
/// 10 s.
static KEPT_LOGGED: Mutex<Option<Instant>> = Mutex::new(None);
/// At most one "kept" line this often.
const KEPT_LOG_EVERY: Duration = Duration::from_secs(30);

/// Whether the loaded masking models stay beside a helper process's idle
/// compile (`helper`: its process id once it runs), by
/// `memory_pressure::models_beside_helper`; one INFO line with the numbers
/// either way (the "kept" line at most every `KEPT_LOG_EVERY`), read after
/// the caches that rebuild on demand went (callers release them first).
/// Memory that cannot be read unloads, as before.
fn keeps_models_beside_helper(helper: Option<u32>, when: &str) -> bool {
    use crate::memory_pressure::{BesideHelper, models_beside_helper};
    let Some(memory) = BesideHelper::now(helper) else {
        log::info!("AI models: unloading them {when}: the memory cannot be read");
        return false;
    };
    match models_beside_helper(&memory) {
        Ok(numbers) => {
            let mut logged = lock_recover(&KEPT_LOGGED);
            if logged.is_none_or(|at| at.elapsed() >= KEPT_LOG_EVERY) {
                *logged = Some(Instant::now());
                log::info!("AI models kept loaded {when}: {numbers}");
            }
            true
        }
        Err(why) => {
            log::info!("AI models: unloading them {when}: {why}");
            false
        }
    }
}

/// A masking computation's turn beside the GPU's idle shader compiles
/// (`rawtonic_gpu::memory_turns`), held while the result lives: on an
/// integrated GPU under a compile limit (a Radeon 680M on Windows) a
/// network on the CPU and a compile in its helper process do not run at the
/// same time. `asked`: the photographer waits for this run (a click), so an
/// idle compile stops for it; a run made ahead waits for the compile.
/// Take it before the model loads and before the network runs, not for a
/// result that is cached. At once on every other computer.
pub async fn turn(asked: bool) -> rawtonic_gpu::memory_turns::AiRunTurn {
    use rawtonic_gpu::memory_turns::AiRun;
    turn_of(if asked { AiRun::Asked } else { AiRun::Ahead }).await
}

/// As [`turn`], of any kind: `AiRun::Pending` for a run made ahead that
/// holds a grant of the photographer's class in the memory budget.
pub async fn turn_of(
    kind: rawtonic_gpu::memory_turns::AiRun,
) -> rawtonic_gpu::memory_turns::AiRunTurn {
    use rawtonic_gpu::memory_turns::{ai_run, takes_turns};
    if !takes_turns() {
        return ai_run(kind);
    }
    // The wait blocks; a run that gives up meanwhile drops the turn when
    // the wait ends.
    match tauri::async_runtime::spawn_blocking(move || ai_run(kind)).await {
        Ok(turn) => turn,
        Err(_) => ai_run(kind),
    }
}

/// An export's turn beside the masking computations
/// (`rawtonic_gpu::memory_turns`), held while the export runs: where they
/// take turns, the runs made ahead of a click stop now (a click computes
/// that mask; the next photo opened gets its own ahead again), the export
/// waits for a run the
/// photographer asked for, and masking computations made ahead wait for the
/// export; one asked for waits only for its photos in flight, and its next
/// photo waits for it (`memory_broker::admit_export_photo`, G74/AISUB1).
/// The export's own networks (a selection computed for an export, AI
/// Denoise, Super Resolution) take no turn. At once on every other
/// computer.
pub async fn export_turn(app: &tauri::AppHandle) -> rawtonic_gpu::memory_turns::ExportTurn {
    use rawtonic_gpu::memory_turns::{export, takes_turns};
    if !takes_turns() {
        return export();
    }
    cancel_background_runs(&app.state::<AiState>(), true);
    match tauri::async_runtime::spawn_blocking(export).await {
        Ok(turn) => turn,
        Err(_) => export(),
    }
}

/// When a helper process of the idle shader compiles turns out to compile
/// cold, and every 10 s while it runs
/// (`rawtonic_gpu::gpu_processing::set_on_cold_helper_compile`): the
/// masking models go, whenever they were last used, unless the memory
/// covers the rest of the helper's peak beside them
/// (`keeps_models_beside_helper`; never while an export runs), and what
/// rebuilds on demand goes. `before_idle_compile` keeps models used in the
/// last 20 s whatever the memory, so someone working with the brush or a
/// mask kept them beside every compile: the app held 3.8 GB beside a
/// helper's 4.4 GB on a Radeon 680M (G76/WSMOKE20). No masking computation
/// runs beside the helper there (`turn`); one that waits for it after an
/// unload loads its model again (7–9 s there, G76/WAIW1). Also stops the
/// runs made ahead when a compile a frame or an export waits for starts
/// beside them (`rawtonic_gpu::memory_turns::on_awaited_compile`).
pub fn release_for_cold_helper_compiles(app: &tauri::AppHandle) {
    // A compile a frame or an export waits for does not wait for the runs
    // made ahead (`rawtonic_gpu::memory_turns`): they stop, as for an
    // export, so the two overlap as briefly as the runs allow.
    let stopping = app.clone();
    rawtonic_gpu::memory_turns::on_awaited_compile(move || {
        cancel_background_runs(&stopping.state::<AiState>(), true);
    });
    let app = app.clone();
    rawtonic_gpu::gpu_processing::set_on_cold_helper_compile(Box::new(move |helper| {
        // What rebuilds on demand goes first: the models' decision is made
        // on the memory left after it (review AIW3 r1).
        crate::memory_pressure::release_rebuildable_memory(&app);
        if models_loaded(&app.state::<AiState>()) {
            let when = "beside a cold shader compile";
            let unload = if memory_may_keep(true, true, export_runs(&app)) {
                !keeps_models_beside_helper(Some(helper), when)
            } else {
                log::info!("AI models: unloading them {when}");
                true
            };
            if unload {
                unload_and_notify(&app, UnloadReason::Idle);
                // Their freed pages go back to the system too.
                crate::memory_pressure::release_rebuildable_memory(&app);
            }
        }
        // Seen in a first session only (a few lines per cold compile).
        log::info!("Rebuildable memory released beside a cold shader compile");
    }));
}

/// Starts the idle check and the memory pressure watch (not for headless
/// exports).
pub fn start(app: &tauri::AppHandle) {
    let idle_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(IDLE_CHECK).await;
            let ai_state = idle_app.state::<AiState>();
            let footprint_before = footprint_mb();
            let denoisers =
                crate::ai_denoise::unload(&ai_state, Some(crate::ai_denoise::IDLE_UNLOAD));
            if denoisers > 0 {
                log::info!(
                    "AI Denoise unloaded after {} s unused: {denoisers} denoiser(s){}",
                    crate::ai_denoise::IDLE_UNLOAD.as_secs(),
                    footprint_before
                        .zip(footprint_mb())
                        .map(|(a, b)| format!("; footprint {a:.0} → {b:.0} MB"))
                        .unwrap_or_default()
                );
            }
            log::info!("MASKUN1 idle check: {}", ai_state.lifecycle.snapshot());
            if ai_state.lifecycle.due_at(Instant::now()) {
                if models_loaded(&ai_state) {
                    unload_and_notify(&idle_app, UnloadReason::Idle);
                } else {
                    // Used, but nothing loaded since: stop the idle time.
                    ai_state.lifecycle.forget_use();
                }
            }
        }
    });
    let pressure_app = app.clone();
    crate::memory_pressure::watch(Arc::new(move |level| {
        log::warn!("Memory pressure ({level:?}): unloading the AI models");
        unload_and_notify(&pressure_app, UnloadReason::MemoryPressure);
    }));
}

/// The webview's unload request: `library` when the Library is shown
/// (QA builds may also ask for `memoryPressure`).
#[tauri::command]
pub fn unload_ai_models(reason: UnloadReason, app_handle: tauri::AppHandle) -> Vec<String> {
    unload_and_notify(&app_handle, reason)
        .into_iter()
        .map(String::from)
        .collect()
}

/// After a background warm-up (`warm_up_ai_mask_models`): drops the
/// model it loaded, with `take`, unless the masking tools were used since
/// `uses_before` (`Lifecycle::uses`). Someone who has not masked keeps no
/// model in memory (user decision 2026-10-11); `true` when dropped.
pub fn release_after_warm_up(
    lifecycle: &Lifecycle,
    ai: &mut Option<AiModels>,
    uses_before: u64,
    take: impl FnOnce(&mut AiModels),
) -> bool {
    if lifecycle.uses() != uses_before {
        return false;
    }
    if let Some(ai) = ai.as_mut() {
        take(ai);
    }
    true
}

/// The webview reports masking use (the masking tools opened, a selection
/// pointed at or clicked): the models stay loaded `IDLE_UNLOAD` from now.
#[tauri::command]
pub fn note_ai_mask_use(ai_state: tauri::State<'_, AiState>) {
    log::info!("MASKUN1 note_ai_mask_use");
    ai_state.lifecycle.touch();
}

/// The webview reports the masking tools opened or closed in Develop (the
/// Layers tab or a selected layer): while they are closed, models unused for
/// `IDLE_UNLOAD_TOOLS_CLOSED` are dropped (WINMEM1).
#[tauri::command]
pub fn note_ai_masking_tools(open: bool, ai_state: tauri::State<'_, AiState>) {
    log::info!("MASKUN1 note_ai_masking_tools open={open} before: {}", ai_state.lifecycle.snapshot());
    ai_state.lifecycle.set_tools_open(open);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only an idle compile in a helper while no export runs asks the
    /// memory; the compile an export waits for, a compile in the app and
    /// a helper beside an export unload unused models as before (AIW3).
    #[test]
    fn only_idle_helper_compiles_may_keep_the_models() {
        assert!(memory_may_keep(true, true, false));
        assert!(!memory_may_keep(false, true, false));
        assert!(!memory_may_keep(true, false, false));
        assert!(!memory_may_keep(true, true, true));
    }
    use crate::ai_processing::{CachedDepthMap, CachedMask, ImageEmbeddings};

    fn mask(key: &str) -> CachedMask {
        CachedMask {
            key: key.to_string(),
            mask_data_base64: Arc::new(String::from("data:image/png;base64,AAAA")),
        }
    }

    fn filled_state() -> AiModels {
        let zeros = |shape: &[usize]| ndarray::Array::zeros(ndarray::IxDyn(shape));
        AiModels {
            embeddings: Some(Arc::new(ImageEmbeddings {
                path_hash: "a".into(),
                embeddings: zeros(&[1, 4]),
                high_res_feats: [zeros(&[1, 2]), zeros(&[1, 2])],
                original_size: (10, 10),
            })),
            depth_map: Some(CachedDepthMap {
                path_hash: "a".into(),
                depth_image: image::GrayImage::new(4, 4),
                original_size: (4, 4),
            }),
            subject_masks: vec![mask("a")],
            sky_masks: vec![mask("a"), mask("b")],
            ..Default::default()
        }
    }

    #[test]
    fn models_unused_for_the_idle_time_are_due() {
        let lifecycle = Arc::new(Lifecycle::new());
        let t0 = Instant::now();
        let idle = Duration::from_secs(300);
        // Nothing loaded or used: nothing to unload.
        assert!(!lifecycle.idle_at(t0 + idle * 2, idle));
        assert!(lifecycle.keep_at(lifecycle.generation(), t0));
        assert!(!lifecycle.idle_at(t0 + idle - Duration::from_secs(1), idle));
        assert!(lifecycle.idle_at(t0 + idle, idle));
        // Use restarts the idle time.
        lifecycle.touch_at(t0 + Duration::from_secs(200));
        assert!(!lifecycle.idle_at(t0 + idle, idle));
        assert!(lifecycle.idle_at(t0 + Duration::from_secs(500), idle));
        // A second load does not restart it (loading ahead is not use).
        assert!(lifecycle.keep_at(lifecycle.generation(), t0 + Duration::from_secs(499)));
        assert!(lifecycle.idle_at(t0 + Duration::from_secs(500), idle));
    }

    /// WINMEM1: models loaded ahead with the masking tools closed go after
    /// `IDLE_UNLOAD_TOOLS_CLOSED`; with the tools open after `IDLE_UNLOAD`;
    /// closing them restarts the shorter time from then; nothing loaded
    /// stays nothing to unload.
    #[test]
    fn models_go_sooner_while_the_masking_tools_are_closed() {
        let lifecycle = Arc::new(Lifecycle::new());
        let t0 = Instant::now();
        let s = Duration::from_secs;
        lifecycle.set_tools_open_at(false, t0);
        assert!(!lifecycle.due_at(t0 + s(600)));
        // Loaded ahead on a photo's opening, tools never opened.
        assert!(lifecycle.keep_at(lifecycle.generation(), t0));
        assert!(!lifecycle.due_at(t0 + IDLE_UNLOAD_TOOLS_CLOSED - s(1)));
        assert!(lifecycle.due_at(t0 + IDLE_UNLOAD_TOOLS_CLOSED));
        // Tools open: the long idle time.
        lifecycle.set_tools_open_at(true, t0 + s(10));
        lifecycle.touch_at(t0 + s(10));
        assert!(!lifecycle.due_at(t0 + s(10) + IDLE_UNLOAD - s(1)));
        assert!(lifecycle.due_at(t0 + s(10) + IDLE_UNLOAD));
        // Closed at 200 s: the short time counts from the closing.
        lifecycle.set_tools_open_at(false, t0 + s(200));
        assert!(!lifecycle.due_at(t0 + s(200) + IDLE_UNLOAD_TOOLS_CLOSED - s(1)));
        assert!(lifecycle.due_at(t0 + s(200) + IDLE_UNLOAD_TOOLS_CLOSED));
        // Closing them does not count as masking use.
        assert_eq!(lifecycle.uses(), 1);
    }

    #[test]
    fn nothing_is_unloaded_for_idleness_while_a_computation_runs() {
        let lifecycle = Arc::new(Lifecycle::new());
        let idle = IDLE_COMPILE_UNLOAD;
        lifecycle.touch_at(Instant::now() - idle * 2);
        let uses = lifecycle.uses();
        let run = lifecycle.run();
        let second = lifecycle.run();
        assert!(!lifecycle.idle_at(Instant::now(), idle));
        drop(run);
        assert!(!lifecycle.idle_at(Instant::now() + idle * 2, idle));
        drop(second);
        assert!(!lifecycle.idle_at(Instant::now(), idle));
        assert!(lifecycle.idle_at(Instant::now() + idle, idle));
        assert_eq!(lifecycle.uses(), uses);
    }

    #[test]
    fn finishing_after_an_unload_does_not_restart_the_idle_clock() {
        let lifecycle = Arc::new(Lifecycle::new());
        lifecycle.touch();
        let run = lifecycle.run();
        lifecycle.unloaded(UnloadReason::MemoryPressure);
        drop(run);
        assert!(!lifecycle.idle_at(Instant::now() + IDLE_UNLOAD, IDLE_UNLOAD));
    }

    /// The tagging models outlive Library and idle unloads, but a load
    /// that finishes after a memory-pressure unload is not kept either.
    #[test]
    fn tag_models_loaded_during_a_memory_pressure_unload_are_not_kept() {
        let lifecycle = Arc::new(Lifecycle::new());
        let before = lifecycle.pressure_generation();
        lifecycle.unloaded(UnloadReason::Library);
        lifecycle.unloaded(UnloadReason::Idle);
        assert!(lifecycle.keep_tag_models(before));
        lifecycle.unloaded(UnloadReason::MemoryPressure);
        assert!(!lifecycle.keep_tag_models(before));
        assert!(lifecycle.keep_tag_models(lifecycle.pressure_generation()));
    }

    #[test]
    fn a_load_that_finishes_after_an_unload_is_not_kept() {
        let lifecycle = Arc::new(Lifecycle::new());
        let before = lifecycle.generation();
        lifecycle.unloaded(UnloadReason::Library);
        assert!(!lifecycle.keep(before));
        // The unload stopped the idle time; a later load starts it again.
        assert!(!lifecycle.idle_at(Instant::now() + IDLE_UNLOAD * 2, IDLE_UNLOAD));
        let now = lifecycle.generation();
        assert!(lifecycle.keep(now));
        assert!(lifecycle.idle_at(Instant::now() + IDLE_UNLOAD, IDLE_UNLOAD));
    }

    #[test]
    fn idle_and_library_unloads_keep_the_finished_masks() {
        for reason in [UnloadReason::Idle, UnloadReason::Library] {
            let mut ai = filled_state();
            let taken = take_unloaded(&mut ai, reason);
            assert!(ai.embeddings.is_none() && ai.depth_map.is_none());
            assert_eq!(ai.subject_masks.len(), 1);
            assert_eq!(ai.sky_masks.len(), 2);
            assert_eq!(names(&taken), ["SAM embedding", "depth map"]);
        }
    }

    #[test]
    fn memory_pressure_drops_everything() {
        let mut ai = filled_state();
        let taken = take_unloaded(&mut ai, UnloadReason::MemoryPressure);
        assert!(ai.embeddings.is_none() && ai.depth_map.is_none());
        assert!(ai.subject_masks.is_empty() && ai.sky_masks.is_empty());
        assert_eq!(
            names(&taken),
            ["SAM embedding", "depth map", "subject masks", "sky masks"]
        );
    }

    #[test]
    fn a_computation_keeps_its_model_through_an_unload() {
        // What a run holds (`Arc` clones of the models) stays valid; the
        // state no longer has it, and the next use loads again.
        let lifecycle = Arc::new(Lifecycle::new());
        let slot: Mutex<Option<Arc<String>>> = Mutex::new(None);
        let generation = lifecycle.generation();
        let model = Arc::new(String::from("model"));
        {
            let mut slot = slot.lock().unwrap();
            assert!(lifecycle.keep(generation));
            *slot = Some(model.clone());
        }
        let in_run = slot.lock().unwrap().clone().unwrap();
        let running = lifecycle.run();
        drop(model);
        // An unload while it runs.
        lifecycle.unloaded(UnloadReason::Library);
        let taken = slot.lock().unwrap().take();
        drop(taken);
        assert_eq!(in_run.as_str(), "model");
        assert_eq!(Arc::strong_count(&in_run), 1);
        drop(running);
        drop(in_run);
        assert!(slot.lock().unwrap().is_none());
    }

    #[test]
    fn only_runs_started_ahead_are_cancelled() {
        for warm_up in [false, true] {
            assert!(cancelled_for("subject-precompute-1234", warm_up));
            assert!(cancelled_for("sky-precompute-1234", warm_up));
            assert!(cancelled_for("sam-precompute-1234", warm_up));
            assert!(!cancelled_for("4f1c2a7e-sub-mask", warm_up));
        }
        // The warm-up goes on when the Library shows (AIMF1), not on
        // memory pressure or an export's turn.
        assert!(!cancelled_for("mask-warm-up-1234", false));
        assert!(cancelled_for("mask-warm-up-1234", true));
    }

    #[test]
    fn a_warm_up_keeps_its_model_only_after_masking_use() {
        let lifecycle = Arc::new(Lifecycle::new());
        let uses = lifecycle.uses();
        let mut ai = Some(filled_state());
        assert!(release_after_warm_up(&lifecycle, &mut ai, uses, |ai| {
            ai.subject_masks.clear()
        }));
        assert!(ai.as_ref().unwrap().subject_masks.is_empty());
        let uses = lifecycle.uses();
        lifecycle.touch();
        let mut ai = Some(filled_state());
        assert!(!release_after_warm_up(&lifecycle, &mut ai, uses, |ai| {
            ai.subject_masks.clear()
        }));
        assert_eq!(ai.as_ref().unwrap().subject_masks.len(), 1);
    }

    #[test]
    fn masking_use_during_the_first_warm_up_keeps_both_models() {
        let lifecycle = Arc::new(Lifecycle::new());
        // Counted once before Subject and Sky; the user masks during Subject.
        let uses = lifecycle.uses();
        lifecycle.touch();
        let mut ai = Some(filled_state());
        let subject =
            release_after_warm_up(&lifecycle, &mut ai, uses, |ai| ai.subject_masks.clear());
        let sky = release_after_warm_up(&lifecycle, &mut ai, uses, |ai| ai.sky_masks.clear());
        assert!(!subject && !sky);
        assert_eq!(ai.as_ref().unwrap().sky_masks.len(), 2);
    }

    #[test]
    fn reasons_are_named_as_the_webview_sends_them() {
        let parse = |s: &str| serde_json::from_value::<UnloadReason>(serde_json::json!(s)).unwrap();
        assert_eq!(parse("library"), UnloadReason::Library);
        assert_eq!(parse("idle"), UnloadReason::Idle);
        assert_eq!(parse("memoryPressure"), UnloadReason::MemoryPressure);
    }
}
