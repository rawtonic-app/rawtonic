//! Fast band-leakage guardrails without external references (GATECOMBO1).
//!
//! Each tone slider should move its target tonal range without pulling distant
//! non-target bands along (for example, Highlights -100 at Exposure +2 dragging
//! shadows and lower midtones down, or Contrast -50 at Exposure +2 lifting the
//! midtones because the pivot read pre-exposure levels).
//!
//! Limits are anchored to Adobe Camera Raw 19.0 renders across the 21 SLIDE1
//! photographs (20 diverse non-DNG validation RAWs plus one backlit indoor
//! portrait; notes: `benchmark-results/slide1-2026-12-15/REPORT.md`, section
//! "Input für GATECOMBO1", `analysis_phase1.json` and `analysis_phase2.json`).
//! - Off-band tone-slider rules (`LEAKAGE_RULES`, Highlights/Shadows/Whites/
//!   Blacks) add a safety margin above Camera Raw's 95th-percentile leakage so
//!   general scenes pass while broad cross-band spill fails immediately.
//! - Contrast rules (`ct-*`, `balanced_only: true`) enforce a stricter chosen
//!   midtone-pivot stability target (`<= 2.5 L*`) on a symmetric scene around
//!   L* 50 (on real asymmetric photos Camera Raw's median is 0.84-1.48 L* while
//!   p95 reaches 2.11-6.21 L*).
//! - Luminance-neutrality rules (`NEUTRAL_SLIDER_RULES`, Texture `<= 1.5 L*`,
//!   Saturation `<= 2.0 L*`) enforce chosen luminance-neutrality targets on our
//!   moderate-saturation synthetic scenes; across eligible SLIDE1 photos
//!   (photos with enough pixels in the given band), Camera Raw's per-band
//!   medians are <= 0.95 L*, while p95 across eligible SLIDE1 photos reaches
//!   3.31 L* (Texture +100 at +2 EV, `sh(15..35)`, 18 photos) and 5.03 L*
//!   (Saturation +100 at +2 EV, `hi(65..85)`, 21 photos).
//!
//! Scenes are three small synthetic linear-sRGB scenes (256 x 160, no private
//! photos, no external files) covering balanced, low-key backlit, and high-key
//! outdoor luminance distributions with fine texture and moderate colour
//! saturation. Each renders through the export path (`ReadbackShader::Export`,
//! 16-bit, Camera Raw look, `image_key` and `airlight` measured as on a real
//! decode).
//!
//! Known gaps where current `main` still misses a limit are listed in
//! `BAND_LEAKAGE_KNOWN` with their gap ID (for example `G02`). Known entries
//! report rather than block until the fix lands, act as a ratchet against
//! getting worse (5 % + 10 % of limit slack for cross-GPU rounding), and fail
//! with a reminder to drop the line once the check passes.
//!
//! Run:
//! `cargo test -p rawtonic-gpu --locked --lib -- --ignored --exact gpu_processing::preview_tests::slider_response::band_leakage::band_leakage_stays_within_camera_raw_bounds --nocapture`
//! Set `BAND_LEAKAGE_PRINT=1` to print every measured cell.

use super::*;

const BL_W: u32 = 256;
const BL_H: u32 = 160;
const MIN_BAND_PIXELS: usize = 128;

/// Non-target tonal band defined on the exposure-matched baseline's CIE L*.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ToneBand {
    /// `L* < 30` (shadows).
    Below30,
    /// `L* < 50` (shadows and lower midtones).
    Below50,
    /// `35 <= L* < 65` (midtones, around the L* 50 contrast pivot).
    Mid35To65,
    /// `L* >= 70` (highlights).
    Above70,
    /// One of the five standard SLIDE1 bands (`[lo, hi)`).
    Range {
        name: &'static str,
        lo: f64,
        hi: f64,
    },
}

impl ToneBand {
    fn name(self) -> &'static str {
        match self {
            Self::Below30 => "L*<30",
            Self::Below50 => "L*<50",
            Self::Mid35To65 => "L*35..65",
            Self::Above70 => "L*>=70",
            Self::Range { name, .. } => name,
        }
    }

    fn contains(self, lstar: f64) -> bool {
        match self {
            Self::Below30 => lstar < 30.0,
            Self::Below50 => lstar < 50.0,
            Self::Mid35To65 => (35.0..65.0).contains(&lstar),
            Self::Above70 => lstar >= 70.0,
            Self::Range { lo, hi, .. } => lstar >= lo && lstar < hi,
        }
    }
}

