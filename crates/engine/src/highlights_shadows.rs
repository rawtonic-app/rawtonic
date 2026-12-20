//! Lowered Highlights and raised Shadows on the RAW look, `toneVersion` 30
//! (HLSH2; the model is study HLSH1's variant L, notes:
//! benchmark-results/hlsh1-2026-12-19/REPORT.md and model.json).
//!
//! The tone stage's Highlights and Shadows stay as they are; two global
//! corrections bring their combined result closer to Camera Raw's:
//!
//! - **Step A.** At raised Exposure Highlights' change in display L* (from
//!   the look's colour before `apply_highlights_adjustment_v14` to the one
//!   after it) is taken `m = 1 − 0.5 · h · wp` times
//!   ([`highlights_strength`]), as a luminance gain on the finished colour:
//!   Camera Raw's Highlights follow the exposed photo, so a photo that the
//!   raised Exposure made bright gets a much weaker pull, while a photo that
//!   stays dark (`raised` near 0) keeps the full one.
//! - **Step B.** A luminance gain `2^e(x)` in EV on the look's finished
//!   colour (after the tone map, the look and tone version 29's Whites and
//!   Blacks; before the colour controls' later stages and the output
//!   encoding), with `x` the pixel's L* in the same rendering with the tone
//!   stage left out ([`gain_ev`]). `e` is built from three components per
//!   Exposure anchor (0, +2, −2 EV): Highlights' `HL`, Shadows' `SH` and
//!   their interaction `INT`, `C = h · HL + s · SH + h · s · INT`, blended
//!   between the anchors by [`exposure_weights`].
//!
//! `h = −Highlights / 100` and `s = Shadows / 100` (slider values, 0…1);
//! raised Highlights and lowered Shadows are untouched. The curves were
//! fitted by the study as L* offsets, smoothed over σ 3 L*, slope-limited
//! to 0.3 / 0.1 / 0.25 L* per L* at 0 / +2 / −2 EV (the limits that kept the
//! halo rule at ±2 EV), scaled by 0.8 and turned into EV; the knots below
//! are that frozen result on L* 0, 5, …, 100, interpolated linearly.
//! Shadows' own curves are zero at ±2 EV, so Shadows +100 alone keeps the
//! earlier response where that anchor has full weight: +2 EV on a photo
//! the gate counts as brightened (`raised` = 1), −2 EV on one it counts as
//! dark (`raised` = 0). Elsewhere the 0 EV curve keeps its share (a dark
//! photo at +2 EV takes the whole 0 EV correction, −0.17 EV at L* 25);
//! Shadows +100 alone at ±2 EV is a named gap of G02.
//!
//! The numbers are our own fit to Camera Raw's output on our own test
//! photos (21 training photos, leave-one-photo-out; checked on 9 + 6
//! further photos), not a table or curve of another product.

/// L* step between the knots (x = 0, 5, …, 100).
pub const KNOT_STEP: f32 = 5.0;
/// Knots per curve.
pub const KNOTS: usize = 21;

