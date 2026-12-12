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
/// developed with the baseline `baseline_ev`.
///
/// Inside the frames the rule changes, the share is
///
/// - 0.5,
/// - towards 0.65 on a frame of upper mid key (median over
///   `UPPER_MID_MEDIAN`),
/// - towards 0.75 where the lights reach white (95th percentile over
///   `NEAR_WHITE`) or deep shadows stand under weak lights (5th percentile
///   under `DEEP_SHADOWS`, 95th under `WEAK_LIGHTS`),
///
/// and it returns to `UNCHANGED` on a dark frame (median from `DARK_MEDIAN`
/// down to `DARK_UNCHANGED`), a bright one (median from `BRIGHT_MEDIAN` up
/// to `BRIGHT_UNCHANGED`) and one with little light in the mid tones and
/// above (85th percentile from `LIT_FROM` down to `UNLIT`: night scenes,
/// small lights).
///
/// Every border is a smooth transition, not a step: photographs of one
/// series, exposed or framed a little differently, would otherwise render
/// up to 11.6 L* apart in their bright half (EXHL4's series check, 25 of 64
/// photos more than 1 L* at ±0.3 EV or a tenth of the frame cut off). The
/// outer borders fade out away from the frames the rule changes, the three
/// inner ones are centred, `INNER_HALF_WIDTH` to either side. One
/// photograph still has one share, measured once on its decode, so it never
/// changes while its sliders move.
pub fn strength(key: ImageKey, spread: ImageSpread, baseline_ev: f32) -> f32 {
    let [p5, median, p85, p95] = levels(key, spread, baseline_ev);
    let applies = smoothstep(DARK_UNCHANGED, DARK_MEDIAN, median)
        * (1.0 - smoothstep(BRIGHT_MEDIAN, BRIGHT_UNCHANGED, median))
        * smoothstep(UNLIT, LIT_FROM, p85);
    let over = |border: f32, level: f32| {
        smoothstep(border - INNER_HALF_WIDTH, border + INNER_HALF_WIDTH, level)
    };
    let near_white = over(NEAR_WHITE, p95);
    let deep_under_weak = (1.0 - over(DEEP_SHADOWS, p5)) * (1.0 - over(WEAK_LIGHTS, p95));
    let upper_mid = 0.5 + 0.15 * over(UPPER_MID_MEDIAN, median);
    let inside = upper_mid + (0.75 - upper_mid) * near_white.max(deep_under_weak);
    UNCHANGED - applies * (UNCHANGED - inside)
}

