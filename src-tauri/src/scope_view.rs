//! The scopes' view options, pinned reference photo (VSC2) and samples of the
//! frame they counted (VSC1; notes: reference/scopes-vsc0-2026-11-30.md,
//! parity-gaps/G23-analysis.md).
//!
//! The analytics worker keeps the last frame it counted (`keep`), the
//! displayed photo's whole frame in the space the scopes show, without the
//! clipping warnings: the same pixels whatever the platform shows them with
//! (a native frame, the webview's image on Linux) and however far the view
//! is zoomed in. Three things read it:
//!
//! - `set_scope_view` counts it again when an option of the scopes' own
//!   changes (the vectorscope's zoom or the layer mask), so the scope follows
//!   at once without a render;
//! - `set_scope_reference` pins a reference photo (using the shown frame at
//!   once when pinning the open photo, or developing it at scope size in the
//!   background) and counts the current frame again with the two-colour
//!   vectorscope overlay (azure edit, orange reference, white overlap);
//! - `sample_scope_points` reads blocks of it for the vectorscope's ring
//!   at the pointer and the sample points, so they land on the trace of
//!   those pixels. A sample is a mean over at most 15 x 15 pixels of the
//!   frame, read on the CPU (no GPU readback; develop pixels never cross
//!   the IPC, only the means).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use image::DynamicImage;
use rawtonic_export::sidecars::parse_virtual_path;
use tauri::{Emitter, Manager};

use crate::app_state::{AnalyticsJob, AppState};
use crate::state::lock::lock_recover;
use crate::state::preview::PreviewState;
use rawtonic_engine::mask_generation::MaskBitmap;
use rawtonic_engine::output_color_space::OutputColorSpace;
use rawtonic_engine::scopes::{
    self, ClippedSides, LayerClipMarks, LayerMasks, ScopeSample, ScopeSpace, ScopeView,
    ScopeWeights,
};

/// At most this many points per request (the sample points' limit).
const MAX_POINTS: usize = 20;
/// The largest block: 15 x 15 pixels.
const MAX_RADIUS: u32 = 7;
/// Maximum cached `(space, proof_space, proof_warning, zoom)` vectorscope count
/// tables per reference frame.
const MAX_REFERENCE_COUNT_ENTRIES: usize = 8;

/// Colour-space and Soft-Proof settings a reference frame or count table was
/// rendered with.
type ScopeRenderSpace = (OutputColorSpace, Option<OutputColorSpace>, bool);

/// Cached final-rendition frame of a pinned reference photo, plus its
/// vectorscope bin counts lazily cached per `(space, proof_space, proof_warning, zoom)`.
struct ReferenceFrame {
    /// Revision at which this frame was installed (checked by
    /// [`keep_if_options_are`] so a newly finished re-render triggers a
    /// recount of any analytics job that counted with the previous frame).
    revision: u64,
    image: Arc<DynamicImage>,
    space: OutputColorSpace,
    proof_space: Option<OutputColorSpace>,
    proof_warning: bool,
    counts: Vec<(ScopeRenderSpace, u8, Arc<[u32]>)>,
}

/// The pinned scope reference photo (VSC2).
pub(crate) struct ScopeReference {
    path: String,
    revision: u64,
    frame: Option<ReferenceFrame>,
    /// Target `(space, proof_space, proof_warning)` of an in-flight re-render
    /// triggered by a Soft Proof or output-space change, so it is spawned at
    /// most once.
    pending_space: Option<ScopeRenderSpace>,
}

/// Request to re-render the pinned reference photo into a newly active
/// `(space, proof_space, proof_warning)` (e.g. Soft Proof or gamut warning
/// toggled).
pub(crate) struct ReferenceRerender {
    pub path: String,
    pub revision: u64,
    pub space: OutputColorSpace,
    pub proof_space: Option<OutputColorSpace>,
    pub proof_warning: bool,
}

/// Snapshot of the reference photo's vectorscope counts for one analytics job.
pub(crate) struct ScopeReferenceCounts {
    /// Revision of the ready reference frame (`0` when no reference frame is
    /// ready). Checked by [`keep_if_options_are`] so a pin/clear/refresh mid-job
    /// triggers a recount.
    pub revision: u64,
    pub counts: Option<Arc<[u32]>>,
    /// Set when the active `(space, proof_space)` differs from the cached
    /// reference frame's rendering space and no matching re-render is in flight.
    pub rerender: Option<ReferenceRerender>,
}

/// Reply of `set_scope_reference` and payload of `scope-reference-updated`.
#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScopeReferenceStatus {
    pub path: Option<String>,
    pub revision: u64,
    pub ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The scopes' own options, which the webview sets (`set_scope_view`): the
/// vectorscope's zoom and the layer whose mask the scopes count.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScopeOptions {
    /// 2: the vectorscope at twice its scale; anything else: 1.
    pub vectorscope_zoom: u8,
    /// The layer (its id) the histogram and the scopes are limited to,
    /// each pixel counted as much as its mask covers it; None: the whole
    /// photo.
    pub mask_layer: Option<String>,
}

impl ScopeOptions {
    pub(crate) fn view(&self) -> ScopeView {
        ScopeView {
            vectorscope_zoom: self.vectorscope_zoom,
        }
    }
}

/// The frame the analytics worker counted last and how it counted it.
pub(crate) struct ScopedFrame {
    path: String,
    image: Arc<crate::gpu_processing::AnalyticsImage>,
    space: OutputColorSpace,
    proof_space: Option<OutputColorSpace>,
    proof_warning: bool,
    crop_edit: bool,
    clipped: ClippedSides,
    generation: u64,
    compute_waveform: bool,
    active_waveform_channel: Option<String>,
    interactive: bool,
    layer_masks: LayerMasks,
    also_clipped_layers: LayerClipMarks,
}