const FIVE_BANDS: [ToneBand; 5] = [
    ToneBand::Range {
        name: "deep_sh(0..15)",
        lo: 0.0,
        hi: 15.0,
    },
    ToneBand::Range {
        name: "sh(15..35)",
        lo: 15.0,
        hi: 35.0,
    },
    ToneBand::Range {
        name: "mid(35..65)",
        lo: 35.0,
        hi: 65.0,
    },
    ToneBand::Range {
        name: "hi(65..85)",
        lo: 65.0,
        hi: 85.0,
    },
    ToneBand::Range {
        name: "near_w(>=85)",
        lo: 85.0,
        hi: 101.0,
    },
];

/// One band-leakage limit derived from Camera Raw 19.0 (SLIDE1, 21 photos).
struct LeakageRule {
    id: &'static str,
    exposure: f64,
    slider: &'static str,
    amount: f64,
    band: ToneBand,
    /// Maximum allowed `|mean(L*(edit) - L*(exp_base))|` in `band`.
    limit_lstar: f64,
    /// When `true`, only evaluated on scenes whose midtones are balanced around
    /// L* 50 (`balanced_scene`), because Contrast tilts asymmetric midtone
    /// histograms even in Camera Raw.
    balanced_only: bool,
    /// Source measurement on Camera Raw 19.0 (SLIDE1).
    cr_source: &'static str,
}

const LEAKAGE_RULES: &[LeakageRule] = &[
    LeakageRule {
        id: "hl-100@e0",
        exposure: 0.0,
        slider: "highlights",
        amount: -100.0,
        band: ToneBand::Below30,
        limit_lstar: 3.0,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 2.38 L* (SLIDE1 21 photos, e0_hl_m100 below30)",
    },
    LeakageRule {
        id: "hl-100@e+2",
        exposure: 2.0,
        slider: "highlights",
        amount: -100.0,
        band: ToneBand::Below50,
        limit_lstar: 4.0,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 3.05 L* (SLIDE1 21 photos, ep2_hl_m100 below50)",
    },
    LeakageRule {
        id: "hl+100@e+2",
        exposure: 2.0,
        slider: "highlights",
        amount: 100.0,
        band: ToneBand::Below50,
        limit_lstar: 4.0,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 3.42 L* (SLIDE1 21 photos, ep2_hl_p100 below50)",
    },
    LeakageRule {
        id: "hl-100@e-2",
        exposure: -2.0,
        slider: "highlights",
        amount: -100.0,
        band: ToneBand::Below30,
        limit_lstar: 4.0,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 3.06 L* (SLIDE1 21 photos, em2_hl_m100 below30)",
    },
    LeakageRule {
        id: "sh+100@e0",
        exposure: 0.0,
        slider: "shadows",
        amount: 100.0,
        band: ToneBand::Above70,
        limit_lstar: 2.5,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 1.69 L* (SLIDE1 21 photos, e0_sh_p100 above70)",
    },
    LeakageRule {
        id: "sh-100@e0",
        exposure: 0.0,
        slider: "shadows",
        amount: -100.0,
        band: ToneBand::Above70,
        limit_lstar: 2.5,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 1.80 L* (SLIDE1 21 photos, e0_sh_m100 above70)",
    },
    LeakageRule {
        id: "sh+100@e-2",
        exposure: -2.0,
        slider: "shadows",
        amount: 100.0,
        band: ToneBand::Above70,
        limit_lstar: 2.0,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 1.08 L* (SLIDE1 21 photos, em2_sh_p100 above70)",
    },
    LeakageRule {
        id: "sh-100@e-2",
        exposure: -2.0,
        slider: "shadows",
        amount: -100.0,
        band: ToneBand::Above70,
        limit_lstar: 2.0,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 1.08 L* (SLIDE1 21 photos, em2_sh_m100 above70)",
    },
    LeakageRule {
        id: "wh-100@e0",
        exposure: 0.0,
        slider: "whites",
        amount: -100.0,
        band: ToneBand::Below30,
        limit_lstar: 1.5,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 0.85 L* (SLIDE1 21 photos, e0_wh_m100 below30)",
    },
    LeakageRule {
        id: "wh-100@e+2",
        exposure: 2.0,
        slider: "whites",
        amount: -100.0,
        band: ToneBand::Below30,
        limit_lstar: 1.5,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 1.01 L* (SLIDE1 21 photos, ep2_wh_m100 below30)",
    },
    LeakageRule {
        id: "bl+50@e0",
        exposure: 0.0,
        slider: "blacks",
        amount: 50.0,
        band: ToneBand::Above70,
        limit_lstar: 2.5,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 1.34 L* (SLIDE1 21 photos, e0_bl_p50 above70)",
    },
    LeakageRule {
        id: "bl+50@e+2",
        exposure: 2.0,
        slider: "blacks",
        amount: 50.0,
        band: ToneBand::Above70,
        limit_lstar: 3.5,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 1.51 L* (SLIDE1 21 photos, ep2_bl_p50 above70; ep2_bl_p100 3.24)",
    },
    LeakageRule {
        id: "bl+100@e+2",
        exposure: 2.0,
        slider: "blacks",
        amount: 100.0,
        band: ToneBand::Above70,
        limit_lstar: 4.0,
        balanced_only: false,
        cr_source: "CR 19.0 p95 = 3.24 L* (SLIDE1 21 photos, ep2_bl_p100 above70)",
    },
    LeakageRule {
        id: "ct-50@e0",
        exposure: 0.0,
        slider: "contrast",
        amount: -50.0,
        band: ToneBand::Mid35To65,
        limit_lstar: 2.5,
        balanced_only: true,
        cr_source: "chosen balanced-scene target <= 2.5 L*; CR 19.0 med = 1.10, p95 = 2.11 L* (SLIDE1 21 photos, e0_ct_m50 mid)",
    },
    LeakageRule {
        id: "ct-50@e+2",
        exposure: 2.0,
        slider: "contrast",
        amount: -50.0,
        band: ToneBand::Mid35To65,
        limit_lstar: 2.5,
        balanced_only: true,
        cr_source: "chosen balanced-scene target <= 2.5 L*; CR 19.0 med = 0.84, p95 = 3.39 L* (SLIDE1 21 photos, ep2_ct_m50 mid)",
    },
    LeakageRule {
        id: "ct-100@e+2",
        exposure: 2.0,
        slider: "contrast",
        amount: -100.0,
        band: ToneBand::Mid35To65,
        limit_lstar: 2.5,
        balanced_only: true,
        cr_source: "chosen balanced-scene target <= 2.5 L*; CR 19.0 med = 1.48, p95 = 6.21 L* (SLIDE1 21 photos, ep2_ct_m100 mid)",
    },
];

