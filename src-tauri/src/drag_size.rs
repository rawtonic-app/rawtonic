//! The size a Fit drag's frames render at (live quality "high"): the whole
//! preview, or a [`REDUCED`]th of it where the GPU needs longer for a whole
//! one than [`TOO_SLOW_MS`]. Decided by the measured time of the frames
//! themselves, so a fast GPU or a small window never shows a softer drag.
//!
//! One drag changes its size at most once, from whole to reduced, after
//! [`SLOW_IN_A_ROW`] slow frames; the next drag begins as the time of the
//! last whole frames says. After a reduced drag that is the settled frame's
//! time. A tone drag keeps the blur fields from before. A geometry drag
//! rebuilds them, so its times belong to a separate instance.
//!
//! Measured (BIGDRAG1, 2304 px, M5 Pro): 0.7 of the size takes half the GPU
//! time; a half of the size was visibly soft (SLIDEFAST2).

use crate::state::lock::lock_recover;
use std::sync::Mutex;
use std::time::Duration;

/// What a reduced drag divides the preview's size by.
pub const REDUCED: f32 = 1.4;

/// Keep small Fit previews whole. At this size geometry already met its
/// 13 frames/s target on the measuring Mac.
const GEOMETRY_FLOOR: u32 = 1536;

/// A whole frame slower than this keeps a drag below 50 frames a second.
const TOO_SLOW_MS: f32 = 20.0;

/// After reduced drags a whole frame has to be this fast for the next drag
/// to be whole again, so that drags do not alternate at the limit.
const FAST_AGAIN_MS: f32 = 18.0;

/// Slow frames in a row that reduce a drag begun at the whole size: a single
/// one is a hitch (a thumbnail, a compile), and a drag's first frame builds
/// what the others keep.
const SLOW_IN_A_ROW: u32 = 3;

/// Whether a drag of `recipe` may render smaller. A grain control shows its
/// grain at the size it settles, and a view of single pixels (clipping marks
/// and view, sharpening view, a colour range) must not lose a small highlight
/// to the averaging until the release.
pub fn may_reduce(grain_drag: bool, recipe: &serde_json::Value) -> bool {
    !grain_drag && rawtonic_engine::image_processing::view_value(recipe) == 0
}

/// A frame the display takes, as [`DragSize::finished`] gets it.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub interactive: bool,
    /// Rendered at 1/[`REDUCED`] of the preview's size.
    pub reduced: bool,
    /// The whole preview's long edge.
    pub preview_dim: u32,
}

#[derive(Default)]
pub struct DragSize(Mutex<State>);

#[derive(Default)]
struct State {
    dragging: bool,
    reduced: bool,
    /// The frames of this drag that finished, and how many of the last were
    /// slow.
    finished: u32,
    slow: u32,
    /// A whole frame's time and the preview's long edge it had.
    whole: Option<(f32, u32)>,
}

impl DragSize {
    /// The Crop panel changes the base itself. Build it smaller only
    /// during the drag, with the same speed test as for a tone slider.
    pub fn geometry_draft(&self, interactive: bool, preview_dim: u32) -> Option<u32> {
        let divisor = self.begin(interactive, preview_dim);
        let edge = ((preview_dim as f32 / divisor) as u32).max(GEOMETRY_FLOOR);
        (interactive && edge < preview_dim).then_some(edge)
    }

    /// What the next frame's preview size is divided by. A settled frame
    /// ends the drag and is told its size, for which the reduced input is
    /// kept.
    pub fn begin(&self, interactive: bool, preview_dim: u32) -> f32 {
        let mut state = lock_recover(&self.0);
        if interactive && !state.dragging {
            state.finished = 0;
            state.slow = 0;
            if let Some((ms, dim)) = state.whole {
                let edge = preview_dim as f32 / dim.max(1) as f32;
                let limit = if state.reduced {
                    FAST_AGAIN_MS
                } else {
                    TOO_SLOW_MS
                };
                state.reduced = ms * edge * edge > limit;
            }
        }
        state.dragging = interactive;
        if state.reduced { REDUCED } else { 1.0 }
    }