impl ScopedFrame {
    fn of(job: &AnalyticsJob) -> Self {
        Self {
            path: job.path.clone(),
            image: Arc::clone(&job.image),
            space: job.space,
            proof_space: job.proof_space,
            proof_warning: job.proof_warning,
            crop_edit: job.crop_edit,
            clipped: job.clipped,
            generation: job.generation,
            compute_waveform: job.compute_waveform,
            active_waveform_channel: job.active_waveform_channel.clone(),
            interactive: job.interactive,
            layer_masks: Arc::clone(&job.layer_masks),
            also_clipped_layers: Arc::clone(&job.also_clipped_layers),
        }
    }

    /// The job that counts the frame again.
    fn again(&self) -> AnalyticsJob {
        AnalyticsJob {
            path: self.path.clone(),
            image: Arc::clone(&self.image),
            compute_waveform: self.compute_waveform,
            active_waveform_channel: self.active_waveform_channel.clone(),
            interactive: self.interactive,
            clipped: self.clipped,
            space: self.space,
            proof_space: self.proof_space,
            proof_warning: self.proof_warning,
            crop_edit: self.crop_edit,
            generation: self.generation,
            layer_masks: Arc::clone(&self.layer_masks),
            also_clipped_layers: Arc::clone(&self.also_clipped_layers),
        }
    }
}

/// The options the scopes are counted with now.
pub(crate) fn current_options(preview: &PreviewState) -> ScopeOptions {
    lock_recover(&preview.scope_view).clone()
}

/// The weights of the layer the scopes count, from a frame's layer masks
/// (`scopes::ScopeWeights`), kept while the frames bring the same mask (a
/// drag's frames reuse the mask cache's bitmap; a changed mask is another).
#[derive(Default)]
pub(crate) struct LayerWeights {
    kept: Option<(Weak<MaskBitmap>, Arc<ScopeWeights>)>,
}

impl LayerWeights {
    /// The weights of `layer`'s mask among `masks`, when it has one of
    /// `image`'s size; None: the scopes count the whole photo.
    pub(crate) fn of(
        &mut self,
        masks: &LayerMasks,
        layer: Option<&str>,
        image: &DynamicImage,
    ) -> Option<Arc<ScopeWeights>> {
        let layer = layer?;
        let (_, mask) = masks.iter().find(|(id, _)| id == layer)?;
        let weights = match &self.kept {
            Some((kept, weights)) if kept.ptr_eq(&Arc::downgrade(mask)) => Arc::clone(weights),
            _ => {
                let weights = Arc::new(ScopeWeights::of_mask(mask));
                self.kept = Some((Arc::downgrade(mask), Arc::clone(&weights)));
                weights
            }
        };
        weights.fit(image).then_some(weights)
    }
}

/// Keeps `job`'s frame as the one the scopes show (the analytics worker,
/// for each job it counts).
fn keep(preview: &PreviewState, job: &AnalyticsJob) {
    *lock_recover(&preview.scoped_frame) = Some(ScopedFrame::of(job));
}

/// Revision of the pinned reference frame currently installed for counting (`0`
/// when none is pinned or its initial render is still in flight).
fn ready_reference_revision(preview: &PreviewState) -> u64 {
    lock_recover(&preview.scope_reference)
        .as_ref()
        .and_then(|r| r.frame.as_ref())
        .map_or(0, |f| f.revision)
}

/// Converts `image` from `from` into `to`, optionally clipping through
/// `proof_space` when `from_proof` did not already apply it (immediate
/// fallback while a shader-proofed reference re-render is in flight).
fn carry_reference_image(
    image: &DynamicImage,
    from: OutputColorSpace,
    from_proof: Option<OutputColorSpace>,
    to: OutputColorSpace,
    to_proof: Option<OutputColorSpace>,
) -> Option<DynamicImage> {
    if from == to && from_proof == to_proof {
        return None;
    }
    if let Some(proof) = to_proof
        && from_proof != Some(proof)
    {
        let in_proof = scopes::convert_scope_frame(image, from, proof);
        return Some(if proof == to {
            in_proof
        } else {
            scopes::convert_scope_frame(&in_proof, proof, to)
        });
    }
    (from != to).then(|| scopes::convert_scope_frame(image, from, to))
}

