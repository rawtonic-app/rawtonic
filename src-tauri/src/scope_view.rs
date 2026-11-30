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

use std::sync::Arc;

use image::DynamicImage;
use tauri::Manager;

use crate::app_state::{AnalyticsJob, AppState};
use crate::state::lock::lock_recover;
use crate::state::preview::PreviewState;
use rawtonic_engine::output_color_space::OutputColorSpace;
use rawtonic_engine::scopes::{self, ClippedSides, ScopeSample, ScopeView};

/// At most this many points per request (the sample points' limit).
const MAX_POINTS: usize = 20;
/// The largest block: 15 x 15 pixels.
const MAX_RADIUS: u32 = 7;

/// The frame the analytics worker counted last and how it counted it.
pub(crate) struct ScopedFrame {
    path: String,
    image: Arc<DynamicImage>,
    space: OutputColorSpace,
    clipped: ClippedSides,
    generation: u64,
    active_waveform_channel: Option<String>,
    interactive: bool,
}

impl ScopedFrame {
    fn of(job: &AnalyticsJob) -> Self {
        Self {
            path: job.path.clone(),
            image: Arc::clone(&job.image),
            space: job.space,
            clipped: job.clipped,
            generation: job.generation,
            active_waveform_channel: job.active_waveform_channel.clone(),
            interactive: job.interactive,
        }
    }

    /// The job that counts the frame again, with the scopes (the panel that
    /// changed a view option shows them).
    fn again(&self) -> AnalyticsJob {
        AnalyticsJob {
            path: self.path.clone(),
            image: Arc::clone(&self.image),
            compute_waveform: true,
            active_waveform_channel: self.active_waveform_channel.clone(),
            interactive: self.interactive,
            clipped: self.clipped,
            space: self.space,
            generation: self.generation,
        }
    }
}

/// The view options the scopes are counted with now.
pub(crate) fn current_view(preview: &PreviewState) -> ScopeView {
    *lock_recover(&preview.scope_view)
}

/// Keeps `job`'s frame as the one the scopes show (the analytics worker,
/// for each job it counts).
pub(crate) fn keep(preview: &PreviewState, job: &AnalyticsJob) {
    *lock_recover(&preview.scoped_frame) = Some(ScopedFrame::of(job));
}

/// Sets the scopes' view options; a change counts the last frame again (on
/// the analytics worker; this only hands it the job).
#[tauri::command]
pub async fn set_scope_view(view: ScopeView, app_handle: tauri::AppHandle) {
    let state = app_handle.state::<AppState>();
    let preview = &state.preview;
    let changed = {
        let mut current = lock_recover(&preview.scope_view);
        let changed = *current != view;
        *current = view;
        changed
    };
    if !changed {
        return;
    }
    let job = lock_recover(&preview.scoped_frame)
        .as_ref()
        .map(ScopedFrame::again);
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