/// Luminance-neutrality targets for Texture and Saturation: chosen synthetic
/// bounds (stricter than Camera Raw's p95 across eligible SLIDE1 photos)
/// asserting that mean L* stays stable across all five tonal bands on our
/// moderate-saturation synthetic scenes.
struct NeutralSliderRule {
    id: &'static str,
    exposure: f64,
    slider: &'static str,
    amount: f64,
    limit_lstar: f64,
    cr_source: &'static str,
}

const NEUTRAL_SLIDER_RULES: &[NeutralSliderRule] = &[
    NeutralSliderRule {
        id: "tx+100@e0",
        exposure: 0.0,
        slider: "structure",
        amount: 100.0,
        limit_lstar: 1.5,
        cr_source: "chosen target <= 1.5 L*; CR 19.0 max-band med = 0.54, p95 = 1.48 L* in deep_sh (SLIDE1 21 photos, e0_tx_p100)",
    },
    NeutralSliderRule {
        id: "tx-100@e0",
        exposure: 0.0,
        slider: "structure",
        amount: -100.0,
        limit_lstar: 1.5,
        cr_source: "chosen target <= 1.5 L*; CR 19.0 max-band med = 0.43, p95 = 1.15 L* in hi (SLIDE1 21 photos, e0_tx_m100)",
    },
    NeutralSliderRule {
        id: "tx+100@e+2",
        exposure: 2.0,
        slider: "structure",
        amount: 100.0,
        limit_lstar: 1.5,
        cr_source: "chosen target <= 1.5 L*; CR 19.0 max-band med = 0.76, p95 = 3.31 L* in sh(15..35) (SLIDE1 21 photos, ep2_tx_p100)",
    },
    NeutralSliderRule {
        id: "tx-100@e+2",
        exposure: 2.0,
        slider: "structure",
        amount: -100.0,
        limit_lstar: 1.5,
        cr_source: "chosen target <= 1.5 L*; CR 19.0 max-band med = 0.91, p95 = 2.61 L* in sh(15..35) (SLIDE1 21 photos, ep2_tx_m100)",
    },
    NeutralSliderRule {
        id: "sa+100@e0",
        exposure: 0.0,
        slider: "saturation",
        amount: 100.0,
        limit_lstar: 2.0,
        cr_source: "chosen target <= 2.0 L*; CR 19.0 max-band med = 0.48, p95 = 2.53 L* in hi(65..85) (SLIDE1 21 photos, e0_sa_p100)",
    },
    NeutralSliderRule {
        id: "sa-100@e0",
        exposure: 0.0,
        slider: "saturation",
        amount: -100.0,
        limit_lstar: 2.0,
        cr_source: "chosen target <= 2.0 L*; CR 19.0 max-band med = 0.31, p95 = 1.26 L* in hi(65..85) (SLIDE1 21 photos, e0_sa_m100)",
    },
    NeutralSliderRule {
        id: "sa+100@e+2",
        exposure: 2.0,
        slider: "saturation",
        amount: 100.0,
        limit_lstar: 2.0,
        cr_source: "chosen target <= 2.0 L*; CR 19.0 max-band med = 0.95, p95 = 5.03 L* in hi(65..85) (SLIDE1 21 photos, ep2_sa_p100)",
    },
    NeutralSliderRule {
        id: "sa-100@e+2",
        exposure: 2.0,
        slider: "saturation",
        amount: -100.0,
        limit_lstar: 2.0,
        cr_source: "chosen target <= 2.0 L*; CR 19.0 max-band med = 0.46, p95 = 2.83 L* in hi(65..85) (SLIDE1 21 photos, ep2_sa_m100)",
    },
];