/// Highlights' component at Exposure 0, in EV.
pub const HL_E0: [f32; KNOTS] = [
    0.0, -0.145, -0.169, -0.225, -0.284, -0.322, -0.289, -0.286, -0.305, -0.293, -0.268, -0.222,
    -0.205, -0.199, -0.181, -0.133, -0.062, 0.008, -0.028, -0.044, 0.0,
];
/// Shadows' component at Exposure 0.
pub const SH_E0: [f32; KNOTS] = [
    0.0, -0.083, -0.056, -0.188, -0.21, -0.172, -0.147, -0.051, 0.028, 0.016, -0.006, -0.002,
    0.018, 0.041, 0.047, 0.038, 0.027, 0.023, 0.026, 0.014, 0.0,
];
/// The interaction at Exposure 0 (both sliders together minus each alone).
pub const INT_E0: [f32; KNOTS] = [
    0.0, 0.131, 0.062, 0.197, 0.231, 0.182, 0.086, 0.031, 0.048, 0.083, 0.102, 0.108, 0.123, 0.137,
    0.136, 0.122, 0.118, 0.081, 0.071, 0.062, 0.0,
];
/// Highlights' component at Exposure +2 (after step A).
pub const HL_EP2: [f32; KNOTS] = [
    0.0, 0.111, 0.036, 0.008, -0.007, -0.013, -0.018, -0.023, -0.018, 0.001, 0.013, 0.005, -0.006,
    0.012, 0.038, 0.042, 0.038, 0.058, 0.064, 0.03, 0.0,
];
/// The interaction at Exposure +2 (Shadows' own curve is zero there).
pub const INT_EP2: [f32; KNOTS] = [
    0.0, -0.232, -0.147, -0.111, -0.091, -0.08, -0.071, -0.062, -0.052, -0.018, 0.008, 0.013,
    0.022, 0.037, 0.044, 0.029, 0.012, -0.022, -0.043, -0.029, 0.0,
];
/// Highlights' component at Exposure −2.
pub const HL_EM2: [f32; KNOTS] = [
    0.0, -0.308, -0.27, -0.335, -0.381, -0.423, -0.453, -0.471, -0.49, -0.513, -0.544, -0.563,
    -0.578, -0.604, -0.638, -0.666, -0.653, -0.668, -0.588, -0.56, -0.587,
];
/// The interaction at Exposure −2 (Shadows' own curve is zero there).
pub const INT_EM2: [f32; KNOTS] = [
    0.0, 0.24, 0.042, 0.045, 0.048, 0.045, 0.038, 0.028, 0.02, 0.015, 0.012, 0.008, 0.004, 0.002,
    0.001, 0.039, 0.11, 0.14, 0.138, 0.132, 0.125,
];

/// Step A's largest weakening of Highlights' change (at h = 1, wp = 1).
pub const STRENGTH_DROP: f32 = 0.5;
/// The exposed median's range over which `raised` rises from 0 to 1
/// (HLFIX1's weight, shader `lifted_midtone_weight`).
pub const RAISED_LOW: f32 = 0.09;
pub const RAISED_HIGH: f32 = 0.18;

/// The photo's `raised` from its base median `median`: the median display
/// luminance (linear) of the photo rendered at its Exposure with the tone
/// sliders at 0, as the study measured it (its renders' median L* as
/// luminance; notes: benchmark-results/hlsh1-2026-12-19, `weight` of
/// model.py). HLFIX1's thresholds, read on the rendered photo: a photo that
/// stays dark after raised Exposure (a night scene) keeps Highlights' full
/// pull, one that it brightens gets the +2 EV model.
pub fn gate(median: f32) -> f32 {
    smoothstep(RAISED_LOW, RAISED_HIGH, median)
}

/// The base median rounded to 1/64 L*: the preview, windowed exports and
/// whole exports downsample the photo on different paths, and the rounding
/// gives them the same `raised` (as `whites_blacks::quantize_anchor`).
pub fn quantize_median(median: f64) -> f64 {
    let l = crate::whites_blacks::lstar(median.clamp(0.0, 1.0));
    let l = (l * 64.0).round() / 64.0;
    let f = (l + 16.0) / 116.0;
    if l > 8.0 {
        f * f * f
    } else {
        l / (24389.0 / 27.0)
    }
}

fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// HLFIX1's `raised`: how far the Exposure `ev` made the photo bright,
/// from its key median (`image_key_median`, linear before Exposure and
/// baseline exposure). The shader's stand-in where the base median was not
/// measured ([`gate`]).
pub fn raised_weight(image_key_median: f32, baseline_exposure: f32, ev: f32) -> f32 {
    smoothstep(
        RAISED_LOW,
        RAISED_HIGH,
        image_key_median * (baseline_exposure + ev).exp2(),
    )
}

/// The weights `(w0, wp, wn)` of the Exposure anchors 0, +2 and −2 at
/// Exposure `ev`: linear in Exposure up to ±2 EV, the +2 anchor gated by
/// `raised` (a photo that stays dark after raised Exposure behaves as at
/// 0 EV), the −2 anchor by `1 − raised`.
pub fn exposure_weights(ev: f32, raised: f32) -> (f32, f32, f32) {
    let wp = (ev / 2.0).clamp(0.0, 1.0) * raised;
    let wn = (-ev / 2.0).clamp(0.0, 1.0) * (1.0 - raised);
    (1.0 - wp - wn, wp, wn)
}