    /// Time to GPU completion for a tone frame or to submission for a
    /// geometry job (its warp already waits for the preceding GPU frame).
    pub fn finished(&self, frame: Frame, took: Duration) {
        let ms = took.as_secs_f32() * 1000.0;
        let mut state = lock_recover(&self.0);
        if !frame.interactive {
            // A whole drag measured itself.
            if state.reduced {
                state.whole = Some((ms, frame.preview_dim));
            }
            return;
        }
        state.finished += 1;
        if frame.reduced || state.finished == 1 {
            return;
        }
        state.slow = if ms > TOO_SLOW_MS { state.slow + 1 } else { 0 };
        // The last frames weigh most; a hitch counts as a slow frame only.
        let ms = ms.min(2.0 * TOO_SLOW_MS);
        let smoothed = match state.whole {
            Some((before, dim)) if dim == frame.preview_dim => before + 0.3 * (ms - before),
            _ => ms,
        };
        state.whole = Some((smoothed, frame.preview_dim));
        if state.slow >= SLOW_IN_A_ROW && state.dragging {
            state.reduced = true;
            state.whole = Some((ms, frame.preview_dim));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One drag of `frames` frames at the times a whole and a reduced frame
    /// take, then its settled frame: the divisors of its frames.
    fn drag(size: &DragSize, dim: u32, whole: f32, reduced: f32, frames: usize) -> Vec<f32> {
        let run = |interactive: bool| {
            let divisor = size.begin(interactive, dim);
            let small = interactive && divisor > 1.0;
            let frame = Frame {
                interactive,
                reduced: small,
                preview_dim: dim,
            };
            let ms = if small { reduced } else { whole };
            size.finished(frame, Duration::from_secs_f32(ms / 1000.0));
            divisor
        };
        let divisors = (0..frames).map(|_| run(true)).collect();
        run(false);
        divisors
    }

    #[test]
    fn views_of_single_pixels_and_grain_keep_their_size() {
        use serde_json::json;
        assert!(may_reduce(false, &json!({"exposure": 1.0})));
        assert!(!may_reduce(true, &json!({})));
        for view in [
            json!({"showClipping": true}),
            json!({"clippingView": "highlights"}),
            json!({"clippingView": "shadows"}),
            json!({"sharpenView": "mask"}),
        ] {
            assert!(!may_reduce(false, &view), "{view}");
        }
    }

    #[test]
    fn only_slow_geometry_jobs_reduce_the_base_and_only_until_release() {
        let preview = crate::state::preview::PreviewState::default();
        let size = &preview.geometry_drag_size;
        let run = |interactive, dim, ms| {
            let draft = size.geometry_draft(interactive, dim);
            size.finished(
                Frame {
                    interactive,
                    reduced: draft.is_some(),
                    preview_dim: dim,
                },
                Duration::from_millis(ms),
            );
            draft
        };
        for _ in 0..8 {
            assert_eq!(run(true, 2304, 12), None);
        }
        assert_eq!(run(false, 2304, 12), None);
        // First job and three consecutive slow ones. A fast draft must
        // never switch the base back before the gesture ends.
        for _ in 0..4 {
            assert_eq!(run(true, 2304, 120), None);
        }
        for _ in 0..8 {
            assert_eq!(run(true, 2304, 14), Some(1645));
        }
        assert_eq!(run(false, 2304, 120), None);
        assert_eq!(preview.drag_size.begin(true, 2304), 1.0);
        assert_eq!(run(true, 2304, 14), Some(1645));
        assert_eq!(run(false, 2304, 120), None);
        for _ in 0..8 {
            assert_eq!(run(true, 1536, 60), None);
        }
    }

    #[test]
    fn a_fast_gpu_never_reduces_a_drag() {
        let size = DragSize::default();
        for _ in 0..3 {
            assert!(drag(&size, 2304, 16.0, 9.0, 40).iter().all(|d| *d == 1.0));
        }
    }

    #[test]
    fn a_slow_drag_changes_its_size_once_and_the_next_begins_reduced() {
        let size = DragSize::default();
        let first = drag(&size, 2304, 32.0, 16.0, 40);
        assert_eq!(first[..4], [1.0; 4]);
        assert!(first[4..].iter().all(|d| *d == REDUCED), "{first:?}");
        for _ in 0..3 {
            assert!(
                drag(&size, 2304, 32.0, 16.0, 40)
                    .iter()
                    .all(|d| *d == REDUCED)
            );
        }
    }

    #[test]
    fn a_faster_recipe_or_window_is_whole_again_from_the_next_drag_on() {
        let size = DragSize::default();
        drag(&size, 2304, 32.0, 16.0, 10);
        // Another slider: this drag begins as the last one said and stays so.
        assert!(
            drag(&size, 2304, 14.0, 7.0, 40)
                .iter()
                .all(|d| *d == REDUCED)
        );
        assert!(drag(&size, 2304, 14.0, 7.0, 40).iter().all(|d| *d == 1.0));
        // A smaller window: a quarter of the pixels.
        drag(&size, 2304, 32.0, 16.0, 10);
        assert_eq!(size.begin(true, 1152), 1.0);
    }

    #[test]
    fn times_around_the_limit_do_not_alternate_between_drags() {
        let size = DragSize::default();
        drag(&size, 2304, 21.0, 11.0, 10);
        for _ in 0..4 {
            assert!(
                drag(&size, 2304, 19.0, 10.0, 10)
                    .iter()
                    .all(|d| *d == REDUCED)
            );
        }
    }

    #[test]
    fn single_slow_frames_do_not_reduce_a_drag() {
        let size = DragSize::default();
        for ms in [60.0, 12.0, 400.0, 12.0, 30.0, 30.0, 12.0] {
            assert_eq!(size.begin(true, 2304), 1.0);
            let frame = Frame {
                interactive: true,
                reduced: false,
                preview_dim: 2304,
            };
            size.finished(frame, Duration::from_secs_f32(ms / 1000.0));
        }
        assert_eq!(size.begin(true, 2304), 1.0);
    }
}
