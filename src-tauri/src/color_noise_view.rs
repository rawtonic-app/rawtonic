//! The export's render input in the Develop fit view. A fit view renders
//! from a reduced copy of the photograph, and the colour noise filter run on
//! that copy leaves 1.5–3 × the chroma noise the export shows at the same
//! size (its finest level is one of the export's coarse levels: notes:
//! benchmark-results/tpx-thumb-parity-2026-11-12/REPORT.md, TPX3); its warp
//! and edge-fringe pass at the view's scale also leave out what the
//! export's full-resolution pass does to a noisy photo's colour noise (up to
//! 1.9 × the export's at Color 0; TPX7). So the export's render input — the
//! full decode warped, through the edge-fringe pass and the colour noise
//! filter at full resolution, as an export uploads it — is made once per
//! photograph, geometry and colour noise setting, in the background after
//! the frame is shown, on the GPU
//! (`rawtonic_gpu::gpu_processing::color_noise_view::reduced_render_input`),
//! and kept at the fit view's pre-crop resolution: the fit view's final
//! frames render from it at Color 0 instead of their own reduced, warped and
//! fringe-treated copy, and so do a drag's at the whole size
//! ([`kept_corrected_base`]). A reduced drag, a colour noise slider's and the
//! frames before it is in show the reduced copy; the input's frame follows on its own
//! (`Wanted::refresh`; webview previews, as on Linux, ask for it on
//! [`READY_EVENT`]). Kept for the open photograph only and dropped with its
//! source (`DevelopSession::invalidate`, `release_rebuildable`).
//! Measured: notes: benchmark-results/tpx4-cached-chroma-2026-11-15/REPORT.md
//! (the design, Apple silicon), benchmark-results/tpx5-gpu-chroma-2026-11-15/REPORT.md
//! (GPU), benchmark-results/tpx6-2026-11-17/REPORT.md (Linux),
//! benchmark-results/tpx7-2026-11-17/REPORT.md (the render input instead
//! of a correction of the bare decode).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use image::{DynamicImage, GenericImageView as _, Rgb32FImage};
use rawtonic_engine::image_processing::{AllAdjustments, GlobalAdjustments};
use tauri::Manager as _;

use rawtonic_runtime::memory_budget::{Class, Request};

use crate::app_state::MaskOverlayRequest;
use crate::state::lock::lock_recover;

/// Quiet time after a final frame before the render input is built: a typed
/// value or a click on a slider is often followed by another.
pub(crate) const BUILD_IDLE: std::time::Duration = std::time::Duration::from_millis(300);

/// The largest render input kept (pixels): a fit view of a tightly cropped
/// photograph reduces less; beyond this the view keeps its own base.
const MAX_PIXELS: u64 = 6_000_000;

/// [`SLOW_IN_A_ROW`] builds in a row slower than this per 24 MP stop them
/// for the session: the fit view keeps its own base and quick filter. On a
/// Radeon 680M laptop (Ryzen CPU) the CPU build of a 24 MP colour noise
/// correction took 2.1–2.9 s with +1.3–1.85 GB of private memory and a drag
/// right after stuttered (gaps up to 402 ms; G17/WTPX4); an M5 Pro takes
/// 0.4 s, the GPU build there (TPX5) less, an RTX 3080 0.48–0.61 s with the
/// warp and edge-fringe pass (TPX7).
const MAX_MS_PER_24MP: f64 = 1000.0;

/// One slow build is not enough: a build beside a photograph's opening
/// (decode, thumbnails) took 1026 ms on the RTX 3080 where the next ones
/// took 0.5 s (TPX7); a machine too slow for it is slow every time.
const SLOW_IN_A_ROW: u32 = 2;

static TOO_SLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Slow builds in a row so far.
static SLOW_BUILDS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Counts a build of `ms_per_24mp`; true when it stops the builds for the
/// session ([`SLOW_IN_A_ROW`] slow ones in a row).
fn note_build_time(ms_per_24mp: f64) -> bool {
    if ms_per_24mp <= MAX_MS_PER_24MP {
        SLOW_BUILDS.store(0, Ordering::Relaxed);
        return false;
    }
    SLOW_BUILDS.fetch_add(1, Ordering::Relaxed) + 1 >= SLOW_IN_A_ROW
}

/// Whether render inputs are built here: while no build was too slow and
/// the system is not short of memory.
pub(crate) fn enabled() -> bool {
    enabled_without_pressure() && crate::memory_pressure::level_now().is_none()
}
fn enabled_without_pressure() -> bool {
    // Profiling builds can switch it off for A/B timing runs.
    #[cfg(feature = "performance-profiling")]
    if std::env::var_os("RAWTONIC_NO_COLOR_NOISE_VIEW").is_some() {
        return false;
    }
    !TOO_SLOW.load(Ordering::Relaxed)
}

/// The event telling the editor that the open photograph's render input is in
/// and its fit frame should be requested again: previews in the webview
/// (Linux) are answers to the editor's requests, so the render input's frame
/// cannot be pushed to it (`src/utils/settledFrameReady.ts`).
pub(crate) const READY_EVENT: &str = "color-noise-view-ready";

/// The colour noise settings and the geometry a render input was built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    amount: u32,
    detail: u32,
    smoothness: u32,
    version: u64,
    /// [`geometry_key`] of the recipe.
    geometry: u64,
}

/// What of `recipe` the render input depends on besides the colour noise
/// setting: the warp (lens inputs, automatic CA, perspective,
/// distortion) and the edge-fringe treatment. Rotation, orientation, crop
/// and lens blur follow the input in the fit view's base.
fn geometry_key(recipe: &serde_json::Value, is_raw: bool) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&rawtonic_engine::image_processing::geometry_params_for(
        recipe, is_raw,
    ))
    .unwrap_or_default()
    .hash(&mut hasher);
    rawtonic_engine::recipe_versions::FringeVersion::of(recipe)
        .enabled()
        .hash(&mut hasher);
    recipe
        .get(rawtonic_engine::edge_fringe::VERSION_KEY)
        .map(serde_json::Value::to_string)
        .hash(&mut hasher);
    hasher.finish()
}

impl Key {
    fn of(global: &GlobalAdjustments, recipe: &serde_json::Value, is_raw: bool) -> Self {
        Self {
            amount: global.color_noise_reduction.to_bits(),
            detail: global.noise_detail[2].to_bits(),
            smoothness: global.noise_detail[3].to_bits(),
            version: crate::gpu_processing::color_noise_tuning(global).0,
            geometry: geometry_key(recipe, is_raw),
        }
    }
}

struct RenderInput {
    source: Weak<DynamicImage>,
    /// The photograph's (virtual) path, for its thumbnail.
    path: String,
    key: Key,
    /// The export's render input at the fit view's pre-crop size.
    input: Arc<Rgb32FImage>,
}

/// An uncorrected Fit view that a native zoom may have to restore.
/// No pixels or upload are kept alive across a memory release.
struct FitFallback {
    source: Weak<DynamicImage>,
    path: String,
    key: Key,
    dims: (u32, u32),
    restore_at: Option<u64>,
}

/// The photograph and render input size of the last Fit frame, also one of
/// a proxy shown while the photograph decodes (`note_fit_view`). A settled
/// native region builds that input ahead (`want_ahead_of_fit`), so the first
/// Fit frame after it is final (PRV100D).
struct FitView {
    path: String,
    /// The Fit frame's preview size: the input's size follows from the
    /// full decode's, which a proxy only estimates.
    preview_dim: u32,
    /// A build ahead failed for this setting while its region was current
    /// (no memory): regions do not try again until the next Fit frame.
    ahead_failed: Option<Key>,
}

/// A fit view's base made from a render input, for the base it replaces.
struct CorrectedBase {
    base: Weak<DynamicImage>,
    input: Weak<Rgb32FImage>,
    image: Arc<DynamicImage>,
}

/// The final frame to render again once its render input is in.
pub(crate) struct Refresh {
    pub adjustments: serde_json::Value,
    pub target_resolution: Option<u32>,
    pub request_analytics: bool,
    pub compute_waveform: bool,
    pub active_waveform_channel: Option<String>,
    pub mask_overlay: Option<MaskOverlayRequest>,
    pub generation: usize,
    /// Shown on the native display; else the frame is a JPEG answer to the
    /// editor's request, which asks again on [`READY_EVENT`].
    pub native: bool,
}

struct Wanted {
    source: Weak<DynamicImage>,
    path: String,
    key: Key,
    /// The recipe's adjustments (the GPU build takes its uniforms).
    global: GlobalAdjustments,
    /// The recipe (its warp and edge-fringe pass).
    recipe: serde_json::Value,
    dims: (u32, u32),
    /// The preview frame it was wanted for (`ColorNoiseView::note_frame`)
    /// and that frame to render again: none for a settled native region,
    /// which wants the Fit view's input ahead (`want_ahead_of_fit`); None
    /// for the split view's before.
    frame: Option<(u64, Option<Refresh>)>,
}

#[derive(Default)]
struct Builds {
    /// At most [`KEPT`], oldest first.
    wanted: Vec<Wanted>,
    running: bool,
    /// The running build waits for its memory in the budget
    /// ([`admit`]): nothing of it is allocated yet.
    admitting: bool,
}

/// Render inputs (and the bases made from them) kept: the edit's and the
/// split view's before when its setting differs.
const KEPT: usize = 2;

/// The split view's last before request (`editor_preview::
/// render_split_before`), rendered again when a render input comes in.
pub(crate) struct SplitBeforeRequest {
    pub path: String,
    pub adjustments: serde_json::Value,
    pub target_resolution: Option<u32>,
}

/// The open photograph's render inputs, the fit view bases they made and
/// what to build next. Part of `DevelopSession`.
#[derive(Default)]
pub struct ColorNoiseView {
    inputs: Mutex<Vec<RenderInput>>,
    fallback: Mutex<Option<FitFallback>>,
    fit_view: Mutex<Option<FitView>>,
    corrected: Mutex<Vec<CorrectedBase>>,
    builds: Mutex<Builds>,
    /// Preview frames rendered so far (`note_frame`): a render input's frame
    /// follows only when none came after the one it was wanted for.
    frames: AtomicU64,
    /// Frames nobody sees rendering now (`render_unseen`): a render input's
    /// frame follows as if none came, and no shown marker is written.
    hidden_frames: AtomicU64,
    /// Changes with every render input stored or dropped (`revision`).
    revision: AtomicU64,
    split_before: Mutex<Option<SplitBeforeRequest>>,
    /// The corrected base the last preview frame rendered from (`note_shown`),
    /// None when it rendered from its own base.
    shown: Mutex<Option<Weak<DynamicImage>>>,
    /// On integrated GPUs, the last build's uploaded input for the next
    /// build of the same photograph and geometry (`on_gpu`).
    kept_input: rawtonic_gpu::gpu_processing::color_noise_view::KeptInput,
}