/// Exposure monotonicity: raising Exposure must not darken any non-clipped band,
/// and lowering Exposure must not brighten any non-black band (CR 19.0: 0.00 L*
/// opposite-direction drift across all 21 SLIDE1 photos).
const EXPOSURE_OPPOSITE_LIMIT: f64 = 0.5;

/// Known gaps on current `main` (gap ID, rule ID, scene name, band name,
/// recorded |dL*|). Entries here report rather than block until the fix lands,
/// while acting as a ratchet against getting worse (5 % + 0.1 * limit slack).
/// Once a fix makes a recorded entry pass below `limit`, drop its line here.
///
/// - `G02` (`ct-100@e+2` on `balanced_scene`, `L*35..65`): TONEPOST1 (PR #1579)
///   brought Contrast -100 at Exposure +2 down from ~14.6 L* to ~+3.14 L* on a
///   balanced ramp (residual ~+2 L* midtone drift remains an open G02 follow-up;
///   notes: `benchmark-results/tonepost1-2026-12-16/REPORT.md`).
#[allow(clippy::approx_constant)] // measured L* shift, not pi
const BAND_LEAKAGE_KNOWN: &[(&str, &str, &str, &str, f64)] =
    &[("G02", "ct-100@e+2", "balanced_scene", "L*35..65", 3.14)];

#[derive(Clone, Debug, PartialEq)]
enum Verdict {
    Pass,
    KnownGap {
        gap_id: &'static str,
        recorded: f64,
    },
    KnownNowPasses {
        gap_id: &'static str,
        recorded: f64,
    },
    RegressedKnown {
        gap_id: &'static str,
        recorded: f64,
        ceiling: f64,
    },
    Fail,
}

fn evaluate_check(
    known: &[(&'static str, &'static str, &'static str, &'static str, f64)],
    rule_id: &str,
    scene: &str,
    band: &str,
    value: f64,
    limit: f64,
) -> Verdict {
    let entry = known
        .iter()
        .find(|(_, r, s, b, _)| *r == rule_id && *s == scene && *b == band);
    match entry {
        Some(&(gap_id, _, _, _, recorded)) => {
            let ceiling = recorded * 1.05 + 0.1 * limit;
            if value <= limit {
                Verdict::KnownNowPasses { gap_id, recorded }
            } else if value > ceiling {
                Verdict::RegressedKnown {
                    gap_id,
                    recorded,
                    ceiling,
                }
            } else {
                Verdict::KnownGap { gap_id, recorded }
            }
        }
        None if value > limit => Verdict::Fail,
        None => Verdict::Pass,
    }
}

/// Mean signed `L*(edit) - L*(base)` over pixels whose baseline `L*` falls in
/// `band`. Returns `None` if fewer than `MIN_BAND_PIXELS` pixels fall in the
/// band.
fn band_mean_delta_l(base_l: &[f64], edit_l: &[f64], band: ToneBand) -> Option<(f64, usize)> {
    assert_eq!(base_l.len(), edit_l.len());
    let (mut sum, mut count) = (0.0_f64, 0usize);
    for (&b, &e) in base_l.iter().zip(edit_l) {
        if band.contains(b) {
            sum += e - b;
            count += 1;
        }
    }
    (count >= MIN_BAND_PIXELS).then_some((sum / count as f64, count))
}

/// Worst opposite-direction band shift for an Exposure step (`sign > 0` expects
/// `dL* >= 0`; `sign < 0` expects `dL* <= 0`). Returns `(worst_opposite_lstar,
/// worst_band_name)`.
fn exposure_opposite_drift(base_l: &[f64], edit_l: &[f64], sign: f64) -> (f64, &'static str) {
    let mut worst = 0.0_f64;
    let mut worst_band = "none";
    for band in FIVE_BANDS {
        let Some((mean_dl, _)) = band_mean_delta_l(base_l, edit_l, band) else {
            continue;
        };
        let opposite = (-sign * mean_dl).max(0.0);
        if opposite > worst {
            worst = opposite;
            worst_band = band.name();
        }
    }
    (worst, worst_band)
}

/// Deterministic small scene in linear sRGB (`BL_W x BL_H`).
struct SyntheticScene {
    name: &'static str,
    balanced_mids: bool,
    image: DynamicImage,
    hash: u64,
    key: Option<[f32; 3]>,
    airlight: Option<f32>,
}

