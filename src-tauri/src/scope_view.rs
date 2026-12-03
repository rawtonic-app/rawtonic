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
/// Maximum cached (space, zoom) vectorscope count tables per reference frame
/// (4 output colour spaces × 2 zoom levels).
const MAX_REFERENCE_COUNT_ENTRIES: usize = 8;

/// Cached final-rendition frame of a pinned reference photo at scope size,
/// plus its vectorscope bin counts lazily cached per `(space, zoom)`.
struct ReferenceFrame {
    image: Arc<DynamicImage>,
    space: OutputColorSpace,
    counts: Vec<(OutputColorSpace, u8, Arc<[u32]>)>,
}

/// The pinned scope reference photo (VSC2).
pub(crate) struct ScopeReference {
    path: String,
    revision: u64,
    frame: Option<ReferenceFrame>,
}

/// Snapshot of the reference photo's vectorscope counts for one analytics job.
pub(crate) struct ScopeReferenceCounts {
    /// Revision of the ready reference frame (`0` when no reference frame is
    /// ready). Checked by [`keep_if_options_are`] so a pin/clear/refresh mid-job
    /// triggers a recount.
    pub revision: u64,
    pub counts: Option<Arc<[u32]>>,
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
    image: Arc<DynamicImage>,
    space: OutputColorSpace,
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

/// Revision of the pinned reference frame currently ready for counting (`0`
/// when none is pinned or its initial render is still in flight).
fn ready_reference_revision(preview: &PreviewState) -> u64 {
    lock_recover(&preview.scope_reference)
        .as_ref()
        .filter(|r| r.frame.is_some())
        .map_or(0, |r| r.revision)
}

/// The pinned reference photo's vectorscope counts in `space` at `view`'s
/// zoom, computed once per `(revision, space, zoom)` and cached on the
/// reference frame (zero work per drag frame after the first).
pub(crate) fn current_reference_counts(
    preview: &PreviewState,
    space: OutputColorSpace,
    view: ScopeView,
) -> ScopeReferenceCounts {
    let zoom = view.zoom();
    let miss = {
        let guard = lock_recover(&preview.scope_reference);
        let Some(reference) = guard.as_ref() else {
            return ScopeReferenceCounts {
                revision: 0,
                counts: None,
            };
        };
        let Some(frame) = reference.frame.as_ref() else {
            return ScopeReferenceCounts {
                revision: 0,
                counts: None,
            };
        };
        if let Some((_, _, cached)) = frame
            .counts
            .iter()
            .find(|(s, z, _)| *s == space && *z == zoom)
        {
            return ScopeReferenceCounts {
                revision: reference.revision,
                counts: Some(Arc::clone(cached)),
            };
        }
        (reference.revision, Arc::clone(&frame.image), frame.space)
    };
    let (revision, image, frame_space) = miss;
    let converted =
        (frame_space != space).then(|| scopes::convert_scope_frame(&image, frame_space, space));
    let source = converted.as_ref().unwrap_or(&image);
    let Ok(bins) = scopes::vectorscope_counts_in_view(source, ScopeSpace::of(space), view) else {
        return ScopeReferenceCounts {
            revision: 0,
            counts: None,
        };
    };
    let counts: Arc<[u32]> = Arc::from(bins);
    let mut guard = lock_recover(&preview.scope_reference);
    if let Some(reference) = guard.as_mut()
        && reference.revision == revision
        && let Some(frame) = reference.frame.as_mut()
        && !frame
            .counts
            .iter()
            .any(|(s, z, _)| *s == space && *z == zoom)
    {
        if frame.counts.len() >= MAX_REFERENCE_COUNT_ENTRIES {
            frame.counts.remove(0);
        }
        frame.counts.push((space, zoom, Arc::clone(&counts)));
    }
    ScopeReferenceCounts {
        revision,
        counts: Some(counts),
    }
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

/// Reduces a full preview frame to scope size (`SCOPE_PROXY_EDGE`) for the
/// pinned reference cache so it keeps a bounded footprint (~700 KB) even when
/// pinned from a high-DPI Develop frame.
fn downscale_for_scope(image: &DynamicImage) -> DynamicImage {
    let (w, h) = crate::scope_analytics::proxy_size(image.width(), image.height());
    if (w, h) == (image.width(), image.height()) {
        return image.clone();
    }
    DynamicImage::ImageRgba8(image::imageops::resize(
        &image.to_rgba8(),
        w,
        h,
        image::imageops::FilterType::Triangle,
    ))
}

/// Output space the scopes currently show (from the last counted frame, or
/// the platform's display space before a photo is opened).
fn active_scope_space(app_handle: &tauri::AppHandle, preview: &PreviewState) -> OutputColorSpace {
    if let Some(space) = lock_recover(&preview.scoped_frame)
        .as_ref()
        .map(|f| f.space)
    {
        return space;
    }
    if let Some(gpu) = app_handle.try_state::<crate::state::gpu::GpuState>()
        && let Some(ctx) = gpu.context()
    {
        return ctx.display_space;
    }
    if cfg!(target_os = "macos") {
        OutputColorSpace::DisplayP3
    } else {
        OutputColorSpace::Srgb
    }
}

fn render_reference_in_background(
    app_handle: tauri::AppHandle,
    path: String,
    revision: u64,
    adjustments: Option<serde_json::Value>,
    space: OutputColorSpace,
) {
    tauri::async_runtime::spawn_blocking(move || {
        let preview = &app_handle.state::<AppState>().preview;
        if preview.scope_reference_revision.load(Ordering::SeqCst) != revision {
            return;
        }
        let recipe = match adjustments {
            Some(recipe) => recipe,
            None => {
                let (_, sidecar) = parse_virtual_path(&path);
                crate::exif_processing::load_sidecar(&sidecar).adjustments
            }
        };
        match crate::file_management::develop_scope_frame(&path, recipe, space, &app_handle) {
            Ok(image) => {
                let installed = {
                    let mut guard = lock_recover(&preview.scope_reference);
                    if let Some(reference) = guard.as_mut()
                        && reference.revision == revision
                        && reference.path == path
                    {
                        reference.frame = Some(ReferenceFrame {
                            image: Arc::new(image),
                            space,
                            counts: Vec::new(),
                        });
                        true
                    } else {
                        false
                    }
                };
                if installed {
                    recount_scoped_frame(preview);
                    let _ = app_handle.emit(
                        "scope-reference-updated",
                        ScopeReferenceStatus {
                            path: Some(path),
                            revision,
                            ready: true,
                            error: None,
                        },
                    );
                }
            }
            Err(err) => {
                let message = format!("{err:#}");
                log::warn!("Scope reference render failed for '{path}': {message}");
                let still_current = lock_recover(&preview.scope_reference)
                    .as_ref()
                    .is_some_and(|r| r.revision == revision && r.path == path);
                if still_current {
                    let _ = app_handle.emit(
                        "scope-reference-updated",
                        ScopeReferenceStatus {
                            path: Some(path),
                            revision,
                            ready: false,
                            error: Some(message),
                        },
                    );
                }
            }
        }
    });
}

/// Pins `path` as the vectorscope reference photo (or clears it when `None`).
/// When `use_shown_frame` is true and the analytics worker already holds that
/// photo's final-rendition frame, its scope-sized copy is cached immediately
/// without a second GPU render; otherwise the photo is developed at scope size
/// (`SCOPE_PROXY_EDGE`) in the background and cached until its recipe changes
/// or the reference is cleared.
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
            .filter(|frame| frame.path == path)
            .map(|frame| (Arc::clone(&frame.image), frame.space));
        if let Some((image, space)) = shown {
            let scaled = Arc::new(downscale_for_scope(&image));
            *lock_recover(&preview.scope_reference) = Some(ScopeReference {
                path: path.clone(),
                revision,
                frame: Some(ReferenceFrame {
                    image: scaled,
                    space,
                    counts: Vec::new(),
                }),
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
    let space = active_scope_space(&app_handle, preview);
    *lock_recover(&preview.scope_reference) = Some(ScopeReference {
        path: path.clone(),
        revision,
        frame: None,
    });
    recount_scoped_frame(preview);
    render_reference_in_background(app_handle, path.clone(), revision, adjustments, space);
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
    let refresh = {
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
        let frame_space = reference.frame.as_ref().map(|f| f.space);
        (revision, frame_space)
    };
    let (revision, frame_space) = refresh;
    let space = frame_space.unwrap_or_else(|| active_scope_space(app_handle, preview));
    render_reference_in_background(
        app_handle.clone(),
        path.to_string(),
        revision,
        adjustments,
        space,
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

/// Samples a single reference point (`point`, 0–1 across and down) from the
/// cached scope reference frame when it belongs to `path`, carried into the
/// currently shown scope's colour space so its vectorscope marker (`×`) aligns
/// with the edit's trace and targets.
#[tauri::command]
pub async fn sample_scope_reference_point(
    path: String,
    point: [f64; 2],
    radius: u32,
    app_handle: tauri::AppHandle,
) -> Result<Option<ScopeSample>, String> {
    let state = app_handle.state::<AppState>();
    let preview = &state.preview;
    let ref_frame = lock_recover(&preview.scope_reference)
        .as_ref()
        .filter(|r| r.path == path)
        .and_then(|r| r.frame.as_ref().map(|f| (Arc::clone(&f.image), f.space)));
    let Some((image, ref_space)) = ref_frame else {
        return Ok(None);
    };
    let target_space = lock_recover(&preview.scoped_frame)
        .as_ref()
        .map_or(ref_space, |f| f.space);
    let converted = (ref_space != target_space)
        .then(|| scopes::convert_scope_frame(&image, ref_space, target_space));
    let source = converted.as_ref().unwrap_or(&image);
    let sample = scopes::sample_points(source, target_space, &[point], radius.min(MAX_RADIUS))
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
        samples: scopes::sample_points(&image, space, &points, radius.min(MAX_RADIUS)),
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
            image: solid_frame(32, 24, [120, 140, 160]),
            compute_waveform: true,
            active_waveform_channel: None,
            interactive: false,
            clipped: ClippedSides::default(),
            space: OutputColorSpace::Srgb,
            generation,
            layer_masks: LayerMasks::default(),
            also_clipped_layers: LayerClipMarks::default(),
        }
    }

    #[test]
    fn reference_counts_are_cached_per_space_and_zoom_and_cleared_cleanly() {
        let preview = PreviewState::default();
        let view_1x = ScopeView::default();
        let view_2x = ScopeView {
            vectorscope_zoom: 2,
        };
        let empty = current_reference_counts(&preview, OutputColorSpace::Srgb, view_1x);
        assert_eq!(empty.revision, 0);
        assert!(empty.counts.is_none());

        // Install a reference frame in Display P3.
        *lock_recover(&preview.scope_reference) = Some(ScopeReference {
            path: "/ref.arw".into(),
            revision: 3,
            frame: Some(ReferenceFrame {
                image: solid_frame(40, 30, [210, 160, 130]),
                space: OutputColorSpace::DisplayP3,
                counts: Vec::new(),
            }),
        });

        let first = current_reference_counts(&preview, OutputColorSpace::DisplayP3, view_1x);
        assert_eq!(first.revision, 3);
        let first_counts = first.counts.expect("1x counts");
        // Second call hits the cache and returns the same Arc allocation.
        let second = current_reference_counts(&preview, OutputColorSpace::DisplayP3, view_1x);
        assert!(Arc::ptr_eq(&first_counts, second.counts.as_ref().unwrap()));

        // 2× zoom computes and caches its own table without evicting 1×.
        let zoomed = current_reference_counts(&preview, OutputColorSpace::DisplayP3, view_2x);
        assert_eq!(zoomed.revision, 3);
        let zoomed_counts = zoomed.counts.expect("2x counts");
        assert_ne!(first_counts.as_ref(), zoomed_counts.as_ref());

        // Another output colour space (e.g. Soft Proof → sRGB) converts & caches.
        let srgb = current_reference_counts(&preview, OutputColorSpace::Srgb, view_1x);
        assert_eq!(srgb.revision, 3);
        let srgb_counts = srgb.counts.expect("srgb counts");
        assert_ne!(first_counts.as_ref(), srgb_counts.as_ref());

        // Clearing drops the reference cleanly.
        *lock_recover(&preview.scope_reference) = None;
        let cleared = current_reference_counts(&preview, OutputColorSpace::DisplayP3, view_1x);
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
                image: solid_frame(32, 24, [200, 120, 80]),
                space: OutputColorSpace::Srgb,
                counts: Vec::new(),
            }),
        });
        assert!(keep_if_options_are(&preview, &job, &options, 0).is_err());
        // Once counted with revision 5 -> accepted.
        assert!(keep_if_options_are(&preview, &job, &options, 5).is_ok());
        // If cleared mid-job -> rejected so the worker recounts without it.
        *lock_recover(&preview.scope_reference) = None;
        assert!(keep_if_options_are(&preview, &job, &options, 5).is_err());
    }

    #[test]
    fn downscale_for_scope_caps_long_edge_to_scope_proxy() {
        let large = solid_frame(1200, 800, [100, 120, 140]);
        let scaled = downscale_for_scope(&large);
        assert_eq!(
            (scaled.width(), scaled.height()),
            crate::scope_analytics::proxy_size(1200, 800)
        );
        let small = solid_frame(400, 300, [100, 120, 140]);
        let kept = downscale_for_scope(&small);
        assert_eq!((kept.width(), kept.height()), (400, 300));
    }
}