/// Keeps `item` last in `list` of at most [`KEPT`], dropping the oldest.
fn keep_last<T>(list: &mut Vec<T>, item: T) {
    list.push(item);
    if list.len() > KEPT {
        list.remove(0);
    }
}

impl ColorNoiseView {
    /// Drops the render inputs and their bases (memory; rebuilt on demand).
    pub fn clear(&self) {
        lock_recover(&self.inputs).clear();
        lock_recover(&self.corrected).clear();
        self.kept_input.clear();
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    /// Gives memory back before a shader compile or under memory pressure:
    /// the kept full-size upload and the bases that rebuild from an input
    /// in the frame. The inputs stay. Each holds the fit view's pre-crop size
    /// (13 MB at 1280x853), while building one again takes the full decode's
    /// upload and seconds of GPU work (1.25-1.33 s on a Radeon 680M at 24 MP,
    /// WINQA10). A return from 100 % then had to show Fit twice.
    pub fn release(&self) {
        lock_recover(&self.corrected).clear();
        self.kept_input.clear();
    }

    fn has_wanted(&self) -> bool {
        !lock_recover(&self.builds).wanted.is_empty()
    }

    /// Whether a render input is wanted or being built: the frame it was
    /// wanted for has more of its caches to come (the full-resolution warp
    /// and edge-fringe bands, +1.07–1.68 GB on a Radeon 680M laptop,
    /// WTPX5B), which an AI mask's answer stays held for
    /// (`memory_broker::after_answer`, G74/BRK4). Not while the running
    /// build waits for its memory ([`admit`]): it waits for that answer's
    /// hold among others, and counts its own estimate once it starts.
    pub(crate) fn building(&self) -> bool {
        let builds = lock_recover(&self.builds);
        if builds.running {
            !builds.admitting
        } else {
            !builds.wanted.is_empty()
        }
    }

    /// Wants a render input; one wanted for the same photograph and setting
    /// merges with it: the larger size, and the edit's frame to render
    /// again whichever asked last (a before asks for none).
    fn want(&self, mut wanted: Wanted) {
        let mut builds = lock_recover(&self.builds);
        if let Some(i) = builds
            .wanted
            .iter()
            .position(|w| w.key == wanted.key && Weak::ptr_eq(&w.source, &wanted.source))
        {
            let earlier = builds.wanted.remove(i);
            wanted.dims = (
                wanted.dims.0.max(earlier.dims.0),
                wanted.dims.1.max(earlier.dims.1),
            );
            if wanted.frame.is_none() {
                wanted.frame = earlier.frame;
            }
        }
        keep_last(&mut builds.wanted, wanted);
    }

    fn store(&self, wanted: &Wanted, input: Rgb32FImage) {
        // Ringing is cut at 0 and colours beyond sRGB keep their negative
        // channels already, as in the view's own reduction
        // (`resample_f32_image`, `lanczos::resize_wide_gamut`).
        let mut inputs = lock_recover(&self.inputs);
        inputs.retain(|c| Weak::ptr_eq(&c.source, &wanted.source) && c.key != wanted.key);
        keep_last(
            &mut inputs,
            RenderInput {
                source: wanted.source.clone(),
                path: wanted.path.clone(),
                key: wanted.key,
                input: Arc::new(input),
            },
        );
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    /// A number that changes whenever the render inputs do: a split view's
    /// before rendered with another is stale.
    pub(crate) fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    /// Remembers the split view's before request, to render it again when
    /// a render input comes in.
    pub(crate) fn note_split_before(&self, request: SplitBeforeRequest) {
        *lock_recover(&self.split_before) = Some(request);
    }

    /// A missing input alone can mean that the zoom interrupted a build.
    /// Remember a failed attempt only while its native Fit is still current.
    fn note_failed_fit(&self, wanted: &Wanted) {
        let Some((number, refresh)) = &wanted.frame else {
            return;
        };
        if *number != self.frames.load(Ordering::SeqCst) {
            return;
        }
        let Some(refresh) = refresh else {
            // A build ahead of Fit: the return to Fit may still find room.
            if let Some(fit) = lock_recover(&self.fit_view)
                .as_mut()
                .filter(|fit| fit.path == wanted.path)
            {
                fit.ahead_failed = Some(wanted.key);
            }
            return;
        };
        let mut fallback = lock_recover(&self.fallback);
        if refresh.native {
            *fallback = Some(FitFallback {
                source: wanted.source.clone(),
                path: wanted.path.clone(),
                key: wanted.key,
                dims: wanted.dims,
                restore_at: None,
            });
        }
    }

    /// A Fit frame of `path` (of its full decode or a proxy) at
    /// `preview_dim`. A settled native region builds its input ahead
    /// (`want_ahead_of_fit`) and may try again.
    pub(crate) fn note_fit_view(&self, path: &str, preview_dim: u32) {
        *lock_recover(&self.fit_view) = Some(FitView {
            path: path.to_owned(),
            preview_dim,
            ahead_failed: None,
        });
    }

    /// Only a direct return from a native region restores the previous Fit.
    /// A drag, an edit in Fit or another view consumes the next frame number.
    pub(crate) fn note_native_region(&self, number: u64) {
        if let Some(fallback) = lock_recover(&self.fallback).as_mut() {
            fallback.restore_at = number.checked_add(1);
        }
    }

    /// Counts a preview frame of the open photograph (every frame, a drag's
    /// too) and returns its number. A frame nobody sees is not one.
    pub(crate) fn note_frame(&self) -> u64 {
        if UNSEEN.with(|unseen| unseen.get()) {
            return self.frames.load(Ordering::SeqCst);
        }
        self.frames.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Renders a frame nobody sees (Linux's drag-draft warm-up) with
    /// `render`, on a thread of its own: the frame ends with that render,
    /// whatever the job it submits does (and gives way) in between, so the
    /// next warm-up finds none.
    pub(crate) fn render_unseen<T: Send>(&self, render: impl FnOnce() -> T + Send) -> T {
        let frames = &self.hidden_frames;
        std::thread::scope(|scope| {
            let render =
                rawtonic_runtime::spawn_scoped_render_thread(scope, "draft-warmup", move || {
                    let _unseen = HiddenFrame::new(frames);
                    render()
                });
            render
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    }

    /// Whether a frame nobody sees renders now (on any thread).
    pub(crate) fn any_hidden(&self) -> bool {
        self.hidden_frames.load(Ordering::SeqCst) > 0
    }

    /// What the preview frame being rendered now renders from: `corrected`
    /// (from [`corrected_base`]) or its own base (None). Probes of the
    /// shown frame follow it ([`shown_corrected_base`]); a frame nobody sees
    /// writes no marker.
    pub(crate) fn note_shown(&self, corrected: Option<&Arc<DynamicImage>>) {
        if self.any_hidden() {
            return;
        }
        *lock_recover(&self.shown) = corrected.map(Arc::downgrade);
    }

    /// What [`note_shown`](Self::note_shown) last recorded: the shown
    /// frame's base, never one a frame nobody sees wrote (it writes none).
    pub(crate) fn shown_mark(&self) -> Option<Weak<DynamicImage>> {
        lock_recover(&self.shown).clone()
    }

    /// Runs one pick pass with the shown frame's marker taken once for it;
    /// None when a shown frame changed the marker meanwhile, so the caller
    /// runs the pass again from the new frame's base. A frame nobody sees
    /// never changes it, so a pick during one samples the shown frame's base.
    pub(crate) fn with_shown_mark<T>(
        &self,
        pass: impl FnOnce(Option<Weak<DynamicImage>>) -> T,
    ) -> Option<T> {
        let mark = self.shown_mark();
        let out = pass(mark.clone());
        let same = match (&mark, &self.shown_mark()) {
            (Some(a), Some(b)) => Weak::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same.then_some(out)
    }

    /// The number of the last frame noted.
    #[cfg(test)]
    pub(crate) fn frames_noted(&self) -> u64 {
        self.frames.load(Ordering::SeqCst)
    }
}

thread_local! {
    /// A frame nobody sees renders on this thread (`HiddenFrame`).
    static UNSEEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A frame nobody sees rendering (`ColorNoiseView::render_unseen`), until it
/// drops: it counts as no frame (`note_frame`) and writes no shown marker
/// (`note_shown`).
struct HiddenFrame<'a> {
    frames: &'a AtomicU64,
}

impl HiddenFrame<'_> {
    fn new(frames: &AtomicU64) -> HiddenFrame<'_> {
        assert!(
            !UNSEEN.with(|unseen| unseen.get()),
            "one frame nobody sees per thread"
        );
        UNSEEN.with(|unseen| unseen.set(true));
        frames.fetch_add(1, Ordering::SeqCst);
        HiddenFrame { frames }
    }
}

impl Drop for HiddenFrame<'_> {
    fn drop(&mut self) {
        UNSEEN.with(|unseen| unseen.set(false));
        self.frames.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A final fit frame of a full decode that a render input stands in for.
pub(crate) struct FitFrame<'a> {
    /// Its number (`ColorNoiseView::note_frame`); None for the split view's
    /// before.
    pub number: Option<u64>,
    pub source: &'a Arc<DynamicImage>,
    pub path: &'a str,
    /// The frame's recipe.
    pub recipe: &'a serde_json::Value,
    pub is_raw: bool,
    /// The frame's reduced base (warped, cropped) and the size of its
    /// pre-warp reduction (`editor_preview::build_reduced_preview_base`).
    pub base: &'a Arc<DynamicImage>,
    pub reduced_dims: (u32, u32),
}

/// Whether a render input stands in for a RAW's fit view base with
/// `adjustments` (of `recipe`): the export's colour noise reduction is off
/// or the multi-scale filter the GPU build runs (version 11), with nothing a
/// local layer adds to it, and there is something the view's own base
/// leaves out (the filter or an edge-fringe pass); not with retouching
/// needing the full decode (AI patches, spots, red eyes). Face Retouch
/// runs locally on the reduced input before the Fit view crops it.
pub(crate) fn applies(
    adjustments: &AllAdjustments,
    recipe: &serde_json::Value,
    is_raw: bool,
) -> bool {
    let global = &adjustments.global;
    let filtered = global.color_noise_reduction > 0.0;
    is_raw
        && (!filtered
            || (global.color_noise[0] > 0.0
                && crate::gpu_processing::color_noise_tuning(global)
                    .1
                    .gpu_pyramid))
        && (filtered || rawtonic_engine::recipe_versions::FringeVersion::of(recipe).enabled())
        && !crate::image_loader::retouch_needs_full_resolution(recipe)
        && !rawtonic_engine::negative::is_active(recipe)
        && adjustments.mask_adjustments
            [..(adjustments.mask_count as usize).min(adjustments.mask_adjustments.len())]
            .iter()
            .all(|mask| mask.color_noise_reduction == 0.0)
}

/// The size a render input for a reduction to `dims` is built at: `dims`,
/// within [`MAX_PIXELS`].
fn build_dims(dims: (u32, u32)) -> Option<(u32, u32)> {
    let pixels = u64::from(dims.0) * u64::from(dims.1);
    (dims.0 > 0 && dims.1 > 0 && pixels <= MAX_PIXELS).then_some(dims)
}

/// The base a final fit `frame` renders from instead of its own, with the
/// colour noise reduction already in (the frame then renders at Color 0),
/// built with `build` from the render input; None when there is no
/// render input for this photograph, setting, geometry and size yet: then one is wanted
/// (built after [`BUILD_IDLE`], `after_final_frame`), its frame rendered
/// from `refresh` (the split view's before: rendered again,
/// `SplitBeforeRequest`).
pub(crate) fn corrected_base(
    view: &ColorNoiseView,
    global: &GlobalAdjustments,
    frame: FitFrame<'_>,
    build: impl FnOnce(&Rgb32FImage) -> Result<Arc<DynamicImage>, String>,
    refresh: impl FnOnce() -> Refresh,
) -> Option<Arc<DynamicImage>> {
    let dims = build_dims(frame.reduced_dims)?;
    let key = Key::of(global, frame.recipe, frame.is_raw);
    let source = Arc::downgrade(frame.source);
    let input = {
        let mut inputs = lock_recover(&view.inputs);
        // Another photograph's render inputs go as soon as this one shows.
        let before = inputs.len();
        inputs.retain(|c| Weak::ptr_eq(&c.source, &source));
        if inputs.len() != before {
            view.revision.fetch_add(1, Ordering::SeqCst);
        }
        inputs
            .iter()
            .find(|c| c.key == key && c.input.width() >= dims.0 && c.input.height() >= dims.1)
            .map(|c| Arc::clone(&c.input))
    };
    // Returning from a native region needs a whole frame even without an
    // edit. If Fit had settled on its own base, do not use that return as
    // a retry of the same speculative full-photo upload. It can replace
    // the restored image seconds later and compete with the first drag.
    // An available correction always wins. Split befores have no number.
    if let Some(number) = frame.number {
        let mut fallback = lock_recover(&view.fallback);
        if input.is_none()
            && fallback.as_ref().is_some_and(|old| {
                old.restore_at == Some(number)
                    && old.source.ptr_eq(&source)
                    && old.path == frame.path
                    && old.key == key
                    && old.dims == dims
            })
        {
            #[cfg(feature = "performance-profiling")]
            log::info!("Colour noise view: restored Fit without retrying the full upload");
            return None;
        }
        *fallback = None;
    }
    let Some(input) = input else {
        view.want(Wanted {
            source,
            path: frame.path.to_string(),
            key,
            global: *global,
            recipe: build_recipe(frame.recipe),
            dims,
            frame: frame.number.map(|number| (number, Some(refresh()))),
        });
        return None;
    };
    {
        let corrected = lock_recover(&view.corrected);
        if let Some(c) = corrected.iter().find(|c| {
            Weak::ptr_eq(&c.base, &Arc::downgrade(frame.base))
                && Weak::ptr_eq(&c.input, &Arc::downgrade(&input))
        }) {
            return Some(Arc::clone(&c.image));
        }
    }
    match build(&input) {
        Ok(image) if image.dimensions() == frame.base.dimensions() => {
            let mut corrected = lock_recover(&view.corrected);
            corrected.retain(|c| c.input.strong_count() > 0);
            keep_last(
                &mut corrected,
                CorrectedBase {
                    base: Arc::downgrade(frame.base),
                    input: Arc::downgrade(&input),
                    image: Arc::clone(&image),
                },
            );
            Some(image)
        }
        Ok(image) => {
            log::warn!(
                "Colour noise view: corrected base {:?} is not the base's {:?}",
                image.dimensions(),
                frame.base.dimensions()
            );
            None
        }
        Err(e) => {
            log::warn!("Colour noise view: corrected base failed: {e}");
            None
        }
    }
}

/// The corrected base the last settled Fit frame made for `base`, if it
/// holds for `recipe` too (its colour noise setting and geometry): a drag's
/// frames render from it like that frame. Nothing is built or wanted here.
pub(crate) fn kept_corrected_base(
    view: &ColorNoiseView,
    global: &GlobalAdjustments,
    recipe: &serde_json::Value,
    is_raw: bool,
    source: &Arc<DynamicImage>,
    base: &Arc<DynamicImage>,
) -> Option<Arc<DynamicImage>> {
    let key = Key::of(global, recipe, is_raw);
    let (source, base) = (Arc::downgrade(source), Arc::downgrade(base));
    let inputs = lock_recover(&view.inputs);
    let holds = |input: &Weak<Rgb32FImage>| {
        inputs.iter().any(|i| {
            i.key == key
                && Weak::ptr_eq(&i.source, &source)
                && Weak::ptr_eq(input, &Arc::downgrade(&i.input))
        })
    };
    lock_recover(&view.corrected)
        .iter()
        .find(|c| Weak::ptr_eq(&c.base, &base) && holds(&c.input))
        .map(|c| Arc::clone(&c.image))
}

/// The recipe a build takes: Face Retouch runs on the reduced input later.
fn build_recipe(recipe: &serde_json::Value) -> serde_json::Value {
    match recipe.as_object() {
        Some(recipe) => serde_json::Value::Object(
            recipe
                .iter()
                .filter(|(key, _)| key.as_str() != "faceRetouch")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ),
        None => recipe.clone(),
    }
}

/// A settled native region (100 % and closer) of the full decode of the
/// photograph the last Fit frame showed (`note_fit_view`, a proxy's too)
/// wants that Fit view's render input for its own colour noise setting,
/// with no frame to render again. The return to Fit then finds it, and its
/// first frame is final; before, the input was built only after that frame
/// and replaced it 1.9-2.1 s later (WINQA10, 24 MP on a Radeon 680M). It
/// builds once the region stayed settled for [`BUILD_IDLE`], as speculative
/// work in the memory budget; a pan or a drag stops it like any newer
/// frame, and the next settled region wants it again. Not after a Fit build
/// or a build ahead found no memory (`FitFallback`, `FitView::ahead_failed`),
/// and not for photographs only seen at 100 % (stepping through a series).
#[allow(clippy::too_many_arguments)]
pub(crate) fn want_ahead_of_fit(
    view: &ColorNoiseView,
    global: &GlobalAdjustments,
    recipe: &serde_json::Value,
    is_raw: bool,
    source: &Arc<DynamicImage>,
    path: &str,
    number: u64,
    reduced_dims: impl FnOnce(u32) -> Option<(u32, u32)>,
) {
    let source = Arc::downgrade(source);
    let key = Key::of(global, recipe, is_raw);
    let Some(preview_dim) = lock_recover(&view.fit_view)
        .as_ref()
        .filter(|fit| fit.path == path && fit.ahead_failed != Some(key))
        .map(|fit| fit.preview_dim)
    else {
        return;
    };
    // What the full decode's Fit frame reduces to (`corrected_base`).
    let Some(dims) = reduced_dims(preview_dim).and_then(build_dims) else {
        return;
    };
    let built = lock_recover(&view.inputs).iter().any(|c| {
        c.source.ptr_eq(&source)
            && c.key == key
            && c.input.width() >= dims.0
            && c.input.height() >= dims.1
    });
    let failed = lock_recover(&view.fallback).as_ref().is_some_and(|old| {
        old.source.ptr_eq(&source) && old.path == path && old.key == key && old.dims == dims
    });
    if built || failed {
        return;
    }
    view.want(Wanted {
        source,
        path: path.to_owned(),
        key,
        global: *global,
        recipe: build_recipe(recipe),
        dims,
        frame: Some((number, None)),
    });
}

/// The corrected base the last preview frame of `base` rendered from for
/// this colour noise setting (a settled fit frame; `note_shown`), if it
/// did: what probes of the shown frame (the Levels pickers) render from,
/// at Color 0. `shown` is the marker the pick went on
/// ([`ColorNoiseView::with_shown_mark`]); None after a frame from its own base
/// (a zoomed region, a drag). Looks up only; never wants or builds one.
pub(crate) fn shown_corrected_base(
    view: &ColorNoiseView,
    adjustments: &AllAdjustments,
    recipe: &serde_json::Value,
    source: &Arc<DynamicImage>,
    is_raw: bool,
    base: &Arc<DynamicImage>,
    shown: &Weak<DynamicImage>,
) -> Option<Arc<DynamicImage>> {
    shown_corrected_base_at_pressure(
        crate::memory_pressure::level_now(),
        view,
        adjustments,
        recipe,
        source,
        is_raw,
        base,
        shown,
    )
}

// The pressure level is an input so frame/probe tests do not depend on the host.
#[allow(clippy::too_many_arguments)]
fn shown_corrected_base_at_pressure(
    pressure: Option<crate::memory_pressure::Level>,
    view: &ColorNoiseView,
    adjustments: &AllAdjustments,
    recipe: &serde_json::Value,
    source: &Arc<DynamicImage>,
    is_raw: bool,
    base: &Arc<DynamicImage>,
    shown: &Weak<DynamicImage>,
) -> Option<Arc<DynamicImage>> {
    if pressure.is_some() || !enabled_without_pressure() || !applies(adjustments, recipe, is_raw) {
        return None;
    }
    let key = Key::of(&adjustments.global, recipe, is_raw);
    let source = Arc::downgrade(source);
    let inputs: Vec<Weak<Rgb32FImage>> = lock_recover(&view.inputs)
        .iter()
        .filter(|c| Weak::ptr_eq(&c.source, &source) && c.key == key)
        .map(|c| Arc::downgrade(&c.input))
        .collect();
    let base = Arc::downgrade(base);
    lock_recover(&view.corrected)
        .iter()
        .find(|c| {
            Weak::ptr_eq(&c.base, &base)
                && inputs.iter().any(|i| Weak::ptr_eq(&c.input, i))
                && Weak::ptr_eq(&Arc::downgrade(&c.image), shown)
        })
        .map(|c| Arc::clone(&c.image))
}

/// The preview worker after a final frame: when a render input is wanted and
/// no request comes within [`BUILD_IDLE`], it is built in the background;
/// a request that comes is returned (the next final frame wants again).
pub(crate) fn after_final_frame<T>(
    app_handle: &tauri::AppHandle,
    jobs: &crate::preview_slot::LatestSlot<T>,
) -> Option<T> {
    let develop = app_handle.state::<crate::state::develop::DevelopSession>();
    if !develop.color_noise_view.has_wanted() {
        return None;
    }
    if let Some(next) = jobs.take_timeout(BUILD_IDLE) {
        return Some(next);
    }
    start_build(app_handle);
    None
}

/// After the split view's before rendered: a render input it wanted is built
/// once no preview frame came within [`BUILD_IDLE`] (a before alone, as
/// when a snapshot is chosen, renders no frame that would start it).
pub(crate) fn after_split_before(app_handle: &tauri::AppHandle) {
    let develop = app_handle.state::<crate::state::develop::DevelopSession>();
    let view = &develop.color_noise_view;
    if !view.has_wanted() {
        return;
    }
    let frames = view.frames.load(Ordering::SeqCst);
    let app = app_handle.clone();
    let spawned = std::thread::Builder::new()
        .name("color-noise-view-wait".into())
        .spawn(move || {
            std::thread::sleep(BUILD_IDLE);
            let develop = app.state::<crate::state::develop::DevelopSession>();
            if develop.color_noise_view.frames.load(Ordering::SeqCst) == frames {
                start_build(&app);
            }
        });
    if let Err(e) = spawned {
        log::warn!("Colour noise view: no wait thread: {e}");
    }
}

fn start_build(app_handle: &tauri::AppHandle) {
    let develop = app_handle.state::<crate::state::develop::DevelopSession>();
    let wanted = {
        let mut builds = lock_recover(&develop.color_noise_view.builds);
        if builds.running {
            // The running build takes it next.
            return;
        }
        if builds.wanted.is_empty() {
            return;
        }
        let wanted = builds.wanted.remove(0);
        builds.running = true;
        wanted
    };
    let app = app_handle.clone();
    let spawned = std::thread::Builder::new()
        .name("color-noise-view".into())
        .spawn(move || {
            let mut next = Some(wanted);
            while let Some(wanted) = next {
                build(&app, wanted);
                let develop = app.state::<crate::state::develop::DevelopSession>();
                let mut builds = lock_recover(&develop.color_noise_view.builds);
                next = (!builds.wanted.is_empty()).then(|| builds.wanted.remove(0));
                builds.running = next.is_some();
            }
        });
    if let Err(e) = spawned {
        log::warn!("Colour noise view: no build thread: {e}");
        lock_recover(&develop.color_noise_view.builds).running = false;
    }
}

/// Every core below the editor's priority, as preview proxy builds
/// (`proxy_worker`): the editor's frames and the next photograph's decode
/// go first. Only the build's CPU work runs here; its GPU calls stay on the
/// build thread at normal priority (`reduced_render_input`'s `cpu`).
fn pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .thread_name(|i| format!("color-noise-view-{i}"))
            .stack_size(rawtonic_runtime::RENDER_STACK_SIZE)
            .start_handler(|_| crate::export_processing::lower_thread_priority())
            .build()
            .expect("colour noise view thread pool")
    })
}

/// Apple silicon's GPU is integrated but shares the machine's memory
/// bandwidth and is no Radeon 680M: the 1 s guard decides there.
const APPLE_SILICON: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));

