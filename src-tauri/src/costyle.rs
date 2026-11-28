//! Capture One styles (`.costyle`, also `.cos` settings files) as Rawtonic
//! presets. By Rawtonic's law there is one tool per job, so a style's
//! settings are translated into Rawtonic's tools as closely as they were
//! measured (notes: reference/capture-one-tools.md, "Style import"):
//!
//! - Color Balance: Capture One stores each wheel as RGB multipliers,
//!   `(1 − 0.3·s·(1 − c(h)))·f` with c(h) the hue at full saturation and
//!   f the lightness factor (1 + L/3 raising, 1 + L/4 lowering). Decoded to
//!   hue, saturation and lightness, then mapped per region and hue to the
//!   Rawtonic grading wheel whose Oklab shift by lightness fits Capture
//!   One's measured shift best.
//! - Levels: `R;G;B;RGB` in 0–1; the midtone (−1…1) as the gamma Capture
//!   One's renders showed.
//! - Tone sliders by the values that reproduce Capture One's measured
//!   change; the unmeasured ones are marked below.
//!
//! - Color Editor: each range as a colour editor range, fitted on Capture
//!   One's renders (`color_editor_ranges`).
//!
//! Not translated: ICC profiles and film curves (Capture One's own
//! rendering, files Rawtonic cannot read), Color Editor entries for all
//! colours or inverted ranges, white balance multipliers (camera
//! specific), noise reduction (different baselines), lens and keystone
//! settings, retouching. `untranslated_settings` names them for the import
//! report, along with approximate skin entries, unsupported bounds/clipped
//! values, unknown/malformed entries and ranges beyond the recipe limits.

use rawtonic_recipe::color as recipe_color;
use rawtonic_recipe::effects;
use rawtonic_recipe::masks;
use rawtonic_recipe::tone;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use uuid::Uuid;

use crate::file_management::Preset;

/// Rawtonic grading hue and strength (saturation for Capture One's
/// saturation 1) for Capture One hues 0, 15 … 345, and Capture One's
/// saturation exponent, per region: master, shadow, midtone, highlight.
/// Hue and the shape over hue come from a model of Capture One's response
/// matched to Rawtonic's grading; the strength is scaled to Capture One's
/// measured shifts (three photos, saturation 0.5 at six hues and 1.0 at
/// three: the model was ×1.8–2.2 too weak, by a constant per region).
struct WheelMap {
    hue: [f32; 24],
    strength: [f32; 24],
    exponent: f32,
}

const MASTER: WheelMap = WheelMap {
    hue: [
        25.0, 30.0, 35.0, 45.0, 90.0, 105.0, 120.0, 120.0, 120.0, 120.0, 140.0, 195.0, 200.0,
        210.0, 215.0, 230.0, 270.0, 285.0, 295.0, 300.0, 300.0, 300.0, 315.0, 15.0,
    ],
    strength: [
        72.7, 80.6, 75.2, 58.0, 46.7, 48.2, 48.8, 56.6, 63.4, 57.7, 54.7, 68.0, 68.4, 81.1, 76.5,
        56.1, 52.7, 53.1, 55.4, 60.2, 67.3, 61.2, 56.9, 68.0,
    ],
    exponent: 1.1,
};
const SHADOW: WheelMap = WheelMap {
    hue: [
        15.0, 35.0, 45.0, 55.0, 70.0, 80.0, 90.0, 100.0, 125.0, 145.0, 160.0, 180.0, 190.0, 210.0,
        220.0, 230.0, 240.0, 250.0, 260.0, 275.0, 295.0, 315.0, 335.0, 355.0,
    ],
    strength: [
        82.7, 108.9, 110.7, 97.7, 82.1, 92.7, 97.6, 99.6, 90.0, 88.2, 83.0, 75.5, 79.5, 111.0,
        123.6, 124.4, 114.0, 120.8, 118.8, 104.5, 84.2, 77.9, 75.9, 71.1,
    ],
    exponent: 0.93,
};
const MIDTONE: WheelMap = WheelMap {
    hue: [
        15.0, 25.0, 35.0, 50.0, 85.0, 90.0, 105.0, 115.0, 120.0, 145.0, 165.0, 190.0, 200.0, 205.0,
        215.0, 230.0, 260.0, 270.0, 275.0, 285.0, 300.0, 310.0, 330.0, 350.0,
    ],
    strength: [
        84.1, 90.3, 83.4, 62.6, 54.1, 64.8, 68.3, 72.2, 77.8, 78.2, 74.8, 83.5, 91.6, 97.9, 98.1,
        81.0, 79.5, 84.3, 89.9, 89.5, 81.6, 78.7, 76.5, 71.4,
    ],
    exponent: 1.18,
};
const HIGHLIGHT: WheelMap = WheelMap {
    hue: [
        10.0, 30.0, 45.0, 55.0, 65.0, 75.0, 80.0, 95.0, 115.0, 140.0, 160.0, 175.0, 190.0, 210.0,
        225.0, 235.0, 250.0, 260.0, 265.0, 280.0, 295.0, 315.0, 335.0, 355.0,
    ],
    strength: [
        78.8, 106.2, 117.2, 105.3, 92.6, 98.0, 104.3, 95.0, 80.4, 75.2, 72.7, 67.2, 71.8, 99.6,
        110.7, 105.5, 100.9, 102.7, 105.6, 93.9, 82.7, 77.4, 76.3, 72.5,
    ],
    exponent: 1.08,
};

/// Rawtonic luminance for Capture One lightness ±1 and its exponent,
/// raising then lowering, for shadow, midtone and highlight (Capture One
/// reaches beyond Rawtonic's ±100 from about ±0.6).
const LIGHTNESS: [[(f32, f32); 2]; 3] = [
    [(167.1, 0.854), (153.0, 0.728)],
    [(197.9, 0.96), (138.1, 1.04)],
    [(160.7, 0.82), (127.4, 1.175)],
];

/// Capture One's Color Balance multipliers `r;g;b` as hue (degrees),
/// saturation (0–1) and lightness (−1…1).
fn decode_color_balance(value: &str) -> Option<(f32, f32, f32)> {
    let m: Vec<f32> = value
        .split(';')
        .map(|v| v.trim().parse().ok())
        .collect::<Option<_>>()?;
    let [r, g, b] = <[f32; 3]>::try_from(m).ok()?;
    let f = r.max(g).max(b);
    if !(f.is_finite() && f > 0.0) {
        return None;
    }
    let lightness = if f >= 1.0 {
        (f - 1.0) * 3.0
    } else {
        (f - 1.0) * 4.0
    };
    let n = [r / f, g / f, b / f];
    let saturation = (1.0 - n[0].min(n[1]).min(n[2])) / 0.3;
    if saturation < 1e-3 {
        return Some((0.0, 0.0, lightness.clamp(-1.0, 1.0)));
    }
    // The pure hue colour: one channel 1, one 0.
    let c = n.map(|x| 1.0 - (1.0 - x) / (0.3 * saturation));
    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let d = (max - min).max(1e-6);
    let hue = if max == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if max == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    } * 60.0;
    Some((
        hue.rem_euclid(360.0),
        saturation.clamp(0.0, 1.0),
        lightness.clamp(-1.0, 1.0),
    ))
}

/// A Rawtonic grading wheel for one decoded Capture One wheel.
fn wheel(map: &WheelMap, region: Option<usize>, (hue, sat, light): (f32, f32, f32)) -> Value {
    let position = hue.rem_euclid(360.0) / 15.0;
    let i = position as usize % 24;
    let j = (i + 1) % 24;
    let t = position.fract();
    let turn = ((map.hue[j] - map.hue[i] + 540.0) % 360.0) - 180.0;
    let rt_hue = (map.hue[i] + t * turn).rem_euclid(360.0);
    let strength = map.strength[i] + t * (map.strength[j] - map.strength[i]);
    let saturation = (strength * sat.powf(map.exponent)).clamp(0.0, 100.0);
    let luminance = region.map_or(0.0, |r| {
        let (k, p) = LIGHTNESS[r][usize::from(light < 0.0)];
        (light.signum() * k * light.abs().powf(p)).clamp(-100.0, 100.0)
    });
    json!({
        recipe_color::HUE.name(): rt_hue.round(),
        recipe_color::SATURATION.name(): saturation.round(),
        recipe_color::LUMINANCE.name(): luminance.round(),
    })
}

/// Capture One's Shadow (−100…100) → the Shadows amount (tone version 20's
/// slider value, the unit carried settings use).
/// - Raised: the amount whose median lift of the darkest quarter on the
///   slider atlas's 48 photos equals Capture One's (notes:
///   benchmark-results/shg4-2026-11-22); refitting by the whole photo's
///   effect gained nothing on held-out photos (impt2-2026-11-28).
/// - Lowered −10…−40: the same value. Against Capture One 16.9.1's renders
///   of 24 held-out atlas photos (each editor's render against its own
///   neutral, ΔE00 over the photo; Capture One's neutral extrapolated from
///   its −10 and −20) the effect's median error is 0.23 / 0.48 / 0.69 /
///   0.89 at −10 / −20 / −30 / −40 (the earlier points: 0.30 / 0.56 / 0.94
///   / 1.52); the train photos' best values lie within that noise of it
///   (−40: −45, 0.03 better on train, 0.04 worse held out). Beyond −40
///   nothing was measured by that effect: the points follow Capture One's
///   lift of the darkest quarter at −50 and −100 (the slider atlas),
///   scaled as at −40 (impt2-2026-11-28).
///
/// Capture One's Shadow reaches further at both ends: beyond +61.9 / −72.4
/// it lifts or darkens more than Rawtonic's ±100, which it then gets
/// (`shadows_beyond_reach`).
const C1_SHADOWS: [(f64, f64); 11] = [
    (-72.4, -100.0),
    (-50.0, -61.6),
    (-40.0, -40.0),
    (0.0, 0.0),
    (10.0, 36.2),
    (20.0, 59.0),
    (30.0, 72.0),
    (40.0, 82.7),
    (50.0, 92.6),
    (60.0, 98.7),
    (61.9, 100.0),
];

/// Capture One's Shadow `value` as a Rawtonic Shadows amount (`C1_SHADOWS`,
/// linear between its points, ±100 beyond them).
pub fn shadows_amount(value: f64) -> f64 {
    let (first, last) = (C1_SHADOWS[0], C1_SHADOWS[C1_SHADOWS.len() - 1]);
    if value <= first.0 {
        return first.1;
    }
    if value >= last.0 {
        return last.1;
    }
    C1_SHADOWS
        .windows(2)
        .find(|w| value <= w[1].0)
        .map_or(last.1, |w| {
            let ((x0, y0), (x1, y1)) = (w[0], w[1]);
            y0 + (value - x0) / (x1 - x0) * (y1 - y0)
        })
}

/// Capture One's Shadow `value` lifts (or darkens) further than Rawtonic's
/// Shadows reach: it comes over as +100 / −100.
pub fn shadows_beyond_reach(value: f64) -> bool {
    value > C1_SHADOWS[C1_SHADOWS.len() - 1].0 || value < C1_SHADOWS[0].0
}