/// The pinned reference photo's vectorscope counts in
/// `(space, proof_space, proof_warning)` at `view`'s zoom, computed once per
/// `(revision, space, proof_space, proof_warning, zoom)` and cached on the
/// reference frame (zero work per drag frame after the first). When the active
/// Soft Proof, gamut warning or output space differs from the cached frame's
/// render, returns an immediate converted fallback plus a one-shot
/// [`ReferenceRerender`] so the reference re-renders through the exact same
/// shader proof transform.
pub(crate) fn current_reference_counts(
    preview: &PreviewState,
    space: OutputColorSpace,
    proof_space: Option<OutputColorSpace>,
    proof_warning: bool,
    view: ScopeView,
) -> ScopeReferenceCounts {
    let proof_warning = proof_space.is_some() && proof_warning;
    let target: ScopeRenderSpace = (space, proof_space, proof_warning);
    let zoom = view.zoom();
    let (miss, rerender) = {
        let mut guard = lock_recover(&preview.scope_reference);
        let Some(reference) = guard.as_mut() else {
            return ScopeReferenceCounts {
                revision: 0,
                counts: None,
                rerender: None,
            };
        };
        let Some(frame) = reference.frame.as_ref() else {
            return ScopeReferenceCounts {
                revision: 0,
                counts: None,
                rerender: None,
            };
        };
        let needs_rerender = frame.space != space
            || frame.proof_space != proof_space
            || frame.proof_warning != proof_warning;
        let rerender = if needs_rerender && reference.pending_space != Some(target) {
            let next_rev = preview
                .scope_reference_revision
                .fetch_add(1, Ordering::SeqCst)
                + 1;
            reference.revision = next_rev;
            reference.pending_space = Some(target);
            Some(ReferenceRerender {
                path: reference.path.clone(),
                revision: next_rev,
                space,
                proof_space,
                proof_warning,
            })
        } else {
            None
        };
        // A cached frame rendered with the Soft Proof gamut warning has
        // warning-coloured pixels baked into it that colour-space conversion
        // cannot undo: suppress it until the warning-off re-render completes
        // (or stays hidden if the source drive is offline).
        if frame.proof_warning && !proof_warning {
            return ScopeReferenceCounts {
                revision: frame.revision,
                counts: None,
                rerender,
            };
        }
        if let Some((_, _, cached)) = frame
            .counts
            .iter()
            .find(|(render_space, z, _)| *render_space == target && *z == zoom)
        {
            return ScopeReferenceCounts {
                revision: frame.revision,
                counts: Some(Arc::clone(cached)),
                rerender,
            };
        }
        (
            (
                frame.revision,
                Arc::clone(&frame.image),
                frame.space,
                frame.proof_space,
            ),
            rerender,
        )
    };
    let (frame_revision, image, frame_space, frame_proof) = miss;
    let converted = carry_reference_image(&image, frame_space, frame_proof, space, proof_space);
    let source = converted.as_ref().unwrap_or(&image);
    let Ok(bins) = scopes::vectorscope_counts_in_view(source, ScopeSpace::of(space), view) else {
        return ScopeReferenceCounts {
            revision: 0,
            counts: None,
            rerender,
        };
    };
    let counts: Arc<[u32]> = Arc::from(bins);
    let mut guard = lock_recover(&preview.scope_reference);
    if let Some(reference) = guard.as_mut()
        && let Some(frame) = reference.frame.as_mut()
        && frame.revision == frame_revision
        && !frame
            .counts
            .iter()
            .any(|(render_space, z, _)| *render_space == target && *z == zoom)
    {
        if frame.counts.len() >= MAX_REFERENCE_COUNT_ENTRIES {
            frame.counts.remove(0);
        }
        frame.counts.push((target, zoom, Arc::clone(&counts)));
    }
    ScopeReferenceCounts {
        revision: frame_revision,
        counts: Some(counts),
        rerender,
    }
}

/// Spawns the background re-render requested by [`current_reference_counts`]
/// when Soft Proof, its gamut warning or the output space changed after pinning.
pub(crate) fn spawn_reference_rerender(app_handle: &tauri::AppHandle, request: ReferenceRerender) {
    render_reference_in_background(
        app_handle.clone(),
        request.path,
        request.revision,
        None,
        request.space,
        request.proof_space,
        request.proof_warning,
    );
}

/// Keeps `job`'s frame if the options and reference revision are still
/// `(counted_with, counted_ref_revision)`, else returns the options now.
/// Checked and kept under the options' lock (`scope_view` → `scope_reference`
/// → `scoped_frame`), which `set_scope_view` and `recount_scoped_frame` hold
/// while reading the kept frame: a change either comes before (and the worker
/// counts again) or reads this frame.
pub(crate) fn keep_if_options_are(
    preview: &PreviewState,
    job: &AnalyticsJob,
    counted_with: &ScopeOptions,
    counted_ref_revision: u64,
) -> Result<(), ScopeOptions> {
    let now = lock_recover(&preview.scope_view);
    let ref_changed =
        job.compute_waveform && ready_reference_revision(preview) != counted_ref_revision;
    let changed = now.mask_layer != counted_with.mask_layer
        || (job.compute_waveform && now.view() != counted_with.view())
        || ref_changed;
    if changed {
        return Err(now.clone());
    }
    keep(preview, job);
    Ok(())
}

/// Sends the last counted frame back to the analytics worker under the
/// options lock so a view or reference change never races `keep_if_options_are`.
fn recount_scoped_frame(preview: &PreviewState) {
    let job = {
        let _options = lock_recover(&preview.scope_view);
        lock_recover(&preview.scoped_frame)
            .as_ref()
            .map(ScopedFrame::again)
    };
    let sender = lock_recover(&preview.analytics_worker_tx).clone();
    if let (Some(job), Some(sender)) = (job, sender) {
        sender.send_unless_older(job, |job| job.generation);
    }
}

/// Output space, optional Soft Proof space and gamut-warning flag the scopes
/// currently show (from the last counted frame, or the platform's display space
/// before a photo is opened).
fn active_scope_spaces(app_handle: &tauri::AppHandle, preview: &PreviewState) -> ScopeRenderSpace {
    if let Some((space, proof, warning)) = lock_recover(&preview.scoped_frame)
        .as_ref()
        .map(|f| (f.space, f.proof_space, f.proof_warning))
    {
        return (space, proof, proof.is_some() && warning);
    }
    let space = if let Some(gpu) = app_handle.try_state::<crate::state::gpu::GpuState>()
        && let Some(ctx) = gpu.context()
    {
        ctx.display_space
    } else if cfg!(target_os = "macos") {
        OutputColorSpace::DisplayP3
    } else {
        OutputColorSpace::Srgb
    };
    (space, None, false)
}

/// Outcome of a failed background reference render when checked against the
/// current pinned reference state.
#[derive(Debug, PartialEq, Eq)]
enum ReferenceFailure {
    /// The pinned photo was moved/renamed while this render was in flight:
    /// retry once from the new path.
    Retry(String),
    /// Still the active revision at the same path: report the error to the UI.
    Report(String),
    /// Superseded by a newer revision or cleared: ignore silently.
    Stale,
}