fn make_scene(
    name: &'static str,
    balanced_mids: bool,
    hash: u64,
    pixel: impl Fn(u32, u32) -> [f32; 3],
) -> SyntheticScene {
    let mut buf = ImageBuffer::new(BL_W, BL_H);
    for y in 0..BL_H {
        for x in 0..BL_W {
            buf.put_pixel(x, y, image::Rgb(pixel(x, y)));
        }
    }
    let image = DynamicImage::ImageRgb32F(buf);
    let key = rawtonic_rawdecode::image_key::measure(&image);
    let airlight = rawtonic_rawdecode::airlight::measure(&image);
    SyntheticScene {
        name,
        balanced_mids,
        image,
        hash,
        key,
        airlight,
    }
}

/// Apply mild hue tint to linear luminance `y` (keeps luminance close to `y`).
fn tinted(y: f32, r_mul: f32, g_mul: f32, b_mul: f32) -> [f32; 3] {
    let norm = 0.2126 * r_mul + 0.7152 * g_mul + 0.0722 * b_mul;
    [y * r_mul / norm, y * g_mul / norm, y * b_mul / norm]
}

fn synthetic_scenes() -> Vec<SyntheticScene> {
    // 1. Balanced full-range scene: continuous log-EV ramp from -8.0 to +1.5 EV
    // with subtle texture in the top half and moderate colour saturation patches
    // in the bottom half.
    let balanced = make_scene("balanced_scene", true, 0xB4AD_0001, |x, y| {
        let t = x as f32 / (BL_W - 1) as f32;
        let ev = -8.0 + 9.5 * t;
        let tex = if y < BL_H / 2 {
            0.08 * ((x as f32 * 0.7).sin() * (y as f32 * 0.7).cos())
        } else {
            0.0
        };
        let lum = (ev + tex).exp2();
        if y >= BL_H / 2 {
            match (y - BL_H / 2) / 20 {
                0 => tinted(lum, 1.35, 0.88, 0.80), // warm skin/brick
                1 => tinted(lum, 0.85, 1.25, 0.82), // foliage green
                2 => tinted(lum, 0.78, 0.92, 1.45), // sky blue
                _ => [lum, lum, lum],
            }
        } else {
            [lum, lum, lum]
        }
    });

    // 2. Low-key backlit interior with a bright window (75% shadows/midtones,
    // 25% bright sunlit window): matches the backlit scene class where
    // Exposure +2 / Highlights -100 previously darkened L* < 50.
    let dark_window = make_scene("dark_with_window", false, 0xB4AD_0002, |x, y| {
        let in_window = x >= BL_W * 3 / 4;
        let ev = if in_window {
            let t = (x - BL_W * 3 / 4) as f32 / (BL_W / 4 - 1).max(1) as f32;
            -0.5 + 2.5 * t
        } else {
            let t = x as f32 / (BL_W * 3 / 4 - 1).max(1) as f32;
            -7.5 + 5.5 * t
        };
        let tex = 0.06 * ((x as f32 * 0.5).sin() * (y as f32 * 0.5).cos());
        let lum = (ev + tex).exp2();
        if in_window {
            tinted(lum, 1.05, 1.02, 0.92)
        } else if y < BL_H / 2 {
            tinted(lum, 1.20, 0.96, 0.84)
        } else {
            [lum, lum, lum]
        }
    });

    // 3. High-key bright outdoor scene (60% bright sky/highlights, 25% midtones,
    // 15% deep shadows).
    let bright_outdoor = make_scene("bright_outdoor", false, 0xB4AD_0003, |x, y| {
        let u = x as f32 / (BL_W - 1) as f32;
        let ev = if u < 0.15 {
            -6.5 + 3.0 * (u / 0.15)
        } else if u < 0.40 {
            -3.5 + 2.2 * ((u - 0.15) / 0.25)
        } else {
            -1.3 + 2.8 * ((u - 0.40) / 0.60)
        };
        let tex = 0.06 * ((x as f32 * 0.6).cos() * (y as f32 * 0.6).sin());
        let lum = (ev + tex).exp2();
        if u >= 0.40 {
            tinted(lum, 0.88, 0.98, 1.20) // bright sky
        } else if u >= 0.15 {
            tinted(lum, 0.90, 1.18, 0.85) // foliage
        } else {
            [lum, lum, lum]
        }
    });

    vec![balanced, dark_window, bright_outdoor]
}