/// Where a brightening gain starts to roll the brightest channel off.
pub const HEADROOM_KNEE: f64 = 0.9;
/// The value the rolled-off brightest channel approaches, below white.
pub const HEADROOM_CAP: f64 = 0.99;

/// The gain the renderer applies for the model's gain `gain` on a colour
/// whose brightest linear channel is `peak`: a brightening gain scales all
/// channels alike and rolls the brightest one off from [`HEADROOM_KNEE`]
/// towards [`HEADROOM_CAP`] instead of clipping it. Clipping one channel
/// turned saturated colours (LED blue at +2 EV by 30-50 degrees) and
/// pushed bright skies of brightened photos to white (r2206/r2317 exph:
/// 36-44 % of the pixels clipped where Camera Raw clips none); a hard stop
/// at white flattened bright lights and gave them a halo. Darkening gains
/// return unchanged (see [`apply_gain`]).
pub fn headroom_gain(gain: f64, peak: f64) -> f64 {
    if gain <= 1.0 {
        return gain;
    }
    let peak = peak.max(1e-6);
    let p = peak * gain;
    if p <= HEADROOM_KNEE {
        return gain;
    }
    let room = HEADROOM_CAP - HEADROOM_KNEE;
    let rolled = HEADROOM_KNEE + room * (1.0 - (-(p - HEADROOM_KNEE) / room).exp());
    (rolled / peak).max(1.0)
}

/// Rec. 709 luminance of linear RGB (shader `get_luma`).
fn luma709(c: [f64; 3]) -> f64 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The renderer's colour for the model's gain `gain` on display-linear
/// `lin` (shader `hlsh_v30_apply`): a brightening gain through
/// [`headroom_gain`]; a darkening gain scales the luminance and widens the
/// colour's distance from its grey by `gain^(-1/3)`, so its chroma (C*)
/// stays as before instead of falling with L*. Scaling RGB alone made
/// saturated colours paler than Camera Raw at Highlights -100 (photo gate
/// chk: chroma ratio down 0.04-0.06 on 20 photo x edits).
pub fn apply_gain(lin: [f64; 3], gain: f64) -> [f64; 3] {
    if gain < 1.0 {
        let y = luma709(lin);
        let k = gain.powf(-1.0 / 3.0);
        return lin.map(|c| gain * (y + (c - y) * k));
    }
    let peak = lin[0].max(lin[1]).max(lin[2]);
    let g = headroom_gain(gain, peak);
    lin.map(|c| c * g)
}

/// Step A: the share `m` of Highlights' change in display L* that stays.
pub fn highlights_strength(h: f32, ev: f32, raised: f32) -> f32 {
    let (_, wp, _) = exposure_weights(ev, raised);
    1.0 - STRENGTH_DROP * h.clamp(0.0, 1.0) * wp
}

fn knot(curve: &[f32; KNOTS], x: f32) -> f32 {
    let p = x.clamp(0.0, 100.0) / KNOT_STEP;
    let i = (p as usize).min(KNOTS - 2);
    let t = p - i as f32;
    curve[i] + (curve[i + 1] - curve[i]) * t
}