/// Installs a newly rendered reference frame when `revision` is still current.
/// Matches by `revision` alone so a rename/move while the render was in flight
/// still completes and emits the photo's updated path.
fn install_reference_frame(
    preview: &PreviewState,
    revision: u64,
    image: DynamicImage,
    space: OutputColorSpace,
    proof_space: Option<OutputColorSpace>,
    proof_warning: bool,
) -> Option<String> {
    let mut guard = lock_recover(&preview.scope_reference);
    let reference = guard.as_mut()?;
    if reference.revision != revision {
        return None;
    }
    reference.frame = Some(ReferenceFrame {
        revision,
        image: Arc::new(image),
        space,
        proof_space,
        proof_warning: proof_space.is_some() && proof_warning,
        counts: Vec::new(),
    });
    reference.pending_space = None;
    Some(reference.path.clone())
}

/// Decides how to handle a failed background reference render for `revision`:
/// retries once if the photo was moved to a new path mid-render, otherwise
/// clears `pending_space` and returns the current path to report.
fn handle_reference_failure(
    preview: &PreviewState,
    revision: u64,
    attempted_path: &str,
    can_retry: bool,
) -> ReferenceFailure {
    let mut guard = lock_recover(&preview.scope_reference);
    let Some(reference) = guard.as_mut() else {
        return ReferenceFailure::Stale;
    };
    if reference.revision != revision {
        return ReferenceFailure::Stale;
    }
    if can_retry && reference.path != attempted_path {
        return ReferenceFailure::Retry(reference.path.clone());
    }
    reference.pending_space = None;
    ReferenceFailure::Report(reference.path.clone())
}

fn render_reference_in_background(
    app_handle: tauri::AppHandle,
    path: String,
    revision: u64,
    adjustments: Option<serde_json::Value>,
    space: OutputColorSpace,
    proof_space: Option<OutputColorSpace>,
    proof_warning: bool,
) {
    let proof_warning = proof_space.is_some() && proof_warning;
    tauri::async_runtime::spawn(async move {
        let mut current_path = path;
        for attempt in 0..2 {
            let can_retry = attempt == 0;
            let preview = &app_handle.state::<AppState>().preview;
            if preview.scope_reference_revision.load(Ordering::SeqCst) != revision {
                return;
            }
            let recipe = match &adjustments {
                Some(recipe) => recipe.clone(),
                None => {
                    let p = current_path.clone();
                    match tauri::async_runtime::spawn_blocking(move || {
                        let (_, sidecar) = parse_virtual_path(&p);
                        crate::exif_processing::load_sidecar(&sidecar).adjustments
                    })
                    .await
                    {
                        Ok(r) => r,
                        Err(e) => {
                            log::warn!(
                                "Scope reference recipe load failed for '{current_path}': {e}"
                            );
                            if let ReferenceFailure::Report(report_path) =
                                handle_reference_failure(preview, revision, &current_path, false)
                            {
                                let _ = app_handle.emit(
                                    "scope-reference-updated",
                                    ScopeReferenceStatus {
                                        path: Some(report_path),
                                        revision,
                                        ready: false,
                                        error: Some(e.to_string()),
                                    },
                                );
                            }
                            return;
                        }
                    }
                }
            };
            let (source, _) = parse_virtual_path(&current_path);
            let is_raw = crate::formats::is_raw_file(&source);
            let denoise = if is_raw
                && rawtonic_engine::image_loader::ai_denoise_settings(&recipe).is_some()
            {
                match crate::ai_denoise::option_for_installed(&app_handle, &recipe, &source).await {
                    Ok(denoise) => denoise,
                    Err(err) => {
                        let message = err.to_string();
                        log::warn!(
                            "Scope reference AI Denoise preparation failed for '{current_path}': {message}"
                        );
                        match handle_reference_failure(preview, revision, &current_path, can_retry)
                        {
                            ReferenceFailure::Retry(moved) => {
                                current_path = moved;
                                continue;
                            }
                            ReferenceFailure::Report(report_path) => {
                                let _ = app_handle.emit(
                                    "scope-reference-updated",
                                    ScopeReferenceStatus {
                                        path: Some(report_path),
                                        revision,
                                        ready: false,
                                        error: Some(message),
                                    },
                                );
                            }
                            ReferenceFailure::Stale => {}
                        }
                        return;
                    }
                }
            } else {
                None
            };
            let app_clone = app_handle.clone();
            let path_clone = current_path.clone();
            let rendered = tauri::async_runtime::spawn_blocking(move || {
                crate::file_management::develop_scope_frame(
                    &path_clone,
                    recipe,
                    space,
                    proof_space,
                    proof_warning,
                    denoise,
                    &app_clone,
                )
            })
            .await;
            let preview = &app_handle.state::<AppState>().preview;
            match rendered {
                Ok(Ok(image)) => {
                    if let Some(report_path) = install_reference_frame(
                        preview,
                        revision,
                        image,
                        space,
                        proof_space,
                        proof_warning,
                    ) {
                        recount_scoped_frame(preview);
                        let _ = app_handle.emit(
                            "scope-reference-updated",
                            ScopeReferenceStatus {
                                path: Some(report_path),
                                revision,
                                ready: true,
                                error: None,
                            },
                        );
                    }
                    return;
                }
                Ok(Err(err)) => {
                    let message = format!("{err:#}");
                    log::warn!("Scope reference render failed for '{current_path}': {message}");
                    match handle_reference_failure(preview, revision, &current_path, can_retry) {
                        ReferenceFailure::Retry(moved) => {
                            current_path = moved;
                            continue;
                        }
                        ReferenceFailure::Report(report_path) => {
                            let _ = app_handle.emit(
                                "scope-reference-updated",
                                ScopeReferenceStatus {
                                    path: Some(report_path),
                                    revision,
                                    ready: false,
                                    error: Some(message),
                                },
                            );
                        }
                        ReferenceFailure::Stale => {}
                    }
                    return;
                }
                Err(err) => {
                    log::warn!("Scope reference task join failed for '{current_path}': {err}");
                    if let ReferenceFailure::Report(report_path) =
                        handle_reference_failure(preview, revision, &current_path, false)
                    {
                        let _ = app_handle.emit(
                            "scope-reference-updated",
                            ScopeReferenceStatus {
                                path: Some(report_path),
                                revision,
                                ready: false,
                                error: Some(err.to_string()),
                            },
                        );
                    }
                    return;
                }
            }
        }
    });
}