/// 0 up to `from`, 1 from `to` on, with no slope at either end.
fn smoothstep(from: f32, to: f32, level: f32) -> f32 {
    let t = ((level - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// The inner levels and `BRIGHT_MEDIAN`, `LIT_FROM` are EXHL3B's, which read
// them on the default render through the base curve's inverse (−1.5, −2.5,
// −3, −0.25, −7 and −1.5 EV), taken back to scene EV through that render's
// black ramp (0.6 % with its toe: −7 EV rendered is −6.25 EV of the scene)
// and highlight roll-off (−0.25 EV rendered is the curve's white, 0 EV), so
// the decode's own percentiles tell the frames apart. Where the outer
// borders fade out to, and `DARK_MEDIAN` (EXHL3B's −4.5 EV rendered is
// −4.32), were chosen on FOSSCMP2's 41 fit photos with renders at forced
// shares: no photo red in the gate's measures, then the smallest jump
// between a photograph and its eight near copies, then the change measure
// (notes: benchmark-results/exhl4-2026-12-12, scan.py).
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

const DARK_MEDIAN: f32 = -4.5;
const DARK_UNCHANGED: f32 = -5.6;
const BRIGHT_MEDIAN: f32 = -1.48;
const BRIGHT_UNCHANGED: f32 = -0.6;
const UPPER_MID_MEDIAN: f32 = -2.46;
/// The level the 85th percentile reaches on a frame with enough light for
/// the rule (EXHL3B: at least 15 % of the frame over −3 EV rendered).
const LIT_FROM: f32 = -2.94;
const UNLIT: f32 = -3.44;
const NEAR_WHITE: f32 = 0.0;
const DEEP_SHADOWS: f32 = -6.25;
const WEAK_LIGHTS: f32 = -1.48;
const INNER_HALF_WIDTH: f32 = 0.3;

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

    fn near(share: f32, expected: f32) -> bool {
        (share - expected).abs() < 1e-5
    }

    #[test]
    fn away_from_the_borders_the_frame_sets_the_share() {
        // Mid key, lights below white, no deep shadows.
        assert!(near(of(-5.5, -3.2, -1.5, -1.0), 0.5));
        // Upper mid key.
        assert!(near(of(-5.0, -2.0, -1.2, -0.8), 0.65));
        // Lights at white, or deep shadows under weak lights.
        assert!(near(of(-5.5, -3.2, -1.0, 0.5), 0.75));
        assert!(near(of(-7.5, -3.5, -2.2, -1.9), 0.75));
        // Deep shadows under strong lights: not towards 0.75.
        assert!(near(of(-7.5, -3.5, -1.2, -0.8), 0.5));
    }

    #[test]
    fn dark_bright_and_unlit_frames_keep_all_of_the_pull() {
        assert_eq!(of(-9.0, -6.0, -2.0, -0.5), UNCHANGED);
        assert_eq!(of(-4.0, -0.5, -0.3, -0.1), UNCHANGED);
        // A night scene with small lights: little of it over −3 EV.
        assert_eq!(of(-8.0, -4.2, -3.6, -1.0), UNCHANGED);
        // Between a border and where it has faded out: a part of the rule.
        let fading = of(-8.0, -5.0, -2.0, -1.0);
        assert!(fading > 0.55 && fading < 0.95, "{fading}");
    }

    /// EXHL4's series check: photographs of one series differ by a fraction
    /// of an EV in every level, and must not fall apart. No step anywhere:
    /// 0.01 EV in any one level moves the share by less than 0.016 (the
    /// steepest border, 0.5 of share over the half EV from `LIT_FROM` to
    /// `UNLIT`, has a slope of 1.5 per EV; a step moved it by up to 0.5 at
    /// once), and the share stays between 0.5 and 1.
    #[test]
    fn the_share_has_no_steps() {
        let grid = |from: f32, to: f32| {
            let n = ((to - from) / 0.25).round() as i32;
            (0..=n).map(move |i| from + 0.25 * i as f32)
        };
        let mut steepest = 0.0f32;
        for p5 in grid(-9.0, -4.0) {
            for median in grid(-7.0, 0.0) {
                for p85 in grid(-4.5, 0.5) {
                    for p95 in grid(-3.0, 1.0) {
                        let here = of(p5, median, p85, p95);
                        assert!((0.5..=1.0).contains(&here), "{here}");
                        let d = 0.01;
                        for moved in [
                            of(p5 + d, median, p85, p95),
                            of(p5, median + d, p85, p95),
                            of(p5, median, p85 + d, p95),
                            of(p5, median, p85, p95 + d),
                        ] {
                            steepest = steepest.max((moved - here).abs());
                        }
                        // A whole frame exposed 0.3 EV more: every level
                        // moves, the share by a bounded part of its range
                        // (a step moved it by all of it, 0.5).
                        let brighter = of(p5 + 0.3, median + 0.3, p85 + 0.3, p95 + 0.3);
                        assert!(
                            (brighter - here).abs() < 0.45,
                            "{p5} {median} {p85} {p95}: {here} -> {brighter}"
                        );
                    }
                }
            }
        }
        assert!(steepest < 0.016, "steepest {steepest} per 0.01 EV");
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
        let (key, spread) = frame(-5.5, -3.2, -1.9, -1.6);
        assert!(near(strength(key, spread, 0.0), 0.5));
        // Brighter by the baseline: an upper mid key.
        assert!(near(strength(key, spread, 1.2), 0.65));
        // Darker by it: a dark frame.
        assert_eq!(strength(key, spread, -3.0), UNCHANGED);
    }
}