/// Import check text for a photo or layer whose Shadow is applied at the limit.
pub fn shadows_limit_report(entries: &[(String, String)]) -> Option<String> {
    // Match the style converter: the last entry takes precedence.
    let (_, value) = entries
        .iter()
        .rev()
        .find(|(key, _)| key == "ShadowRecovery")?;
    let shadow = value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| shadows_beyond_reach(*v))?;
    let end = shadows_amount(shadow);
    Some(format!(
        "Capture One's Shadow {shadow:+} reaches further than Rawtonic's Shadows: set to {end:+}"
    ))
}

pub const SHADOWS_BEYOND_REACH: &str = "shadowsBeyondReach";

/// Sets a non-zero value, clamped and rounded to two decimals.
fn put(adjustments: &mut Map<String, Value>, key: &str, value: f64, min: f64, max: f64) {
    if value != 0.0 {
        let rounded = (value.clamp(min, max) * 100.0).round() / 100.0;
        adjustments.insert(key.to_string(), json!(rounded));
    }
}

fn numbers(value: &str, separator: char) -> Option<Vec<f64>> {
    value
        .split(separator)
        .map(|v| v.trim().parse().ok())
        .collect()
}

/// Capture One's level midtone (−1…1) as a Photoshop gamma, fitted to its
/// renders: +1 ≈ 2.04, +0.5 ≈ 1.72, −0.5 ≈ 0.59, −1 ≈ 0.48.
fn midtone_gamma(m: f64) -> f64 {
    (m.signum() * 0.72 * m.abs().powf(0.42)).exp()
}

fn levels(settings: &HashMap<String, String>) -> Option<Value> {
    let get = |key: &str| settings.get(key).and_then(|v| numbers(v, ';'));
    let (shadow, highlight, midtone, target_shadow, target_highlight) = (
        get("Shadow"),
        get("Highlight"),
        get("Midtone"),
        get("TargetShadow"),
        get("TargetHighlight"),
    );
    if [
        &shadow,
        &highlight,
        &midtone,
        &target_shadow,
        &target_highlight,
    ]
    .iter()
    .all(|v| v.is_none())
    {
        return None;
    }
    let at = |values: &Option<Vec<f64>>, i: usize, default: f64| {
        values
            .as_ref()
            .and_then(|v| v.get(i).copied())
            .unwrap_or(default)
    };
    let mut out = Map::new();
    // Stored as R;G;B;RGB.
    for (name, i) in [("red", 0), ("green", 1), ("blue", 2), ("rgb", 3)] {
        let level = json!({
            "inBlack": (at(&shadow, i, 0.0) * 255.0).round(),
            "inWhite": (at(&highlight, i, 1.0) * 255.0).round(),
            "gamma": (midtone_gamma(at(&midtone, i, 0.0)) * 1000.0).round() / 1000.0,
            "outBlack": (at(&target_shadow, i, 0.0) * 255.0).round(),
            "outWhite": (at(&target_highlight, i, 1.0) * 255.0).round(),
        });
        out.insert(name.to_string(), level);
    }
    let identity = out.values().all(|l| {
        l["inBlack"] == json!(0.0)
            && l["inWhite"] == json!(255.0)
            && l["gamma"] == json!(1.0)
            && l["outBlack"] == json!(0.0)
            && l["outWhite"] == json!(255.0)
    });
    (!identity).then_some(Value::Object(out))
}

/// `x,y;x,y…` in 0–1 as Rawtonic curve points in 0–255.
/// How Capture One draws a curve through its points, measured on a ramp
/// (notes: benchmark-results/scr1-2026-11-23): two points are a line, three a
/// parabola, four or more a natural cubic spline (zero curvature at the
/// ends), all on the display values. The renderer draws a monotone cubic
/// through its points instead, so the import hands it the control points
/// plus samples of Capture One's curve (`CURVE_IMPORT_POINTS` in all).
/// Points an imported curve holds at most: 12 follow Capture One's curve
/// within 0.12 L* on average (0.5–1.6 L* at most; 16 would give 0.03–0.5) and
/// leave four of the 16 slots for adding points in Develop (a curve that
/// already has 12 or more source points keeps them all, so it may have fewer
/// free slots or none).
const CURVE_IMPORT_POINTS: usize = 12;

fn capture_one_curve_at(points: &[(f64, f64)], x: f64) -> f64 {
    let n = points.len();
    if n == 2 {
        let t = (x - points[0].0) / (points[1].0 - points[0].0);
        return points[0].1 + t * (points[1].1 - points[0].1);
    }
    if n == 3 {
        // Lagrange form of the parabola through the three points.
        return (0..3)
            .map(|i| {
                let weight: f64 = (0..3)
                    .filter(|&j| j != i)
                    .map(|j| (x - points[j].0) / (points[i].0 - points[j].0))
                    .product();
                points[i].1 * weight
            })
            .sum();
    }
    // Natural cubic spline: the second-derivative coefficients `c` from the
    // tridiagonal system (row i: h[i-1], 2(h[i-1]+h[i]), h[i]), by the
    // Thomas algorithm; the end rows pin c to 0.
    let h: Vec<f64> = points.windows(2).map(|w| w[1].0 - w[0].0).collect();
    let mut diagonal = vec![1.0; n];
    let mut upper = vec![0.0; n];
    let mut rhs = vec![0.0; n];
    for i in 1..n - 1 {
        diagonal[i] = 2.0 * (h[i - 1] + h[i]);
        upper[i] = h[i];
        rhs[i] = 3.0
            * ((points[i + 1].1 - points[i].1) / h[i] - (points[i].1 - points[i - 1].1) / h[i - 1]);
    }
    for i in 1..n {
        let lower = if i < n - 1 { h[i - 1] } else { 0.0 };
        let factor = lower / diagonal[i - 1];
        diagonal[i] -= factor * upper[i - 1];
        rhs[i] -= factor * rhs[i - 1];
    }
    let mut c = vec![0.0; n];
    c[n - 1] = rhs[n - 1] / diagonal[n - 1];
    for i in (0..n - 1).rev() {
        c[i] = (rhs[i] - upper[i] * c[i + 1]) / diagonal[i];
    }
    let i = points.windows(2).position(|w| x <= w[1].0).unwrap_or(n - 2);
    let dx = x - points[i].0;
    let b = (points[i + 1].1 - points[i].1) / h[i] - h[i] * (2.0 * c[i] + c[i + 1]) / 3.0;
    let d = (c[i + 1] - c[i]) / (3.0 * h[i]);
    points[i].1 + b * dx + c[i] * dx * dx + d * dx * dx * dx
}

/// The curve's control points plus samples of Capture One's curve between
/// them, at most `SHADER_CURVE_POINTS` in all (the samples go to the longer
/// gaps). A line (two points) and a curve with that many points or more keep
/// their own points.
fn sampled_capture_one_curve(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    if points.len() == 2 {
        return points.to_vec();
    }
    let budget = CURVE_IMPORT_POINTS;
    let extra = budget.saturating_sub(points.len());
    let span = points[points.len() - 1].0 - points[0].0;
    let share = |i: usize| extra as f64 * (points[i + 1].0 - points[i].0) / span;
    let mut per_gap: Vec<usize> = (0..points.len() - 1)
        .map(|i| share(i).floor() as usize)
        .collect();
    // The samples the rounding left over go to the gaps that lost most.
    let mut order: Vec<usize> = (0..per_gap.len()).collect();
    order.sort_by(|&a, &b| (share(b) - share(b).floor()).total_cmp(&(share(a) - share(a).floor())));
    for gap in order
        .into_iter()
        .take(extra - per_gap.iter().sum::<usize>())
    {
        per_gap[gap] += 1;
    }
    let mut out = vec![points[0]];
    for (i, w) in points.windows(2).enumerate() {
        for k in 1..=per_gap[i] {
            let x = w[0].0 + (w[1].0 - w[0].0) * k as f64 / (per_gap[i] + 1) as f64;
            out.push((x, capture_one_curve_at(points, x).clamp(0.0, 1.0)));
        }
        out.push(w[1]);
    }
    out
}

fn curve(value: &str) -> Option<Value> {
    let mut points: Vec<(f64, f64)> = value
        .split(';')
        .map(|p| {
            let xy = numbers(p, ',')?;
            (xy.len() == 2).then(|| (xy[0].clamp(0.0, 1.0), xy[1].clamp(0.0, 1.0)))
        })
        .collect::<Option<_>>()?;
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points.dedup_by(|later, earlier| later.0 == earlier.0);
    let at = |v: f64| (v * 255.0).round();
    let identity = points.len() == 2
        && (at(points[0].0), at(points[0].1)) == (0.0, 0.0)
        && (at(points[1].0), at(points[1].1)) == (255.0, 255.0);
    if points.len() < 2 || identity {
        return None;
    }
    Some(Value::Array(
        sampled_capture_one_curve(&points)
            .into_iter()
            .map(|(x, y)| {
                let unit = |v: f64| (v * 255.0 * 100.0).round() / 100.0;
                json!({"x": unit(x), "y": unit(y)})
            })
            .collect(),
    ))
}