/// Pins `path` as the vectorscope reference photo (or clears it when `None`).
/// When `use_shown_frame` is true and the analytics worker already holds that
/// photo's settled, final-rendition frame (never an uncropped Crop preview or
/// drag proxy), its pixels are read on demand and shared without a second
/// GPU render (and keeps full preview resolution so reference sample points
/// agree bit-for-bit with Develop sample points); otherwise the photo is
/// developed at scope size (`SCOPE_PROXY_EDGE`) in the background and cached
/// until its recipe changes or the reference is cleared.
#[tauri::command]
pub async fn set_scope_reference(
    path: Option<String>,
    adjustments: Option<serde_json::Value>,
    use_shown_frame: Option<bool>,
    app_handle: tauri::AppHandle,
) -> Result<ScopeReferenceStatus, String> {
    let state = app_handle.state::<AppState>();
    let preview = &state.preview;
    let revision = preview
        .scope_reference_revision
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    let Some(path) = path else {
        *lock_recover(&preview.scope_reference) = None;
        recount_scoped_frame(preview);
        return Ok(ScopeReferenceStatus {
            path: None,
            revision,
            ready: false,
            error: None,
        });
    };
    if use_shown_frame.unwrap_or(false) {
        let shown = lock_recover(&preview.scoped_frame)
            .as_ref()
            .filter(|frame| frame.path == path && !frame.crop_edit && !frame.interactive)
            .map(|frame| {
                (
                    Arc::clone(&frame.image),
                    frame.space,
                    frame.proof_space,
                    frame.proof_warning,
                )
            });
        if let Some((image, space, proof_space, proof_warning)) = shown {
            let image = Arc::clone(image.pixels()?);
            *lock_recover(&preview.scope_reference) = Some(ScopeReference {
                path: path.clone(),
                revision,
                frame: Some(ReferenceFrame {
                    revision,
                    image,
                    space,
                    proof_space,
                    proof_warning: proof_space.is_some() && proof_warning,
                    counts: Vec::new(),
                }),
                pending_space: None,
            });
            recount_scoped_frame(preview);
            return Ok(ScopeReferenceStatus {
                path: Some(path),
                revision,
                ready: true,
                error: None,
            });
        }
    }
    let (space, proof_space, proof_warning) = active_scope_spaces(&app_handle, preview);
    *lock_recover(&preview.scope_reference) = Some(ScopeReference {
        path: path.clone(),
        revision,
        frame: None,
        pending_space: Some((space, proof_space, proof_warning)),
    });
    recount_scoped_frame(preview);
    render_reference_in_background(
        app_handle,
        path.clone(),
        revision,
        adjustments,
        space,
        proof_space,
        proof_warning,
    );
    Ok(ScopeReferenceStatus {
        path: Some(path),
        revision,
        ready: false,
        error: None,
    })
}

/// Refreshes the cached scope reference if `path` is currently pinned, after
/// its recipe changed (in Develop or via a batch edit / paste / reset / sync).
/// Keeps the previous reference frame visible until the new render finishes.
pub(crate) fn refresh_reference_if_path(
    app_handle: &tauri::AppHandle,
    path: &str,
    adjustments: Option<serde_json::Value>,
) {
    let Some(state) = app_handle.try_state::<AppState>() else {
        return;
    };
    let preview = &state.preview;
    let fallback_spaces = active_scope_spaces(app_handle, preview);
    let (revision, space, proof_space, proof_warning) = {
        let mut guard = lock_recover(&preview.scope_reference);
        let Some(reference) = guard.as_mut() else {
            return;
        };
        if reference.path != path {
            return;
        }
        let revision = preview
            .scope_reference_revision
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        reference.revision = revision;
        let spaces = reference
            .frame
            .as_ref()
            .map(|f| (f.space, f.proof_space, f.proof_warning))
            .or(reference.pending_space)
            .unwrap_or(fallback_spaces);
        reference.pending_space = Some(spaces);
        (revision, spaces.0, spaces.1, spaces.2)
    };
    render_reference_in_background(
        app_handle.clone(),
        path.to_string(),
        revision,
        adjustments,
        space,
        proof_space,
        proof_warning,
    );
}

/// Refreshes the cached scope reference if any of `paths` is currently pinned.
pub(crate) fn refresh_reference_if_any(app_handle: &tauri::AppHandle, paths: &[String]) {
    let Some(state) = app_handle.try_state::<AppState>() else {
        return;
    };
    let pinned = lock_recover(&state.preview.scope_reference)
        .as_ref()
        .map(|r| r.path.clone());
    if let Some(pinned) = pinned
        && paths.iter().any(|p| p == &pinned)
    {
        refresh_reference_if_path(app_handle, &pinned, None);
    }
}

/// Remaps a stored photo path (including virtual copies `<source>?vc=<copy>`
/// and files inside a moved folder) across `moves`, matching `movedPath` in
/// `src/utils/pathKeyedState.ts`.
pub(crate) fn remap_moved_path(path: &str, moves: &[(String, String)]) -> String {
    const COPY_MARKER: &str = "?vc=";
    let (base, copy) = match path.rfind(COPY_MARKER) {
        Some(at) => (&path[..at], &path[at..]),
        None => (path, ""),
    };
    for (from, to) in moves {
        if base == from {
            return format!("{to}{copy}");
        }
    }
    let mut cut = base.len();
    while cut > 0 {
        let prefix = &base[..cut];
        let next_cut = prefix.rfind(['/', '\\']).unwrap_or(0);
        if next_cut == 0 {
            break;
        }
        let folder = &base[..next_cut];
        for (from, to) in moves {
            if folder == from {
                return format!("{to}{}{copy}", &base[next_cut..]);
            }
        }
        cut = next_cut;
    }
    path.to_string()
}