fn render_scene_lstar(
    context: &GpuContext,
    slot: &GpuProcessorSlot,
    scene: &SyntheticScene,
    recipe: &Value,
) -> Vec<f64> {
    let mut adjustments = get_all_adjustments_from_json(recipe, true, None);
    camera_raw_look().apply(&mut adjustments.global);
    assert_eq!(adjustments.global.tonemapper_mode, 3, "Camera Raw look");
    let [low, high, median] = scene.key.unwrap_or([0.0; 3]);
    adjustments.global.image_key = high;
    adjustments.global.image_key_low = low;
    adjustments.global.image_key_median = median;
    adjustments.global.airlight = scene.airlight.unwrap_or(0.0);
    let output = process_and_get_dynamic_image_inner(
        context,
        slot,
        &Mutex::new(None),
        RenderSource::Image {
            image: &scene.image,
            transform_hash: scene.hash,
        },
        RenderRequest {
            adjustments,
            mask_bitmaps: &[],
            lut: None,
            roi: None,
        },
        "band_leakage_test",
        RenderOutputPrecision::SixteenBit,
        false,
        None,
        None,
        ReadbackShader::Export,
    )
    .unwrap();
    assert_eq!((output.width(), output.height()), (BL_W, BL_H));
    output
        .to_rgb32f()
        .pixels()
        .map(|p| srgb_to_lab(p.0)[0])
        .collect()
}

fn with_overrides(base: &Value, overrides: &Value) -> Value {
    let mut recipe = base.clone();
    for (k, v) in overrides.as_object().unwrap() {
        recipe[k] = v.clone();
    }
    recipe
}

