//! The scopes' view options and samples of the frame they counted (VSC1;
//! notes: reference/scopes-vsc0-2026-11-30.md, parity-gaps/G23-analysis.md).
//!
//! The analytics worker keeps the last frame it counted (`keep`), the
//! displayed photo's whole frame in the space the scopes show, without the
//! clipping warnings: the same pixels whatever the platform shows them with
//! (a native frame, the webview's image on Linux) and however far the view
//! is zoomed in. Two things read it:
//!
//! - `set_scope_view` counts it again when an option of the scopes' own
//!   changes (the vectorscope's zoom), so the scope follows at once
//!   without a render;
//! - `sample_scope_points` reads blocks of it for the vectorscope's ring
//!   at the pointer and the histogram's tick, so they land on the trace of
//!   those pixels. A sample is a mean over at most 15 x 15 pixels of the
//!   frame, read on the CPU (no GPU readback; develop pixels never cross
//!   the IPC, only the means).

use std::sync::{Arc, Weak};

use image::DynamicImage;
use tauri::Manager;

use crate::app_state::{AnalyticsJob, AppState};
use crate::state::lock::lock_recover;
use crate::state::preview::PreviewState;
use rawtonic_engine::mask_generation::MaskBitmap;
use rawtonic_engine::output_color_space::OutputColorSpace;
use rawtonic_engine::scopes::{
    self, ClippedSides, LayerClipMarks, LayerMasks, ScopeSample, ScopeView, ScopeWeights,
};

/// At most this many points per request (the sample points' limit).
const MAX_POINTS: usize = 20;
/// The largest block: 15 x 15 pixels.
const MAX_RADIUS: u32 = 7;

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

/// Keeps `job`'s frame if the options are still `counted_with`, else
/// returns the options now. Checked and kept under the options' lock, which
/// `set_scope_view` holds while it reads the kept frame: an option change
/// either comes before (and the worker counts again) or reads this frame.
pub(crate) fn keep_if_options_are(
    preview: &PreviewState,
    job: &AnalyticsJob,
    counted_with: &ScopeOptions,
) -> Result<(), ScopeOptions> {
    let now = lock_recover(&preview.scope_view);
    let changed = now.mask_layer != counted_with.mask_layer
        || (job.compute_waveform && now.view() != counted_with.view());
    if changed {
        return Err(now.clone());
    }
    keep(preview, job);
    Ok(())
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