/// Updates the pinned reference photo's path when it (or its parent folder)
/// was renamed or moved, so subsequent edits at the new path still refresh
/// the cached trace. When an initial render already failed at the old path
/// before the move notification arrived (`frame.is_none() && pending_space.is_none()`),
/// returns a [`ReferenceRerender`] so it retries automatically at the new path.
pub(crate) fn follow_reference_moves(
    preview: &PreviewState,
    moves: &[(String, String)],
    spaces: ScopeRenderSpace,
) -> Option<ReferenceRerender> {
    if moves.is_empty() {
        return None;
    }
    let mut guard = lock_recover(&preview.scope_reference);
    let reference = guard.as_mut()?;
    let next = remap_moved_path(&reference.path, moves);
    if next == reference.path {
        return None;
    }
    reference.path = next.clone();
    if reference.frame.is_none() && reference.pending_space.is_none() {
        let next_rev = preview
            .scope_reference_revision
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        reference.revision = next_rev;
        let normalized = (spaces.0, spaces.1, spaces.1.is_some() && spaces.2);
        reference.pending_space = Some(normalized);
        return Some(ReferenceRerender {
            path: next,
            revision: next_rev,
            space: normalized.0,
            proof_space: normalized.1,
            proof_warning: normalized.2,
        });
    }
    None
}

/// Follows file/folder renames and moves for the pinned scope reference.
#[tauri::command]
pub async fn follow_scope_reference_moves(
    moves: Vec<(String, String)>,
    app_handle: tauri::AppHandle,
) {
    let state = app_handle.state::<AppState>();
    let spaces = active_scope_spaces(&app_handle, &state.preview);
    if let Some(rerender) = follow_reference_moves(&state.preview, &moves, spaces) {
        spawn_reference_rerender(&app_handle, rerender);
    }
}

/// Samples a single reference point (`point`, 0–1 across and down) from the
/// cached scope reference frame when it belongs to `path`, carried into the
/// currently shown scope's colour/proof space so its vectorscope marker (`×`)
/// aligns with the edit's trace and targets. When the open Develop frame is
/// already that photo's settled final rendition, samples it directly so a
/// point pinned from the open photo reads identically to its edit point.
#[tauri::command]
pub async fn sample_scope_reference_point(
    path: String,
    point: [f64; 2],
    radius: u32,
    app_handle: tauri::AppHandle,
) -> Result<Option<ScopeSample>, String> {
    let state = app_handle.state::<AppState>();
    let preview = &state.preview;
    let clamped_radius = radius.min(MAX_RADIUS);
    let (target_space, target_proof, shown_match) = {
        let guard = lock_recover(&preview.scoped_frame);
        match guard.as_ref() {
            Some(frame) => {
                let exact = (frame.path == path && !frame.crop_edit && !frame.interactive)
                    .then(|| (Arc::clone(&frame.image), frame.space));
                (Some(frame.space), frame.proof_space, exact)
            }
            None => (None, None, None),
        }
    };
    if let Some((image, space)) = shown_match {
        let sample = scopes::sample_points(image.pixels()?, space, &[point], clamped_radius)
            .into_iter()
            .next()
            .flatten();
        return Ok(sample);
    }
    let ref_frame = lock_recover(&preview.scope_reference)
        .as_ref()
        .filter(|r| r.path == path)
        .and_then(|r| {
            r.frame
                .as_ref()
                .map(|f| (Arc::clone(&f.image), f.space, f.proof_space))
        });
    let Some((image, ref_space, ref_proof)) = ref_frame else {
        return Ok(None);
    };
    let space = target_space.unwrap_or(ref_space);
    let converted = carry_reference_image(&image, ref_space, ref_proof, space, target_proof);
    let source = converted.as_ref().unwrap_or(&image);
    let sample = scopes::sample_points(source, space, &[point], clamped_radius)
        .into_iter()
        .next()
        .flatten();
    Ok(sample)
}

/// Sets the scopes' options; a change counts the last frame again (on the
/// analytics worker; this only hands it the job).
#[tauri::command]
pub async fn set_scope_view(view: ScopeOptions, app_handle: tauri::AppHandle) {
    let state = app_handle.state::<AppState>();
    let preview = &state.preview;
    // The frame is read while the options' lock is held, so a frame the
    // worker counted with the old options is either kept already (and
    // counted again here) or not kept (the worker sees the change).
    let job = {
        let mut current = lock_recover(&preview.scope_view);
        if *current == view {
            return;
        }
        *current = view;
        lock_recover(&preview.scoped_frame)
            .as_ref()
            .map(ScopedFrame::again)
    };
    let sender = lock_recover(&preview.analytics_worker_tx).clone();
    if let (Some(job), Some(sender)) = (job, sender) {
        sender.send_unless_older(job, |job| job.generation);
    }
}

/// The samples of a frame and the frame's analytics generation, which its
/// `analytics-update` carries too: the webview uses them only with that
/// frame's scopes.
#[derive(serde::Serialize)]
pub struct ScopeSamples {
    generation: u64,
    samples: Vec<Option<ScopeSample>>,
}

