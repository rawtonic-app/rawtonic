//! Lowered Highlights under raised Exposure.
//!
//! Camera Raw pulls its highlights less than our slider does once Exposure
//! is raised: at Exposure +2 with Highlights −100 our render's bright half
//! lay 5.8 to 9.3 L* under Camera Raw's (FOSSCMP2's 41 fit and 23 blind
//! photos). How much less depends on the photograph. `strength` is the share
//! of the slider's pull that is kept at Exposure +2 and beyond, read from
//! where the frame's light lies before Exposure (EXHL3B's rule; notes:
//! benchmark-results/exhl3b-2026-12-12, exhl4-2026-12-12). The shader fades
//! it in with Exposure (`exposure_highlights_weight`) and adds a shoulder
//! under white for the same pair of sliders (`exposure_highlights_shoulder`).

use crate::image_key::{ImageKey, ImageSpread};

/// The share kept on a frame the rule leaves alone.
pub const UNCHANGED: f32 = 1.0;

/// Scene EV (0 = the base curve's white) of the linear luminance `luma` of a
/// decode developed with the baseline `baseline_ev`.
fn scene_ev(luma: f32, baseline_ev: f32) -> f32 {
    luma.max(1e-9).log2() + baseline_ev
}

/// The frame's light before Exposure as the rule reads it: the scene EV of
/// its 5th, 50th, 85th and 95th percentile of luminance.
pub fn levels(key: ImageKey, spread: ImageSpread, baseline_ev: f32) -> [f32; 4] {
    [spread[0], key[2], spread[1], spread[2]].map(|luma| scene_ev(luma, baseline_ev))
}

/// The share of lowered Highlights' pull kept at Exposure +2 and beyond on
/// a frame with the image key `key` and spread `spread` (image_key.rs),
/// developed with the baseline `baseline_ev`. The first row that fits:
///
/// - `UNCHANGED` on a dark frame (median under `DARK_MEDIAN`), a bright one
///   (median over `BRIGHT_MEDIAN`) and one with little light in the mid
///   tones and above (85th percentile under `LIT_FROM`: night scenes, small
///   lights);
/// - 0.75 where the lights reach white (95th percentile over `NEAR_WHITE`)
///   or deep shadows stand under weak lights (5th percentile under
///   `DEEP_SHADOWS`, 95th under `WEAK_LIGHTS`);
/// - 0.65 on a frame of upper mid key (median over `UPPER_MID_MEDIAN`);
/// - 0.5 otherwise.
///
/// The rows are steps: a photograph has one share, measured once on its
/// decode, so it never changes while its sliders move.
pub fn strength(key: ImageKey, spread: ImageSpread, baseline_ev: f32) -> f32 {
    let [p5, median, p85, p95] = levels(key, spread, baseline_ev);
    if !(DARK_MEDIAN..=BRIGHT_MEDIAN).contains(&median) || p85 < LIT_FROM {
        UNCHANGED
    } else if p95 > NEAR_WHITE || (p5 < DEEP_SHADOWS && p95 < WEAK_LIGHTS) {
        0.75
    } else if median > UPPER_MID_MEDIAN {
        0.65
    } else {
        0.5
    }
}