/// A GPU build's render input, when it started (after the pass's
/// pipelines are ready: their compile is no build's time) and whether its
/// time counts for the guard.
struct GpuBuild {
    input: Rgb32FImage,
    started: std::time::Instant,
    timed: bool,
}

/// The key of `wanted`'s uploaded input: its photograph and geometry.
fn kept_key(wanted: &Wanted) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    wanted.path.hash(&mut hasher);
    (Weak::as_ptr(&wanted.source) as usize).hash(&mut hasher);
    wanted.key.geometry.hash(&mut hasher);
    hasher.finish()
}

/// Whether a build of `needed` bytes fits what the app may still take
/// (`memory_pressure::work_headroom`); logs when it does not.
fn fits_headroom(needed: u64) -> bool {
    let room = crate::memory_pressure::work_headroom();
    let fits = room.is_some_and(|room| needed <= room);
    if !fits {
        log::info!(
            "Colour noise view: not built, {} MB wanted, room {:?} MB",
            needed >> 20,
            room.map(|r| r >> 20)
        );
    }
    fits
}

/// The GPU build of `wanted`'s render input; None when a newer frame came
/// meanwhile (`stop`; its final frame wants again), when an integrated
/// GPU's memory has no room for it, for recipes the GPU pass does not take
/// and on errors (logged).
///
/// On an integrated GPU (outside Apple silicon) or under a compile limit
/// the graphics memory is the machine's own: there a build runs only when
/// its memory (`color_noise_view::transient_bytes`) fits what the app may
/// still take (`memory_pressure::work_headroom`), and its uploaded input is
/// kept for the next build of the photograph and geometry, so that typed
/// Color, Detail and Smoothness changes skip the upload, the build's
/// largest part (a Radeon 680M laptop: 1.9–2.9 s and +1.07–1.68 GB of
/// private memory per build with the upload, WTPX5B; notes:
/// benchmark-results/tpx8-2026-11-22/REPORT.md). The build with the upload
/// that is then kept does not count for the 1 s guard there: the changes
/// after it do (photographs too large to keep count every build).
fn on_gpu(
    app: &tauri::AppHandle,
    context: &rawtonic_gpu::gpu_processing::GpuContext,
    source: &Arc<DynamicImage>,
    wanted: &Wanted,
    plan: &BuildPlan,
    stop: &(dyn Fn() -> bool + Sync),
) -> Option<GpuBuild> {
    use rawtonic_gpu::gpu_processing::color_noise_view;
    let &BuildPlan {
        shared_memory,
        key,
        uploads,
        needed,
        ..
    } = plan;
    let develop = app.state::<crate::state::develop::DevelopSession>();
    let kept = &develop.color_noise_view.kept_input;
    // After the waits: an export may have started meanwhile (exports are
    // not in the memory budget yet).
    if shared_memory && !fits_headroom(needed) {
        return None;
    }
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("color_noise_view_build");
    let started = std::time::Instant::now();
    let input = color_noise_view::reduced_render_input(
        context,
        source,
        &wanted.recipe,
        &wanted.global,
        wanted.dims,
        stop,
        &|work| pool().install(work),
        // Budgeted for a build from the kept upload: none if it went
        // meanwhile (a memory release); the next frame wants again.
        shared_memory.then_some((kept, key, !uploads)),
    )
    .inspect_err(|e| log::warn!("Colour noise view: GPU build failed: {e}"))
    .ok()??;
    Some(GpuBuild {
        input,
        started,
        // A build whose upload is kept is the photograph's first; one too
        // large to keep uploads every time and counts.
        timed: !(shared_memory
            && uploads
            && color_noise_view::keeps_input_of(source.width(), source.height())),
    })
}