/// Linear sRGB to Oklab (L, chroma, hue in degrees).
fn srgb_to_oklch(rgb: [f64; 3]) -> (f64, f64, f64) {
    let lin = rgb.map(|c| {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let lms = [
        0.4122214708 * lin[0] + 0.5363325363 * lin[1] + 0.0514459929 * lin[2],
        0.2119034982 * lin[0] + 0.6806995451 * lin[1] + 0.1073969566 * lin[2],
        0.0883024619 * lin[0] + 0.2817188376 * lin[1] + 0.6299787005 * lin[2],
    ]
    .map(f64::cbrt);
    let l = 0.2104542553 * lms[0] + 0.7936177850 * lms[1] - 0.0040720468 * lms[2];
    let a = 1.9779984951 * lms[0] - 2.4285922050 * lms[1] + 0.4505937099 * lms[2];
    let b = 0.0259040371 * lms[0] + 0.7827717662 * lms[1] - 0.8086757660 * lms[2];
    (l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// An sRGB colour (0–1) with its HSV hue turned by `degrees`.
fn turn_hsv_hue(rgb: [f64; 3], degrees: f64) -> [f64; 3] {
    let max = rgb[0].max(rgb[1]).max(rgb[2]);
    let min = rgb[0].min(rgb[1]).min(rgb[2]);
    let delta = max - min;
    if delta <= 0.0 {
        return rgb;
    }
    let hue = if max == rgb[0] {
        ((rgb[1] - rgb[2]) / delta).rem_euclid(6.0)
    } else if max == rgb[1] {
        (rgb[2] - rgb[0]) / delta + 2.0
    } else {
        (rgb[0] - rgb[1]) / delta + 4.0
    };
    let h = (hue + degrees / 60.0).rem_euclid(6.0);
    let x = delta * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (delta, x, 0.0),
        1 => (x, delta, 0.0),
        2 => (0.0, delta, x),
        3 => (0.0, x, delta),
        4 => (x, 0.0, delta),
        _ => (delta, 0.0, x),
    };
    [r + min, g + min, b + min]
}

fn hue_difference(a: f64, b: f64) -> f64 {
    (a - b + 540.0).rem_euclid(360.0) - 180.0
}

/// Capture One's Color Editor (`ColorCorrections`, one entry of 18 numbers
/// per range, `;`-separated) as colour editor ranges, and whether some of
/// it could not be translated. Decoded and fitted on test styles rendered by
/// Capture One (notes: reference/capture-one-color-editor.md): 0 one range
/// (1) or all colours (0), 1 on, 3/4/5 hue/saturation/lightness shift in
/// the editor's units, 6–8 the range's colour (sRGB 0–255), 9/10 its hue
/// extent below/above that colour (HSV degrees), 11 the lowest saturation it
/// takes (−100 all), 13 smoothness, 15 inverted. Rawtonic's ranges are
/// symmetric windows in Oklab hue (at most eight); all-colour and inverted
/// entries are not translated. List 2 is a skin entry. In lists 0 (Advanced)
/// and 2, fields 14/16/17 are H/S/L uniformity, a pull towards the picked
/// colour, which then becomes the range's centre. Skin selection is
/// approximate and reported as a partial Colour Editor import.
fn color_editor_ranges(value: &str) -> (Vec<Value>, bool) {
    let mut ranges = Vec::new();
    let mut untranslated = false;
    let mut skin_seen = false;
    for entry in value.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let Some(f) =
            numbers(entry, ',').filter(|v| v.len() == 18 && v.iter().all(|n| n.is_finite()))
        else {
            untranslated = true;
            continue;
        };
        if f[1] == 0.0 {
            continue;
        }
        let skin = f[2] == 2.0;
        // Field 2 is 0 for the ranges Capture One's Advanced tab writes (all
        // C1R4 styles, 16.9.1) and 1 for the older test styles the fit below
        // was made on. Advanced and Skin Tone entries take uniformity (a pull
        // towards the picked colour); field-2 = 1 entries ignore it.
        let advanced = f[2] == 0.0;
        if !skin && !advanced && f[2] != 1.0 {
            untranslated = true;
            continue;
        }
        let uniformity = (skin || advanced) && [f[14], f[16], f[17]].iter().any(|u| *u != 0.0);
        // The centre is also the uniformity target: a component is the
        // picked colour's where it is a target (always for skin), otherwise
        // the selection's own. The lightness band is open, so its centre
        // selects nothing.
        let picked_hue = skin || (uniformity && f[14] != 0.0);
        let picked_chroma = skin || (uniformity && f[16] != 0.0);
        if f[3] == 0.0 && f[4] == 0.0 && f[5] == 0.0 && !uniformity {
            continue;
        }
        if f[0] != 1.0
            || f[15] != 0.0
            || ranges.len() >= 8
            || (skin && skin_seen)
            || f[6..9].iter().any(|c| !(0.0..=255.0).contains(c))
        {
            untranslated = true;
            continue;
        }
        // Skin selection and uniformity are approximate (also without
        // uniformity): the chroma band now follows the picked target,
        // whereas the Advanced shape fit used CE_CHROMA. Name the tool in
        // the partial-import report. The
        // range model cannot express an upper saturation bound, nor keep
        // asymmetric hue edges and the skin's picked target independently.
        untranslated |= skin
            || f[12] != 100.0
            || (advanced && f[11] != -100.0)
            // A range centred on its picked hue cannot keep asymmetric hue
            // edges.
            || (picked_hue && (f[9] + f[10]).abs() > 1e-6)
            || !(0.0..=50.0).contains(&f[13])
            || !(-100.0..=100.0).contains(&f[11])
            || (uniformity
                && [f[14], f[16], f[17]]
                    .iter()
                    .any(|u| !(0.0..=100.0).contains(u)));
        // Capture One turns hues as an HSV turn of the range's colour at
        // 60 % of its saturation and 80 % of its value would (the pixels a
        // range takes are rarely its pure colour), measured in Oklab.
        let pure = [f[6] / 255.0, f[7] / 255.0, f[8] / 255.0];
        let max = pure[0].max(pure[1]).max(pure[2]);
        let rgb = pure.map(|c| 0.8 * (max - 0.6 * (max - c)));
        let (_, _, hue) = srgb_to_oklch(rgb);
        let below = hue_difference(srgb_to_oklch(turn_hsv_hue(rgb, f[9])).2, hue);
        let above = hue_difference(srgb_to_oklch(turn_hsv_hue(rgb, f[10])).2, hue);
        let turn = hue_difference(srgb_to_oklch(turn_hsv_hue(rgb, f[3])).2, hue);
        // The Skin Tone tab's hue and lightness amounts act at 0.57 of the
        // Advanced tab's (CER1); saturation ±5 changed too little in Capture
        // One to fit, so its factor is assumed the same.
        let amount = if skin { SKIN_AMOUNT } else { 1.0 };
        let saturation = amount
            * if f[4] > 0.0 {
                CE_SAT_UP * (f[4] / 100.0).powf(CE_SAT_POWER) * 100.0
            } else {
                CE_SAT_DOWN * f[4]
            };
        let lightness = amount
            * f[5]
            * if f[5] > 0.0 {
                CE_LIGHT_UP
            } else {
                CE_LIGHT_DOWN
            };
        let round = |x: f64| (x * 1000.0).round() / 1000.0;
        let (picked_l, picked_c, picked_h) = srgb_to_oklch(pure);
        let hue_shift = amount * 2.0 * CE_HUE_SCALE * turn;
        untranslated |=
            hue_shift.abs() > 100.0 || saturation.abs() > 100.0 || lightness.abs() > 100.0;
        let mut range = json!({
            "id": Uuid::new_v4().to_string(),
            recipe_color::RANGE_HUE.name(): round((hue + 0.5 * (below + above)).rem_euclid(360.0)),
            recipe_color::RANGE_CHROMA.name(): CE_CHROMA,
            recipe_color::RANGE_LIGHTNESS.name(): 0.5,
            recipe_color::RANGE_HUE_RANGE.name(): round((CE_WIDTH_SCALE * 0.5 * (above - below) + CE_WIDTH_OFFSET).clamp(5.0, 90.0)),
            recipe_color::RANGE_CHROMA_RANGE.name(): if advanced || skin {
                100.0
            } else {
                round((100.0 - CE_CHROMA_FLOOR * (f[11] + 100.0)).clamp(0.0, 100.0))
            },
            recipe_color::RANGE_LIGHTNESS_RANGE.name(): 100,
            recipe_color::RANGE_SMOOTHNESS.name(): round((CE_SMOOTH_BASE + CE_SMOOTH_SCALE * f[13] + if advanced || skin { CE_SMOOTH_ADVANCED } else { 0.0 }).clamp(0.0, 100.0)),
            recipe_color::RANGE_HUE_SHIFT.name(): round(hue_shift.clamp(-100.0, 100.0)),
            recipe_color::RANGE_SATURATION.name(): round(saturation.clamp(-100.0, 100.0)),
            recipe_color::RANGE_LIGHTNESS_SHIFT.name(): round(lightness.clamp(-100.0, 100.0)),
            recipe_color::RANGE_HUE_UNIFORMITY.name(): 0,
            recipe_color::RANGE_SATURATION_UNIFORMITY.name(): 0,
            recipe_color::RANGE_LIGHTNESS_UNIFORMITY.name(): 0,
        });
        if skin {
            range["kind"] = json!("skin");
        }
        if picked_hue {
            range[recipe_color::RANGE_HUE.name()] = json!(round(picked_h));
        }
        if picked_chroma {
            range[recipe_color::RANGE_CHROMA.name()] = json!((picked_c * 1e6).round() / 1e6);
        }
        if skin || uniformity {
            range[recipe_color::RANGE_LIGHTNESS.name()] = json!((picked_l * 1e6).round() / 1e6);
            for (key, field, scale) in [
                (
                    recipe_color::RANGE_HUE_UNIFORMITY.name(),
                    14,
                    CE_UNIFORMITY_H,
                ),
                (
                    recipe_color::RANGE_SATURATION_UNIFORMITY.name(),
                    16,
                    CE_UNIFORMITY_S,
                ),
                (
                    recipe_color::RANGE_LIGHTNESS_UNIFORMITY.name(),
                    17,
                    CE_UNIFORMITY_L,
                ),
            ] {
                range[key] = json!(round(f[field].clamp(0.0, 100.0) * scale));
            }
            skin_seen |= skin;
        }
        ranges.push(range);
    }
    (ranges, untranslated)
}

// The Color Editor mapping, fitted on Capture One's renders of 22 test
// styles (three photos; notes: reference/capture-one-color-editor.md).
const CE_WIDTH_SCALE: f64 = 0.941;
const CE_WIDTH_OFFSET: f64 = 11.61;
const CE_SMOOTH_BASE: f64 = 35.05;
const CE_SMOOTH_SCALE: f64 = 0.719;
// Advanced-tab ranges (field 2 = 0): Capture One's renders of the 14 C1R4
// styles (office208) took the whole saturation window and a smoother edge
// than the older field-2 = 1 fit: chroma range 100 and smoothness +21
// (notes: benchmark-results/scr1-2026-11-23; held-out half of the styles).
const CE_SMOOTH_ADVANCED: f64 = 21.0;
const CE_HUE_SCALE: f64 = 0.958;
const CE_SAT_UP: f64 = 0.705;
const CE_SAT_POWER: f64 = 0.743;
const CE_SAT_DOWN: f64 = 1.151;
const CE_CHROMA: f64 = 0.12;
const CE_CHROMA_FLOOR: f64 = 0.883;
const CE_LIGHT_UP: f64 = 16.65;
const CE_LIGHT_DOWN: f64 = 15.37;

// Uniformity (fields 14/16/17, Advanced and Skin Tone entries) as our pull
// towards the picked colour: fitted on Capture One 16.9.1's Advanced renders
// at 100 (office208), held out on its Skin Tone renders of two portraits.
// Skin Tone amounts: 0.57 of the Advanced conversion (fitted on one
// portrait, held out on the other). Strengths other than 100 (uniformity)
// and ±5 (amounts) are not measured. notes: benchmark-results/cer1-2026-11-24.
const CE_UNIFORMITY_H: f64 = 0.90;
const CE_UNIFORMITY_S: f64 = 0.30;
const CE_UNIFORMITY_L: f64 = 0.25;
const SKIN_AMOUNT: f64 = 0.57;

/// Reads the `<E K="…" V="…"/>` entries; later entries win (a `.cos` file
/// lists defaults before the variant's values).
fn entries(content: &str) -> HashMap<String, String> {
    let re = regex::regex!(r#"<E\s+K="([^"]+)"\s+V="([^"]*)""#);
    re.captures_iter(content)
        .map(|c| (c[1].to_string(), c[2].replace("&amp;", "&")))
        .collect()
}

/// Capture One's B&W split toning (`BwLight*` highlights, `BwDark*`
/// shadows: hue 0–360, saturation 0–100) as B&W Toning settings that render
/// like it. Fitted on Capture One 16.9.1 renders of a grey ramp at its 12
/// hues every 30° × saturation 20/40/60 per tone and 6 splits (notes:
/// benchmark-results/spt1-2026-11-24; fitted on 8 hues, the 4 others held
/// out: ΔE00 median 1.9 highlights, 1.3 shadows; these tables use all 12).
/// Per hue: our hue's offset from Capture One's (its hue wheel is not the
/// sRGB one), our saturation per unit of its saturation, and for the
/// highlights the density (Capture One darkens its toned end by 0.2–1.5
/// times the tint's chroma, by hue). Shadows keep their lightness; Paper
/// 85 (its highlights tone tints white); Balance moves with the shadows'
/// saturation, which in Capture One changes where the tones meet. Rows:
/// Capture One hues 0°, 30° … 330°.
const C1_TONE_HIGHLIGHTS: [[f64; 3]; 12] = [
    [-16.5, 1.488, 1.156],
    [2.5, 0.990, 1.036],
    [-1.9, 1.260, 0.178],
    [0.9, 1.531, 0.479],
    [29.0, 1.949, 0.569],
    [15.2, 1.578, 0.638],
    [-0.3, 1.416, 0.611],
    [-11.1, 1.118, 1.5],
    [21.6, 1.667, 1.479],
    [13.5, 1.512, 1.352],
    [4.9, 1.853, 0.756],
    [-6.5, 1.575, 1.007],
];
const C1_TONE_SHADOWS: [[f64; 2]; 12] = [
    [-18.3, 0.592],
    [0.7, 0.393],
    [-3.5, 0.566],
    [-3.2, 0.661],
    [26.5, 1.115],
    [14.0, 0.783],
    [-1.0, 0.609],
    [-11.5, 0.416],
    [20.9, 0.582],
    [11.8, 0.610],
    [3.6, 0.756],
    [-7.4, 0.625],
];

/// Linear in hue between the table's hues, around the circle.
fn at_c1_hue<const N: usize>(table: &[[f64; N]; 12], hue: f64, k: usize) -> f64 {
    let x = hue.rem_euclid(360.0) / 30.0;
    let i = (x as usize).min(11);
    let f = x - i as f64;
    table[i][k] * (1.0 - f) + table[(i + 1) % 12][k] * f
}

fn bw_toning(num: &impl Fn(&str) -> Option<f64>) -> Option<Value> {
    let tone = |hue: &str, sat: &str| {
        let saturation = num(sat).unwrap_or(0.0).clamp(0.0, 100.0);
        (saturation > 0.0).then(|| (num(hue).unwrap_or(0.0).rem_euclid(360.0), saturation))
    };
    let (light, dark) = (
        tone("BwLightHue", "BwLightSaturation"),
        tone("BwDarkHue", "BwDarkSaturation"),
    );
    if light.is_none() && dark.is_none() {
        return None;
    }
    let round = |v: f64| (v * 10.0).round() / 10.0;
    let band = |hue: f64, saturation: f64, density: f64| {
        json!({
            // Whole degrees 0–359, as the slider holds them.
            recipe_color::HUE.name(): hue.rem_euclid(360.0).round() % 360.0,
            recipe_color::SATURATION.name(): round(saturation.clamp(0.0, 100.0)),
            recipe_color::TONE_DENSITY.name(): round((density * 50.0).clamp(0.0, 100.0)),
        })
    };
    let off = || band(rawtonic_recipe::color::ToneBand::DEFAULT_HUE, 0.0, 0.0);
    let highlights = light.map_or_else(off, |(h, s)| {
        band(
            h + at_c1_hue(&C1_TONE_HIGHLIGHTS, h, 0),
            s * at_c1_hue(&C1_TONE_HIGHLIGHTS, h, 1),
            at_c1_hue(&C1_TONE_HIGHLIGHTS, h, 2),
        )
    });
    let shadows = dark.map_or_else(off, |(h, s)| {
        band(
            h + at_c1_hue(&C1_TONE_SHADOWS, h, 0),
            s * at_c1_hue(&C1_TONE_SHADOWS, h, 1),
            0.0,
        )
    });
    let balance = match (light, dark) {
        (Some(_), Some((_, s))) => -12.9 - 10.0 * s / 60.0,
        (Some(_), None) => -12.9,
        // Shadows alone: 61 at saturation 20, 22 at 40, −6 at 60.
        (None, Some((_, s))) => {
            let s = s.clamp(20.0, 60.0);
            if s <= 40.0 {
                60.7 + (21.8 - 60.7) * (s - 20.0) / 20.0
            } else {
                21.8 + (-6.1 - 21.8) * (s - 40.0) / 20.0
            }
        }
        (None, None) => 0.0,
    };
    Some(json!({
        recipe_color::BW_TONING_BANDS[0].name(): shadows,
        recipe_color::BW_TONING_BANDS[1].name(): highlights,
        recipe_color::BALANCE.name(): round(balance),
        recipe_color::TONE_PAPER.name(): 85.0,
    }))
}

pub fn convert_costyle_to_preset(content: &str, fallback_name: &str) -> Result<Preset, String> {
    if !content.contains("<SL") && !content.contains("<DL") {
        return Err("Not a Capture One style".to_string());
    }
    let s = entries(content);
    let num = |key: &str| s.get(key).and_then(|v| v.trim().parse::<f64>().ok());
    let mut adjustments = Map::new();

    // Tone and presence, as Rawtonic values that reproduce Capture One's
    // measured change by lightness (three photos, notes: reference/
    // capture-one-tools.md): Highlight ×0.5 raising / ×0.56 lowering (the
    // older HighlightRecovery recovers, i.e. lowers), Shadow by
    // `shadows_amount` (48 photos),
    // White ×0.69 / ×0.44, Black ×0.65 / ×0.79, Contrast ×2.25 / ×0.9,
    // Brightness ÷43.5, Saturation ×0.73, Dehaze ×0.78; Exposure 1:1.
    let signed = |v: f64, up: f64, down: f64| v * if v > 0.0 { up } else { down };
    if let Some(v) = num("Exposure") {
        put(&mut adjustments, tone::EXPOSURE.name(), v, -5.0, 5.0);
    }
    if let Some(v) = num("Contrast") {
        put(
            &mut adjustments,
            tone::CONTRAST.name(),
            signed(v, 2.25, 0.9),
            -100.0,
            100.0,
        );
    }
    if let Some(v) = num("Brightness") {
        put(
            &mut adjustments,
            tone::BRIGHTNESS.name(),
            v / 43.5,
            -5.0,
            5.0,
        );
    }
    if let Some(v) = num("Saturation") {
        put(
            &mut adjustments,
            recipe_color::SATURATION.name(),
            0.73 * v,
            -100.0,
            100.0,
        );
    }
    let highlights = num("HighlightRecoveryEx").map_or(0.0, |v| signed(v, 0.5, 0.56))
        - 0.56 * num("HighlightRecovery").unwrap_or(0.0);
    put(
        &mut adjustments,
        tone::HIGHLIGHTS.name(),
        highlights,
        -100.0,
        100.0,
    );
    if let Some(v) = num("ShadowRecovery") {
        put(
            &mut adjustments,
            tone::SHADOWS.name(),
            shadows_amount(v),
            -100.0,
            100.0,
        );
    }
    if let Some(v) = num("WhiteRecovery") {
        put(
            &mut adjustments,
            tone::WHITES.name(),
            signed(v, 0.69, 0.44),
            -100.0,
            100.0,
        );
    }
    if let Some(v) = num("BlackRecovery") {
        put(
            &mut adjustments,
            tone::BLACKS.name(),
            signed(v, 0.65, 0.79),
            -100.0,
            100.0,
        );
    }
    if let Some(v) = num("DehazeAmount") {
        put(
            &mut adjustments,
            rawtonic_recipe::detail::DEHAZE.name(),
            0.78 * v,
            -100.0,
            100.0,
        );
    }
    // Clarity and Structure change local contrast, which these lightness
    // shifts do not see; their ratios come from the band contrast measured
    // in notes: reference/tone-controls.md: Clarity ±50 moved medium contrast
    // ×0.98/×1.09 in Capture One and ×0.95/×1.21 at Rawtonic ±50,
    // Structure ×0.71/×1.84 against ×0.74/×1.49.
    if let Some(v) = num("Clarity") {
        put(
            &mut adjustments,
            rawtonic_recipe::detail::CLARITY.name(),
            signed(v, 0.5, 0.4),
            -100.0,
            100.0,
        );
    }
    if let Some(v) = num("ClarityStructure") {
        put(
            &mut adjustments,
            rawtonic_recipe::detail::STRUCTURE.name(),
            signed(v, 1.5, 1.0),
            -100.0,
            100.0,
        );
    }
    // Unmeasured scales: vignetting in EV, grain size, sharpening (Capture One's
    // default 160 / 0.8 px ≈ Lightroom's 40 / 1.0), moiré pattern 1–20 and
    // purple fringing 0–100.
    if let Some(v) = s
        .get("Vignetting")
        .and_then(|v| v.split('|').next()?.trim().parse::<f64>().ok())
    {
        put(
            &mut adjustments,
            effects::VIGNETTE_AMOUNT.name(),
            25.0 * v,
            -100.0,
            100.0,
        );
    }
    if let Some(impact) = num("FilmGrainAmount") {
        let kind = num("FilmGrainType").map_or(0, |t| t.round() as i64);
        let granularity = num("FilmGrainGranularity")
            .unwrap_or(50.0)
            .clamp(0.0, 100.0);
        // Capture One's grain types onto film grain (user decision
        // 2026-10-27), fitted on a grey chart (notes: reference/grain.md
        // "Imports"): Size per Granularity 0 / 50 / 100 and one Roughness
        // per type so the grain's spectrum (centroid, share below 0.05
        // cycles/px) matches; Impact onto Amount by the midtone strength at
        // Impact 50 against film grain at Amount 50. FilmGrainType 0-5:
        // Fine (also Capture One's default; Granularity does nothing),
        // Silver Rich, Soft, Cubic, Tabular, Harsh.
        let (roughness, at) = match kind {
            1 => (100.0, [(7.1, 0.36), (17.3, 0.60), (21.4, 1.25)]),
            2 => (100.0, [(7.9, 0.58), (11.3, 0.90), (18.2, 1.33)]),
            3 => (99.0, [(10.1, 0.46), (14.8, 0.75), (22.5, 1.16)]),
            4 => (11.0, [(37.8, 0.46), (48.6, 0.84), (61.2, 1.45)]),
            5 => (0.0, [(49.6, 0.74), (60.0, 1.23), (63.1, 2.20)]),
            _ => (27.0, [(5.0, 0.63); 3]),
        };
        let (lo, hi, t) = if granularity <= 50.0 {
            (at[0], at[1], granularity / 50.0)
        } else {
            (at[1], at[2], granularity / 50.0 - 1.0)
        };
        let (size, strength) = (lo.0 + t * (hi.0 - lo.0), lo.1 + t * (hi.1 - lo.1));
        let v = impact * strength;
        put(
            &mut adjustments,
            effects::GRAIN_AMOUNT.name(),
            v,
            0.0,
            100.0,
        );
        if v > 0.0 {
            // Explicit even at 0, so the photo's own values do not stay.
            adjustments.insert(effects::GRAIN_SIZE.name().into(), json!(size.round()));
            adjustments.insert(effects::GRAIN_ROUGHNESS.name().into(), json!(roughness));
            // Capture One's grain is monochrome.
            adjustments.insert(effects::GRAIN_COLOR.name().into(), json!(0));
            adjustments.insert(
                rawtonic_engine::image_processing::GRAIN_VERSION_KEY.into(),
                json!(rawtonic_engine::image_processing::GRAIN_VERSION),
            );
        }
    }
    if let Some(v) = num("UsmAmount") {
        adjustments.insert(
            rawtonic_recipe::detail::SHARPNESS.name().into(),
            json!((v / 4.0).clamp(0.0, 150.0).round()),
        );
        if let Some(r) = num("UsmRadius") {
            put(
                &mut adjustments,
                rawtonic_recipe::detail::SHARPEN_RADIUS.name(),
                r,
                0.5,
                3.0,
            );
        }
    }
    if let Some(m) = s.get("Moire").and_then(|v| numbers(v, ';'))
        && m.len() == 2
        && m[0] > 0.0
    {
        put(
            &mut adjustments,
            rawtonic_recipe::detail::MOIRE_AMOUNT.name(),
            m[0],
            0.0,
            100.0,
        );
        put(
            &mut adjustments,
            rawtonic_recipe::detail::MOIRE_PATTERN.name(),
            (m[1] - 1.0) / 19.0 * 100.0,
            0.0,
            100.0,
        );
    }
    if let Some(v) = num("PurpleFringingAmount") {
        put(
            &mut adjustments,
            rawtonic_recipe::detail::DEFRINGE_PURPLE_AMOUNT.name(),
            v / 5.0,
            0.0,
            20.0,
        );
    }
    // Color Balance → one colour grading.
    let mut grading = Map::new();
    for (key, region, map, index) in [
        (
            "ColorBalance",
            recipe_color::GRADING_WHEELS[3].name(),
            &MASTER,
            None,
        ),
        (
            "ColorBalanceShadow",
            recipe_color::GRADING_WHEELS[0].name(),
            &SHADOW,
            Some(0),
        ),
        (
            "ColorBalanceMidtone",
            recipe_color::GRADING_WHEELS[1].name(),
            &MIDTONE,
            Some(1),
        ),
        (
            "ColorBalanceHighlight",
            recipe_color::GRADING_WHEELS[2].name(),
            &HIGHLIGHT,
            Some(2),
        ),
    ] {
        if let Some(decoded) = s.get(key).and_then(|v| decode_color_balance(v)) {
            let w = wheel(map, index, decoded);
            if w[recipe_color::SATURATION.name()] != json!(0.0)
                || w[recipe_color::LUMINANCE.name()] != json!(0.0)
            {
                grading.insert(region.to_string(), w);
            }
        }
    }

    // Black & White: six sensitivities onto the eight-channel mix (orange
    // and purple between their neighbours); split toning onto B&W Toning
    // (`bw_toning`).
    if num("BwEnabled").is_some_and(|v| v != 0.0) {
        adjustments.insert(recipe_color::BLACK_AND_WHITE.name().into(), json!(true));
        let bw = |key: &str| num(key).unwrap_or(0.0).clamp(-100.0, 100.0);
        let (r, y, g, c, b, m) = (
            bw("BwRed"),
            bw("BwYellow"),
            bw("BwGreen"),
            bw("BwCyan"),
            bw("BwBlue"),
            bw("BwMagenta"),
        );
        let mix = [
            (recipe_color::GRAY_CHANNELS[0].name(), r),
            (recipe_color::GRAY_CHANNELS[1].name(), (r + y) / 2.0),
            (recipe_color::GRAY_CHANNELS[2].name(), y),
            (recipe_color::GRAY_CHANNELS[3].name(), g),
            (recipe_color::GRAY_CHANNELS[4].name(), c),
            (recipe_color::GRAY_CHANNELS[5].name(), b),
            (recipe_color::GRAY_CHANNELS[6].name(), (b + m) / 2.0),
            (recipe_color::GRAY_CHANNELS[7].name(), m),
        ];
        if mix.iter().any(|(_, v)| *v != 0.0) {
            let mix: Map<String, Value> = mix
                .iter()
                .map(|(k, v)| (k.to_string(), json!(v.round())))
                .collect();
            adjustments.insert(recipe_color::GRAY_MIXER.name().into(), Value::Object(mix));
        }
        if let Some(toning) = bw_toning(&num) {
            adjustments.insert(recipe_color::BW_TONING.name().into(), toning);
        }
    }
    if !grading.is_empty() {
        adjustments.insert(
            recipe_color::COLOR_GRADING.name().into(),
            Value::Object(grading),
        );
    }

    if let Some(levels) = levels(&s) {
        adjustments.insert("levels".into(), levels);
    }
    // Capture One's RGB curve is Rawtonic's RGB curve and its Luma curve,
    // which keeps saturation, the Luminance curve. On photographs Capture One
    // evaluates its curves on a wider, gamma-1.8-like encoding than the
    // display values the points are drawn on (notes: reference/point-curve.md,
    // benchmark-results/scr1-2026-11-23), so they come over close, not
    // exactly (`untranslated_settings` says so).
    let mut curves = Map::new();
    for (key, channel) in [
        ("GradationCurve", "luma"),
        ("GradationCurveY", "luminance"),
        ("GradationCurveRed", "red"),
        ("GradationCurveGreen", "green"),
        ("GradationCurveBlue", "blue"),
    ] {
        if let Some(points) = s.get(key).and_then(|v| curve(v)) {
            curves.insert(channel.into(), points);
        }
    }
    if !curves.is_empty() {
        let mut full = serde_json::to_value(default_curves()).unwrap_or(json!({}));
        for (k, v) in curves {
            full[k] = v;
        }
        adjustments.insert(masks::CURVES.name().into(), full);
        adjustments.insert(masks::CURVE_MODE.name().into(), json!("point"));
    }

    let mut color_editor_untranslated = false;
    if let Some(value) = s.get("ColorCorrections") {
        let (ranges, untranslated) = color_editor_ranges(value);
        color_editor_untranslated = untranslated;
        if !ranges.is_empty() {
            adjustments.insert(
                recipe_color::COLOR_RANGES.name().into(),
                Value::Array(ranges),
            );
        }
    }

    let skipped: Vec<&str> = ["ICCProfile", "FilmCurve", "WhiteBalance"]
        .into_iter()
        .filter(|k| s.get(*k).is_some_and(|v| !v.is_empty()))
        .chain(color_editor_untranslated.then_some("ColorCorrections"))
        .collect();
    if !skipped.is_empty() {
        log::info!("Capture One style import: not translated {skipped:?}");
    }
    if adjustments.is_empty() && !skipped.is_empty() {
        return Err(format!(
            "Its look lives in {} — Capture One's own rendering, which Rawtonic does not read",
            skipped.join(", ")
        ));
    }

    let mut name = s
        .get("Name")
        .filter(|n| !n.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| fallback_name.to_string());
    // Part of such a style's look stays behind; say so where it is chosen.
    if skipped
        .iter()
        .any(|k| *k == "ICCProfile" || *k == "FilmCurve")
    {
        name.push_str(" (without its ICC look)");
    }
    Ok(Preset {
        id: Uuid::new_v4().to_string(),
        name,
        adjustments: Value::Object(adjustments),
        include_masks: Some(false),
        include_crop_transform: Some(false),
        preset_type: Some("style".to_string()),
        tool_keys: None,
    })
}

fn default_curves() -> Value {
    let identity = json!([{"x": 0, "y": 0}, {"x": 255, "y": 255}]);
    json!({
        "luma": identity,
        "red": identity,
        "green": identity,
        "blue": identity,
    })
}

/// Whether a Capture One Color Editor entry contains a range that was
/// approximated or left out.
pub(crate) fn color_editor_is_partial(value: &str) -> bool {
    color_editor_ranges(value).1
}

/// Settings in a style that `convert_costyle_to_preset` cannot fully translate
/// (see the module comment), as codes the import report names: `profile`,
/// `filmCurve`, `colorEditor`, `whiteBalance`, `noiseReduction`, `lens`,
/// and `curves` for curves that come over only approximately (measured: a
/// few levels off Capture One's renders). `colorEditor` also covers approximate
/// skin ranges, unsupported bounds/clipped values, unknown/malformed entries,
/// inverted/all-colour ranges and ranges beyond the recipe limits.
/// Only settings that change something, or cannot be interpreted, are listed, so a `.cos` file's
/// defaults (ICC `EMBEDDED`, an `Auto` film curve, white balance `1;1;1`,
/// zero amounts) report nothing.
pub fn untranslated_settings(content: &str) -> Vec<&'static str> {
    let s = entries(content);
    let nonzero = |key: &str| {
        s.get(key).is_some_and(|v| {
            v.split([';', ','])
                .any(|n| n.trim().parse::<f64>().is_ok_and(|n| n != 0.0))
        })
    };
    // An image's settings file (`.cos`) holds every setting of that image,
    // so its camera's own profile, white balance and default noise
    // reduction are no part of a look; a style holds only what it sets.
    let settings_file = content.contains("<IMG>") || content.contains("<AL");
    let mut out = Vec::new();
    if s.get("ICCProfile").is_some_and(|v| {
        let v = v.trim();
        !v.is_empty() && v != "EMBEDDED" && !v.to_ascii_lowercase().contains("generic")
    }) {
        out.push("profile");
    }
    if s.get("FilmCurve")
        .is_some_and(|v| !v.trim().is_empty() && !v.contains("Auto"))
    {
        out.push("filmCurve");
    }
    // Approximate skin ranges and unsupported, clipped, malformed, unknown
    // or excess colour ranges (see color_editor_ranges).
    if s.get("ColorCorrections")
        .is_some_and(|v| color_editor_is_partial(v))
    {
        out.push("colorEditor");
    }
    if !settings_file
        && s.get("WhiteBalance").is_some_and(|v| {
            v.split(';').any(|n| {
                n.trim()
                    .parse::<f64>()
                    .is_ok_and(|n| (n - 1.0).abs() > 1e-6)
            })
        })
    {
        out.push("whiteBalance");
    }
    // Capture One's defaults: luminance, colour and detail 50, surface 0.
    if [
        ("NrAmount", 50.0),
        ("CnrAmount", 50.0),
        ("NoiseDetailsAmount", 50.0),
        ("SurfaceSmoothnessAmount", 0.0),
    ]
    .iter()
    .any(|(k, default)| {
        s.get(*k)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .is_some_and(|v| v != *default)
    }) {
        out.push("noiseReduction");
    }
    if [
        "GradationCurve",
        "GradationCurveY",
        "GradationCurveRed",
        "GradationCurveGreen",
        "GradationCurveBlue",
    ]
    .iter()
    .any(|k| s.get(*k).is_some_and(|v| curve(v).is_some()))
    {
        out.push("curves");
    }
    if s.get("ShadowRecovery")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .is_some_and(shadows_beyond_reach)
    {
        out.push(SHADOWS_BEYOND_REACH);
    }
    if [
        "GeometryKeystoneTiltX",
        "GeometryKeystoneTiltY",
        "LensShift",
        "LensTilt",
        "LensLccLightFalloffAmount",
    ]
    .iter()
    .any(|k| nonzero(k))
    {
        out.push("lens");
    }
    out
}

#[cfg(test)]
mod tests {
    /// Capture One's Shadow maps onto the Shadows amount with its measured
    /// effect (notes: benchmark-results/shg4-2026-11-22, impt2-2026-11-28):
    /// monotone, 0 at 0, ±100
    /// where Capture One reaches further, and reported there.
    #[test]
    fn capture_one_shadow_maps_onto_the_amount_with_its_lift() {
        use super::{shadows_amount, shadows_beyond_reach, untranslated_settings};
        let mut last = -100.0;
        for i in -1000..=1000 {
            let value = f64::from(i) / 10.0;
            let amount = shadows_amount(value);
            assert!(amount >= last, "{value}");
            assert!((-100.0..=100.0).contains(&amount));
            last = amount;
        }
        assert_eq!(shadows_amount(0.0), 0.0);
        assert_eq!(shadows_amount(20.0), 59.0);
        assert!((shadows_amount(25.0) - 65.5).abs() < 1e-9);
        assert_eq!(shadows_amount(70.0), 100.0);
        assert_eq!(shadows_amount(-80.0), -100.0);
        assert!(!shadows_beyond_reach(61.9) && shadows_beyond_reach(62.0));
        assert!(!shadows_beyond_reach(-72.4) && shadows_beyond_reach(-73.0));
        let style = |v: &str| format!(r#"<SL><E K="ShadowRecovery" V="{v}"/></SL>"#);
        assert!(untranslated_settings(&style("80")).contains(&"shadowsBeyondReach"));
        assert!(!untranslated_settings(&style("40")).contains(&"shadowsBeyondReach"));
    }

    /// Capture One's lowered Shadow comes over with its measured effect
    /// (notes: benchmark-results/impt2-2026-11-28): −10…−40 one to one, then
    /// along Capture One's lift of the darkest quarter (−50 → −61.6) to −100
    /// at −72.4.
    #[test]
    fn capture_one_lowered_shadow_translates_by_its_measured_effect() {
        use super::{shadows_amount, shadows_beyond_reach};
        for (value, amount) in [
            (-10.0, -10.0),
            (-20.0, -20.0),
            (-30.0, -30.0),
            (-40.0, -40.0),
            (-50.0, -61.6),
            (-72.4, -100.0),
            (-100.0, -100.0),
        ] {
            assert!(
                (shadows_amount(value) - amount).abs() < 1e-9,
                "{value}: {}",
                shadows_amount(value)
            );
        }
        assert!((shadows_amount(-45.0) + 50.8).abs() < 1e-9);
        assert!(!shadows_beyond_reach(-72.4) && shadows_beyond_reach(-73.0));
    }

    /// Converts every style and settings file listed in `COSTYLE_LIST` (one
    /// path per line) and prints what came over and what did not; checks
    /// that nothing fails on real files. `cargo test -p rawtonic-app --lib
    /// converts_real_styles -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn converts_real_styles() {
        let list = std::fs::read_to_string(std::env::var("COSTYLE_LIST").unwrap()).unwrap();
        let (mut ok, mut failed, mut with_ranges) = (0, 0, 0);
        let mut reports = std::collections::BTreeMap::<String, usize>::new();
        for path in list.lines().filter(|l| !l.is_empty()) {
            let Ok(content) = std::fs::read_to_string(path) else {
                continue;
            };
            match super::convert_costyle_to_preset(&content, "x") {
                Ok(preset) => {
                    ok += 1;
                    if preset.adjustments.get("colorRanges").is_some() {
                        with_ranges += 1;
                    }
                }
                Err(_) => failed += 1,
            }
            for code in super::untranslated_settings(&content) {
                *reports.entry(code.to_string()).or_default() += 1;
            }
        }
        println!(
            "converted {ok}, refused {failed}, with colour ranges {with_ranges}, untranslated {reports:?}"
        );
    }

    #[test]
    fn imports_skin_uniformity_without_amount_shifts() {
        let style = r#"<SL><E K="ColorCorrections" V="1,1,2,0,0,0,180,120,90,-25,35,-100,100,15,40,0,60,80"/></SL>"#;
        let a = super::convert_costyle_to_preset(style, "skin")
            .unwrap()
            .adjustments;
        let r = &a["colorRanges"][0];
        assert_eq!(r["kind"], json!("skin"));
        let (l, c, h) = super::srgb_to_oklch([180.0 / 255.0, 120.0 / 255.0, 90.0 / 255.0]);
        for (key, expected) in [("hue", h), ("chroma", c), ("lightness", l)] {
            assert!((r[key].as_f64().unwrap() - expected).abs() < 0.001, "{key}");
        }
        for (key, expected) in [
            ("hueUniformity", 36.0),
            ("saturationUniformity", 18.0),
            ("lightnessUniformity", 20.0),
        ] {
            assert!((r[key].as_f64().unwrap() - expected).abs() < 0.001, "{key}");
        }
        assert_eq!(
            super::untranslated_settings(style),
            ["colorEditor"],
            "approximation must be visible"
        );
    }

    #[test]
    fn reports_unsupported_skin_fields_and_keeps_supported_amounts() {
        // Upper saturation bound is not represented by the range model.
        let style = r#"<SL><E K="ColorCorrections" V="1,1,2,3,-10,1,180,120,90,-30,30,-100,60,15,0,0,0,0"/></SL>"#;
        let a = super::convert_costyle_to_preset(style, "skin")
            .unwrap()
            .adjustments;
        assert_eq!(a["colorRanges"][0]["kind"], json!("skin"));
        let r = &a["colorRanges"][0];
        assert!(r["hueShift"].as_f64().unwrap() > 0.0);
        // Skin Tone amounts act at 0.57 of the Advanced conversion; the
        // selection takes the Advanced tab's shape.
        assert!((r["saturation"].as_f64().unwrap() + 0.57 * 11.51).abs() < 0.001);
        assert!((r["lightnessShift"].as_f64().unwrap() - 0.57 * 16.65).abs() < 0.001);
        assert_eq!(r["chromaRange"], json!(100.0));
        assert_eq!(r["lightnessRange"], json!(100));
        assert_eq!(r["smoothness"], json!(66.835));
        assert_eq!(super::untranslated_settings(style), ["colorEditor"]);
        assert_eq!(
            super::untranslated_settings(&style.replace(",-100,60,", ",-100,100,")),
            ["colorEditor"],
            "amount-only skin selection is approximate too"
        );
        let advanced = style.replace("1,1,2,", "1,1,1,");
        assert_eq!(super::untranslated_settings(&advanced), ["colorEditor"]);
        assert!(
            super::untranslated_settings(&advanced.replace(",-100,60,", ",-100,100,")).is_empty()
        );
        let advanced = advanced.replace(",-100,60,", ",-100,100,");
        for partial in [
            advanced.replace(",100,15,", ",100,60,"), // smoothness outside the decoded range
            advanced.replace(",-100,100,", ",-101,100,"), // saturation floor clipped
            advanced.replace(",3,-10,1,", ",3,-10,100,"), // lightness shift clipped
        ] {
            assert_eq!(super::untranslated_settings(&partial), ["colorEditor"]);
        }
    }

    #[test]
    fn skin_entries_respect_enable_and_single_skin_range_limit() {
        let skin = "1,1,2,0,0,0,180,120,90,-30,30,-100,100,15,50,0,0,0";
        let (ranges, report) = super::color_editor_ranges(&format!("{skin};{skin}"));
        assert_eq!(ranges.len(), 1);
        assert!(report, "a second skin range must be reported");
        let (ranges, report) = super::color_editor_ranges(&skin.replacen("1,1,2", "1,0,2", 1));
        assert!(ranges.is_empty());
        assert!(!report);
        let (ranges, report) = super::color_editor_ranges(&skin.replace(",50,0,0,0", ",0,0,0,0"));
        assert!(ranges.is_empty());
        assert!(!report);
        let advanced = skin.replacen("1,1,2", "1,1,1", 1);
        assert!(
            super::color_editor_ranges(&advanced).0.is_empty(),
            "unused Basic/Advanced uniformity fields do nothing"
        );
        let advanced = "1,1,1,5,0,0,180,120,90,-30,30,-100,100,15,0,0,0,0";
        let mixed = format!("{advanced};{skin}");
        let (ranges, report) = super::color_editor_ranges(&mixed);
        assert_eq!(ranges.len(), 2);
        assert!(report, "skin uniformity is approximate");
        assert!(ranges[0].get("kind").is_none());
        assert_eq!(ranges[1]["kind"], json!("skin"));
        let full = format!("{};{skin}", [advanced; 8].join(";"));
        assert_eq!(super::color_editor_ranges(&full).0.len(), 8);
        assert!(super::color_editor_ranges(&full).1);
    }

    #[test]
    fn malformed_or_unknown_active_color_entries_are_reported() {
        for entry in [
            "1,1,2,0,0,0,180,120,90", // truncated
            "1,1,2,0,0,0,180,120,90,-30,30,-100,100,15,NaN,0,0,0",
            "1,1,2,0,0,0,180,120,90,-30,30,-100,100,15,oops,0,0,0",
            "1,1,2,0,0,0,180,120,90,-30,30,-100,100,15,50,0,0,0,99", // future field
            "1,1,3,5,0,0,180,120,90,-30,30,-100,100,15,0,0,0,0",     // unknown list
            "1,1,2,0,0,0,180,120,90,-30,30,-100,100,15,50,1,0,0",    // inverted
            "0,1,2,0,0,0,180,120,90,-30,30,-100,100,15,50,0,0,0",    // all colours
        ] {
            // Keep a supported edit so this tests the partial-import report;
            // a style with only an unsupported look is refused outright.
            let style = format!(
                r#"<SL><E K="Exposure" V="0.1"/><E K="ColorCorrections" V="{entry}"/></SL>"#
            );
            let a = super::convert_costyle_to_preset(&style, "x")
                .unwrap()
                .adjustments;
            assert!(a.get("colorRanges").is_none(), "{entry}");
            assert_eq!(
                super::untranslated_settings(&style),
                ["colorEditor"],
                "{entry}"
            );
        }
    }

    #[test]
    fn translates_color_editor_ranges() {
        // A red range turned and desaturated, a disabled one, an unchanged
        // one and an all-colours entry (not translatable).
        let (ranges, untranslated) = super::color_editor_ranges(
            "1,1,1,10,-50,3,255,0,0,-30,30,-100,100,15,0,0,0,0;\
             1,0,1,10,0,0,0,255,0,-30,30,-100,100,15,0,0,0,0;\
             1,1,1,0,0,0,0,0,255,-30,30,-100,100,15,0,0,0,0;\
             0,1,1,0,30,0,255,0,0,-30,30,-100,100,15,0,0,0,0",
        );
        assert!(untranslated);
        // Pin every imported field; only the generated identifier varies.
        let mut pinned = ranges[0].clone();
        pinned.as_object_mut().unwrap().remove("id");
        assert_eq!(
            pinned,
            json!({"chroma":0.12,"chromaRange":100.0,"hue":28.246,"hueRange":45.658,"hueShift":18.439,"hueUniformity":0,"lightness":0.5,"lightnessRange":100,"lightnessShift":49.95,"lightnessUniformity":0,"saturation":-57.55,"saturationUniformity":0,"smoothness":45.835})
        );
        assert_eq!(ranges.len(), 1);
        // The same numbers as the fitting script (notes: scripts/reference/
        // c1_color_editor/fit.py).
        let close = |key: &str, want: f64| {
            let got = ranges[0][key].as_f64().unwrap();
            assert!((got - want).abs() < 0.01, "{key}: {got} vs {want}");
        };
        close("hue", 28.246);
        close("hueRange", 45.656);
        close("smoothness", 45.835);
        close("hueShift", 18.439);
        close("saturation", -57.55);
        close("lightnessShift", 49.953);
        close("chromaRange", 100.0);
        let (skin, _) =
            super::color_editor_ranges("1,1,1,-5,-20,2,230,170,140,-20,20,-100,100,15,0,0,0,0");
        assert!((skin[0]["hue"].as_f64().unwrap() - 51.53).abs() < 0.01);
        assert!((skin[0]["hueRange"].as_f64().unwrap() - 42.663).abs() < 0.01);
        assert!((skin[0]["hueShift"].as_f64().unwrap() + 16.998).abs() < 0.01);
        assert!(super::untranslated_settings(
            r#"<SL><E K="ColorCorrections" V="1,1,1,10,0,0,255,0,0,-30,30,-100,100,15,0,0,0,0"/></SL>"#
        )
        .is_empty());
    }

    #[test]
    fn reports_untranslated_settings_only_when_they_change_something() {
        let defaults = r#"<SL><E K="ICCProfile" V="EMBEDDED"/>
            <E K="FilmCurve" V="FileSystemJpeg-Auto.fcrv"/><E K="WhiteBalance" V="1;1;1"/>
            <E K="NrAmount" V="50"/><E K="GeometryKeystoneAmount" V="100"/>
            <E K="ColorCorrections" V="1,1,1,0,0,0,255,0,168.9,-7.1,7.1,-100,100,15,0,0,0,0;0,1,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0"/></SL>"#;
        assert!(super::untranslated_settings(defaults).is_empty());
        // An image's settings file: its camera profile and white balance.
        let image = r#"<IMG><AL><E K="ICCProfile" V="FujiX100V-Generic.icm"/>
            <E K="WhiteBalance" V="1.9;1;1.4"/><E K="CnrAmount" V="50"/></AL></IMG>"#;
        assert!(super::untranslated_settings(image).is_empty());
        let style = r#"<SL><E K="ICCProfile" V="Warm Film Look.icc"/>
            <E K="FilmCurve" V="Film Extra Shadow.fcrv"/><E K="WhiteBalance" V="1.2;1;0.9"/>
            <E K="NrAmount" V="40"/><E K="GeometryKeystoneTiltY" V="-12"/>
            <E K="ColorCorrections" V="1,1,1,10,0,0,255,0,168.9,-7.1,7.1,-100,100,15,0,1,0,0"/></SL>"#;
        assert_eq!(
            super::untranslated_settings(style),
            [
                "profile",
                "filmCurve",
                "colorEditor",
                "whiteBalance",
                "noiseReduction",
                "lens"
            ]
        );
    }

    use super::*;

    /// Writes each style in `$COSTYLE_FILES` (`;`-separated) as a Rawtonic
    /// recipe next to it (`<file>.json`).
    #[test]
    #[ignore = "tool: needs COSTYLE_FILES"]
    fn write_converted_styles() {
        for path in std::env::var("COSTYLE_FILES").unwrap().split(';') {
            let content = std::fs::read_to_string(path).unwrap();
            let preset = convert_costyle_to_preset(&content, "style").unwrap();
            std::fs::write(format!("{path}.json"), preset.adjustments.to_string()).unwrap();
        }
    }

    #[test]
    fn color_balance_multipliers_decode_as_capture_one_wrote_them() {
        // Written by Capture One 16 for known settings (test session).
        let cases = [
            ("1;0.970000028610229;0.939999997615814", (30.0, 0.2, 0.0)),
            (
                "0.909333288669586;1.03333330154419;0.909333288669586",
                (120.0, 0.4, 0.1),
            ),
            (
                "0.864499986171722;0.921500027179718;0.949999988079071",
                (200.0, 0.3, -0.2),
            ),
            (
                "1.10000002384186;1.10000002384186;0.935000061988831",
                (60.0, 0.5, 0.3),
            ),
            ("1;0.85;0.85", (0.0, 0.5, 0.0)),
        ];
        for (stored, (h, s, l)) in cases {
            let (hue, sat, light) = decode_color_balance(stored).unwrap();
            assert!((hue - h).abs() < 0.5, "{stored}: hue {hue}");
            assert!((sat - s).abs() < 0.005, "{stored}: sat {sat}");
            assert!((light - l).abs() < 0.005, "{stored}: lightness {light}");
        }
        assert_eq!(decode_color_balance("1;1;1"), Some((0.0, 0.0, 0.0)));
        assert_eq!(decode_color_balance("1;1"), None);
    }

    #[test]
    fn a_style_becomes_one_rawtonic_preset() {
        let style = r#"<?xml version="1.0" encoding="utf-8"?>
<SL Engine="1300">
 <E K="Name" V="Warm matte"/>
 <E K="Exposure" V="0.37"/>
 <E K="Contrast" V="17"/>
 <E K="HighlightRecoveryEx" V="23"/>
 <E K="ShadowRecovery" V="29"/>
 <E K="Clarity" V="40"/>
 <E K="ColorBalanceShadow" V="0.909333288669586;1.03333330154419;0.909333288669586"/>
 <E K="Highlight" V="0.901960790157318;1;1;0.941176474094391"/>
 <E K="Midtone" V="0;0;0;0.25"/>
 <E K="TargetShadow" V="0;0;0;0.0196078438311815"/>
 <E K="GradationCurve" V="0,0.05;0.5,0.55;1,1"/>
 <E K="ICCProfile" V="Film.icc"/>
</SL>"#;
        let preset = convert_costyle_to_preset(style, "file").unwrap();
        let a = &preset.adjustments;
        assert_eq!(preset.name, "Warm matte (without its ICC look)");
        assert_eq!(a["exposure"], json!(0.37));
        assert_eq!(a["contrast"], json!(38.25));
        assert_eq!(a["highlights"], json!(11.5));
        assert_eq!(a["shadows"], json!(70.7));
        assert_eq!(a["clarity"], json!(20.0));
        // Shadow wheel: green, lifted.
        let shadows = &a["colorGrading"]["shadows"];
        assert!((100.0..=150.0).contains(&shadows["hue"].as_f64().unwrap()));
        assert!(shadows["saturation"].as_f64().unwrap() > 10.0);
        assert!(shadows["luminance"].as_f64().unwrap() > 0.0);
        // Levels: RGB composite is the fourth value.
        assert_eq!(a["levels"]["rgb"]["inWhite"], json!(240.0));
        assert_eq!(a["levels"]["red"]["inWhite"], json!(230.0));
        assert_eq!(a["levels"]["rgb"]["outBlack"], json!(5.0));
        assert!(a["levels"]["rgb"]["gamma"].as_f64().unwrap() > 1.3);
        // Three points are a parabola in Capture One: the samples lie on it
        // (y = 0.05 + 1.05x − 0.1x² through (0, .05), (.5, .55), (1, 1)),
        // the control points stay.
        let luma = a["curves"]["luma"].as_array().unwrap();
        assert_eq!(luma.len(), 12);
        assert!(luma.contains(&json!({"x": 127.5, "y": 140.25})));
        for p in luma {
            let x = p["x"].as_f64().unwrap() / 255.0;
            let y = p["y"].as_f64().unwrap() / 255.0;
            assert!((y - (0.05 + 1.05 * x - 0.1 * x * x)).abs() < 0.0001);
        }
        assert_eq!(a["curves"]["red"].as_array().unwrap().len(), 2);
        assert!(a["curves"].get("luminance").is_none());
    }

    #[test]
    fn the_luma_curve_becomes_the_luminance_curve() {
        // Capture One's Luma curve keeps saturation (measured), as the
        // Luminance curve does; it no longer lands on the RGB curve.
        let style =
            r#"<SL><E K="GradationCurveY" V="0,0;0.251,0.188;0.502,0.502;0.753,0.816;1,1"/></SL>"#;
        let a = convert_costyle_to_preset(style, "luma")
            .unwrap()
            .adjustments;
        assert_eq!(a["curves"]["luminance"].as_array().unwrap().len(), 12);
        assert!(
            a["curves"]["luminance"]
                .as_array()
                .unwrap()
                .contains(&json!({"x": 64.01, "y": 47.94}))
        );
        assert_eq!(a["curves"]["luma"].as_array().unwrap().len(), 2);
        assert_eq!(
            rawtonic_engine::point_curve::luminance_points(&a["curves"]).len(),
            12
        );
        // The import report says the curves come over only approximately;
        // neutral curves report nothing.
        assert_eq!(super::untranslated_settings(style), vec!["curves"]);
        assert!(
            super::untranslated_settings(r#"<SL><E K="GradationCurve" V="0,0;1,1"/></SL>"#)
                .is_empty()
        );
    }

    #[test]
    fn curves_follow_capture_ones_interpolation_between_their_points() {
        // Capture One draws four points as a natural cubic spline, which
        // overshoots below black here; the renderer's monotone cubic would
        // not (measured on a ramp: benchmark-results/scr1-2026-11-23).
        let style = r#"<SL><E K="GradationCurve" V="0,0;0.3,0.1;0.6,0.9;1,1"/></SL>"#;
        let a = convert_costyle_to_preset(style, "steep")
            .unwrap()
            .adjustments;
        let luma = a["curves"]["luma"].as_array().unwrap();
        assert_eq!(luma.len(), 12, "four of the 16 slots stay free for edits");
        for control in [(76.5, 25.5), (153.0, 229.5), (0.0, 0.0), (255.0, 255.0)] {
            assert!(luma.contains(&json!({"x": control.0, "y": control.1})));
        }
        // Spline value at x = 0.225 is 0.0009 (0.22 of 255); below its
        // undershoot at x = 0.075…0.15 the curve is clipped to black.
        assert!(luma.iter().any(|p| {
            (p["x"].as_f64().unwrap() - 57.375).abs() < 0.01
                && (p["y"].as_f64().unwrap() - 0.22).abs() < 0.01
        }));
        assert!(luma.contains(&json!({"x": 38.25, "y": 0.0})));
        let xs: Vec<f64> = luma.iter().map(|p| p["x"].as_f64().unwrap()).collect();
        assert!(xs.windows(2).all(|w| w[0] < w[1]));
        assert!(
            luma.iter()
                .all(|p| (0.0..=255.0).contains(&p["y"].as_f64().unwrap()))
        );
    }

    #[test]
    fn lines_and_long_curves_keep_their_own_points() {
        let line = r#"<SL><E K="GradationCurve" V="0,0.1;1,1"/></SL>"#;
        let a = convert_costyle_to_preset(line, "line").unwrap().adjustments;
        assert_eq!(a["curves"]["luma"].as_array().unwrap().len(), 2);
        let many: Vec<String> = (0..20)
            .map(|i| format!("{},{}", i as f64 / 19.0, (i as f64 / 19.0).powf(1.2)))
            .collect();
        let style = format!(r#"<SL><E K="GradationCurve" V="{}"/></SL>"#, many.join(";"));
        let a = convert_costyle_to_preset(&style, "long")
            .unwrap()
            .adjustments;
        assert_eq!(a["curves"]["luma"].as_array().unwrap().len(), 20);
    }

    #[test]
    fn advanced_tab_ranges_and_their_uniformity_are_translated() {
        // Capture One 16.9.1's Advanced tab writes field 2 = 0 (fresh pick:
        // hue ±20, saturation ±29.6, smoothness 20).
        let (ranges, untranslated) =
            super::color_editor_ranges("1,1,0,30,0,0,145,108,88,-20,20,-29.6,29.6,20,0,0,0,0");
        assert!(untranslated, "the saturation window is not carried over");
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0]["chromaRange"].as_f64(), Some(100.0));
        let smoothness = ranges[0]["smoothness"].as_f64().unwrap();
        assert!((smoothness - (35.05 + 0.719 * 20.0 + 21.0)).abs() < 0.01);
        assert!(ranges[0]["hueShift"].as_f64().unwrap() > 50.0);
        assert_eq!(ranges[0]["chroma"].as_f64(), Some(super::CE_CHROMA));
        assert_eq!(ranges[0]["hueUniformity"], json!(0));
        // Uniformity pulls towards the picked colour, which becomes the
        // centre (the shift-only range keeps its typical-pixel proxy).
        let (ranges, untranslated) =
            super::color_editor_ranges("1,1,0,0,0,0,145,108,88,-20,20,-100,100,20,100,0,40,60");
        assert!(!untranslated);
        assert_eq!(ranges.len(), 1);
        let r = &ranges[0];
        assert!(r.get("kind").is_none());
        let (l, c, h) = super::srgb_to_oklch([145.0 / 255.0, 108.0 / 255.0, 88.0 / 255.0]);
        for (key, expected) in [("hue", h), ("chroma", c), ("lightness", l)] {
            assert!((r[key].as_f64().unwrap() - expected).abs() < 0.001, "{key}");
        }
        assert_eq!(r["hueUniformity"], json!(90.0));
        assert_eq!(r["saturationUniformity"], json!(12.0));
        assert_eq!(r["lightnessUniformity"], json!(15.0));
        assert_eq!(r["chromaRange"].as_f64(), Some(100.0));
        // Lightness uniformity keeps the selection's hue midpoint and chroma
        // centre, so asymmetric hue edges come over; hue uniformity centres
        // the range on the picked hue and reports them.
        let asymmetric = "1,1,0,10,0,0,145,108,88,-5,60,-100,100,20,0,0,0,40";
        let (ranges, untranslated) = super::color_editor_ranges(asymmetric);
        let (shift_only, _) =
            super::color_editor_ranges(&asymmetric.replace(",0,0,0,40", ",0,0,0,0"));
        assert!(!untranslated);
        assert_eq!(ranges[0]["hue"], shift_only[0]["hue"]);
        assert_eq!(ranges[0]["chroma"], shift_only[0]["chroma"]);
        assert!((ranges[0]["lightness"].as_f64().unwrap() - l).abs() < 0.001);
        let (ranges, untranslated) =
            super::color_editor_ranges(&asymmetric.replace(",0,0,0,40", ",40,0,0,0"));
        assert!(untranslated);
        assert!((ranges[0]["hue"].as_f64().unwrap() - h).abs() < 0.001);
        // A restricted lower saturation bound is dropped too: reported.
        let (ranges, untranslated) =
            super::color_editor_ranges("1,1,0,30,0,0,145,108,88,-20,20,-50,100,20,0,0,0,0");
        assert_eq!(ranges.len(), 1);
        assert!(untranslated);
        // An unknown field-2 value is still refused.
        let (ranges, untranslated) =
            super::color_editor_ranges("1,1,3,30,0,0,145,108,88,-20,20,-100,100,20,0,0,0,0");
        assert!(ranges.is_empty() && untranslated);
    }

    #[test]
    fn black_and_white_maps_six_sensitivities_onto_eight_channels() {
        let style = r#"<SL><E K="BwEnabled" V="1"/><E K="BwRed" V="-40"/>
            <E K="BwYellow" V="20"/><E K="BwBlue" V="30"/><E K="BwMagenta" V="-10"/>
            <E K="BwLightHue" V="40"/><E K="BwLightSaturation" V="25"/></SL>"#;
        let a = convert_costyle_to_preset(style, "bw").unwrap().adjustments;
        assert_eq!(a["blackAndWhite"], json!(true));
        assert_eq!(a["grayMixer"]["orange"], json!(-10.0));
        assert_eq!(a["grayMixer"]["purple"], json!(10.0));
        // Split toning goes to B&W Toning, not Color Grading.
        assert!(a.get("colorGrading").is_none());
        let toning = &a["blackAndWhiteToning"];
        // 40° lies between the table's 30° and 60°: offset 2.5 → −1.9.
        assert_eq!(toning["highlights"]["hue"], json!(41.0));
        assert_eq!(toning["highlights"]["saturation"], json!(27.0));
        assert_eq!(toning["highlights"]["density"], json!(37.5));
        assert_eq!(toning["shadows"]["saturation"], json!(0.0));
        assert_eq!(toning["balance"], json!(-12.9));
        assert_eq!(toning["paper"], json!(85.0));
        assert_eq!(convert_costyle_to_preset(style, "bw").unwrap().name, "bw");
        // A hue that lands just below 360° comes in as 0°, as the slider holds it.
        let red = r#"<SL><E K="BwEnabled" V="1"/><E K="BwLightHue" V="10"/>
            <E K="BwLightSaturation" V="30"/></SL>"#;
        let a = convert_costyle_to_preset(red, "red").unwrap().adjustments;
        assert_eq!(a["blackAndWhiteToning"]["highlights"]["hue"], json!(0.0));
    }

    #[test]
    fn grain_sharpening_and_vignetting_come_along() {
        let style = r#"<SL><E K="FilmGrainAmount" V="50"/><E K="FilmGrainGranularity" V="70"/>
            <E K="UsmAmount" V="0"/><E K="Vignetting" V="-1|1|0|1"/><E K="Moire" V="20;8"/></SL>"#;
        let a = convert_costyle_to_preset(style, "g").unwrap().adjustments;
        // Fine: Granularity changes nothing in Capture One.
        assert_eq!(a["grainAmount"], json!(31.5));
        assert_eq!(a["grainSize"], json!(5.0));
        assert_eq!(a["grainRoughness"], json!(27.0));
        assert_eq!(a["sharpness"], json!(0.0));
        assert_eq!(a["vignetteAmount"], json!(-25.0));
        assert_eq!(a["moireAmount"], json!(20.0));
        assert!(a.get("grainStructure").is_none());
        assert_eq!(a["grainColor"], json!(0));
        assert_eq!(
            a["grainVersion"],
            json!(rawtonic_engine::image_processing::GRAIN_VERSION)
        );
    }

    #[test]
    fn grain_types_map_onto_film_grain_by_their_measured_spectrum() {
        let grain = |kind: i64, granularity: f64| {
            let style = format!(
                r#"<SL><E K="FilmGrainAmount" V="40"/><E K="FilmGrainType" V="{kind}"/><E K="FilmGrainGranularity" V="{granularity}"/></SL>"#
            );
            let a = convert_costyle_to_preset(&style, "g").unwrap().adjustments;
            (
                a["grainAmount"].as_f64().unwrap(),
                a["grainSize"].as_f64().unwrap(),
                a["grainRoughness"].as_f64().unwrap(),
            )
        };
        // Harsh is the coarsest type, Fine the finest; Granularity coarsens
        // and strengthens every type but Fine.
        assert_eq!(grain(5, 50.0), (49.2, 60.0, 0.0));
        assert_eq!(grain(0, 0.0), grain(0, 100.0));
        for kind in 1..=5 {
            let (fine, coarse) = (grain(kind, 0.0), grain(kind, 100.0));
            assert!(coarse.0 > fine.0 && coarse.1 > fine.1, "type {kind}");
            assert!(grain(kind, 50.0).1 > grain(0, 50.0).1, "type {kind}");
        }
        // Between the measured Granularities the mapping is linear.
        assert_eq!(grain(2, 25.0).1, ((7.9_f64 + 11.3) / 2.0).round());
        // Impact 100 at the strongest type stays within the slider.
        let style = r#"<SL><E K="FilmGrainAmount" V="100"/><E K="FilmGrainType" V="5"/><E K="FilmGrainGranularity" V="100"/></SL>"#;
        let a = convert_costyle_to_preset(style, "g").unwrap().adjustments;
        assert_eq!(a["grainAmount"], json!(100.0));
    }

    #[test]
    fn a_look_that_lives_only_in_an_icc_profile_is_refused_with_the_reason() {
        let style = r#"<SL><E K="ICCProfile" V="film.icc"/><E K="Name" V="Film"/></SL>"#;
        let error = convert_costyle_to_preset(style, "f").unwrap_err();
        assert!(error.contains("ICCProfile"), "{error}");
    }

    #[test]
    fn untouched_settings_add_nothing() {
        let style = r#"<SL><E K="Name" V="n"/><E K="ColorBalance" V="1;1;1"/>
            <E K="Highlight" V="1;1;1;1"/><E K="GradationCurve" V="0,0;1,1"/></SL>"#;
        let a = convert_costyle_to_preset(style, "x").unwrap().adjustments;
        assert_eq!(a, json!({}));
        assert!(convert_costyle_to_preset("{}", "x").is_err());
    }
}