// The levels are EXHL3B's, which read them on the default render through
// the base curve's inverse (−4.5, −1.5, −2.5, −3, −0.25, −7 and −1.5 EV),
// taken back to scene EV through that render's black ramp (0.6 % with its
// toe: −7 EV rendered is −6.25 EV of the scene, −4.5 is −4.32) and
// highlight roll-off (−0.25 EV rendered is the curve's white, 0 EV), so the
// decode's own percentiles tell the rows apart (EXHL4: 59 of the 64 photos
// fall into the row the study gave them, the other five lie on a border).
/// Whether `recipe` (a recipe's adjustments) raises Exposure and lowers
/// Highlights, each on the photo or on a layer: the recipes the rule can
/// change (the renderer decides per pixel, gpu `exposure_highlights`). Read
/// from the recipe alone, for what is kept by recipe (previews, thumbnails).
pub fn in_recipe(recipe: &serde_json::Value) -> bool {
    let layers = || {
        recipe["masks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|mask| &mask["adjustments"])
    };
    let any = |slider: &str, moved: fn(f64) -> bool| {
        std::iter::once(recipe)
            .chain(layers())
            .any(|adjustments| adjustments[slider].as_f64().is_some_and(moved))
    };
    any("exposure", |value| value > 0.0) && any("highlights", |value| value < 0.0)
}

const DARK_MEDIAN: f32 = -4.32;
const BRIGHT_MEDIAN: f32 = -1.48;
const UPPER_MID_MEDIAN: f32 = -2.46;
/// The level the 85th percentile reaches on a frame with enough light for
/// the rule (EXHL3B: at least 15 % of the frame over −3 EV rendered).
const LIT_FROM: f32 = -2.94;
const NEAR_WHITE: f32 = 0.0;
const DEEP_SHADOWS: f32 = -6.25;
const WEAK_LIGHTS: f32 = -1.48;

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame from the scene EV of its 5th, 50th, 85th and 95th percentile
    /// at baseline 0 (the key's other two percentiles do not enter).
    fn frame(p5: f32, median: f32, p85: f32, p95: f32) -> (ImageKey, ImageSpread) {
        let luma = |ev: f32| ev.exp2();
        (
            [luma(p5), luma(p95), luma(median)],
            [luma(p5), luma(p85), luma(p95)],
        )
    }

    fn of(p5: f32, median: f32, p85: f32, p95: f32) -> f32 {
        let (key, spread) = frame(p5, median, p85, p95);
        strength(key, spread, 0.0)
    }

    #[test]
    fn the_first_row_that_fits_sets_the_share() {
        // Mid key, lights below white, no deep shadows.
        assert_eq!(of(-6.0, -3.0, -1.5, -1.0), 0.5);
        // Upper mid key.
        assert_eq!(of(-5.0, -2.2, -1.2, -0.8), 0.65);
        // Lights at white, or deep shadows under weak lights.
        assert_eq!(of(-6.0, -3.0, -1.0, 0.1), 0.75);
        assert_eq!(of(-7.5, -3.5, -2.2, -1.8), 0.75);
        // Deep shadows under strong lights: not that row.
        assert_eq!(of(-7.5, -3.5, -1.2, -0.8), 0.5);
    }

    #[test]
    fn dark_bright_and_unlit_frames_keep_all_of_the_pull() {
        assert_eq!(of(-9.0, -5.0, -2.0, -0.5), UNCHANGED);
        assert_eq!(of(-4.0, -1.2, -0.5, -0.2), UNCHANGED);
        // A night scene with small lights: under 15 % of it over −3 EV.
        assert_eq!(of(-8.0, -4.2, -3.4, -1.0), UNCHANGED);
    }

    #[test]
    fn a_recipe_has_the_pair_on_the_photo_or_on_layers() {
        use serde_json::json;
        let layer = |adjustments: serde_json::Value| json!({"adjustments": adjustments});
        for recipe in [
            json!({"exposure": 0.3, "highlights": -10}),
            json!({"exposure": 0.3, "masks": [layer(json!({"highlights": -10}))]}),
            json!({"masks": [layer(json!({"exposure": 1.0})), layer(json!({"highlights": -5}))]}),
        ] {
            assert!(in_recipe(&recipe), "{recipe}");
        }
        for recipe in [
            json!({}),
            json!(null),
            json!({"exposure": 0.3}),
            json!({"highlights": -10}),
            json!({"exposure": -0.3, "highlights": -10}),
            json!({"exposure": 0.3, "highlights": 10, "masks": [layer(json!({"shadows": 20}))]}),
        ] {
            assert!(!in_recipe(&recipe), "{recipe}");
        }
    }

    #[test]
    fn the_baseline_moves_the_frame() {
        let (key, spread) = frame(-6.0, -3.0, -1.5, -1.0);
        assert_eq!(strength(key, spread, 0.0), 0.5);
        assert_eq!(strength(key, spread, 0.6), 0.65);
        assert_eq!(strength(key, spread, -1.6), UNCHANGED);
    }
}