/// The GPU context with the pass's pipelines ready, after any shader
/// compile running now (a frame's variant, an idle compile: it goes first,
/// and its time is no build's); None when `stop` says so meanwhile or on
/// errors (logged). Before the build's memory is reserved: the pipelines'
/// first compile took seconds on a fresh Mac, which a reservation held
/// through would keep from other work.
fn gpu_ready(
    app: &tauri::AppHandle,
    stop: &dyn Fn() -> bool,
) -> Option<rawtonic_gpu::gpu_processing::GpuContext> {
    let gpu = app.state::<crate::state::gpu::GpuState>();
    let context = crate::gpu_processing::get_or_init_gpu_context(&gpu, app)
        .inspect_err(|e| log::warn!("Colour noise view: no GPU: {e}"))
        .ok()?;
    rawtonic_gpu::gpu_processing::color_noise_view::ready(&context)
        .inspect_err(|e| log::warn!("Colour noise view: GPU pass failed: {e}"))
        .ok()?;
    while rawtonic_gpu::gpu_processing::compiling_now() {
        if stop() {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Some(context)
}

/// What a build of a render input does and needs, decided before it waits
/// for its memory ([`admit`]): whether the GPU shares the machine's memory
/// (outside Apple silicon an integrated GPU, or a compile limit), its
/// photograph's key for the kept upload, whether it uploads (else it
/// reuses the kept upload), the memory it may take there
/// (`color_noise_view::transient_bytes`, for `fits_headroom`) and its
/// estimate in the memory budget ([`budget_estimate`]).
#[derive(Clone, Copy)]
struct BuildPlan {
    shared_memory: bool,
    key: u64,
    uploads: bool,
    needed: u64,
    estimate: u64,
}

/// What a build of `pixels` adds to the app's memory, for the budget:
/// - On a GPU that shares the machine's memory outside Apple silicon (or
///   under a compile limit), `needed` (`color_noise_view::transient_bytes`,
///   the Radeon 680M's Private Bytes per build, TPX8).
/// - Apple silicon: [`APPLE_SILICON_BYTES_PER_PIXEL`].
/// - A discrete GPU: [`DISCRETE_BYTES_PER_PIXEL`].
fn budget_estimate(shared_memory: bool, needed: u64, pixels: u64) -> u64 {
    if shared_memory {
        needed
    } else if APPLE_SILICON {
        pixels.saturating_mul(APPLE_SILICON_BYTES_PER_PIXEL)
    } else {
        pixels.saturating_mul(DISCRETE_BYTES_PER_PIXEL)
    }
}

/// The physical footprint a build added on a Mac mini M4 Pro (24 GB) inside
/// its own window (sampled every 20 ms, MEMNR1): up to +872 MB for 24 MP
/// (36.3 bytes per pixel), +1.40 GB for 42.2 MP, +1.61 GB for 60.2 MP;
/// 44 bytes per pixel leaves a fifth above the largest (notes:
/// benchmark-results/memnr1-2026-11-30/REPORT.md).
const APPLE_SILICON_BYTES_PER_PIXEL: u64 = 44;

/// A discrete GPU keeps the build's textures in its own memory: the build
/// alone took 1.06–1.21 GB of GPU and resident memory together for 24 MP on
/// an RTX 3080 (TPX7), so the system memory it adds is at most 1.21 GB /
/// 24 MP → 50.4 bytes per pixel, rounded up (an upper bound, not a
/// measurement of the system memory alone).
const DISCRETE_BYTES_PER_PIXEL: u64 = 52;

impl BuildPlan {
    fn of(app: &tauri::AppHandle, source: &DynamicImage, wanted: &Wanted) -> Self {
        use rawtonic_gpu::gpu_processing::color_noise_view;
        let gpu = app.state::<crate::state::gpu::GpuState>();
        let integrated = lock_recover(&gpu.adapter)
            .as_ref()
            .is_some_and(|(_, adapter)| {
                adapter.get_info().device_type == wgpu::DeviceType::IntegratedGpu
            });
        let shared_memory =
            (integrated && !APPLE_SILICON) || rawtonic_gpu::gpu_processing::compiles_limited();
        let develop = app.state::<crate::state::develop::DevelopSession>();
        let key = kept_key(wanted);
        let uploads = !shared_memory || !develop.color_noise_view.kept_input.holds(key);
        let needed = color_noise_view::transient_bytes(source.width(), source.height(), uploads);
        let pixels = u64::from(source.width()) * u64::from(source.height());
        Self {
            shared_memory,
            key,
            uploads,
            needed,
            estimate: budget_estimate(shared_memory, needed, pixels),
        }
    }
}

/// How long a build waits at most for its memory in the budget ([`admit`]):
/// a Subject run the photographer asked for took up to 26 s on a 14 GB
/// laptop's CPU (WMEM18) and its answer is held up to
/// `memory_broker::AFTER_ANSWER_HOLD` after it. After this the render input
/// is not built; the next final frame wants it again.
const MEMORY_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The memory budget's request of a build of `pixels` (G74/MEMNR1): it
/// counts what the build allocates for the requests decided while it runs
/// (beside an object encoding the app grew by 2.33 GB against the
/// encoding's 2.09 GB reserved, MEMOE1) and starts only with room for it.
/// Speculative work (P3): the frame it improves is on screen already, so
/// it waits while a request of the photographer runs or waits and is the
/// first to yield — a P0/P1 that needs its room cancels it (`cancel`), and
/// it asks again once that has run. It leaves no click reserve
/// (`memory_broker::click_reserve`, 2–3 GB on a 14 GB laptop, which would
/// keep it from ever starting there beside an open 24 MP photo): a click
/// stops it at its next stage instead (the object encoding started
/// 0.25–1.0 s after asking in 5 of 5 runs that stopped one, MEMNR1).
fn build_request(plan: &BuildPlan, pixels: u64) -> Request {
    // Labels of their own: the broker corrects an estimate by its label's
    // measured peaks, and a reuse of the kept upload takes less.
    let label = if plan.uploads {
        "colour noise view render input"
    } else {
        "colour noise view render input from its kept upload"
    };
    Request::new(Class::Speculative, label, plan.estimate).per_pixels(pixels)
}

/// Waits for `wanted`'s build to be granted its memory ([`build_request`])
/// for at most `wait`, the running build marked as waiting meanwhile
/// (`Builds::admitting`): None when a newer frame came, the photograph
/// was left, the builds were switched off or the time ran out (logged).
/// The frames on screen never wait for it: they only hold their growth
/// (`memory_broker::hold_visible_frame`), and the wait runs on the build's
/// own thread.
fn admit(
    app: &tauri::AppHandle,
    wanted: &Wanted,
    plan: &BuildPlan,
    pixels: u64,
    current: &dyn Fn() -> bool,
    cancelled: &Arc<std::sync::atomic::AtomicBool>,
    wait: std::time::Duration,
) -> Option<rawtonic_runtime::memory_budget::Reservation> {
    let develop = app.state::<crate::state::develop::DevelopSession>();
    let view = &develop.color_noise_view;
    lock_recover(&view.builds).admitting = true;
    let flag = Arc::clone(cancelled);
    let cancel: Arc<dyn Fn() + Send + Sync> = Arc::new(move || flag.store(true, Ordering::SeqCst));
    let granted = crate::memory_broker::reserve_blocking_after_frames(
        build_request(plan, pixels),
        || {
            if !current() {
                Some("a newer frame came")
            } else if !still_open(app, wanted) {
                // Also a split view's before, which has no frame number
                // (review r1): a cache may keep the left photo's decode.
                Some("the photograph was left")
            } else if !enabled() {
                Some("the builds are off (memory pressure)")
            } else {
                None
            }
        },
        Some(cancel),
        Some(wait),
    );
    lock_recover(&view.builds).admitting = false;
    match granted {
        Ok(granted) => Some(granted.reservation),
        Err(crate::memory_broker::NotStarted::GaveUp(why)) => {
            log::info!("Colour noise view: not built, {why}");
            None
        }
        Err(crate::memory_broker::NotStarted::TimedOut(why)) => {
            log::info!(
                "Colour noise view: not built, still waiting after {:.0} s ({})",
                wait.as_secs_f64(),
                crate::memory_broker::describe(why)
            );
            None
        }
    }
}

/// Whether `wanted`'s photograph is the open one: its path and source are
/// the loaded full decode's (a virtual copy may share the decode, review
/// r2).
fn still_open(app: &tauri::AppHandle, wanted: &Wanted) -> bool {
    lock_recover(
        &app.state::<crate::app_state::AppState>()
            .source
            .original_image,
    )
    .as_ref()
    .is_some_and(|loaded| {
        loaded.path == wanted.path
            && std::ptr::eq(Arc::as_ptr(&loaded.image), wanted.source.as_ptr())
    })
}

fn build(app: &tauri::AppHandle, wanted: Wanted) {
    let develop = app.state::<crate::state::develop::DevelopSession>();
    let view = &develop.color_noise_view;
    // A newer frame came: its final frame finds the render input or wants
    // its own.
    let current = |frame: &Option<(u64, Option<Refresh>)>| {
        frame
            .as_ref()
            .is_none_or(|(number, _)| *number == view.frames.load(Ordering::SeqCst))
    };
    if !current(&wanted.frame) {
        return;
    }
    // The pipelines' first compile before the reservation.
    if gpu_ready(app, &|| !current(&wanted.frame)).is_none() {
        return;
    }
    let first = std::time::Instant::now();
    // The build holds its reservation until its buffers went back; one
    // cancelled for a request of the photographer asks again after it.
    let (reservation, source, built) = loop {
        // Decided again for a retry: the stopped build may have taken the
        // kept upload.
        let Some((plan, pixels)) = wanted.source.upgrade().map(|source| {
            (
                BuildPlan::of(app, &source, &wanted),
                u64::from(source.width()) * u64::from(source.height()),
            )
        }) else {
            return;
        };
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reservation = admit(
            app,
            &wanted,
            &plan,
            pixels,
            &|| current(&wanted.frame),
            &cancelled,
            MEMORY_WAIT.saturating_sub(first.elapsed()),
        );
        let Some(reservation) = reservation else {
            view.note_failed_fit(&wanted);
            return;
        };
        let stop = || !current(&wanted.frame) || cancelled.load(Ordering::SeqCst);
        // Again after the wait (a lost device replaced the context, a
        // compile started meanwhile); ready at once otherwise.
        let Some(context) = gpu_ready(app, &stop) else {
            return;
        };
        let Some(source) = wanted.source.upgrade() else {
            return;
        };
        // The kept upload may have gone during the waits (an export's
        // compile, a memory release; review r1/r2): a build that must
        // upload now asks for that estimate.
        let plan_now = BuildPlan::of(app, &source, &wanted);
        if plan_now.estimate > plan.estimate {
            drop(source);
            drop(reservation);
            continue;
        }
        let plan = plan_now;
        let built = on_gpu(app, &context, &source, &wanted, &plan, &stop);
        if built.is_none() && cancelled.load(Ordering::SeqCst) && current(&wanted.frame) {
            log::info!("Colour noise view: build stopped for a request that needs its memory");
            drop(source);
            pool().broadcast(|_| rawtonic_runtime::allocator::release_freed_memory());
            rawtonic_runtime::allocator::release_freed_memory();
            drop(reservation);
            continue;
        }
        break (reservation, source, built);
    };
    let (w, h) = wanted.dims;
    let Some(GpuBuild {
        input,
        started,
        timed,
    }) = built
    else {
        view.note_failed_fit(&wanted);
        return;
    };
    log::info!(
        "Colour noise view: render input of {}x{} at {}x{} in {:.0} ms{}",
        source.width(),
        source.height(),
        w,
        h,
        started.elapsed().as_secs_f64() * 1000.0,
        if timed { "" } else { " (with its upload)" }
    );
    let megapixels = f64::from(source.width()) * f64::from(source.height()) / 1e6;
    if timed
        && note_build_time(started.elapsed().as_secs_f64() * 1000.0 * 24.0 / megapixels.max(1.0))
    {
        TOO_SLOW.store(true, Ordering::Relaxed);
        log::warn!("Colour noise view: too slow here, off for this session");
    }
    drop(source);
    view.store(&wanted, input);
    // The build's buffers go back, then its reservation: the frame and the
    // thumbnail from the render input hold and reserve their own.
    pool().broadcast(|_| rawtonic_runtime::allocator::release_freed_memory());
    rawtonic_runtime::allocator::release_freed_memory();
    drop(reservation);
    // Shown only while the frame it was wanted for is the latest: after a
    // newer one (a drag's) its recipe would be an older state.
    if !current(&wanted.frame) {
        return;
    }
    // The split view's before, when one is shown (it may use it too).
    let split_before = lock_recover(&view.split_before).take();
    if let Some(request) = split_before {
        crate::editor_preview::render_split_before_again(app, request);
    }
    let Some((_, refresh)) = wanted.frame else {
        return;
    };
    let Some(refresh) = refresh else {
        // Built ahead of Fit: the region stays shown, the thumbnail follows.
        crate::file_management::redevelop_thumbnail(app, &wanted.path);
        return;
    };
    if !refresh.native {
        use tauri::Emitter as _;
        let _ = app.emit(READY_EVENT, serde_json::json!({ "path": wanted.path }));
        crate::file_management::redevelop_thumbnail(app, &wanted.path);
        return;
    }
    let (responder, _) = tokio::sync::oneshot::channel();
    let job = crate::state::preview::PreviewJob {
        generation: refresh.generation,
        sequence: None,
        adjustments: refresh.adjustments,
        is_interactive: false,
        grain_drag: false,
        browser_full_zoom: false,
        target_resolution: refresh.target_resolution,
        roi: None,
        request_analytics: refresh.request_analytics,
        compute_waveform: refresh.compute_waveform,
        active_waveform_channel: refresh.active_waveform_channel,
        mask_overlay: refresh.mask_overlay,
        crop_edit: false,
        region_first: false,
        visible_roi: None,
        responder,
    };
    app.state::<crate::app_state::AppState>()
        .preview
        .preview_jobs
        .submit_if_empty(job);
    // Its thumbnail too (`for_thumbnail`).
    crate::file_management::redevelop_thumbnail(app, &wanted.path);
}

/// The open photograph's render input for its thumbnail, which renders
/// from it at Color 0 in place of its warped proxy: when `path` is the
/// photograph it was built for and `adjustments` (the thumbnail's
/// recipe, `recipe`) has that colour noise setting and geometry.
pub(crate) fn for_thumbnail(
    view: &ColorNoiseView,
    path: &str,
    adjustments: &AllAdjustments,
    recipe: &serde_json::Value,
    is_raw: bool,
) -> Option<Arc<Rgb32FImage>> {
    // The thumbnail path does not apply Face Retouch on the corrected input.
    if rawtonic_engine::face_retouch::is_active(recipe) || !applies(adjustments, recipe, is_raw) {
        return None;
    }
    let key = Key::of(&adjustments.global, recipe, is_raw);
    lock_recover(&view.inputs)
        .iter()
        .find(|c| c.path == path && c.key == key)
        .map(|c| Arc::clone(&c.input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn recipe(amount: u32) -> serde_json::Value {
        serde_json::json!({
            "colorNoiseReduction": amount,
            "colorNoiseVersion": 11,
            "fringeVersion": 6,
        })
    }

    fn all(amount: u32) -> AllAdjustments {
        *rawtonic_engine::image_processing::get_all_adjustments_from_json(
            &recipe(amount),
            true,
            None,
        )
        .uniforms
    }

    fn global(amount: u32) -> GlobalAdjustments {
        all(amount).global
    }

    fn refresh() -> Refresh {
        Refresh {
            adjustments: serde_json::Value::Null,
            target_resolution: None,
            request_analytics: false,
            compute_waveform: false,
            active_waveform_channel: None,
            mask_overlay: None,
            generation: 0,
            native: true,
        }
    }

    fn image(w: u32, h: u32) -> Arc<DynamicImage> {
        Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::new(w, h)))
    }

    fn wanted_for(
        source: &Arc<DynamicImage>,
        recipe: serde_json::Value,
        frame: Option<(u64, Option<Refresh>)>,
        dims: (u32, u32),
    ) -> Wanted {
        let global =
            rawtonic_engine::image_processing::get_all_adjustments_from_json(&recipe, true, None)
                .global;
        Wanted {
            source: Arc::downgrade(source),
            path: "a.raw".into(),
            key: Key::of(&global, &recipe, true),
            global,
            recipe,
            dims,
            frame,
        }
    }

    #[test]
    fn two_slow_builds_in_a_row_stop_them() {
        SLOW_BUILDS.store(0, Ordering::Relaxed);
        assert!(!note_build_time(1026.0));
        assert!(!note_build_time(500.0), "a fast one in between");
        assert!(!note_build_time(1100.0));
        assert!(note_build_time(1200.0));
        SLOW_BUILDS.store(0, Ordering::Relaxed);
    }

    /// A build waiting for its memory in the budget is no build an AI
    /// mask's answer stays held for: the build waits for that answer's hold
    /// (P3 behind P1), which would otherwise wait for it until its time
    /// limit (MEMNR1).
    #[test]
    fn a_build_waiting_for_memory_holds_no_answer_back() {
        let view = ColorNoiseView::default();
        assert!(!view.building());
        let source = image(8, 8);
        view.want(wanted_for(&source, recipe(25), None, (4, 4)));
        assert!(view.building(), "wanted, its build not started yet");
        {
            let mut builds = lock_recover(&view.builds);
            builds.wanted.clear();
            builds.running = true;
            builds.admitting = true;
        }
        assert!(!view.building(), "waiting for its memory");
        view.want(wanted_for(&source, recipe(30), None, (4, 4)));
        assert!(
            !view.building(),
            "the waiting build takes the next one after it"
        );
        lock_recover(&view.builds).admitting = false;
        assert!(view.building(), "granted: it allocates now");
    }

    /// A build's request in the memory budget: speculative, its estimate the
    /// pass's (per pixel, so a large photo's measured peak scales), no
    /// click reserve, a label of its own for a reuse of the kept upload.
    #[test]
    fn a_build_reserves_its_estimate_as_speculative_work() {
        use rawtonic_gpu::gpu_processing::color_noise_view::transient_bytes;
        let pixels = 6000 * 4000;
        let upload = BuildPlan {
            shared_memory: true,
            key: 1,
            uploads: true,
            needed: transient_bytes(6000, 4000, true),
            estimate: budget_estimate(true, transient_bytes(6000, 4000, true), pixels),
        };
        let request = build_request(&upload, pixels);
        assert_eq!(request.class, Class::Speculative);
        // Shared memory: the Radeon's measured transient bytes.
        assert_eq!(request.need, transient_bytes(6000, 4000, true));
        assert_eq!(request.pixels, pixels);
        assert_eq!(request.reserve, 0, "no click reserve: a click stops it");
        assert!(!request.exclusive && !request.fits_only);
        let kept = BuildPlan {
            uploads: false,
            needed: transient_bytes(6000, 4000, false),
            estimate: budget_estimate(true, transient_bytes(6000, 4000, false), pixels),
            ..upload
        };
        let reuse = build_request(&kept, pixels);
        assert_ne!(reuse.label, request.label);
        assert!(reuse.need < request.need);
        // Elsewhere by bytes per pixel, below the shared memory's.
        let elsewhere = budget_estimate(false, transient_bytes(6000, 4000, true), pixels);
        assert_eq!(
            elsewhere,
            pixels
                * if APPLE_SILICON {
                    APPLE_SILICON_BYTES_PER_PIXEL
                } else {
                    DISCRETE_BYTES_PER_PIXEL
                }
        );
        assert!(elsewhere < request.need);
    }

    /// A background mask run's release keeps the fit view's render inputs
    /// and the kept upload (TPX8); other releases keep the inputs only
    /// (PRV100D). A new source drops them.
    #[test]
    fn releases_keep_the_render_inputs() {
        let develop = crate::state::develop::DevelopSession::default();
        let source = image(8, 8);
        let view = &develop.color_noise_view;
        let wanted = wanted_for(&source, recipe(25), None, (4, 4));
        view.store(&wanted, Rgb32FImage::new(4, 4));
        develop.release_rebuildable(true);
        assert_eq!(lock_recover(&view.inputs).len(), 1);
        develop.release_rebuildable(false);
        assert_eq!(lock_recover(&view.inputs).len(), 1);
        develop.invalidate(crate::state::develop::Scope::Source);
        assert!(lock_recover(&view.inputs).is_empty());
    }

    #[test]
    fn render_inputs_beyond_the_cap_are_not_built() {
        assert_eq!(build_dims((2588, 1725)), Some((2588, 1725)));
        assert_eq!(build_dims((4000, 3000)), None);
        assert_eq!(build_dims((0, 10)), None);
    }

    /// RAWs whose colour noise filter is version 11 or off, with an
    /// edge-fringe pass or the filter, without retouching in the base.
    #[test]
    fn render_inputs_stand_in_where_the_view_leaves_out_the_exports_passes() {
        let of = |recipe: serde_json::Value, is_raw| {
            let all = rawtonic_engine::image_processing::get_all_adjustments_from_json(
                &recipe, is_raw, None,
            );
            applies(&all, &recipe, is_raw)
        };
        assert!(of(recipe(25), true));
        assert!(of(recipe(0), true), "Color 0 with the edge-fringe pass");
        assert!(!of(recipe(25), false));
        assert!(!of(
            serde_json::json!({"colorNoiseReduction": 0, "colorNoiseVersion": 11}),
            true
        ));
        assert!(of(
            serde_json::json!({"colorNoiseReduction": 25, "colorNoiseVersion": 11}),
            true
        ));
        assert!(!of(
            serde_json::json!({"colorNoiseReduction": 25, "colorNoiseVersion": 10, "fringeVersion": 6}),
            true
        ));
        let mut patched = recipe(25);
        patched["aiPatches"] = serde_json::json!([{"id": "p"}]);
        assert!(crate::image_loader::has_base_retouch(&patched));
        assert!(!of(patched, true));
    }

    /// The geometry is part of the key: another warp or edge-fringe
    /// treatment does not take another's render input; a crop or rotation
    /// (after the input) does.
    #[test]
    fn render_inputs_follow_the_warp_not_the_crop() {
        let key = |recipe: &serde_json::Value| Key::of(&global(25), recipe, true);
        let base = recipe(25);
        let mut warped = base.clone();
        warped["transformDistortion"] = serde_json::json!(20);
        let mut fringe = base.clone();
        fringe["fringeVersion"] = serde_json::json!(4);
        let mut rotated = base.clone();
        rotated["rotation"] = serde_json::json!(2.5);
        rotated["crop"] =
            serde_json::json!({"x": 10.0, "y": 10.0, "width": 300.0, "height": 200.0});
        assert_ne!(key(&base), key(&warped));
        assert_ne!(key(&base), key(&fringe));
        assert_eq!(key(&base), key(&rotated));
    }

    /// A frame without its render input wants one and renders as before;
    /// once it is in, the frame's base is built once from it and reused;
    /// another setting, a larger reduction or another photograph does not
    /// take it.
    #[test]
    fn fit_frames_use_only_their_own_render_input() {
        let view = ColorNoiseView::default();
        let (source, base) = (image(600, 400), image(200, 133));
        let builds = Cell::new(0);
        let corrected = image(200, 133);
        let frame_of = |source: &Arc<DynamicImage>, dims, amount| {
            let number = Some(view.note_frame());
            let recipe = recipe(amount);
            corrected_base(
                &view,
                &global(amount),
                FitFrame {
                    number,
                    source,
                    path: "a.raw",
                    recipe: &recipe,
                    is_raw: true,
                    base: &base,
                    reduced_dims: dims,
                },
                |_| {
                    builds.set(builds.get() + 1);
                    Ok(Arc::clone(&corrected))
                },
                refresh,
            )
        };
        assert!(frame_of(&source, (300, 200), 25).is_none());
        let wanted = lock_recover(&view.builds).wanted.pop().unwrap();
        assert_eq!(wanted.dims, (300, 200));
        view.store(&wanted, Rgb32FImage::new(300, 200));

        let shown = frame_of(&source, (300, 200), 25).unwrap();
        assert!(Arc::ptr_eq(&shown, &corrected));
        assert!(frame_of(&source, (280, 187), 25).is_some());
        assert_eq!(builds.get(), 1, "the base made from it is kept");
        assert!(lock_recover(&view.builds).wanted.is_empty());

        assert!(frame_of(&source, (300, 200), 50).is_none());
        assert!(frame_of(&source, (310, 207), 25).is_none());
        // Another photograph drops the render input.
        let other = image(600, 400);
        assert!(frame_of(&other, (300, 200), 25).is_none());
        assert!(lock_recover(&view.inputs).is_empty());
    }

    /// A Fit frame of `view` (`corrected_base`), numbered as the worker does.
    fn fit_frame(
        view: &ColorNoiseView,
        source: &Arc<DynamicImage>,
        base: &Arc<DynamicImage>,
        amount: u32,
    ) -> Option<Arc<DynamicImage>> {
        let number = Some(view.note_frame());
        view.note_fit_view("a.raw", FIT_DIM);
        corrected_base(
            view,
            &global(amount),
            FitFrame {
                number,
                source,
                path: "a.raw",
                recipe: &recipe(amount),
                is_raw: true,
                base,
                reduced_dims: fit_dims(source.dimensions(), FIT_DIM),
            },
            |_| Ok(image(200, 133)),
            refresh,
        )
    }

    /// The test Fit view's preview size: a 600x400 photograph reduces to
    /// 300x200 (`reduced_preview_scale` in the app, simplified).
    const FIT_DIM: u32 = 300;

    fn fit_dims((w, h): (u32, u32), preview_dim: u32) -> (u32, u32) {
        let scale = preview_dim as f32 / w.max(h) as f32;
        (
            (w as f32 * scale).round() as u32,
            (h as f32 * scale).round() as u32,
        )
    }

    /// A settled native region frame (`editor_preview`): its number and the
    /// Fit input it wants ahead.
    fn region_frame(view: &ColorNoiseView, source: &Arc<DynamicImage>, amount: u32) -> u64 {
        let number = view.note_frame();
        view.note_native_region(number);
        want_ahead_of_fit(
            view,
            &global(amount),
            &recipe(amount),
            true,
            source,
            "a.raw",
            number,
            |preview_dim| Some(fit_dims(source.dimensions(), preview_dim)),
        );
        number
    }

    /// PRV100D (WINQA10): the zoom to 100 % came before the Fit's input was
    /// built, so the return to Fit showed its own base first and the input
    /// built after it replaced that frame 1.9-2.1 s later. The settled region
    /// builds it ahead; the first Fit frame after the region is final.
    #[test]
    fn a_settled_native_region_builds_the_fit_input_so_the_return_is_final() {
        let view = ColorNoiseView::default();
        let (source, base) = (image(600, 400), image(200, 133));
        assert!(fit_frame(&view, &source, &base, 25).is_none());
        let region = region_frame(&view, &source, 25);
        let wanted = {
            let mut builds = lock_recover(&view.builds);
            assert_eq!(builds.wanted.len(), 1, "merged with the Fit's own");
            builds.wanted.pop().unwrap()
        };
        assert_eq!(wanted.dims, (300, 200), "the Fit view's size");
        assert!(
            matches!(wanted.frame, Some((number, None)) if number == region),
            "current while the region stays, without a Fit frame over it"
        );
        view.store(&wanted, Rgb32FImage::new(300, 200));

        // A pan or another settled region wants nothing more.
        region_frame(&view, &source, 25);
        assert!(!view.has_wanted());
        let first = fit_frame(&view, &source, &base, 25).expect("final first Fit frame");
        assert!(!view.has_wanted(), "no second Fit render");
        let settled = fit_frame(&view, &source, &base, 25).unwrap();
        assert!(Arc::ptr_eq(&first, &settled));

        // A Color change at 100 % is built for the return as well.
        region_frame(&view, &source, 40);
        assert!(lock_recover(&view.builds).wanted.pop().is_some());
    }

    /// A shader compile's memory release keeps the built inputs: the return
    /// to Fit must not build one again behind its first frame.
    #[test]
    fn a_memory_release_keeps_the_fit_input() {
        let develop = crate::state::develop::DevelopSession::default();
        let view = &develop.color_noise_view;
        let (source, base) = (image(600, 400), image(200, 133));
        assert!(fit_frame(view, &source, &base, 25).is_none());
        let wanted = lock_recover(&view.builds).wanted.pop().unwrap();
        view.store(&wanted, Rgb32FImage::new(300, 200));
        assert!(fit_frame(view, &source, &base, 25).is_some());
        develop.release_rebuildable(false);
        assert!(lock_recover(&view.corrected).is_empty());
        assert!(fit_frame(view, &source, &base, 25).is_some());
        assert!(!view.has_wanted());
    }

    /// No build ahead where a build found no memory: after the Fit's own
    /// (it settled on its own base) or after one ahead, until the next Fit.
    #[test]
    fn a_region_does_not_build_ahead_what_found_no_memory() {
        let view = ColorNoiseView::default();
        let (source, base) = (image(600, 400), image(200, 133));
        assert!(fit_frame(&view, &source, &base, 25).is_none());
        let fit = lock_recover(&view.builds).wanted.pop().unwrap();
        view.note_failed_fit(&fit);
        region_frame(&view, &source, 25);
        assert!(!view.has_wanted());

        // An ahead build that found no memory while its region was current.
        assert!(fit_frame(&view, &source, &base, 50).is_none());
        lock_recover(&view.builds).wanted.clear();
        region_frame(&view, &source, 50);
        let ahead = lock_recover(&view.builds).wanted.pop().unwrap();
        view.note_failed_fit(&ahead);
        region_frame(&view, &source, 50);
        assert!(!view.has_wanted());
        // One interrupted by a newer frame is wanted again.
        region_frame(&view, &source, 60);
        let interrupted = lock_recover(&view.builds).wanted.pop().unwrap();
        region_frame(&view, &source, 60);
        lock_recover(&view.builds).wanted.clear();
        view.note_failed_fit(&interrupted);
        region_frame(&view, &source, 60);
        assert!(view.has_wanted());

        // Another photograph's region wants nothing for this Fit view, as
        // when stepping through a series at 100 %.
        lock_recover(&view.builds).wanted.clear();
        let number = view.note_frame();
        want_ahead_of_fit(
            &view,
            &global(70),
            &recipe(70),
            true,
            &image(600, 400),
            "b.raw",
            number,
            |preview_dim| Some(fit_dims((600, 400), preview_dim)),
        );
        assert!(!view.has_wanted());
    }

    /// A zoom to 100 % from the proxy shown while the photograph decodes:
    /// the full decode's first frame is a region, and the return to Fit
    /// still finds the full decode's input, also where the proxy's estimate
    /// of the photograph's size differs from the full decode's.
    #[test]
    fn a_region_after_a_proxy_fit_builds_the_full_decodes_input() {
        let view = ColorNoiseView::default();
        let (full, base) = (image(598, 400), image(200, 133));
        view.note_frame();
        // The proxy's frame (estimated 600x400) wants no input itself.
        view.note_fit_view("a.raw", FIT_DIM);
        assert!(!view.has_wanted());
        region_frame(&view, &full, 25);
        let wanted = lock_recover(&view.builds)
            .wanted
            .pop()
            .expect("built ahead");
        assert_eq!(wanted.dims, (300, 201), "the full decode's Fit size");
        view.store(&wanted, Rgb32FImage::new(300, 201));
        assert!(fit_frame(&view, &full, &base, 25).is_some());
        assert!(!view.has_wanted());

        // A Fit view that renders from no input (full resolution needed).
        let number = view.note_frame();
        want_ahead_of_fit(
            &view,
            &global(40),
            &recipe(40),
            true,
            &full,
            "a.raw",
            number,
            |_| None,
        );
        assert!(!view.has_wanted());
    }

    #[test]
    fn returning_from_a_native_region_does_not_retry_the_same_missing_fit_input() {
        let view = ColorNoiseView::default();
        let (source, base) = (image(600, 400), image(200, 133));
        let fit = |amount| {
            corrected_base(
                &view,
                &global(amount),
                FitFrame {
                    number: Some(view.note_frame()),
                    source: &source,
                    path: "a.raw",
                    recipe: &recipe(amount),
                    is_raw: true,
                    base: &base,
                    reduced_dims: (300, 200),
                },
                |_| Ok(image(200, 133)),
                refresh,
            )
        };
        // Zooming during the initial build supersedes it. Even a late
        // failure of that build must not prevent a retry on return.
        assert!(fit(25).is_none());
        let interrupted = lock_recover(&view.builds).wanted.pop().unwrap();
        view.note_native_region(view.note_frame());
        view.note_failed_fit(&interrupted);
        assert!(fit(25).is_none());
        let initial = lock_recover(&view.builds)
            .wanted
            .pop()
            .expect("retry interrupted build");

        // This time Fit settled on its own base (e.g. no memory for a
        // full upload). Zoom, release and pan. Fit should stay as it was.
        view.note_failed_fit(&initial);
        for _ in 0..3 {
            view.note_native_region(view.note_frame());
        }
        assert!(fit(25).is_none());
        assert!(!view.has_wanted(), "no second correction after Fit settles");

        // An ordinary edit in Fit may try again. A ready input always wins.
        assert!(fit(25).is_none());
        assert!(lock_recover(&view.builds).wanted.pop().is_some());
        view.note_native_region(view.note_frame());
        view.store(&initial, Rgb32FImage::new(300, 200));
        assert!(fit(25).is_some());
        assert!(!view.has_wanted());

        // A change at actual pixels needs its own correction.
        assert!(fit(50).is_none());
        let failed = lock_recover(&view.builds).wanted.pop().unwrap();
        view.note_failed_fit(&failed);
        view.note_native_region(view.note_frame());
        assert!(fit(60).is_none());
        assert!(view.has_wanted());
    }

    /// The Levels pickers sample the base a settled fit frame showed, for
    /// its setting only, and never ask for one to be built.
    #[test]
    fn probes_find_the_corrected_base_the_fit_frame_shows() {
        let view = ColorNoiseView::default();
        let (source, base) = (image(600, 400), image(200, 133));
        let corrected = image(200, 133);
        let shown = |amount| {
            let shown = view.shown_mark();
            shown_corrected_base_at_pressure(
                None,
                &view,
                &all(amount),
                &recipe(amount),
                &source,
                true,
                &base,
                shown.as_ref()?,
            )
        };
        assert!(shown(25).is_none(), "no frame showed one yet");
        assert!(
            lock_recover(&view.builds).wanted.is_empty(),
            "a probe wants none"
        );
        let frame = || {
            corrected_base(
                &view,
                &global(25),
                FitFrame {
                    number: Some(view.note_frame()),
                    source: &source,
                    path: "a.raw",
                    recipe: &recipe(25),
                    is_raw: true,
                    base: &base,
                    reduced_dims: (300, 200),
                },
                |_| Ok(Arc::clone(&corrected)),
                refresh,
            )
        };
        assert!(frame().is_none());
        view.note_shown(None);
        let wanted = lock_recover(&view.builds).wanted.pop().unwrap();
        view.store(&wanted, Rgb32FImage::new(300, 200));
        let used = frame().unwrap();
        assert!(
            shown(25).is_none(),
            "built, but no frame rendered from it yet"
        );
        view.note_shown(Some(&used));
        assert!(Arc::ptr_eq(&shown(25).unwrap(), &corrected));
        // A render nobody sees (the drag-draft warm-up) writes nothing: a
        // pick during it samples the shown frame's base.
        assert!(view.render_unseen(|| {
            assert!(view.any_hidden(), "counted while it renders");
            view.note_shown(None);
            shown(25).is_some()
        }));
        assert!(Arc::ptr_eq(&shown(25).unwrap(), &corrected));
        assert!(!view.any_hidden(), "ended with its render");
        // A zoomed or dragged frame after it renders from its own base.
        view.note_shown(None);
        assert!(shown(25).is_none());
        view.note_shown(Some(&used));
        // Another setting or base: the frame would not show it.
        assert!(shown(50).is_none());
        let other = image(200, 133);
        assert!(
            shown_corrected_base_at_pressure(
                None,
                &view,
                &all(25),
                &recipe(25),
                &source,
                true,
                &other,
                &Arc::downgrade(&used)
            )
            .is_none()
        );
    }

    /// A frame nobody sees (the drag-draft warm-up) is no frame: it leaves
    /// the frame before it the latest, and its build never keeps a render
    /// input beside it.
    #[test]
    fn an_unseen_frame_leaves_the_last_shown_frame_current() {
        let view = ColorNoiseView::default();
        let shown = view.note_frame();
        let counted = view.render_unseen(|| view.note_frame());
        assert_eq!(counted, shown, "counted as none");
        assert_eq!(view.frames_noted(), shown);
        // A shown frame after it is the latest, as the two before.
        view.note_frame();
        assert_eq!(view.frames_noted(), shown + 1);
        assert!(!view.any_hidden());
        // However long it renders, and however many frames it notes.
        assert_eq!(
            view.render_unseen(|| {
                let first = view.note_frame();
                assert_eq!(first, shown + 1);
                std::thread::sleep(std::time::Duration::from_millis(5));
                view.note_frame()
            }),
            shown + 1
        );
        assert_eq!(view.frames_noted(), shown + 1, "no frame of its own");
    }

    /// A frame nobody sees writes no shown marker: the one the Levels
    /// pickers sample stays the shown frame's through its render, a pick
    /// pass keeps the marker it took, and a shown frame that changes the
    /// marker meanwhile makes the pass run again.
    #[test]
    fn an_unseen_frame_writes_no_shown_marker() {
        let view = ColorNoiseView::default();
        let (source, base) = (image(600, 400), image(200, 133));
        let shown_base = image(200, 133);
        let hidden_base = image(200, 133);
        let key = Key::of(&global(25), &recipe(25), true);
        *lock_recover(&view.inputs) = vec![RenderInput {
            source: Arc::downgrade(&source),
            path: "a.raw".into(),
            key,
            input: Arc::new(Rgb32FImage::new(200, 133)),
        }];
        let input = Arc::downgrade(&lock_recover(&view.inputs)[0].input);
        *lock_recover(&view.corrected) = vec![CorrectedBase {
            base: Arc::downgrade(&base),
            input: input.clone(),
            image: Arc::clone(&shown_base),
        }];
        // What a pick pass returns: the base it samples.
        let pick = || {
            view.with_shown_mark(|shown| {
                shown_corrected_base_at_pressure(
                    None,
                    &view,
                    &all(25),
                    &recipe(25),
                    &source,
                    true,
                    &base,
                    shown.as_ref()?,
                )
            })
            .flatten()
        };
        view.note_frame();
        view.note_shown(Some(&shown_base));
        assert!(Arc::ptr_eq(&pick().unwrap(), &shown_base));
        for pressure in [
            crate::memory_pressure::Level::Warn,
            crate::memory_pressure::Level::Critical,
        ] {
            assert!(
                shown_corrected_base_at_pressure(
                    Some(pressure),
                    &view,
                    &all(25),
                    &recipe(25),
                    &source,
                    true,
                    &base,
                    &Arc::downgrade(&shown_base)
                )
                .is_none()
            );
        }

        // While a frame nobody sees renders, with a corrected base of its
        // own (a draft-sized one the view kept too) and a pick before, in and
        // after it, every pick samples the shown frame's base.
        let in_pass = view
            .with_shown_mark(|shown| {
                let first = shown_corrected_base_at_pressure(
                    None,
                    &view,
                    &all(25),
                    &recipe(25),
                    &source,
                    true,
                    &base,
                    shown.as_ref().unwrap(),
                );
                let input = input.clone();
                let hidden = Arc::clone(&hidden_base);
                view.render_unseen(|| {
                    lock_recover(&view.corrected).push(CorrectedBase {
                        base: Arc::downgrade(&base),
                        input,
                        image: hidden,
                    });
                    view.note_shown(Some(&hidden_base));
                    view.note_shown(None);
                    assert!(
                        Arc::ptr_eq(&pick().unwrap(), &shown_base),
                        "a pick in its render"
                    );
                });
                first
            })
            .expect("a hidden frame within the pass changes no marker");
        assert!(Arc::ptr_eq(&in_pass.unwrap(), &shown_base));
        assert!(Arc::ptr_eq(&pick().unwrap(), &shown_base));
        // A shown frame that changes the marker makes the pass run again.
        let mut runs = 0;
        let kept = loop {
            if let Some(kept) = view.with_shown_mark(|shown| {
                runs += 1;
                if runs == 1 {
                    view.note_shown(None);
                }
                shown
            }) {
                break kept;
            }
        };
        assert_eq!(runs, 2, "a changed marker ran the pass again");
        assert!(kept.is_none(), "the second pass took the new marker");
    }

    /// A before asking for the edit's render input keeps the edit's frame
    /// to render again, and the larger size.
    #[test]
    fn a_before_wanting_the_same_render_input_keeps_the_edits_frame() {
        let view = ColorNoiseView::default();
        let source = image(600, 400);
        view.want(wanted_for(
            &source,
            recipe(25),
            Some((3, Some(refresh()))),
            (300, 200),
        ));
        view.want(wanted_for(&source, recipe(25), None, (310, 207)));
        let builds = lock_recover(&view.builds);
        assert_eq!(builds.wanted.len(), 1);
        assert_eq!(builds.wanted[0].dims, (310, 207));
        assert_eq!(builds.wanted[0].frame.as_ref().map(|f| f.0), Some(3));
    }

    #[test]
    fn thumbnails_take_the_render_input_of_their_photograph_and_setting() {
        let view = ColorNoiseView::default();
        let source = image(600, 400);
        let wanted = wanted_for(&source, recipe(25), Some((1, Some(refresh()))), (300, 200));
        view.store(&wanted, Rgb32FImage::new(300, 200));
        let thumb = |path, amount, is_raw| {
            for_thumbnail(&view, path, &all(amount), &recipe(amount), is_raw)
        };
        assert!(thumb("a.raw", 25, true).is_some());
        assert!(thumb("a.raw", 50, true).is_none());
        // The split view's before with another setting keeps its own beside
        // the edit's; a third setting replaces the oldest.
        let revision = view.revision();
        view.store(
            &wanted_for(&source, recipe(50), None, (300, 200)),
            Rgb32FImage::new(300, 200),
        );
        assert_ne!(view.revision(), revision);
        assert!(thumb("a.raw", 25, true).is_some());
        assert!(thumb("a.raw", 50, true).is_some());
        view.store(
            &wanted_for(&source, recipe(75), None, (300, 200)),
            Rgb32FImage::new(300, 200),
        );
        assert!(thumb("a.raw", 25, true).is_none());
        assert!(thumb("a.raw", 50, true).is_some());
        view.store(&wanted, Rgb32FImage::new(300, 200));
        assert!(thumb("b.raw", 25, true).is_none());
        assert!(thumb("a.raw", 25, false).is_none());
        view.clear();
        assert!(thumb("a.raw", 25, true).is_none());
    }

    /// The stored render input keeps a colour beyond sRGB (negative red):
    /// its reduction (`SignedRowStream::wide_gamut`) cut the ringing already
    /// and kept such colours, as the view's own reduction.
    #[test]
    fn stored_render_inputs_keep_colours_beyond_srgb() {
        let view = ColorNoiseView::default();
        let source = image(600, 400);
        let mut input = Rgb32FImage::new(4, 4);
        input.put_pixel(1, 1, image::Rgb([-0.01, 0.5, 0.2]));
        view.store(&wanted_for(&source, recipe(25), None, (4, 4)), input);
        let kept = for_thumbnail(&view, "a.raw", &all(25), &recipe(25), true).unwrap();
        assert_eq!(kept.get_pixel(1, 1).0, [-0.01, 0.5, 0.2]);
    }
}