/// Samples of the frame the scopes counted last, when it is `path`'s: per
/// point (0–1 across and down the shown photo) the mean of the
/// `2 radius + 1` square block around it and where the scopes put it
/// (`scopes::sample_points`). `None` before the photo's first scopes.
#[tauri::command]
pub async fn sample_scope_points(
    path: String,
    points: Vec<[f64; 2]>,
    radius: u32,
    app_handle: tauri::AppHandle,
) -> Result<Option<ScopeSamples>, String> {
    let state = app_handle.state::<AppState>();
    let frame = lock_recover(&state.preview.scoped_frame)
        .as_ref()
        .filter(|frame| frame.path == path)
        .map(|frame| (Arc::clone(&frame.image), frame.space, frame.generation));
    let Some((image, space, generation)) = frame else {
        return Ok(None);
    };
    let points: Vec<[f64; 2]> = points.into_iter().take(MAX_POINTS).collect();
    Ok(Some(ScopeSamples {
        generation,
        samples: scopes::sample_points(image.pixels()?, space, &points, radius.min(MAX_RADIUS)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn solid_frame(w: u32, h: u32, rgb: [u8; 3]) -> Arc<DynamicImage> {
        Arc::new(DynamicImage::ImageRgb8(RgbImage::from_pixel(
            w,
            h,
            Rgb(rgb),
        )))
    }

    fn analytics_job(path: &str, generation: u64) -> AnalyticsJob {
        AnalyticsJob {
            path: path.to_string(),
            image: Arc::new(solid_frame(32, 24, [120, 140, 160]).into()),
            compute_waveform: true,
            active_waveform_channel: None,
            interactive: false,
            clipped: ClippedSides::default(),
            space: OutputColorSpace::Srgb,
            proof_space: None,
            proof_warning: false,
            crop_edit: false,
            generation,
            layer_masks: LayerMasks::default(),
            also_clipped_layers: LayerClipMarks::default(),
        }
    }

    #[test]
    fn reference_counts_are_cached_per_space_proof_and_zoom_and_cleared_cleanly() {
        let preview = PreviewState::default();
        let view_1x = ScopeView::default();
        let view_2x = ScopeView {
            vectorscope_zoom: 2,
        };
        let empty =
            current_reference_counts(&preview, OutputColorSpace::Srgb, None, false, view_1x);
        assert_eq!(empty.revision, 0);
        assert!(empty.counts.is_none());
        assert!(empty.rerender.is_none());

        // Install a reference frame rendered in Display P3 (no Soft Proof).
        *lock_recover(&preview.scope_reference) = Some(ScopeReference {
            path: "/ref.arw".into(),
            revision: 3,
            frame: Some(ReferenceFrame {
                revision: 3,
                image: solid_frame(40, 30, [210, 160, 130]),
                space: OutputColorSpace::DisplayP3,
                proof_space: None,
                proof_warning: false,
                counts: Vec::new(),
            }),
            pending_space: None,
        });

        let first =
            current_reference_counts(&preview, OutputColorSpace::DisplayP3, None, false, view_1x);
        assert_eq!(first.revision, 3);
        assert!(first.rerender.is_none());
        let first_counts = first.counts.expect("1x counts");
        // Second call hits the cache and returns the same Arc allocation.
        let second =
            current_reference_counts(&preview, OutputColorSpace::DisplayP3, None, false, view_1x);
        assert!(Arc::ptr_eq(&first_counts, second.counts.as_ref().unwrap()));

        // 2× zoom computes and caches its own table without evicting 1×.
        let zoomed =
            current_reference_counts(&preview, OutputColorSpace::DisplayP3, None, false, view_2x);
        assert_eq!(zoomed.revision, 3);
        let zoomed_counts = zoomed.counts.expect("2x counts");
        assert_ne!(first_counts.as_ref(), zoomed_counts.as_ref());

        // Enabling sRGB Soft Proof on a Display P3 display returns an immediate
        // fallback AND requests one shader-proofed re-render (never duplicated).
        let proofed = current_reference_counts(
            &preview,
            OutputColorSpace::DisplayP3,
            Some(OutputColorSpace::Srgb),
            false,
            view_1x,
        );
        assert!(proofed.counts.is_some());
        let req = proofed.rerender.expect("requests soft-proof re-render");
        assert_eq!(req.space, OutputColorSpace::DisplayP3);
        assert_eq!(req.proof_space, Some(OutputColorSpace::Srgb));
        assert!(!req.proof_warning);
        let repeat = current_reference_counts(
            &preview,
            OutputColorSpace::DisplayP3,
            Some(OutputColorSpace::Srgb),
            false,
            view_1x,
        );
        assert!(repeat.rerender.is_none(), "re-render only spawned once");

        // Enabling Soft Proof gamut warning requests a matching warning re-render.
        let warned = current_reference_counts(
            &preview,
            OutputColorSpace::DisplayP3,
            Some(OutputColorSpace::Srgb),
            true,
            view_1x,
        );
        let warn_req = warned.rerender.expect("requests gamut-warning re-render");
        assert!(warn_req.proof_warning);
        let warn_repeat = current_reference_counts(
            &preview,
            OutputColorSpace::DisplayP3,
            Some(OutputColorSpace::Srgb),
            true,
            view_1x,
        );
        assert!(
            warn_repeat.rerender.is_none(),
            "gamut-warning re-render only spawned once"
        );

        // Clearing drops the reference cleanly.
        *lock_recover(&preview.scope_reference) = None;
        let cleared =
            current_reference_counts(&preview, OutputColorSpace::DisplayP3, None, false, view_1x);
        assert_eq!(cleared.revision, 0);
        assert!(cleared.counts.is_none());
    }

    #[test]
    fn keep_if_options_are_recounts_when_reference_changes_mid_job() {
        let preview = PreviewState::default();
        let options = ScopeOptions::default();
        let job = analytics_job("/edit.arw", 1);

        // No reference before or after -> accepted and frame kept.
        assert!(keep_if_options_are(&preview, &job, &options, 0).is_ok());
        assert!(lock_recover(&preview.scoped_frame).is_some());

        // Reference arrives mid-job -> rejected so the worker recounts with it.
        *lock_recover(&preview.scope_reference) = Some(ScopeReference {
            path: "/ref.arw".into(),
            revision: 5,
            frame: Some(ReferenceFrame {
                revision: 5,
                image: solid_frame(32, 24, [200, 120, 80]),
                space: OutputColorSpace::Srgb,
                proof_space: None,
                proof_warning: false,
                counts: Vec::new(),
            }),
            pending_space: None,
        });
        assert!(keep_if_options_are(&preview, &job, &options, 0).is_err());
        // Once counted with revision 5 -> accepted.
        assert!(keep_if_options_are(&preview, &job, &options, 5).is_ok());
        // If cleared mid-job -> rejected so the worker recounts without it.
        *lock_recover(&preview.scope_reference) = None;
        assert!(keep_if_options_are(&preview, &job, &options, 5).is_err());
    }

    #[test]
    fn in_flight_reference_render_survives_rename_and_retries_moved_path_on_error() {
        let preview = PreviewState::default();
        *lock_recover(&preview.scope_reference) = Some(ScopeReference {
            path: "/job/Capture/A.arw".into(),
            revision: 7,
            frame: None,
            pending_space: Some((OutputColorSpace::Srgb, None, false)),
        });

        // Photo is moved while revision 7's background render is still running:
        // does not spawn a duplicate render while pending_space is active.
        assert!(
            follow_reference_moves(
                &preview,
                &[(
                    "/job/Capture/A.arw".into(),
                    "/job/Selects/A_moved.arw".into()
                )],
                (OutputColorSpace::Srgb, None, false),
            )
            .is_none()
        );

        // If the attempt at the old path fails, it retries once at the new path.
        assert_eq!(
            handle_reference_failure(&preview, 7, "/job/Capture/A.arw", true),
            ReferenceFailure::Retry("/job/Selects/A_moved.arw".into())
        );
        // If an attempt at the new path still fails (or cannot retry), it reports
        // the error at the new path and clears pending_space.
        assert_eq!(
            handle_reference_failure(&preview, 7, "/job/Selects/A_moved.arw", true),
            ReferenceFailure::Report("/job/Selects/A_moved.arw".into())
        );
        assert!(
            lock_recover(&preview.scope_reference)
                .as_ref()
                .unwrap()
                .pending_space
                .is_none()
        );

        // If a move notification arrives AFTER a failed initial render (no frame
        // and no pending_space), follow_reference_moves spawns a fresh retry at
        // the moved path.
        let retry = follow_reference_moves(
            &preview,
            &[(
                "/job/Selects/A_moved.arw".into(),
                "/job/Selects/A_final.arw".into(),
            )],
            (OutputColorSpace::Srgb, None, false),
        )
        .expect("retries failed initial render after move");
        assert_eq!(retry.path, "/job/Selects/A_final.arw");

        // If the render succeeds on that revision, it installs the frame and
        // emits the updated path.
        let reported = install_reference_frame(
            &preview,
            retry.revision,
            DynamicImage::ImageRgb8(RgbImage::from_pixel(16, 16, Rgb([180, 140, 110]))),
            OutputColorSpace::Srgb,
            None,
            false,
        );
        assert_eq!(reported.as_deref(), Some("/job/Selects/A_final.arw"));
        assert!(
            lock_recover(&preview.scope_reference)
                .as_ref()
                .and_then(|r| r.frame.as_ref())
                .is_some()
        );

        // Suppressing a warning-rendered frame when gamut warning is turned off
        // avoids plotting stale warning colours while waiting for a re-render.
        *lock_recover(&preview.scope_reference) = Some(ScopeReference {
            path: "/job/Selects/A_final.arw".into(),
            revision: 9,
            frame: Some(ReferenceFrame {
                revision: 9,
                image: solid_frame(16, 16, [255, 0, 255]),
                space: OutputColorSpace::DisplayP3,
                proof_space: Some(OutputColorSpace::Srgb),
                proof_warning: true,
                counts: Vec::new(),
            }),
            pending_space: None,
        });
        let suppressed = current_reference_counts(
            &preview,
            OutputColorSpace::DisplayP3,
            Some(OutputColorSpace::Srgb),
            false,
            ScopeView::default(),
        );
        assert!(suppressed.counts.is_none());
        assert!(suppressed.rerender.is_some());
    }

    #[test]
    fn follow_reference_moves_remaps_file_virtual_copy_and_folder_paths() {
        assert_eq!(
            remap_moved_path(
                "/job/Capture/A.arw",
                &[("/job/Capture/A.arw".into(), "/job/Selects/A.arw".into())]
            ),
            "/job/Selects/A.arw"
        );
        assert_eq!(
            remap_moved_path(
                "/job/Capture/A.arw?vc=copy-1",
                &[("/job/Capture/A.arw".into(), "/job/Selects/A_new.arw".into())]
            ),
            "/job/Selects/A_new.arw?vc=copy-1"
        );
        assert_eq!(
            remap_moved_path(
                "/job/Day1/A.arw",
                &[("/job/Day1".into(), "/job/Day2".into())]
            ),
            "/job/Day2/A.arw"
        );
        let preview = PreviewState::default();
        *lock_recover(&preview.scope_reference) = Some(ScopeReference {
            path: "/job/Capture/A.arw".into(),
            revision: 1,
            frame: Some(ReferenceFrame {
                revision: 1,
                image: solid_frame(16, 16, [120, 120, 120]),
                space: OutputColorSpace::Srgb,
                proof_space: None,
                proof_warning: false,
                counts: Vec::new(),
            }),
            pending_space: None,
        });
        // With a ready frame, moving updates the path without re-rendering.
        assert!(
            follow_reference_moves(
                &preview,
                &[("/job/Capture/A.arw".into(), "/job/Selects/A.arw".into())],
                (OutputColorSpace::Srgb, None, false),
            )
            .is_none()
        );
        assert_eq!(
            lock_recover(&preview.scope_reference)
                .as_ref()
                .map(|r| r.path.as_str()),
            Some("/job/Selects/A.arw")
        );
    }
}