/// Band-leakage guardrails on three synthetic scenes through the export shader
/// (GATECOMBO1). Run by `scripts/artefact_gate.sh` in `scripts/check.sh` and CI.
#[test]
#[ignore = "requires a GPU (or software Vulkan in CI); fast synthetic band-leakage gate (GATECOMBO1)"]
fn band_leakage_stays_within_camera_raw_bounds() {
    let context = context();
    let slot = GpuProcessorSlot::new(None);
    let base_recipe = base_recipe();
    let print_all = std::env::var("BAND_LEAKAGE_PRINT").is_ok();
    let scenes = synthetic_scenes();

    let mut failures = Vec::new();
    let mut known_reports = Vec::new();
    let mut checked = 0usize;

    for scene in &scenes {
        let base_e0 = render_scene_lstar(&context, &slot, scene, &base_recipe);
        let base_ep2 = render_scene_lstar(
            &context,
            &slot,
            scene,
            &with_overrides(&base_recipe, &json!({ "exposure": 2.0 })),
        );
        let base_em2 = render_scene_lstar(
            &context,
            &slot,
            scene,
            &with_overrides(&base_recipe, &json!({ "exposure": -2.0 })),
        );

        let base_for = |exposure: f64| -> &[f64] {
            if (exposure - 2.0).abs() < 1e-6 {
                &base_ep2
            } else if (exposure + 2.0).abs() < 1e-6 {
                &base_em2
            } else {
                &base_e0
            }
        };

        // 1. Exposure monotonicity checks (no opposite-direction band drift).
        for (rule_id, edit_l, sign) in [
            ("exp+2_mono", &base_ep2, 1.0_f64),
            ("exp-2_mono", &base_em2, -1.0_f64),
        ] {
            let (drift, band_name) = exposure_opposite_drift(&base_e0, edit_l, sign);
            checked += 1;
            if print_all {
                println!(
                    "{:<18} {:<14} {:<15} opposite={:.3} L* (limit <= {:.2})",
                    scene.name, rule_id, band_name, drift, EXPOSURE_OPPOSITE_LIMIT
                );
            }
            if drift > EXPOSURE_OPPOSITE_LIMIT {
                failures.push(format!(
                    "{} {} ({}): opposite-direction Exposure drift {:.2} L* > {:.2} L* (CR 19.0: 0.00 L*)",
                    scene.name, rule_id, band_name, drift, EXPOSURE_OPPOSITE_LIMIT
                ));
            }
        }

        // 2. Tone-slider non-target band-leakage rules.
        for rule in LEAKAGE_RULES {
            if rule.balanced_only && !scene.balanced_mids {
                continue;
            }
            let recipe = with_overrides(
                &base_recipe,
                &json!({ "exposure": rule.exposure, rule.slider: rule.amount }),
            );
            let edit_l = render_scene_lstar(&context, &slot, scene, &recipe);
            let Some((mean_dl, count)) =
                band_mean_delta_l(base_for(rule.exposure), &edit_l, rule.band)
            else {
                continue;
            };
            let mag = mean_dl.abs();
            checked += 1;
            let verdict = evaluate_check(
                BAND_LEAKAGE_KNOWN,
                rule.id,
                scene.name,
                rule.band.name(),
                mag,
                rule.limit_lstar,
            );
            if print_all {
                println!(
                    "{:<18} {:<14} {:<15} dL={:+6.2} (|dL|={:5.2}, limit {:4.2}, n={}) {:?}",
                    scene.name,
                    rule.id,
                    rule.band.name(),
                    mean_dl,
                    mag,
                    rule.limit_lstar,
                    count,
                    verdict
                );
            }
            match verdict {
                Verdict::Pass => {}
                Verdict::KnownGap { gap_id, recorded } => {
                    known_reports.push(format!(
                        "known gap [{gap_id}] {} {} ({}): dL={mean_dl:+.2} L* (limit <= {:.2}; recorded {:.2}; {})",
                        scene.name, rule.id, rule.band.name(), rule.limit_lstar, recorded, rule.cr_source
                    ));
                }
                Verdict::KnownNowPasses { gap_id, recorded } => {
                    failures.push(format!(
                        "{} {} ({}): now passes (dL={mean_dl:+.2}, limit <= {:.2}); drop known gap [{gap_id}] (recorded {:.2})",
                        scene.name, rule.id, rule.band.name(), rule.limit_lstar, recorded
                    ));
                }
                Verdict::RegressedKnown {
                    gap_id,
                    recorded,
                    ceiling,
                } => {
                    failures.push(format!(
                        "{} {} ({}): regressed beyond known gap [{gap_id}]: |dL|={mag:.2} > ceiling {ceiling:.2} (recorded {recorded:.2}, limit <= {:.2}; {})",
                        scene.name, rule.id, rule.band.name(), rule.limit_lstar, rule.cr_source
                    ));
                }
                Verdict::Fail => {
                    failures.push(format!(
                        "{} {} ({}): dL={mean_dl:+.2} L* exceeds limit {:.2} L* ({})",
                        scene.name,
                        rule.id,
                        rule.band.name(),
                        rule.limit_lstar,
                        rule.cr_source
                    ));
                }
            }
        }

        // 3. Luminance-neutral sliders (Texture and Saturation) across all 5 bands.
        for rule in NEUTRAL_SLIDER_RULES {
            let recipe = with_overrides(
                &base_recipe,
                &json!({ "exposure": rule.exposure, rule.slider: rule.amount }),
            );
            let edit_l = render_scene_lstar(&context, &slot, scene, &recipe);
            for band in FIVE_BANDS {
                let Some((mean_dl, count)) =
                    band_mean_delta_l(base_for(rule.exposure), &edit_l, band)
                else {
                    continue;
                };
                let mag = mean_dl.abs();
                checked += 1;
                let verdict = evaluate_check(
                    BAND_LEAKAGE_KNOWN,
                    rule.id,
                    scene.name,
                    band.name(),
                    mag,
                    rule.limit_lstar,
                );
                if print_all {
                    println!(
                        "{:<18} {:<14} {:<15} dL={:+6.2} (|dL|={:5.2}, limit {:4.2}, n={}) {:?}",
                        scene.name,
                        rule.id,
                        band.name(),
                        mean_dl,
                        mag,
                        rule.limit_lstar,
                        count,
                        verdict
                    );
                }
                match verdict {
                    Verdict::Pass => {}
                    Verdict::KnownGap { gap_id, recorded } => {
                        known_reports.push(format!(
                            "known gap [{gap_id}] {} {} ({}): dL={mean_dl:+.2} L* (limit <= {:.2}; recorded {:.2}; {})",
                            scene.name, rule.id, band.name(), rule.limit_lstar, recorded, rule.cr_source
                        ));
                    }
                    Verdict::KnownNowPasses { gap_id, recorded } => {
                        failures.push(format!(
                            "{} {} ({}): now passes (dL={mean_dl:+.2}, limit <= {:.2}); drop known gap [{gap_id}] (recorded {:.2})",
                            scene.name, rule.id, band.name(), rule.limit_lstar, recorded
                        ));
                    }
                    Verdict::RegressedKnown {
                        gap_id,
                        recorded,
                        ceiling,
                    } => {
                        failures.push(format!(
                            "{} {} ({}): regressed beyond known gap [{gap_id}]: |dL|={mag:.2} > ceiling {ceiling:.2} (recorded {recorded:.2}, limit <= {:.2}; {})",
                            scene.name, rule.id, band.name(), rule.limit_lstar, rule.cr_source
                        ));
                    }
                    Verdict::Fail => {
                        failures.push(format!(
                            "{} {} ({}): dL={mean_dl:+.2} L* exceeds limit {:.2} L* ({})",
                            scene.name,
                            rule.id,
                            band.name(),
                            rule.limit_lstar,
                            rule.cr_source
                        ));
                    }
                }
            }
        }
    }

    assert!(
        checked >= 100,
        "expected full band-leakage matrix, only checked {checked} cells"
    );
    for line in &known_reports {
        eprintln!("band_leakage: {line}");
    }
    assert!(
        failures.is_empty(),
        "{} band-leakage check(s) failed ({} known gaps reported):\n{}",
        failures.len(),
        known_reports.len(),
        failures.join("\n")
    );
}