/// Step B: the gain in EV at L* `x` for `h` (lowered Highlights, 0…1), `s`
/// (raised Shadows, 0…1) and Exposure `ev` with the photo's `raised`.
pub fn gain_ev(x: f32, h: f32, s: f32, ev: f32, raised: f32) -> f32 {
    let (h, s) = (h.clamp(0.0, 1.0), s.clamp(0.0, 1.0));
    if h <= 0.0 && s <= 0.0 {
        return 0.0;
    }
    let (w0, wp, wn) = exposure_weights(ev, raised);
    let hs = h * s;
    let e0 = h * knot(&HL_E0, x) + s * knot(&SH_E0, x) + hs * knot(&INT_E0, x);
    let ep2 = h * knot(&HL_EP2, x) + hs * knot(&INT_EP2, x);
    let em2 = h * knot(&HL_EM2, x) + hs * knot(&INT_EM2, x);
    w0 * e0 + wp * ep2 + wn * em2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_stays_black_and_untouched_sliders_change_nothing() {
        for ev in [-3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0] {
            for raised in [0.0, 0.5, 1.0] {
                assert_eq!(gain_ev(0.0, 1.0, 1.0, ev, raised), 0.0);
                for x in [0.0, 12.5, 50.0, 99.0] {
                    assert_eq!(gain_ev(x, 0.0, 0.0, ev, raised), 0.0);
                }
            }
        }
    }

    #[test]
    fn the_anchors_give_their_own_curves() {
        // At Exposure 0 the 0 EV curves, at ±2 EV with the gate open the
        // ±2 EV ones; knots are hit exactly.
        assert!((gain_ev(25.0, 1.0, 0.0, 0.0, 1.0) - HL_E0[5]).abs() < 1e-6);
        assert!((gain_ev(25.0, 0.0, 1.0, 0.0, 1.0) - SH_E0[5]).abs() < 1e-6);
        assert!(
            (gain_ev(25.0, 1.0, 1.0, 0.0, 1.0) - (HL_E0[5] + SH_E0[5] + INT_E0[5])).abs() < 1e-6
        );
        assert!((gain_ev(75.0, 1.0, 1.0, 2.0, 1.0) - (HL_EP2[15] + INT_EP2[15])).abs() < 1e-6);
        assert!((gain_ev(75.0, 1.0, 1.0, -2.0, 0.0) - (HL_EM2[15] + INT_EM2[15])).abs() < 1e-6);
        // Shadows alone keeps the earlier response at ±2 EV.
        assert_eq!(gain_ev(30.0, 0.0, 1.0, 2.0, 1.0), 0.0);
        assert_eq!(gain_ev(30.0, 0.0, 1.0, -2.0, 0.0), 0.0);
        // A photo that stays dark after +2 EV behaves as at 0 EV.
        assert_eq!(
            gain_ev(40.0, 1.0, 1.0, 2.0, 0.0),
            gain_ev(40.0, 1.0, 1.0, 0.0, 0.0)
        );
        // Beyond ±2 EV the anchors hold.
        assert_eq!(
            gain_ev(60.0, 1.0, 0.5, 3.0, 1.0),
            gain_ev(60.0, 1.0, 0.5, 2.0, 1.0)
        );
    }

    #[test]
    fn halfway_between_knots_and_anchors_is_linear() {
        let a = gain_ev(20.0, 1.0, 0.0, 0.0, 1.0);
        let b = gain_ev(25.0, 1.0, 0.0, 0.0, 1.0);
        assert!((gain_ev(22.5, 1.0, 0.0, 0.0, 1.0) - 0.5 * (a + b)).abs() < 1e-6);
        let e0 = gain_ev(50.0, 1.0, 1.0, 0.0, 1.0);
        let ep2 = gain_ev(50.0, 1.0, 1.0, 2.0, 1.0);
        assert!((gain_ev(50.0, 1.0, 1.0, 1.0, 1.0) - 0.5 * (e0 + ep2)).abs() < 1e-6);
        // Half amounts scale each component, the interaction by both.
        let half = gain_ev(50.0, 0.5, 0.5, 0.0, 1.0);
        let want = 0.5 * knot(&HL_E0, 50.0) + 0.5 * knot(&SH_E0, 50.0) + 0.25 * knot(&INT_E0, 50.0);
        assert!((half - want).abs() < 1e-6);
    }

    #[test]
    fn step_a_weakens_highlights_only_where_raised_exposure_brightened_the_photo() {
        assert_eq!(highlights_strength(1.0, 0.0, 1.0), 1.0);
        assert_eq!(highlights_strength(1.0, -2.0, 1.0), 1.0);
        assert_eq!(highlights_strength(1.0, 2.0, 0.0), 1.0);
        assert!((highlights_strength(1.0, 2.0, 1.0) - 0.5).abs() < 1e-6);
        assert!((highlights_strength(0.5, 2.0, 1.0) - 0.75).abs() < 1e-6);
        assert!((highlights_strength(1.0, 1.0, 1.0) - 0.75).abs() < 1e-6);
        assert!((raised_weight(0.18, 0.0, 0.0) - 1.0).abs() < 1e-6);
        assert_eq!(raised_weight(0.02, 0.0, 0.0), 0.0);
        assert!((raised_weight(0.0225, 0.0, 3.0) - 1.0).abs() < 1e-6);
    }
}