// ---- CPU unit tests (run in every `scripts/check.sh` without a GPU) -------

#[test]
fn band_leakage_metric_catches_non_target_spill_and_ignores_target_band() {
    // 500 shadow pixels (L* = 20) and 500 highlight pixels (L* = 85).
    let mut base = vec![20.0; 500];
    base.extend(vec![85.0; 500]);

    // Clean highlight pull: shadows move 0.5 L*, highlights pull -18 L*.
    let mut clean = vec![19.5; 500];
    clean.extend(vec![67.0; 500]);
    let (dl_clean, n_clean) = band_mean_delta_l(&base, &clean, ToneBand::Below30).unwrap();
    assert_eq!(n_clean, 500);
    assert!((dl_clean + 0.5).abs() < 1e-9);
    assert_eq!(
        evaluate_check(&[], "hl-100@e0", "s", "L*<30", dl_clean.abs(), 3.0),
        Verdict::Pass
    );

    // Leaking highlight pull: shadows pulled -8.5 L* (fails 3.0 L* limit).
    let mut leaky = vec![11.5; 500];
    leaky.extend(vec![65.0; 500]);
    let (dl_leaky, _) = band_mean_delta_l(&base, &leaky, ToneBand::Below30).unwrap();
    assert!((dl_leaky + 8.5).abs() < 1e-9);
    assert_eq!(
        evaluate_check(&[], "hl-100@e0", "s", "L*<30", dl_leaky.abs(), 3.0),
        Verdict::Fail
    );
}

#[test]
fn band_leakage_known_gap_ratchet_reports_and_blocks_regressions() {
    let known = &[("G02", "hl-100@e+2", "dark_with_window", "L*<50", 6.0)];
    // Within recorded + slack (6.0 * 1.05 + 0.4 = 6.7): reported as known gap, non-blocking.
    assert_eq!(
        evaluate_check(known, "hl-100@e+2", "dark_with_window", "L*<50", 6.2, 4.0),
        Verdict::KnownGap {
            gap_id: "G02",
            recorded: 6.0,
        }
    );
    // Worse than recorded + slack: fails.
    assert!(matches!(
        evaluate_check(known, "hl-100@e+2", "dark_with_window", "L*<50", 6.8, 4.0),
        Verdict::RegressedKnown { gap_id: "G02", .. }
    ));
    // Fixed below limit: asks to drop the known-gap entry.
    assert_eq!(
        evaluate_check(known, "hl-100@e+2", "dark_with_window", "L*<50", 2.5, 4.0),
        Verdict::KnownNowPasses {
            gap_id: "G02",
            recorded: 6.0,
        }
    );
}

#[test]
fn band_leakage_exposure_monotonicity_detects_reversal() {
    let mut base = vec![20.0; 200];
    base.extend(vec![50.0; 200]);
    base.extend(vec![80.0; 200]);

    let mut monotonic = vec![35.0; 200];
    monotonic.extend(vec![70.0; 200]);
    monotonic.extend(vec![92.0; 200]);
    assert_eq!(exposure_opposite_drift(&base, &monotonic, 1.0).0, 0.0);

    let mut reversed = monotonic.clone();
    for v in &mut reversed[200..400] {
        *v = 47.0; // darkened by 3 L* under positive Exposure
    }
    let (drift, band) = exposure_opposite_drift(&base, &reversed, 1.0);
    assert!((drift - 3.0).abs() < 1e-9);
    assert_eq!(band, "mid(35..65)");
}

#[test]
fn band_leakage_known_entries_reference_defined_rules_and_scenes() {
    let scene_names: Vec<&str> = synthetic_scenes().into_iter().map(|s| s.name).collect();
    for &(gap_id, rule_id, scene, band, recorded) in BAND_LEAKAGE_KNOWN {
        assert!(!gap_id.is_empty(), "known gap must name a gap ID");
        assert!(
            scene_names.contains(&scene),
            "unknown scene {scene} in BAND_LEAKAGE_KNOWN"
        );
        let limit = LEAKAGE_RULES
            .iter()
            .find(|r| r.id == rule_id && r.band.name() == band)
            .map(|r| r.limit_lstar)
            .or_else(|| {
                NEUTRAL_SLIDER_RULES
                    .iter()
                    .find(|r| r.id == rule_id && FIVE_BANDS.iter().any(|b| b.name() == band))
                    .map(|r| r.limit_lstar)
            })
            .unwrap_or_else(|| {
                panic!("unknown rule/band ({rule_id}, {band}) in BAND_LEAKAGE_KNOWN")
            });
        assert!(
            recorded > limit,
            "known entry {rule_id}/{scene}/{band} ({recorded}) is not above limit {limit}"
        );
    }
}
