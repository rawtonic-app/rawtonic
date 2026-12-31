use rawtonic_engine::recipe_versions::{gradient, mask};
use rawtonic_recipe::color as recipe_color;
use rawtonic_recipe::detail;
use rawtonic_recipe::effects;
use rawtonic_recipe::geometry;
use rawtonic_recipe::lens;
use rawtonic_recipe::masks;
use rawtonic_recipe::tone;
use regex::Regex;
use regex::regex;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use uuid::Uuid;

use crate::file_management::Preset;

#[derive(Copy, Clone, Debug)]
enum Num {
    I(i64),
    F(f64),
}

fn parse_num(s: &str) -> Option<Num> {
    if let Ok(i) = s.parse::<i64>() {
        Some(Num::I(i))
    } else if let Ok(f) = s.parse::<f64>() {
        Some(Num::F(f))
    } else {
        None
    }
}

fn num_to_json(num: Num) -> Option<Value> {
    match num {
        Num::I(i) => Some(Value::Number(i.into())),
        Num::F(f) => serde_json::Number::from_f64(f).map(Value::Number),
    }
}

fn get_attr_as_f64(attrs: &HashMap<String, String>, key: &str) -> Option<f64> {
    attrs
        .get(key)
        .and_then(|s| s.trim_start_matches('+').parse::<f64>().ok())
}

fn extract_xmp_name(xmp_content: &str) -> Option<String> {
    regex!(r#"(?s)<crs:Name>.*?<rdf:Alt>.*?<rdf:li[^>]*>([^<]+)</rdf:li>.*?</crs:Name>"#)
        .captures(xmp_content)
        .and_then(|c| c.get(1).map(|m| m.as_str().trim().to_string()))
}

fn extract_tone_curve_points(xmp_str: &str, curve_name: &str) -> Option<Vec<Value>> {
    let pattern = format!(
        r"(?s)<crs:{}>\s*<rdf:Seq>(.*?)</rdf:Seq>\s*</crs:{}>",
        curve_name, curve_name
    );
    let re = Regex::new(&pattern).ok()?;
    let captures = re.captures(xmp_str)?;
    let seq_content = captures.get(1)?.as_str();

    let point_re = regex!(r"<rdf:li>(\d+),\s*(\d+)</rdf:li>");
    let mut points = Vec::new();

    for point_cap in point_re.captures_iter(seq_content) {
        let x: u32 = point_cap.get(1)?.as_str().parse().ok()?;
        let y: u32 = point_cap.get(2)?.as_str().parse().ok()?;

        let mut point = Map::new();
        point.insert("x".to_string(), Value::Number(x.into()));
        point.insert("y".to_string(), Value::Number(y.into()));
        points.push(Value::Object(point));
    }

    if points.is_empty() {
        None
    } else {
        Some(lightroom_curve(&points))
    }
}

/// Natural cubic spline through `knots` (sorted, distinct x), flat beyond
/// the ends: Camera Raw's point curve on display values, measured
/// 2026-10-21 (notes: reference/point-curve.md; 3-point curve 0.11 levels
/// mean, overshooting curve 0.21, where the renderer's Hermite through the
/// same points is 1.37 and 5.14 levels off).
fn natural_spline(knots: &[(f64, f64)], x: f64) -> f64 {
    let n = knots.len();
    if x <= knots[0].0 {
        return knots[0].1;
    }
    if x >= knots[n - 1].0 {
        return knots[n - 1].1;
    }
    let h: Vec<f64> = knots.windows(2).map(|w| w[1].0 - w[0].0).collect();
    // Second derivatives (zero at both ends), tridiagonal solve.
    let mut m = vec![0.0; n];
    if n > 2 {
        let mut diag = vec![0.0; n];
        let mut rhs = vec![0.0; n];
        for i in 1..n - 1 {
            diag[i] = 2.0 * (h[i - 1] + h[i]);
            rhs[i] = 6.0
                * ((knots[i + 1].1 - knots[i].1) / h[i] - (knots[i].1 - knots[i - 1].1) / h[i - 1]);
        }
        for i in 2..n - 1 {
            let f = h[i - 1] / diag[i - 1];
            diag[i] -= f * h[i - 1];
            rhs[i] -= f * rhs[i - 1];
        }
        for i in (1..n - 1).rev() {
            m[i] = (rhs[i] - h[i] * m[i + 1]) / diag[i];
        }
    }
    let i = knots.windows(2).position(|w| x <= w[1].0).unwrap_or(n - 2);
    let (x0, y0) = knots[i];
    let (x1, y1) = knots[i + 1];
    let (a, b) = ((x1 - x) / h[i], (x - x0) / h[i]);
    a * y0 + b * y1 + ((a * a * a - a) * m[i] + (b * b * b - b) * m[i + 1]) * h[i] * h[i] / 6.0
}

/// A Lightroom point curve as Rawtonic's: its points, plus knots on
/// Lightroom's spline wherever the renderer's curve through the points
/// would leave it by more than a quarter level (checked every eighth of an
/// input level), on whole levels. Next to steep transitions (a rise of
/// many levels within a few input levels) whole-level points cannot follow
/// the spline closer — 2–12 levels left in the tests — and the remaining
/// error is logged.
fn lightroom_curve(points: &[Value]) -> Vec<Value> {
    let mut knots: Vec<(f64, f64)> = points
        .iter()
        .filter_map(|p| Some((p["x"].as_f64()?, p["y"].as_f64()?)))
        .collect();
    knots.sort_by(|a, b| a.0.total_cmp(&b.0));
    knots.dedup_by(|a, b| a.0 == b.0);
    if knots.len() < 2 {
        return points.to_vec();
    }
    let lightroom = knots.clone();
    let target = |x: f64| natural_spline(&lightroom, x).clamp(0.0, 255.0);
    // Errors every eighth of a level (the renderer's input is continuous),
    // largest first; new knots sit on whole levels, at least one apart, as
    // the curve editor keeps its points.
    let errors = |knots: &[(f64, f64)]| {
        let ours: Vec<(f32, f32)> = knots.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
        let mut errors: Vec<(f64, f64)> = (0..=255 * 8)
            .map(|i| {
                let x = i as f64 / 8.0;
                let got = rawtonic_engine::point_curve::curve_value(&ours, (x / 255.0) as f32);
                (x, (got as f64 * 255.0 - target(x)).abs())
            })
            .filter(|&(_, error)| error > 0.25)
            .collect();
        errors.sort_by(|a, b| b.1.total_cmp(&a.1));
        errors
    };
    loop {
        let free = |x: f64| knots.iter().all(|k| (k.0 - x).abs() >= 1.0);
        let next = errors(&knots)
            .into_iter()
            .flat_map(|(x, _)| [x.round(), x.floor(), x.ceil()])
            .find(|&x| free(x));
        let Some(x) = next else { break };
        let at = knots.partition_point(|k| k.0 < x);
        knots.insert(at, (x, (target(x) * 100.0).round() / 100.0));
    }
    if let Some(&(x, error)) = errors(&knots).first() {
        log::info!(
            "Lightroom curve import: {error:.2} levels from Lightroom's curve at input {x} (no whole-level point left to add)"
        );
    }
    knots
        .into_iter()
        .map(|(x, y)| json!({"x": x, "y": y}))
        .collect()
}

/// Linear ProPhoto (D50) to linear sRGB (D65, Bradford).
const PROPHOTO_TO_SRGB: [[f64; 3]; 3] = [
    [2.0341926, -0.7274817, -0.3067109],
    [-0.2288247, 1.2317265, -0.0029018],
    [-0.0085555, -0.1532680, 1.1618235],
];

/// Oklab (L, chroma, hue in degrees) of a colour given as HSV of linear
/// ProPhoto, as Rawtonic's colour editor sees it after the display clip.
fn prophoto_hsv_to_oklab(hue_sixths: f64, saturation: f64, value: f64) -> (f64, f64, f64) {
    let h = hue_sixths.rem_euclid(6.0);
    let (s, v) = (saturation.clamp(0.0, 1.0), value.clamp(0.0, 1.0));
    let f = h - h.floor();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let rgb = match h.floor() as u32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    };
    let srgb: [f64; 3] = std::array::from_fn(|i| {
        (0..3)
            .map(|k| PROPHOTO_TO_SRGB[i][k] * rgb[k])
            .sum::<f64>()
            .clamp(0.0, 1.0)
    });
    let [r, g, b] = srgb;
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let lab = [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ];
    (
        lab[0],
        lab[1].hypot(lab[2]),
        lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0),
    )
}

/// Camera Raw's hue weights fall off more gently than the colour editor's
/// window of the same half-width (measured, notes: reference/point-color.md).
const HUE_WINDOW_WIDENING: f64 = 1.15;

/// Colour editor uniformity (hue, chroma, lightness) at Point Color
/// Variance −1, growing linearly to it. Camera Raw 18.7 pushes the hue
/// fully towards the swatch and the chroma and lightness much less. Fitted
/// on 2 photos (4 swatches) and checked on 2 others (6 swatches) at −0.25 /
/// −0.5 / −1, in a Python model of the import without shifts: its error
/// against Camera Raw's change (Σ|model − CR| / Σ|CR change|, Oklab) was
/// 2.3–4.0 with equal axes on 8 of those 10 swatches, 0.34–1.04 on the 6
/// held-out ones with this mapping (notes: benchmark-results/ptc2-2026-11-23).
const VARIANCE_UNIFORMITY: [f64; 3] = [100.0, 30.0, 15.0];

fn hue_difference(a: f64, b: f64) -> f64 {
    (a - b + 540.0).rem_euclid(360.0) - 180.0
}

/// Lightroom's Point Color (`crs:PointColors`, one swatch of 19 numbers
/// each, and `crs:ColorVariance`) as colour editor ranges. A swatch holds
/// its colour as HSV of linear ProPhoto (hue in sixths of a turn), the hue,
/// saturation and luminance shifts (−1…1), Range (0–1) and three
/// trapezoids (zero, full, full, zero): hue relative to the swatch (1 = 60°
/// of HSV hue), saturation, and luminance on the value with gamma 2.2.
/// Measured in Camera Raw (notes: reference/point-color.md): a swatch whose
/// own saturation or luminance lies outside its trapezoid's plateau has no
/// effect; hue ±1 turns HSV hue by about ±33°, saturation −1 scales it by
/// 0.53, luminance −1 / +1 scales the value by 0.48 / 2.17; Range widens the
/// hue window (×0.72 / ×1 / ×1.06 for Range 0 / 0.5 / 1).
fn point_color_ranges(xmp_one_line: &str) -> Vec<Value> {
    let seq = |name: &str| -> Vec<String> {
        Regex::new(&format!(
            r"<crs:{name}>\s*<rdf:Seq>(.*?)</rdf:Seq>\s*</crs:{name}>"
        ))
        .ok()
        .and_then(|re| re.captures(xmp_one_line))
        .map(|c| {
            regex!(r"<rdf:li>([^<]*)</rdf:li>")
                .captures_iter(&c[1])
                .map(|li| li[1].to_string())
                .collect()
        })
        .unwrap_or_default()
    };
    point_color_ranges_from(&seq("PointColors"), &seq("ColorVariance"))
}

/// The 19 numbers of a Point Color swatch, when it has them and has an
/// effect: Camera Raw ignores a swatch whose own saturation or luminance lies
/// outside its trapezoid's plateau (notes: reference/point-color.md).
fn effective_swatch(swatch: &str) -> Option<Vec<f64>> {
    let v: Vec<f64> = swatch
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    if v.len() < 19 {
        return None;
    }
    let (s, value) = (v[1], v[2]);
    let (sat_t, lum_t) = (&v[11..15], &v[15..19]);
    let lum = value.max(0.0).powf(1.0 / 2.2);
    let ignored = s < sat_t[1] - 1.0e-4
        || s > sat_t[2] + 1.0e-4
        || lum < lum_t[1] - 1.0e-4
        || lum > lum_t[2] + 1.0e-4;
    (!ignored).then_some(v)
}

/// Point Color swatches with an effect beyond the Color editor's
/// [`recipe_color::MAX_COLOR_RANGES`], summed over the photo's
/// `crs:PointColors` and every mask's `crs:LocalPointColors`: what an import
/// of `xmp` leaves out. Lightroom itself takes eight per photo and per mask,
/// so only a record edited elsewhere holds more.
pub fn point_color_overflow(xmp: &str) -> usize {
    let one_line = xmp.split('\n').collect::<Vec<_>>().join(" ");
    regex!(r"<crs:(?:Local)?PointColors>\s*<rdf:Seq>(.*?)</rdf:Seq>")
        .captures_iter(&one_line)
        .map(|seq| {
            regex!(r"<rdf:li>([^<]*)</rdf:li>")
                .captures_iter(&seq[1])
                .filter(|li| effective_swatch(&li[1]).is_some())
                .count()
                .saturating_sub(recipe_color::MAX_COLOR_RANGES)
        })
        .sum()
}

/// The import report's line for [`point_color_overflow`], if any.
pub fn point_color_overflow_warning(xmp: &str) -> Option<String> {
    let extra = point_color_overflow(xmp);
    (extra > 0).then(|| {
        format!(
            "Point Color: could not convert {extra} swatch(es) beyond the {} the Color Editor holds per photo and per mask.",
            recipe_color::MAX_COLOR_RANGES
        )
    })
}

/// Colour editor ranges for Point Color swatches (19 numbers each), at most
/// [`recipe_color::MAX_COLOR_RANGES`] (the photo's and each mask layer's
/// limit; [`point_color_overflow`] reports the rest).
fn point_color_ranges_from(swatches: &[String], variances: &[String]) -> Vec<Value> {
    let mut ranges = Vec::new();
    for (index, swatch) in swatches.iter().enumerate() {
        if ranges.len() >= recipe_color::MAX_COLOR_RANGES {
            break;
        }
        let Some(v) = effective_swatch(swatch) else {
            continue;
        };
        let (h, s, value) = (v[0], v[1], v[2]);
        let (hue_shift, sat_shift, lum_shift, range) = (v[3], v[4], v[5], v[6]);
        let (hue_t, sat_t, lum_t) = (&v[7..11], &v[11..15], &v[15..19]);
        let (l0, c0, h0) = prophoto_hsv_to_oklab(h, s, value);
        // Hue window: half-weight points of the trapezoid in HSV degrees,
        // as Oklab half-width (widened to match Camera Raw's smooth edges).
        // Range: half-width ×0.72 at 0 and ×1.06 at 1 of that at 0.5.
        let range = range.clamp(0.0, 1.0);
        let range_scale = if range <= 0.5 {
            0.72 + 0.56 * range
        } else {
            1.0 + 0.12 * (range - 0.5)
        };
        let scale = 63.0 * range_scale;
        let below = (0.5 - 0.5 * (hue_t[0] + hue_t[1])) * scale;
        let above = (0.5 * (hue_t[2] + hue_t[3]) - 0.5) * scale;
        let at = |degrees: f64| prophoto_hsv_to_oklab(h + degrees / 60.0, s, value).2;
        let half_width = HUE_WINDOW_WIDENING
            * 0.5
            * (hue_difference(h0, at(-below)).abs() + hue_difference(at(above), h0).abs());
        // Saturation: the lower half-weight point as a chroma fraction.
        let s_low = 0.5 * (sat_t[0] + sat_t[1]);
        let chroma_range = if s_low <= 0.0 || c0 <= 1.0e-4 {
            100.0
        } else {
            (1.0 - prophoto_hsv_to_oklab(h, s_low, value).1 / c0) * 100.0
        };
        // Luminance band as Oklab lightness; an edge at the end of the
        // value axis leaves that side open (lighter or darker colours of
        // the hue have other saturations, so converting it would cut them).
        let l_at = |lum: f64| prophoto_hsv_to_oklab(h, s, lum.clamp(0.0, 1.0).powf(2.2)).0;
        let (lum_low, lum_high) = (0.5 * (lum_t[0] + lum_t[1]), 0.5 * (lum_t[2] + lum_t[3]));
        let l_low = if lum_low <= 0.05 { -0.1 } else { l_at(lum_low) };
        let l_high = if lum_high >= 0.9 { 1.1 } else { l_at(lum_high) };
        // Shifts act in HSV at constant value: the swatch's shifted colour
        // gives Oklab hue, chroma and lightness changes (turning red towards
        // orange or desaturating it also lightens it, as in Camera Raw).
        let shifted_h = h + 33.0 * hue_shift.clamp(-1.0, 1.0) / 60.0;
        let shifted_s = if sat_shift < 0.0 {
            s * 0.53f64.powf(-sat_shift.max(-1.0))
        } else {
            s + (1.0 - s) * (1.0 - 0.33f64.powf(sat_shift.min(1.0)))
        };
        let value_ratio = if lum_shift < 0.0 {
            0.48f64.powf(-lum_shift.max(-1.0))
        } else {
            2.17f64.powf(lum_shift.min(1.0))
        };
        let (l1, c1, h1) =
            prophoto_hsv_to_oklab(shifted_h, shifted_s, (value * value_ratio).min(1.0));
        let hue_degrees = hue_difference(h1, h0);
        let saturation = if c0 > 1.0e-4 {
            (c1 / c0 - 1.0) * 100.0
        } else {
            0.0
        };
        // The colour editor's lightness scales: ±100 = ×1.4 / ×0.6.
        let lightness_shift = if l0 > 1.0e-3 {
            (l1 / l0 - 1.0) / 0.4 * 100.0
        } else {
            0.0
        };
        // Negative variance evens the range out (Capture One's uniformity),
        // by the per-axis amounts measured against Camera Raw (PTC2).
        let variance = variances
            .get(index)
            .and_then(|x| x.trim().parse::<f64>().ok())
            .filter(|x| x.is_finite())
            .map_or(0.0, |x| (-x).clamp(0.0, 1.0));
        let [hue_uniformity, saturation_uniformity, lightness_uniformity] =
            VARIANCE_UNIFORMITY.map(|per_unit| variance * per_unit);
        let round = |x: f64| (x * 1000.0).round() / 1000.0;
        ranges.push(json!({
            "id": Uuid::new_v4().to_string(),
            recipe_color::RANGE_HUE.name(): round(h0),
            recipe_color::RANGE_CHROMA.name(): round(c0),
            recipe_color::RANGE_LIGHTNESS.name(): round(0.5 * (l_low + l_high)),
            recipe_color::RANGE_HUE_RANGE.name(): round(half_width.clamp(5.0, 90.0)),
            recipe_color::RANGE_CHROMA_RANGE.name(): round(chroma_range.clamp(0.0, 100.0)),
            recipe_color::RANGE_LIGHTNESS_RANGE.name(): round(((l_high - l_low) * 50.0 - 2.0).clamp(0.0, 100.0)),
            recipe_color::RANGE_SMOOTHNESS.name(): 55,
            recipe_color::RANGE_HUE_SHIFT.name(): round((hue_degrees / 0.5).clamp(-100.0, 100.0)),
            recipe_color::RANGE_SATURATION.name(): round(saturation.clamp(-100.0, 100.0)),
            recipe_color::RANGE_LIGHTNESS_SHIFT.name(): round(lightness_shift.clamp(-100.0, 100.0)),
            recipe_color::RANGE_HUE_UNIFORMITY.name(): round(hue_uniformity),
            recipe_color::RANGE_SATURATION_UNIFORMITY.name(): round(saturation_uniformity),
            recipe_color::RANGE_LIGHTNESS_UNIFORMITY.name(): round(lightness_uniformity),
        }));
    }
    ranges
}

/// Lightroom's white balance as Rawtonic's Kelvin white balance. Lightroom's
/// Temperature and Tint are absolute: Kelvin and tint of the white point on
/// the camera's own calibration (the DNG SDK's model), which is what
/// `wbTemperature` / `wbTint` mean too (`color_calibration`, per-unit
/// calibration included; notes: reference/white-balance.md). So Custom is
/// taken 1:1, the light presets by name, Auto with the balance Lightroom
/// found, and As Shot keeps the camera's — the Temperature Lightroom writes
/// beside As Shot is only its readout of the camera's balance (it was taken
/// as a shift from 5500 K before, which moved every As Shot photo).
/// Without `WhiteBalance` a Temperature is Custom (older presets).
fn white_balance(attrs: &HashMap<String, String>, adjustments: &mut Map<String, Value>) {
    let mode = attrs
        .get("WhiteBalance")
        .map(|m| m.trim().to_ascii_lowercase());
    let temperature = get_attr_as_f64(attrs, "Temperature").filter(|t| t.is_finite() && *t > 0.0);
    let tint = get_attr_as_f64(attrs, "Tint").filter(|t| t.is_finite());
    let preset = match mode.as_deref() {
        Some("as shot") => Some("asShot"),
        Some("daylight") => Some("daylight"),
        Some("cloudy") => Some("cloudy"),
        Some("shade") => Some("shade"),
        Some("tungsten") => Some("tungsten"),
        Some("fluorescent") => Some("fluorescent"),
        Some("flash") => Some("flash"),
        _ => None,
    };
    if let Some(preset) = preset {
        adjustments.insert(
            recipe_color::WHITE_BALANCE.name().to_string(),
            json!(preset),
        );
        return;
    }
    let Some(temperature) = temperature else {
        return;
    };
    let mode = if mode.as_deref() == Some("auto") {
        "auto"
    } else {
        "custom"
    };
    adjustments.insert(recipe_color::WHITE_BALANCE.name().to_string(), json!(mode));
    adjustments.insert(
        recipe_color::WB_TEMPERATURE.name().to_string(),
        json!(temperature.clamp(2000.0, 50_000.0)),
    );
    adjustments.insert(
        recipe_color::WB_TINT.name().to_string(),
        json!(tint.unwrap_or(0.0).clamp(-150.0, 150.0)),
    );
}

/// Lightroom/Camera Raw slider values in Rawtonic's travel (user decision
/// 2026-11-28, notes: decisions/0009-tone-colour-direction.md option C): the
/// importer translates a value into the one whose effect on the photo comes
/// closest to Camera Raw's at that value. Per slider and sign the knots are
/// (|Lightroom|, |Rawtonic|), piecewise linear through 0; each knot is the
/// median over Camera Raw 18.7 training photos of the per-photo best value of
/// our slider (CORP1's train split, by camera model; notes:
/// benchmark-results/impt1-2026-11-28/REPORT.md, which also names the
/// sliders that keep Lightroom's value because no single map helped). The
/// knots were measured with the responses new edits get (tone version 23,
/// render version 22; Dehaze's again with Dehaze version 5, notes:
/// benchmark-results/dhz3-2026-11-30); an import writes onto those, and
/// states that Dehaze version (`DEHAZE_VERSION`), so a new Dehaze version
/// must measure its knots again.
const LIGHTROOM_TRAVEL: &[(&str, Knots, Knots)] = &[
    // Camera Raw's Dehaze is gentler than ours: its +50 is our +35, its +100
    // our +95 (the knots of the dark/middle/bright group rule, as for
    // Shadows; Dehaze 3's +65 at +100 made bright photos worse on Dehaze 5).
    (
        detail::DEHAZE.name(),
        rawtonic_engine::pasted_versions::LIGHTROOM_DEHAZE_V5,
        &[],
    ),
    // Its Shadows +100 lifts a little less than ours. The median best value
    // (80) made bright photos clearly worse (high-key median +0.68 ΔE00 on
    // validation, interval above noise), so the knot is the best one whose
    // dark/middle/bright groups stay within +0.10 of 1:1 on the training
    // photos: 95, which trades a smaller gain (2.98 → 2.62 against 2.00) for
    // bright photos at +0.12 on validation (interval +0.05…+0.15).
    (tone::SHADOWS.name(), &[(50.0, 50.0), (100.0, 95.0)], &[]),
    // Its Whites + is an image-wide lift ours reaches only at our +100 (from
    // its +50 on); its +25 is ours.
    (
        tone::WHITES.name(),
        &[(25.0, 25.0), (50.0, 100.0), (100.0, 100.0)],
        &[],
    ),
];

/// One side's knots, (|Lightroom|, |Rawtonic|) by rising |Lightroom|.
type Knots = &'static [(f64, f64)];

/// `value` of Lightroom's `key` slider (Rawtonic's name) in Rawtonic's travel.
fn lightroom_travel(key: &str, value: f64) -> f64 {
    let Some((_, positive, negative)) = LIGHTROOM_TRAVEL.iter().find(|(k, ..)| *k == key) else {
        return value;
    };
    let knots = if value >= 0.0 { positive } else { negative };
    let x = value.abs();
    let (mut x0, mut y0) = (0.0, 0.0);
    for &(x1, y1) in *knots {
        if x <= x1 {
            return value.signum() * (y0 + (y1 - y0) * (x - x0) / (x1 - x0));
        }
        (x0, y0) = (x1, y1);
    }
    // Beyond the last knot (a mask's value times an Amount above 100 %): the
    // last segment's slope, up to the slider's end.
    let slope = match knots {
        [.., (xa, ya), (xb, yb)] => (yb - ya) / (xb - xa),
        [(xb, yb)] => yb / xb,
        [] => 1.0,
    };
    value.signum() * (y0 + slope * (x - x0)).min(100.0)
}

/// The global sliders of `adjustments` in Rawtonic's travel, as whole
/// numbers like the sliders show them.
fn to_rawtonic_travel(adjustments: &mut Map<String, Value>) {
    for (key, ..) in LIGHTROOM_TRAVEL {
        if let Some(value) = adjustments.get(*key).and_then(Value::as_f64) {
            adjustments.insert(key.to_string(), json!(lightroom_travel(key, value).round()));
        }
    }
}

/// The `crs:` attributes of a Lightroom XMP packet (name → value).
pub fn crs_attributes(xmp_content: &str) -> HashMap<String, String> {
    let xmp_one_line = xmp_content.replace('\n', " ");
    regex!(r#"crs:([A-Za-z0-9]+)="([^"]*)""#)
        .captures_iter(&xmp_one_line)
        .map(|cap| (cap[1].to_string(), cap[2].to_string()))
        .collect()
}

// Camera Raw process identifiers (not Lightroom application versions):
// 5.0 = PV2003, 5.7 = PV2010, 6.7 = PV2012 (not a legacy process).
// Lightroom Classic 15.6 writes these in every old-process record at the
// process defaults (Brightness 50, Contrast 25, Shadows 5, others 0), also for
// untouched photos; only values the photographer changed are reported.
const LEGACY_CONTROLS: [(&str, f64); 6] = [
    ("Brightness", 50.0),
    ("Contrast", 25.0),
    ("FillLight", 0.0),
    ("HighlightRecovery", 0.0),
    ("Shadows", 5.0),
    ("Clarity", 0.0),
];

const MODERN_CONTROLS: [&str; 7] = [
    "Exposure2012",
    "Contrast2012",
    "Highlights2012",
    "Shadows2012",
    "Whites2012",
    "Blacks2012",
    "Clarity2012",
];

fn legacy_process(attrs: &HashMap<String, String>) -> bool {
    if attrs.contains_key("ProcessVersion") {
        return get_attr_as_f64(attrs, "ProcessVersion").is_some_and(|v| v < 6.7);
    }
    let nonzero = |key: &str| get_attr_as_f64(attrs, key).is_some_and(|v| v != 0.0);
    (nonzero("Exposure") || !changed_legacy_controls(attrs).is_empty())
        && !MODERN_CONTROLS.into_iter().any(nonzero)
}

// All import paths (sidecars, presets and catalog Lua converted to XMP) use
// this selector. Keep a sole family even when the process version disagrees.
// Legacy base tone differs from PV2012: importing its explicit curve in our
// usual working space remains an approximation, like the legacy sliders.
fn tone_curve_family(xmp: &str, attrs: &HashMap<String, String>) -> Vec<(String, &'static str)> {
    let present = |base: &str| {
        ["", "Red", "Green", "Blue"]
            .iter()
            .any(|suffix| xmp.contains(&format!("<crs:{base}{suffix}>")))
    };
    let legacy = present("ToneCurve");
    let modern = present("ToneCurvePV2012");
    let old = if legacy != modern {
        legacy
    } else {
        legacy_process(attrs)
    };
    let base = if old { "ToneCurve" } else { "ToneCurvePV2012" };
    [
        ("", "luma"),
        ("Red", "red"),
        ("Green", "green"),
        ("Blue", "blue"),
    ]
    .into_iter()
    .map(|(suffix, channel)| (format!("{base}{suffix}"), channel))
    .collect()
}

// The old default belongs to its base tone, not to a photographer's edit.
// Detect it by name only: never embed Adobe's curve values.
fn legacy_default_curve(xmp: &str, attrs: &HashMap<String, String>) -> bool {
    tone_curve_family(xmp, attrs)[0].0 == "ToneCurve"
        && attrs
            .get("ToneCurveName")
            .is_some_and(|name| name == "Medium Contrast")
}

/// Warns about missing explicit points or an imported legacy curve's approximation.
pub fn tone_curve_warning(xmp: &str) -> Option<String> {
    tone_curve_gap(xmp).map(|gap| match gap {
        ToneCurveGap::Approximate => "Tone curve imported from an old Lightroom process; it may look different (approximation).".to_string(),
        ToneCurveGap::NoPoints(name) => {
            format!("Lightroom tone curve '{name}' has no explicit points; could not convert it.")
        }
    })
}

/// How an edit's tone curve falls short of Lightroom's.
pub enum ToneCurveGap {
    /// An old process's curve, imported as an approximation.
    Approximate,
    /// A named curve without its points.
    NoPoints(String),
}

pub fn tone_curve_gap(xmp: &str) -> Option<ToneCurveGap> {
    let attrs = crs_attributes(xmp);
    if legacy_default_curve(xmp, &attrs) {
        return None;
    }
    let family = tone_curve_family(xmp, &attrs);
    let old = family[0].0 == "ToneCurve";
    let has_points = family
        .iter()
        .any(|(key, _)| extract_tone_curve_points(xmp, key).is_some());
    if has_points {
        return old.then_some(ToneCurveGap::Approximate);
    }
    let name = attrs
        .get(if old {
            "ToneCurveName"
        } else {
            "ToneCurveName2012"
        })
        .or_else(|| attrs.get("ToneCurveName"))?;
    (!name.is_empty()).then(|| ToneCurveGap::NoPoints(name.clone()))
}

fn changed_legacy_controls(attrs: &HashMap<String, String>) -> Vec<&'static str> {
    LEGACY_CONTROLS
        .into_iter()
        .filter(|(key, default)| get_attr_as_f64(attrs, key).is_some_and(|v| v != *default))
        .map(|(key, _)| key)
        .collect()
}

/// Legacy controls have no measured mapping; exposure alone keeps its stop value.
/// Shared by catalog imports and XMP/preset import reports.
pub fn legacy_process_warning(xmp: &str) -> Option<String> {
    let settings = legacy_process_settings(xmp);
    (!settings.is_empty()).then(|| {
        format!(
            "Lightroom process before 2012: could not convert {} (no measured mapping).",
            settings.join(", ")
        )
    })
}

/// The old process's controls an edit changes and no recipe holds.
pub fn legacy_process_settings(xmp: &str) -> Vec<&'static str> {
    legacy_untranslated(&crs_attributes(xmp))
}

fn legacy_untranslated(attrs: &HashMap<String, String>) -> Vec<&'static str> {
    if !legacy_process(attrs) {
        return Vec::new();
    }
    changed_legacy_controls(attrs)
}

pub fn convert_xmp_to_preset(xmp_content: &str) -> Result<Preset, String> {
    rawtonic_metadata::check_xmp_input(xmp_content).map_err(|error| error.to_string())?;
    let xmp_one_line = xmp_content.replace('\n', " ");
    let mut attrs = crs_attributes(xmp_content);
    let legacy = legacy_process(&attrs);
    // Select before legacy slider translation mutates the process evidence.
    let curve_family = tone_curve_family(xmp_content, &attrs);
    let skip_default_curve = legacy_default_curve(xmp_content, &attrs);
    if legacy {
        // Inactive 2012 controls may coexist with the active old-process ones.
        for key in MODERN_CONTROLS {
            attrs.remove(key);
        }
        if let Some(exposure) = attrs.get("Exposure").cloned() {
            attrs.insert("Exposure2012".into(), exposure);
        }
    }

    let mut adjustments = Map::new();
    let mut hsl_map = Map::new();
    let mut color_grading_map = Map::new();
    let mut curves_map = Map::new();

    let mappings = vec![
        ("Exposure2012", tone::EXPOSURE.name()),
        ("Contrast2012", tone::CONTRAST.name()),
        ("Highlights2012", tone::HIGHLIGHTS.name()),
        ("Whites2012", tone::WHITES.name()),
        ("Blacks2012", tone::BLACKS.name()),
        ("Clarity2012", rawtonic_recipe::detail::CLARITY.name()),
        ("Dehaze", rawtonic_recipe::detail::DEHAZE.name()),
        ("Vibrance", recipe_color::VIBRANCE.name()),
        ("Saturation", recipe_color::SATURATION.name()),
        ("Texture", rawtonic_recipe::detail::STRUCTURE.name()),
        (
            "SharpenRadius",
            rawtonic_recipe::detail::SHARPEN_RADIUS.name(),
        ),
        (
            "SharpenDetail",
            rawtonic_recipe::detail::SHARPEN_DETAIL.name(),
        ),
        (
            "SharpenEdgeMasking",
            rawtonic_recipe::detail::SHARPEN_MASKING.name(),
        ),
        (
            "LuminanceSmoothing",
            rawtonic_recipe::detail::LUMA_NOISE_REDUCTION.name(),
        ),
        (
            "LuminanceNoiseReductionDetail",
            rawtonic_recipe::detail::LUMA_NOISE_DETAIL.name(),
        ),
        (
            "LuminanceNoiseReductionContrast",
            rawtonic_recipe::detail::LUMA_NOISE_CONTRAST.name(),
        ),
        (
            "ColorNoiseReduction",
            rawtonic_recipe::detail::COLOR_NOISE_REDUCTION.name(),
        ),
        (
            "ColorNoiseReductionDetail",
            rawtonic_recipe::detail::COLOR_NOISE_DETAIL.name(),
        ),
        (
            "ColorNoiseReductionSmoothness",
            rawtonic_recipe::detail::COLOR_NOISE_SMOOTHNESS.name(),
        ),
        (
            "ChromaticAberrationRedCyan",
            rawtonic_recipe::detail::CHROMATIC_ABERRATION_RED_CYAN.name(),
        ),
        (
            "ChromaticAberrationBlueYellow",
            rawtonic_recipe::detail::CHROMATIC_ABERRATION_BLUE_YELLOW.name(),
        ),
        ("PostCropVignetteAmount", effects::VIGNETTE_AMOUNT.name()),
        (
            "PostCropVignetteMidpoint",
            effects::VIGNETTE_MIDPOINT.name(),
        ),
        ("PostCropVignetteFeather", effects::VIGNETTE_FEATHER.name()),
        (
            "PostCropVignetteRoundness",
            effects::VIGNETTE_ROUNDNESS.name(),
        ),
        ("GrainAmount", effects::GRAIN_AMOUNT.name()),
        ("GrainSize", effects::GRAIN_SIZE.name()),
        ("GrainFrequency", effects::GRAIN_ROUGHNESS.name()),
        ("ColorGradeBlending", recipe_color::BLENDING.name()),
        (
            "DefringePurpleAmount",
            rawtonic_recipe::detail::DEFRINGE_PURPLE_AMOUNT.name(),
        ),
        (
            "DefringePurpleHueLo",
            rawtonic_recipe::detail::DEFRINGE_PURPLE_HUE_LO.name(),
        ),
        (
            "DefringePurpleHueHi",
            rawtonic_recipe::detail::DEFRINGE_PURPLE_HUE_HI.name(),
        ),
        (
            "DefringeGreenAmount",
            rawtonic_recipe::detail::DEFRINGE_GREEN_AMOUNT.name(),
        ),
        (
            "DefringeGreenHueLo",
            rawtonic_recipe::detail::DEFRINGE_GREEN_HUE_LO.name(),
        ),
        (
            "DefringeGreenHueHi",
            rawtonic_recipe::detail::DEFRINGE_GREEN_HUE_HI.name(),
        ),
        // Same scale and response as Camera Raw (notes:
        // reference/manual-distortion.md).
        (
            "LensManualDistortionAmount",
            geometry::TRANSFORM_DISTORTION.name(),
        ),
        // The manual Transform sliders, measured to Camera Raw's model
        // (notes: reference/transform.md).
        ("PerspectiveVertical", geometry::TRANSFORM_VERTICAL.name()),
        (
            "PerspectiveHorizontal",
            geometry::TRANSFORM_HORIZONTAL.name(),
        ),
        ("PerspectiveRotate", geometry::TRANSFORM_ROTATE.name()),
        ("PerspectiveAspect", geometry::TRANSFORM_ASPECT.name()),
        ("PerspectiveScale", geometry::TRANSFORM_SCALE.name()),
        ("PerspectiveX", geometry::TRANSFORM_X_OFFSET.name()),
        ("PerspectiveY", geometry::TRANSFORM_Y_OFFSET.name()),
    ];

    for (xmp_key, rr_key) in mappings {
        if let Some(raw_val) = attrs.get(xmp_key)
            && let Some(num) = parse_num(raw_val.trim_start_matches('+'))
            && let Some(json_val) = num_to_json(num)
        {
            if rr_key == recipe_color::BLENDING.name() {
                color_grading_map.insert(rr_key.to_string(), json_val);
            } else {
                adjustments.insert(rr_key.to_string(), json_val);
            }
        }
    }

    // Lens Corrections ▸ Manual ▸ Lens Vignetting: the same scale (−100…+100,
    // midpoint 0…100); the engine's response was fitted to Lightroom's
    // (`rawtonic_engine::manual_vignette`).
    if let Some(amount) = get_attr_as_f64(&attrs, "VignetteAmount").filter(|a| a.abs() > 1e-6) {
        adjustments.insert(
            rawtonic_engine::manual_vignette::AMOUNT_KEY.to_string(),
            json!(amount),
        );
        if let Some(midpoint) =
            get_attr_as_f64(&attrs, "VignetteMidpoint").filter(|m| (m - 50.0).abs() > 1e-6)
        {
            adjustments.insert(
                rawtonic_engine::manual_vignette::MIDPOINT_KEY.to_string(),
                json!(midpoint),
            );
        }
    }

    // Lightroom's grain becomes film grain, the grain new edits get (user
    // decision 2026-10-27): monochrome like Lightroom's (Colour 0), Amount,
    // Size and Roughness 1:1 — film grain's scales were calibrated on
    // Lightroom's (notes: reference/grain.md "Imports").
    if adjustments
        .get(effects::GRAIN_AMOUNT.name())
        .and_then(Value::as_f64)
        .is_some_and(|amount| amount > 0.0)
    {
        adjustments.insert(effects::GRAIN_COLOR.name().to_string(), json!(0));
        adjustments.insert(
            rawtonic_engine::image_processing::GRAIN_VERSION_KEY.to_string(),
            json!(rawtonic_engine::image_processing::GRAIN_VERSION),
        );
    }

    // Shadows is calibrated to Lightroom's response (notes: reference), so the
    // former x1.5 compensation for a weak lift would now overshoot.
    if let Some(shadows_val) = get_attr_as_f64(&attrs, "Shadows2012") {
        adjustments.insert(
            tone::SHADOWS.name().to_string(),
            json!(shadows_val.clamp(-100.0, 100.0)),
        );
    }
    to_rawtonic_travel(&mut adjustments);

    // Rawtonic's Amount is calibrated to Lightroom's on the same scale
    // (notes: reference/detail.md: 40 = Lightroom's 40), so it maps 1:1 over
    // Lightroom's whole range to 150, which the slider offers from response
    // 2 on (the import writes the newest; the inherited x100/150 turned
    // Lightroom's 40 into 27).
    if let Some(sharpness_val) = get_attr_as_f64(&attrs, "Sharpness") {
        adjustments.insert(
            rawtonic_recipe::detail::SHARPNESS.name().to_string(),
            json!(sharpness_val.clamp(0.0, 150.0)),
        );
    }

    white_balance(&attrs, &mut adjustments);

    let colors = [
        ("Red", recipe_color::HSL_CHANNELS[0].name()),
        ("Orange", recipe_color::HSL_CHANNELS[1].name()),
        ("Yellow", recipe_color::HSL_CHANNELS[2].name()),
        ("Green", recipe_color::HSL_CHANNELS[3].name()),
        ("Aqua", recipe_color::HSL_CHANNELS[4].name()),
        ("Blue", recipe_color::HSL_CHANNELS[5].name()),
        ("Purple", recipe_color::HSL_CHANNELS[6].name()),
        ("Magenta", recipe_color::HSL_CHANNELS[7].name()),
    ];
    for (src, dst) in colors {
        let mut color_map = Map::new();
        if let Some(raw) = attrs.get(&format!("HueAdjustment{}", src))
            && let Some(num) = parse_num(raw.trim_start_matches('+'))
            && let Some(Value::Number(n)) = num_to_json(num)
            && let Some(val_f64) = n.as_f64()
        {
            // Colour mixer response 2 turns hue as Camera Raw does at the
            // same value.
            color_map.insert(recipe_color::HUE.name().to_string(), json!(val_f64));
        }
        if let Some(raw) = attrs.get(&format!("SaturationAdjustment{}", src))
            && let Some(num) = parse_num(raw.trim_start_matches('+'))
            && let Some(json_val) = num_to_json(num)
        {
            color_map.insert(recipe_color::SATURATION.name().to_string(), json_val);
        }
        if let Some(raw) = attrs.get(&format!("LuminanceAdjustment{}", src))
            && let Some(num) = parse_num(raw.trim_start_matches('+'))
            && let Some(json_val) = num_to_json(num)
        {
            color_map.insert(recipe_color::LUMINANCE.name().to_string(), json_val);
        }
        if !color_map.is_empty() {
            hsl_map.insert(dst.to_string(), Value::Object(color_map));
        }
    }
    if !hsl_map.is_empty() {
        adjustments.insert(recipe_color::HSL.name().to_string(), Value::Object(hsl_map));
        // Lightroom's mixer values: the response fitted to it.
        adjustments.insert(
            rawtonic_engine::image_processing::HSL_VERSION_KEY.to_string(),
            json!(rawtonic_engine::image_processing::HSL_VERSION),
        );
    }

    let mut shadows_map = Map::new();
    let mut midtones_map = Map::new();
    let mut highlights_map = Map::new();
    let mut global_map = Map::new();
    if let Some(raw) = attrs.get("SplitToningShadowHue")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        shadows_map.insert(recipe_color::HUE.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("ColorGradeMidtoneHue")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        midtones_map.insert(recipe_color::HUE.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("SplitToningHighlightHue")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        highlights_map.insert(recipe_color::HUE.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("SplitToningShadowSaturation")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        shadows_map.insert(recipe_color::SATURATION.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("ColorGradeMidtoneSat")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        midtones_map.insert(recipe_color::SATURATION.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("SplitToningHighlightSaturation")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        highlights_map.insert(recipe_color::SATURATION.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("ColorGradeShadowLum")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        shadows_map.insert(recipe_color::LUMINANCE.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("ColorGradeMidtoneLum")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        midtones_map.insert(recipe_color::LUMINANCE.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("ColorGradeHighlightLum")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        highlights_map.insert(recipe_color::LUMINANCE.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("ColorGradeGlobalHue")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        global_map.insert(recipe_color::HUE.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("ColorGradeGlobalSat")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        global_map.insert(recipe_color::SATURATION.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("ColorGradeGlobalLum")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        global_map.insert(recipe_color::LUMINANCE.name().to_string(), json_val);
    }
    if let Some(raw) = attrs.get("SplitToningBalance")
        && let Some(num) = parse_num(raw)
        && let Some(json_val) = num_to_json(num)
    {
        color_grading_map.insert(recipe_color::BALANCE.name().to_string(), json_val);
    }
    if !shadows_map.is_empty() {
        color_grading_map.insert(
            recipe_color::GRADING_WHEELS[0].name().to_string(),
            Value::Object(shadows_map),
        );
    }
    if !midtones_map.is_empty() {
        color_grading_map.insert(
            recipe_color::GRADING_WHEELS[1].name().to_string(),
            Value::Object(midtones_map),
        );
    }
    if !highlights_map.is_empty() {
        color_grading_map.insert(
            recipe_color::GRADING_WHEELS[2].name().to_string(),
            Value::Object(highlights_map),
        );
    }
    if !global_map.is_empty() {
        color_grading_map.insert(
            recipe_color::GRADING_WHEELS[3].name().to_string(),
            Value::Object(global_map),
        );
    }
    // Camera Raw renders split toning without a ColorGradeBlending value
    // (presets from before colour grading) at blending 100, not at the 50
    // new edits start from (measured, notes: reference/color-grading.md).
    if !color_grading_map.is_empty()
        && !color_grading_map.contains_key(recipe_color::BLENDING.name())
    {
        color_grading_map.insert(recipe_color::BLENDING.name().to_string(), json!(100));
    }
    if !color_grading_map.is_empty() {
        adjustments.insert(
            recipe_color::COLOR_GRADING.name().to_string(),
            Value::Object(color_grading_map),
        );
        // Lightroom's wheel values: the response fitted to it.
        adjustments.insert(
            rawtonic_engine::image_processing::COLOR_GRADING_VERSION_KEY.to_string(),
            json!(rawtonic_engine::image_processing::COLOR_GRADING_VERSION),
        );
    }

    // Post-crop vignette style (1 highlight priority, 2 colour priority,
    // 3 paint overlay) and Highlights.
    if let Some(style) = get_attr_as_f64(&attrs, "PostCropVignetteStyle") {
        let name = match style as i64 {
            2 => "colorPriority",
            3 => "paintOverlay",
            _ => "highlightPriority",
        };
        adjustments.insert(effects::VIGNETTE_STYLE.name().to_string(), json!(name));
    }
    if let Some(value) = get_attr_as_f64(&attrs, "PostCropVignetteHighlightContrast") {
        adjustments.insert(
            effects::VIGNETTE_HIGHLIGHTS.name().to_string(),
            json!(value.clamp(0.0, 100.0)),
        );
    }

    // Lightroom's region curve (parametric tone curve) maps 1:1.
    let mut region = Map::new();
    for (src, dst) in [
        ("ParametricShadows", "shadows"),
        ("ParametricDarks", "darks"),
        ("ParametricLights", "lights"),
        ("ParametricHighlights", "highlights"),
        ("ParametricShadowSplit", "shadowSplit"),
        ("ParametricMidtoneSplit", "midtoneSplit"),
        ("ParametricHighlightSplit", "highlightSplit"),
    ] {
        if let Some(value) = get_attr_as_f64(&attrs, src) {
            region.insert(dst.to_string(), json!(value));
        }
    }
    if !region.is_empty() {
        adjustments.insert("regionCurve".to_string(), Value::Object(region));
    }

    // Black & white: Lightroom's treatment and B&W mix map 1:1.
    if attrs
        .get("ConvertToGrayscale")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    {
        adjustments.insert(
            recipe_color::BLACK_AND_WHITE.name().to_string(),
            json!(true),
        );
    }
    // Lightroom's Remove Chromatic Aberration: Rawtonic's measured one.
    if let Some(v) = attrs.get("AutoLateralCA") {
        adjustments.insert(
            lens::AUTO_CHROMATIC_ABERRATION.name().to_string(),
            json!(v.trim() == "1"),
        );
    }
    let mut gray_mixer = Map::new();
    for (src, _) in colors {
        if let Some(value) = get_attr_as_f64(&attrs, &format!("GrayMixer{}", src)) {
            gray_mixer.insert(src.to_lowercase(), json!(value.clamp(-100.0, 100.0)));
        }
    }
    if !gray_mixer.is_empty() {
        adjustments.insert(
            recipe_color::GRAY_MIXER.name().to_string(),
            Value::Object(gray_mixer),
        );
        // Lightroom's mix values: the response fitted to it.
        adjustments.insert(
            rawtonic_engine::image_processing::BW_VERSION_KEY.to_string(),
            json!(rawtonic_engine::image_processing::BW_VERSION),
        );
    }

    for (xmp_curve, rr_curve) in curve_family {
        if !skip_default_curve
            && let Some(points) = extract_tone_curve_points(xmp_content, &xmp_curve)
        {
            curves_map.insert(rr_curve.to_string(), Value::Array(points));
        }
    }
    if let Some(warning) = tone_curve_warning(xmp_content) {
        log::warn!("{warning}");
    }
    if !curves_map.is_empty() {
        // Imported curves render whole, however many points they have, in
        // Camera Raw's working space (`WIDE_CURVE_VERSION`).
        curves_map.insert(
            "version".to_string(),
            json!(rawtonic_engine::point_curve::WIDE_CURVE_VERSION),
        );
        adjustments.insert(masks::CURVES.name().to_string(), Value::Object(curves_map));
    }

    let ranges = point_color_ranges(&xmp_one_line);
    if !ranges.is_empty() {
        adjustments.insert(
            recipe_color::COLOR_RANGES.name().to_string(),
            Value::Array(ranges),
        );
    }

    let (layers, skipped) = lightroom_masks(xmp_content);
    if !skipped.is_empty() {
        log::info!("Lightroom preset import: masks not translated {skipped:?}");
    }
    let (spots, removals) = lightroom_spots(xmp_content);
    if removals > 0 {
        log::info!(
            "Lightroom import: {removals} Remove areas not translated (Lightroom's own fill)"
        );
    }
    if !spots.is_empty() {
        adjustments.insert("spots".to_string(), Value::Array(spots));
    }
    let red_eyes = lightroom_red_eyes(xmp_content);
    if !red_eyes.is_empty() {
        adjustments.insert("redEyes".to_string(), Value::Array(red_eyes));
    }
    let has_masks = !layers.is_empty();
    if has_masks {
        adjustments.insert(masks::MASKS.name().to_string(), Value::Array(layers));
    }

    // Lightroom's sharpening sliders map 1:1 onto the response fitted to
    // Camera Raw at every amount and lightness (notes: reference/detail.md
    // "Sharpening response 3"); without the key the photo would read them
    // with response 1.
    // Layers' sharpening adds to the photo's amount, so it counts too.
    let layer_sharpens = adjustments
        .get(masks::MASKS.name())
        .and_then(Value::as_array)
        .is_some_and(|layers| {
            layers.iter().any(|layer| {
                layer[masks::ADJUSTMENTS.name()][detail::SHARPNESS.name()]
                    .as_f64()
                    .is_some_and(|v| v != 0.0)
            })
        });
    if layer_sharpens
        || [
            rawtonic_recipe::detail::SHARPNESS.name(),
            rawtonic_recipe::detail::SHARPEN_RADIUS.name(),
            rawtonic_recipe::detail::SHARPEN_DETAIL.name(),
            rawtonic_recipe::detail::SHARPEN_MASKING.name(),
        ]
        .iter()
        .any(|key| adjustments.contains_key(*key))
    {
        adjustments.insert(
            rawtonic_engine::image_processing::SHARPEN_VERSION_KEY.to_string(),
            json!(rawtonic_engine::image_processing::SHARPEN_VERSION),
        );
    }

    // Dehaze's values are in the travel of the response they were measured
    // with (`LIGHTROOM_TRAVEL`), the newest; without the key a preset would
    // apply them with response 1. Layers' Dehaze adds to the photo's.
    let layer_dehazes = adjustments
        .get(masks::MASKS.name())
        .and_then(Value::as_array)
        .is_some_and(|layers| {
            layers.iter().any(|layer| {
                layer[masks::ADJUSTMENTS.name()][detail::DEHAZE.name()]
                    .as_f64()
                    .is_some_and(|v| v != 0.0)
            })
        });
    if layer_dehazes || adjustments.contains_key(detail::DEHAZE.name()) {
        adjustments.insert(
            rawtonic_engine::image_processing::DEHAZE_VERSION_KEY.to_string(),
            json!(rawtonic_engine::image_processing::DEHAZE_VERSION),
        );
    }

    let preset_name =
        extract_xmp_name(xmp_content).unwrap_or_else(|| "Imported Preset".to_string());

    Ok(Preset {
        id: Uuid::new_v4().to_string(),
        name: preset_name,
        adjustments: Value::Object(adjustments),
        include_masks: Some(has_masks),
        include_crop_transform: Some(false),
        preset_type: Some("style".to_string()),
        tool_keys: None,
    })
}

/// Lightroom's Heal and Clone spots and strokes (`crs:RetouchAreas`, as
/// Lightroom Classic 15.6 writes them; older files only have the
/// `crs:RetouchInfo` strings) as Rawtonic spots, kept normalised
/// (`lrNormalized`) until they are placed in a photo. A spot is a
/// `Mask/Ellipse` (centre X/Y, radius SizeX as a share of the unrotated
/// width) or a `Mask/Paint` stroke (dabs, Radius); `SourceX`/`OffsetY` is
/// where its centre or first dab copies from. Remove areas
/// (`heal_patchmatch`) carry Lightroom's own fill and are counted, not
/// translated.
pub fn lightroom_spots(xmp: &str) -> (Vec<Value>, usize) {
    let Ok(doc) = roxmltree::Document::parse(xmp) else {
        return (Vec::new(), 0);
    };
    let mut spots = Vec::new();
    let mut removals = 0;
    if let Some(areas) = doc
        .descendants()
        .find(|n| n.has_tag_name((CRS_NS, "RetouchAreas")))
    {
        for li in seq_items_of(areas) {
            let area = described(li);
            let attr = |n: &str| area.attribute((CRS_NS, n));
            let num = |n: &str| attr(n).and_then(|v| v.parse::<f64>().ok());
            let mode = match attr("SpotType") {
                Some("heal") => "heal",
                Some("clone") => "clone",
                Some(_) => {
                    // At opacity 0 it changes nothing.
                    removals += usize::from(num("Opacity") != Some(0.0));
                    continue;
                }
                None => continue,
            };
            let (Some(source_x), Some(source_y)) = (num("SourceX"), num("OffsetY")) else {
                continue;
            };
            let Some(mask) = seq_items(area, "Masks").first().map(|li| described(*li)) else {
                continue;
            };
            let mnum = |n: &str| {
                mask.attribute((CRS_NS, n))
                    .and_then(|v| v.parse::<f64>().ok())
            };
            let (x, y, radius, points) = match mask.attribute((CRS_NS, "What")) {
                Some("Mask/Ellipse") => match (mnum("X"), mnum("Y"), mnum("SizeX")) {
                    (Some(x), Some(y), Some(r)) => (x, y, r, Vec::new()),
                    _ => continue,
                },
                Some("Mask/Paint") => {
                    let dabs: Vec<[f64; 2]> = seq_items(mask, "Dabs")
                        .iter()
                        .filter_map(|li| {
                            let mut parts = li.text()?.split_whitespace();
                            matches!(parts.next(), Some("d" | "M")).then_some(())?;
                            Some([parts.next()?.parse().ok()?, parts.next()?.parse().ok()?])
                        })
                        .collect();
                    let (Some(first), Some(r)) = (dabs.first().copied(), mnum("Radius")) else {
                        continue;
                    };
                    (first[0], first[1], r, dabs)
                }
                _ => continue,
            };
            spots.push(json!({
                "mode": mode,
                "opacity": (num("Opacity").unwrap_or(1.0) * 100.0).clamp(0.0, 100.0),
                "feather": (num("Feather").unwrap_or(0.0) * 100.0).clamp(0.0, 100.0),
                "lrNormalized": {"x": x, "y": y, "radius": radius, "sourceX": source_x,
                    "sourceY": source_y, "points": points},
            }));
        }
    } else if let Some(info) = doc
        .descendants()
        .find(|n| n.has_tag_name((CRS_NS, "RetouchInfo")))
    {
        // "centerX = 0.2, centerY = 0.8, radius = 0.017, sourceState = …,
        // sourceX = 0.2, sourceY = 0.7, spotType = clone"
        for li in seq_items_of(info) {
            let text = li.text().unwrap_or("");
            let field = |key: &str| {
                text.split(',').find_map(|part| {
                    let (k, v) = part.split_once('=')?;
                    (k.trim() == key).then(|| v.trim().to_string())
                })
            };
            let num = |key: &str| field(key).and_then(|v| v.parse::<f64>().ok());
            let mode = match field("spotType").as_deref() {
                Some("clone") => "clone",
                Some("heal") => "heal",
                Some(_) => {
                    removals += 1;
                    continue;
                }
                None => continue,
            };
            if let (Some(x), Some(y), Some(r), Some(sx), Some(sy)) = (
                num("centerX"),
                num("centerY"),
                num("radius"),
                num("sourceX"),
                num("sourceY"),
            ) {
                spots.push(json!({"mode": mode, "opacity": 100.0, "feather": 0.0,
                    "lrNormalized": {"x": x, "y": y, "radius": r, "sourceX": sx, "sourceY": sy,
                        "points": []}}));
            }
        }
    }
    (spots, removals)
}

/// Lightroom's Red Eye corrections (`crs:RedEyeInfo`, one string per eye:
/// "x = 0.52, y = 0.34, width = 0.013, height = 0.019, alpha = 0, …,
/// pupilSize = 0.5, pupilDarkenAmount = 0.5, adaptivePupilColor = 1,
/// showPetEyeHighlight = 1, highlightX = 0.59, highlightY = 0.42"; the
/// ellipse normalised in the unrotated raw, `adaptivePupilColor` = Pet Eye)
/// as Rawtonic corrections kept normalised (`lrNormalized`) until they are
/// placed (`rawtonic_engine::lightroom_retouch::placed_red_eye`). Its
/// density, strength, red bias and gamma settings tune Lightroom's own
/// correction and are not translated.
pub fn lightroom_red_eyes(xmp: &str) -> Vec<Value> {
    let Ok(doc) = roxmltree::Document::parse(xmp) else {
        return Vec::new();
    };
    let Some(info) = doc
        .descendants()
        .find(|n| n.has_tag_name((CRS_NS, "RedEyeInfo")))
    else {
        return Vec::new();
    };
    seq_items_of(info)
        .into_iter()
        .filter_map(|li| {
            let text = li.text().unwrap_or("");
            let num = |key: &str| {
                text.split(',').find_map(|part| {
                    let (k, v) = part.split_once('=')?;
                    (k.trim() == key)
                        .then(|| v.trim().parse::<f64>().ok())
                        .flatten()
                        .filter(|v| v.is_finite())
                })
            };
            let share = |key: &str| (num(key).unwrap_or(0.5).clamp(0.0, 1.0) * 100.0).round();
            let pet = num("adaptivePupilColor").is_some_and(|v| v != 0.0);
            let (x, y, width, height) = (num("x")?, num("y")?, num("width")?, num("height")?);
            (width > 0.0 && height > 0.0).then(|| {
                json!({
                    "kind": if pet { "pet" } else { "red" },
                    "pupilSize": share("pupilSize"),
                    "darken": share("pupilDarkenAmount"),
                    "catchlight": pet && num("showPetEyeHighlight").is_some_and(|v| v != 0.0),
                    "visible": true,
                    "lrNormalized": {
                        "x": x, "y": y, "width": width, "height": height,
                        "alpha": num("alpha").unwrap_or(0.0),
                        "highlightX": num("highlightX").unwrap_or(0.5),
                        "highlightY": num("highlightY").unwrap_or(0.5),
                    },
                })
            })
        })
        .collect()
}

/// The rdf:li items of the rdf:Seq directly inside `parent`.
fn seq_items_of<'a, 'i>(parent: roxmltree::Node<'a, 'i>) -> Vec<roxmltree::Node<'a, 'i>> {
    parent
        .children()
        .find(|c| c.has_tag_name((RDF_NS, "Seq")))
        .map(|seq| {
            seq.children()
                .filter(|c| c.has_tag_name((RDF_NS, "li")))
                .collect()
        })
        .unwrap_or_default()
}

/// Places Lightroom geometry kept normalised (`lrNormalized`: masks, see
/// `lightroom_masks` and `rawtonic_engine::lightroom_masks`; spots and red
/// eye corrections) in a photo of `width` × `height` coordinate pixels (the
/// displayed orientation) whose EXIF orientation is `orientation` (items
/// that record their own keep it). Returns whether anything was placed.
pub fn place_lightroom_geometry(
    adjustments: &mut Value,
    width: f64,
    height: f64,
    orientation: u16,
) -> bool {
    if !(width > 0.0 && height > 0.0) {
        return false;
    }
    let spots = place_lightroom_spots(adjustments, width, height, orientation);
    rawtonic_engine::lightroom_masks::place(adjustments, width, height, Some(orientation)) || spots
}

/// `place_lightroom_geometry` for spots and red eye corrections
/// (`rawtonic_engine::lightroom_retouch::place`), each placed one given an
/// id.
fn place_lightroom_spots(
    adjustments: &mut Value,
    width: f64,
    height: f64,
    orientation: u16,
) -> bool {
    let size = |v: f64| v.round().clamp(1.0, f64::from(u32::MAX)) as u32;
    let placed = rawtonic_engine::lightroom_retouch::place(
        adjustments,
        size(width),
        size(height),
        Some(orientation),
    );
    if placed {
        give_retouch_ids(adjustments);
    }
    placed
}

/// Gives each spot and red eye correction without an id one.
fn give_retouch_ids(adjustments: &mut Value) {
    for key in ["spots", "redEyes"] {
        for item in adjustments
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(object) = item.as_object_mut()
                && !object.contains_key(rawtonic_engine::lightroom_retouch::PENDING)
                && !object.get("id").is_some_and(Value::is_string)
            {
                object.insert("id".into(), json!(Uuid::new_v4().to_string()));
            }
        }
    }
}

/// Places an imported preset's Lightroom geometry in the open photo
/// (`width` × `height` coordinate pixels) when it is shown, with the
/// photo's EXIF orientation read from the file.
#[tauri::command]
pub async fn place_lightroom_masks(
    path: String,
    mut adjustments: Value,
    width: f64,
    height: f64,
) -> Result<Value, String> {
    tokio::task::spawn_blocking(move || {
        let (source, _) = crate::file_management::parse_virtual_path(&path);
        let bytes = std::fs::read(&source).map_err(|e| e.to_string())?;
        let orientation =
            crate::image_loader::source_orientation(&bytes, &source.to_string_lossy());
        place_lightroom_geometry(&mut adjustments, width, height, orientation);
        Ok(adjustments)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Places the open photo's imported Lightroom spots and red eye corrections
/// (`rawtonic_engine::lightroom_retouch`) for editing: on its full decode,
/// carried through the geometry of `js_adjustments`, as its renders place
/// them before. Returns its `spots` and `redEyes` in their order, items
/// that cannot be shown still pending; None when `path` is no longer the
/// open photo (the editor asks again when it is).
#[tauri::command]
pub async fn place_lightroom_retouch(
    path: String,
    mut js_adjustments: Value,
    state: tauri::State<'_, crate::app_state::AppState>,
) -> Result<Option<Value>, String> {
    let loaded = crate::image_loader::original_image(&state.source).await?;
    let (source, _) = crate::file_management::parse_virtual_path(&path);
    if crate::file_management::parse_virtual_path(&loaded.path).0 != source {
        return Ok(None);
    }
    tokio::task::spawn_blocking(move || {
        let orientation = rawtonic_engine::lightroom_retouch::needs_orientation(&js_adjustments)
            .then(|| std::fs::read(&source).ok())
            .flatten()
            .map(|bytes| {
                crate::image_loader::source_orientation(&bytes, &source.to_string_lossy())
            });
        rawtonic_engine::lightroom_retouch::place(
            &mut js_adjustments,
            loaded.image.width(),
            loaded.image.height(),
            orientation,
        );
        give_retouch_ids(&mut js_adjustments);
        Ok(Some(json!({
            "spots": js_adjustments.get("spots").cloned().unwrap_or(json!([])),
            "redEyes": js_adjustments.get("redEyes").cloned().unwrap_or(json!([])),
        })))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Lightroom's brush strokes of a `Mask/Paint` component: its Dabs list
/// ("d x y" dab positions in the unrotated raw, normalised; "M x y" starts a
/// stroke; "r", "f", "h" change radius, flow and CenterWeight, the names
/// Camera Raw's reader uses) grouped into strokes of equal settings.
fn lightroom_strokes(mask: roxmltree::Node) -> Vec<Value> {
    let attr = |n: &str| {
        mask.attribute((CRS_NS, n))
            .and_then(|v| v.parse::<f64>().ok())
    };
    let (mut radius, mut flow, mut center_weight) = (
        attr("Radius").unwrap_or(0.05),
        attr("Flow").unwrap_or(1.0),
        attr("CenterWeight").unwrap_or(0.0),
    );
    let mut strokes = Vec::new();
    let mut dabs: Vec<Value> = Vec::new();
    // "M x y" is a dab with Auto Mask ("d" without): Lightroom stores only
    // the positions and Camera Raw limits each such dab to colours like the
    // one under its centre (notes: reference/auto-mask.md).
    let mut auto_mask = false;
    let flush =
        |dabs: &mut Vec<Value>, strokes: &mut Vec<Value>, r: f64, f: f64, c: f64, a: bool| {
            if !dabs.is_empty() {
                strokes.push(json!({"dabs": std::mem::take(dabs), "radius": r, "flow": f,
                "centerWeight": c, "autoMask": a}));
            }
        };
    for item in seq_items(mask, "Dabs") {
        let text = item.text().unwrap_or("");
        let mut parts = text.split_whitespace();
        let command = parts.next().unwrap_or("");
        let values: Vec<f64> = parts.filter_map(|v| v.parse().ok()).collect();
        match (command, values.as_slice()) {
            ("d" | "M", [x, y]) => {
                let masked = command == "M";
                if masked != auto_mask {
                    flush(
                        &mut dabs,
                        &mut strokes,
                        radius,
                        flow,
                        center_weight,
                        auto_mask,
                    );
                    auto_mask = masked;
                }
                dabs.push(json!([x, y]));
            }
            ("r", [v]) | ("f", [v]) | ("h", [v]) => {
                flush(
                    &mut dabs,
                    &mut strokes,
                    radius,
                    flow,
                    center_weight,
                    auto_mask,
                );
                match command {
                    "r" => radius = *v,
                    "f" => flow = *v,
                    _ => center_weight = *v,
                }
            }
            _ => {}
        }
    }
    flush(
        &mut dabs,
        &mut strokes,
        radius,
        flow,
        center_weight,
        auto_mask,
    );
    strokes
}

/// Lightroom's Luminance Range of a `Mask/RangeMask` component (Type 2) as
/// its zero, full, full, zero points (0–1); `None` for colour and depth
/// ranges.
fn lightroom_luminance_range(mask: roxmltree::Node) -> Option<[f64; 4]> {
    // Lightroom writes the attributes on an rdf:Description inside.
    let range = described(
        mask.children()
            .find(|c| c.has_tag_name((CRS_NS, "CorrectionRangeMask")))?,
    );
    let attr = |n: &str| range.attribute((CRS_NS, n));
    if attr("Type") != Some("2") {
        return None;
    }
    if let Some(points) = attr("LumRange") {
        let v: Vec<f64> = points
            .split_whitespace()
            .filter_map(|p| p.parse().ok())
            .collect();
        if let [a, b, c, d] = v.as_slice() {
            return Some([*a, *b, *c, *d]);
        }
    }
    // Older files: a range and its smoothness (not measured here; the
    // smoothness widens the range by half of itself on either side).
    let num = |n: &str| attr(n).and_then(|v| v.parse::<f64>().ok());
    let (low, high) = (num("LumMin")?, num("LumMax")?);
    let soft = num("LumFeather").unwrap_or(0.5) * (high - low) / 2.0;
    Some([(low - soft).max(0.0), low, high, (high + soft).min(1.0)])
}

/// Lightroom's Color Range of a `Mask/RangeMask` component (Type 1): its
/// samples' positions in the unrotated raw (normalised; `PointModels`
/// "L a b x y flag", whose colour is relative to the photo's own spread
/// and is sampled again from Rawtonic's rendering instead), area samples as
/// their rectangles (`ColorRangeMaskAreaSampleInfo` "cx cy" then four
/// corners), and Refine from `ColorAmount` = (Refine − 1) / 99 (Lightroom
/// writes 0.4949 for 50; notes: reference/color-range.md).
fn lightroom_color_range(mask: roxmltree::Node) -> Option<Value> {
    let range = mask
        .children()
        .find(|c| c.has_tag_name((CRS_NS, "CorrectionRangeMask")))?;
    let range = described(range);
    let attr = |n: &str| range.attribute((CRS_NS, n));
    if attr("Type") != Some("1") {
        return None;
    }
    let numbers = |text: &str| -> Vec<f64> {
        text.split_whitespace()
            .filter_map(|p| p.parse().ok())
            .collect()
    };
    let points: Vec<Value> = seq_items(range, "PointModels")
        .iter()
        .filter_map(|li| {
            let v = numbers(li.text()?);
            (v.len() >= 5).then(|| json!([v[3], v[4]]))
        })
        .collect();
    let areas: Vec<Value> = seq_items(range, "AreaModels")
        .iter()
        .filter_map(|li| {
            let v = numbers(described(*li).attribute((CRS_NS, "ColorRangeMaskAreaSampleInfo"))?);
            (v.len() >= 10).then(|| json!(v[2..10].to_vec()))
        })
        .collect();
    if points.is_empty() && areas.is_empty() {
        return None;
    }
    let amount = attr("ColorAmount")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    Some(json!({"points": points, "areas": areas,
        "refine": ((1.0 + 99.0 * amount) * 100.0).round() / 100.0}))
}

const CRS_NS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// The rdf:Description inside an rdf:li, or the li when it carries the
/// settings itself.
fn described<'a, 'i>(li: roxmltree::Node<'a, 'i>) -> roxmltree::Node<'a, 'i> {
    li.children()
        .find(|c| c.has_tag_name((RDF_NS, "Description")))
        .unwrap_or(li)
}

/// The rdf:li items of a crs:NAME/rdf:Seq child.
fn seq_items<'a, 'i>(parent: roxmltree::Node<'a, 'i>, name: &str) -> Vec<roxmltree::Node<'a, 'i>> {
    parent
        .children()
        .find(|c| c.has_tag_name((CRS_NS, name)))
        .and_then(|n| n.children().find(|c| c.has_tag_name((RDF_NS, "Seq"))))
        .map(|seq| {
            seq.children()
                .filter(|c| c.has_tag_name((RDF_NS, "li")))
                .collect()
        })
        .unwrap_or_default()
}

/// Lightroom's masks (`crs:MaskGroupBasedCorrections`) as Rawtonic layers.
/// Supported: Select Subject (`Mask/Image` subtype 1, Rawtonic's automatic
/// subject, `ai-foreground`) and Select Sky (subtype 2, `ai-sky`), whose
/// mask data is computed when a photo with them opens, and linear and
/// radial gradients and brush strokes, kept normalised (`lrNormalized`)
/// until they are placed in a photo's pixels, and Luminance Ranges (in the
/// photo's luminance percentiles, as Camera Raw selects). The local
/// settings map as Lightroom's global ones do, scaled by the mask's Amount;
/// local tone curves and Point Color come along. Corrections with other
/// masks (people parts, colour and depth ranges) are left out and named in
/// the second result.
/// The Landscape part (`masks::LANDSCAPE_PARTS` key) of a Lightroom
/// Landscape component's `MaskSubCategoryID`.
fn lightroom_landscape_part(id: &str) -> Option<&'static str> {
    Some(match id.trim() {
        "50001" => "architecture",
        "50002" => "mountains",
        "50003" => "artificialGround",
        "50004" => "naturalGround",
        "50005" => "vegetation",
        "50006" => "sky",
        "50007" => "water",
        _ => return None,
    })
}

pub fn lightroom_masks(xmp: &str) -> (Vec<Value>, Vec<String>) {
    let mut layers = Vec::new();
    let mut skipped = Vec::new();
    let Ok(doc) = roxmltree::Document::parse(xmp) else {
        return (layers, skipped);
    };
    let Some(group) = doc
        .descendants()
        .find(|n| n.has_tag_name((CRS_NS, "MaskGroupBasedCorrections")))
    else {
        return (layers, skipped);
    };
    let Some(seq) = group.children().find(|c| c.has_tag_name((RDF_NS, "Seq"))) else {
        return (layers, skipped);
    };
    for (index, li) in seq
        .children()
        .filter(|c| c.has_tag_name((RDF_NS, "li")))
        .enumerate()
    {
        let correction = described(li);
        let attr = |name: &str| correction.attribute((CRS_NS, name));
        let num =
            |name: &str| attr(name).and_then(|v| v.trim_start_matches('+').parse::<f64>().ok());
        let name = attr("CorrectionName")
            .map(str::to_string)
            .unwrap_or_else(|| format!("Mask {}", index + 1));
        let mut sub_masks = Vec::new();
        let mut supported = true;
        // Lightroom Classic 15 keeps a brush as a `Mask/Aggregate` of its
        // strokes (`crs:Masks`: `Mask/Paint` items, erasers among them).
        // Measured in Lightroom itself (MSK5, notes:
        // benchmark-results/msk5-2026-11-23): an aggregate is one mask,
        // painted in order (a stroke adds, an eraser takes away in
        // proportion: a · (1 − e), a stroke below value 1 scales its own
        // coverage); an eraser cuts only its own aggregate's strokes, and
        // aggregates combine like any other component (hidden ones not at
        // all). So it becomes ONE brush component whose lines keep that
        // order, and the layer's Add / Subtract / Intersect laws apply to it.
        // Its own `MaskValue` is ignored (Lightroom resets it to 1, or 0 for
        // a subtraction, as it does for a gradient's or range's).
        // Aggregates holding anything but strokes keep the flat path: their
        // components stand in for it when it adds and does not erase.
        let mut items: Vec<(roxmltree::Node, bool, Option<Vec<Value>>)> = Vec::new();
        for li in seq_items(correction, "CorrectionMasks") {
            let mask = described(li);
            let attr = |n: &str| mask.attribute((CRS_NS, n));
            if attr("What") != Some("Mask/Aggregate") {
                items.push((mask, true, None));
                continue;
            }
            let children = seq_items(mask, "Masks");
            let plain = |child: roxmltree::Node| {
                let attr = |n: &str| described(child).attribute((CRS_NS, n));
                matches!(attr("MaskBlendMode"), None | Some("0"))
                    && attr("MaskInverted") != Some("true")
            };
            if children
                .iter()
                .all(|c| described(*c).attribute((CRS_NS, "What")) == Some("Mask/Paint"))
            {
                if !children.iter().all(|c| plain(*c)) {
                    supported = false;
                    continue;
                }
                // An eraser with Auto Mask erases only across the colours its
                // dabs sit on, which one brush's erasers (they ignore Auto
                // Mask) cannot do: such a group stays the separate stroke
                // components of before (the eraser an Intersect with Invert,
                // colour-gated like a brush). That cuts everything before
                // it, so it is right only as the first component.
                let gated_eraser = children.iter().any(|c| {
                    let c = described(*c);
                    c.attribute((CRS_NS, "MaskValue"))
                        .and_then(|v| v.parse::<f64>().ok())
                        .is_some_and(|v| v <= 0.0)
                        && lightroom_strokes(c).iter().any(|s| s["autoMask"] == true)
                });
                if gated_eraser {
                    // Its eraser cuts everything before it, so the group goes
                    // first when only additive components precede it
                    // (c ∪ b · (1 − e) is one value in either order).
                    let additive = |item: &roxmltree::Node| {
                        let a = |n: &str| item.attribute((CRS_NS, n));
                        // Add commutes whatever the component's inversion.
                        matches!(a("MaskBlendMode"), None | Some("0"))
                            && a("MaskValue")
                                .and_then(|v| v.parse::<f64>().ok())
                                .is_none_or(|v| v > 0.0 || a("What") == Some("Mask/Aggregate"))
                    };
                    if !matches!(attr("MaskBlendMode"), None | Some("0"))
                        || attr("MaskInverted") == Some("true")
                        || !items.iter().all(|(item, _, _)| additive(item))
                    {
                        supported = false;
                        continue;
                    }
                    let active = attr("MaskActive") != Some("false");
                    let flat: Vec<_> = children
                        .into_iter()
                        .map(|c| (described(c), active, None))
                        .collect();
                    items.splice(0..0, flat);
                    continue;
                }
                let mut strokes = Vec::new();
                for child in children {
                    let child = described(child);
                    if child.attribute((CRS_NS, "MaskActive")) == Some("false") {
                        continue;
                    }
                    let value = child
                        .attribute((CRS_NS, "MaskValue"))
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(1.0)
                        .clamp(0.0, 1.0);
                    let painted_strokes = lightroom_strokes(child);
                    // An unreadable active stroke is a partial mask: named.
                    if painted_strokes.is_empty() {
                        supported = false;
                    }
                    for mut stroke in painted_strokes {
                        if value <= 0.0 {
                            stroke["eraser"] = json!(true);
                        } else if value < 1.0 {
                            stroke[masks::OPACITY.name()] = json!(value * 100.0);
                        }
                        strokes.push(stroke);
                    }
                }
                if !strokes.is_empty() {
                    items.push((mask, true, Some(strokes)));
                }
            } else if matches!(attr("MaskBlendMode"), None | Some("0"))
                && attr("MaskInverted") != Some("true")
                && children.iter().all(|c| {
                    described(*c)
                        .attribute((CRS_NS, "MaskValue"))
                        .and_then(|v| v.parse::<f64>().ok())
                        .is_none_or(|v| v > 0.0)
                })
            {
                // The aggregate's switch is the components' own.
                let active = attr("MaskActive") != Some("false");
                for child in children {
                    items.push((described(child), active, None));
                }
            } else {
                supported = false;
            }
        }
        for (m_index, (mask, group_active, painted)) in items.into_iter().enumerate() {
            if !supported {
                break;
            }
            let mattr = |n: &str| mask.attribute((CRS_NS, n));
            let mnum = |n: &str| mattr(n).and_then(|v| v.parse::<f64>().ok());
            // Geometric masks keep Lightroom's normalised geometry until a
            // photo opens (Rawtonic's mask coordinates are its pixels).
            let (kind, parameters) = match (mattr("What"), mattr("MaskSubType")) {
                (Some("Mask/Image"), Some("1")) => (
                    "ai-foreground",
                    json!({masks::MASK_DATA_BASE64.into_name(): null, "grow": 0, "feather": 0,
                        "subjectVersion": rawtonic_segment::SUBJECT_VERSION}),
                ),
                (Some("Mask/Image"), Some("2")) => (
                    "ai-sky",
                    json!({masks::MASK_DATA_BASE64.into_name(): null, "grow": 0, "feather": 0,
                        "skyVersion": rawtonic_segment::SKY_VERSION}),
                ),
                // Lightroom's Landscape mask: one component per part, the
                // part in `MaskSubCategoryID` (Classic 15's own Landscape
                // masks, saved to XMP; notes:
                // benchmark-results/lsm2-2026-11-21/REPORT.md). Detected
                // again on the photo by Rawtonic's Landscape mask, as Sky
                // and Subject are. Snow (50008) has no part here.
                (Some("Mask/Image"), Some("0")) => {
                    match mattr("MaskSubCategoryID").and_then(lightroom_landscape_part) {
                        Some(part) => (
                            "ai-landscape",
                            json!({masks::MASK_DATA_BASE64.into_name(): null,
                                masks::PARTS.name(): [part], "grow": 0, "feather": 0,
                                "landscapeVersion": rawtonic_segment::LANDSCAPE_VERSION}),
                        ),
                        None => {
                            supported = false;
                            break;
                        }
                    }
                }
                (Some("Mask/Gradient"), _) => {
                    match (mnum("ZeroX"), mnum("ZeroY"), mnum("FullX"), mnum("FullY")) {
                        (Some(zx), Some(zy), Some(fx), Some(fy)) => (
                            "linear",
                            json!({"lrNormalized": {"zeroX": zx, "zeroY": zy, "fullX": fx, "fullY": fy,
                                gradient::KEY: gradient::BELL}}),
                        ),
                        _ => {
                            supported = false;
                            break;
                        }
                    }
                }
                (Some("Mask/Aggregate"), _) if painted.is_some() => (
                    "brush",
                    json!({"lrNormalized": {"strokes": painted.clone().unwrap_or_default()}}),
                ),
                (Some("Mask/Paint"), _) => {
                    let strokes = lightroom_strokes(mask);
                    if strokes.is_empty() {
                        supported = false;
                        break;
                    }
                    ("brush", json!({"lrNormalized": {"strokes": strokes}}))
                }
                (Some("Mask/RangeMask"), _) => match lightroom_luminance_range(mask) {
                    Some(range) => (
                        "luma-range",
                        json!({"rangeLow": range[1] * 100.0, "rangeHigh": range[2] * 100.0,
                            "falloff": 10.0, "lrRange": range}),
                    ),
                    None => match lightroom_color_range(mask) {
                        Some(color) => ("color", json!({"lrNormalized": color})),
                        None => {
                            supported = false;
                            break;
                        }
                    },
                },
                (Some("Mask/CircularGradient"), _) => {
                    match (mnum("Top"), mnum("Left"), mnum("Bottom"), mnum("Right")) {
                        (Some(top), Some(left), Some(bottom), Some(right)) => (
                            "radial",
                            json!({"lrNormalized": {
                                "top": top, "left": left, "bottom": bottom, "right": right,
                                "angle": mnum("Angle").unwrap_or(0.0),
                                "feather": mnum("Feather").unwrap_or(50.0),
                                gradient::KEY: gradient::BELL,
                            }}),
                        ),
                        _ => {
                            supported = false;
                            break;
                        }
                    }
                }
                _ => {
                    supported = false;
                    break;
                }
            };
            let blend = mattr("MaskBlendMode");
            let inverted = mattr("MaskInverted") == Some("true");
            let mut value = mattr("MaskValue")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(1.0);
            // Camera Raw ignores a gradient's or range's MaskValue when it
            // adds or subtracts (also Lightroom's Intersect, an inverted
            // Subtract; measured at 0, 0.25, 0.5 and 0.75, notes:
            // benchmark-results/msk4-2026-11-21): a "fractional" Subtract is
            // a full a · (1 − b). Zero stays the Intersect marker below.
            // Brush strokes, the masks computed from the photo and a direct
            // MaskBlendMode 2 (not measured) keep their value as opacity.
            let value_ignored = (matches!(kind, "linear" | "radial" | "luma-range")
                || painted.is_some())
                && matches!(blend, None | Some("0" | "1"));
            if value_ignored && value < 1.0 {
                value = if blend == Some("1") && inverted {
                    0.0
                } else {
                    1.0
                };
            }
            // Lightroom writes Intersect as subtraction of the inverted
            // component: a · (1 − (1 − b)) = a · b. Zero is the subtract
            // marker in this encoding, so restore full component opacity.
            let mut eraser = false;
            let (mode, invert) = match (blend, inverted, value) {
                (Some("1"), true, 0.0 | 1.0) => {
                    value = 1.0;
                    ("intersect", false)
                }
                // Lightroom's eraser paints MaskValue 0 strokes: a · (1 − e)
                // in Camera Raw (the brush's own flow and edge in e; an
                // eraser after a stroke leaves the strokes after it alone).
                _ if kind == "brush" && value <= 0.0 => {
                    value = 1.0;
                    eraser = true;
                    ("intersect", !inverted)
                }
                // Lightroom's Subtract is a · (1 − b), Intersect with the
                // inverse in Rawtonic's version 5 algebra (a − b is its
                // own Subtract). A brush stroke below full value stays a − b
                // (unmeasured as Lightroom writes it: a hand-written Paint
                // with blend 1 reads as an Add at value 1, half an erase at
                // 0.5 in Camera Raw).
                (Some("1"), false, v) if v >= 1.0 => ("intersect", true),
                (Some("1"), _, _) => ("subtractive", inverted),
                (Some("2"), _, _) => ("intersect", inverted),
                _ => ("additive", inverted),
            };
            sub_masks.push(json!({
                "id": format!("lr-{index}-{m_index}-{}", Uuid::new_v4()),
                "type": kind,
                masks::VISIBLE.name(): group_active && mattr("MaskActive") != Some("false"),
                masks::INVERT.name(): invert,
                masks::OPACITY.name(): if eraser {
                    100.0
                } else {
                    (value * 100.0).clamp(0.0, 100.0)
                },
                "mode": mode,
                // AI masks are computed, geometry placed, when a photo opens.
                masks::PARAMETERS.name(): parameters,
            }));
        }
        if !supported || sub_masks.is_empty() {
            skipped.push(name);
            continue;
        }
        // Lightroom's Amount scales every local setting.
        let amount = num("CorrectionAmount").unwrap_or(1.0).clamp(0.0, 2.0);
        let mut adjustments = Map::new();
        for (xmp_key, key, scale) in [
            // Stored as EV / 4 (the ±4 EV slider as ±1): Camera Raw renders
            // 0.5 as exactly 2 EV, and Adobe's presets hold 0.0875 for 0.35 EV.
            ("LocalExposure2012", tone::EXPOSURE.name(), 4.0),
            ("LocalContrast2012", tone::CONTRAST.name(), 100.0),
            ("LocalHighlights2012", tone::HIGHLIGHTS.name(), 100.0),
            ("LocalShadows2012", tone::SHADOWS.name(), 100.0),
            ("LocalWhites2012", tone::WHITES.name(), 100.0),
            ("LocalBlacks2012", tone::BLACKS.name(), 100.0),
            ("LocalClarity2012", detail::CLARITY.name(), 100.0),
            ("LocalDehaze", detail::DEHAZE.name(), 100.0),
            ("LocalTexture", detail::STRUCTURE.name(), 100.0),
            ("LocalSaturation", recipe_color::SATURATION.name(), 100.0),
            ("LocalTemperature", recipe_color::TEMPERATURE.name(), 100.0),
            ("LocalTint", recipe_color::TINT.name(), 100.0),
            // ±1 is Lightroom's ±180° slider (Camera Raw turns 1.0 by ~172°
            // in Oklab; notes: reference/local-hue.md).
            ("LocalHue", recipe_color::HUE.name(), 180.0),
            ("LocalSharpness", detail::SHARPNESS.name(), 100.0),
            (
                "LocalLuminanceNoise",
                detail::LUMA_NOISE_REDUCTION.name(),
                100.0,
            ),
            ("LocalMoire", detail::MOIRE_AMOUNT.name(), 100.0),
            // ±1 = ±100; above 0 fringes go, below 0 the photo's Defringe
            // is held back (notes: reference/local-defringe.md).
            ("LocalDefringe", masks::DEFRINGE.name(), 100.0),
        ] {
            if let Some(v) = num(xmp_key).filter(|v| *v != 0.0) {
                let limit = match key {
                    key if key == tone::EXPOSURE.name() => 5.0,
                    key if key == recipe_color::HUE.name() => 180.0,
                    _ => 100.0,
                };
                // A mask's tone and presence sliders add to the photo's and
                // run through the same operators, so they translate alike.
                let value = lightroom_travel(key, v * scale * amount).clamp(-limit, limit);
                adjustments.insert(key.to_string(), json!((value * 100.0).round() / 100.0));
            }
        }
        if let Some(sat) = num("LocalToningSaturation").filter(|v| *v > 0.0) {
            adjustments.insert(
                recipe_color::COLOR_GRADING.name().into(),
                json!({"global": {
                    recipe_color::HUE.name(): num("LocalToningHue").unwrap_or(0.0).rem_euclid(360.0),
                    recipe_color::SATURATION.name(): (sat * 100.0 * amount).clamp(0.0, 100.0).round(),
                    "luminance": 0.0,
                }}),
            );
        }
        let mut curves = Map::new();
        for (xmp_curve, channel) in [
            ("MainCurve", "luma"),
            ("RedCurve", "red"),
            ("GreenCurve", "green"),
            ("BlueCurve", "blue"),
        ] {
            let points: Vec<Value> = seq_items(correction, xmp_curve)
                .into_iter()
                .filter_map(|p| {
                    let (x, y) = p.text()?.split_once(',')?;
                    let (x, y) = (x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?);
                    Some(json!({"x": x, "y": (x + amount * (y - x)).clamp(0.0, 255.0).round()}))
                })
                .collect();
            let identity = points.len() == 2
                && points[0] == json!({"x": 0.0, "y": 0.0})
                && points[1] == json!({"x": 255.0, "y": 255.0});
            if points.len() >= 2 && !identity {
                curves.insert(channel.into(), Value::Array(points));
            }
        }
        if !curves.is_empty() {
            let identity = json!([{"x": 0, "y": 0}, {"x": 255, "y": 255}]);
            let mut full =
                json!({"luma": identity, "red": identity, "green": identity, "blue": identity});
            for (k, v) in curves {
                full[k] = v;
            }
            adjustments.insert(masks::CURVES.name().into(), full);
        }
        // The layer's Point Color, with its own variance list as the
        // photo's (`LocalColorVariance`, one number per swatch).
        let texts = |name: &str| -> Vec<String> {
            seq_items(correction, name)
                .into_iter()
                .filter_map(|p| p.text().map(str::to_string))
                .collect()
        };
        let ranges =
            point_color_ranges_from(&texts("LocalPointColors"), &texts("LocalColorVariance"));
        if !ranges.is_empty() {
            adjustments.insert(
                recipe_color::COLOR_RANGES.name().into(),
                Value::Array(ranges),
            );
        }
        layers.push(json!({
            "id": format!("lr-mask-{}", Uuid::new_v4()),
            "name": name,
            masks::VISIBLE.name(): attr("CorrectionActive") != Some("false"),
            masks::INVERT.name(): false,
            masks::OPACITY.name(): 100.0,
            masks::MASK_VERSION.name(): mask::WARP_BY_GEOMETRY,
            masks::ADJUSTMENTS.name(): Value::Object(adjustments),
            masks::SUB_MASKS.name(): sub_masks,
        }));
    }
    (layers, skipped)
}

pub fn lightroom_subtract_warning(xmp: &str) -> Option<&'static str> {
    if !xmp.contains("MaskGroupBasedCorrections") {
        return None;
    }
    lightroom_masks(xmp)
        .0
        .iter()
        .filter(|layer| layer[masks::VISIBLE.name()] == true)
        .filter_map(|layer| layer[masks::SUB_MASKS.name()].as_array())
        .any(|subs| {
            subs.iter()
                .filter(|sub| sub[masks::VISIBLE.name()] == true)
                .skip(1)
                .any(|sub| sub["mode"] == "subtractive")
        })
        .then_some(
            "A Subtract of a brush stroke or a computed mask below full strength is imported as max(a − b, 0) and can differ from Lightroom and Camera Raw where soft mask edges overlap.",
        )
}

/// `xmp` without its creative profile (`crs:Look`): a profile's own
/// parameters are not settings of the photo.
fn without_look(xmp: &str) -> std::borrow::Cow<'_, str> {
    regex!(r#"(?s)<crs:Look(?:\s[^>]*)?/>|<crs:Look(?:\s[^>]*[^/>])?>.*?</crs:Look>"#)
        .replace_all(xmp, "")
}

/// The profile a photo or preset renders with — its creative profile
/// (`crs:Look`), else its camera profile (`crs:CameraProfile`) — unless that
/// is Camera Raw's default rendering, which Rawtonic's own base rendering
/// stands in for. Only the name is read: Adobe's profiles are Adobe's content
/// and are not reproduced.
fn untranslated_profile(xmp: &str) -> Option<String> {
    let look = regex!(r#"<crs:Look(?:>\s*<rdf:Description)?\s[^>]*>"#)
        .find(xmp)
        .map(|tag| tag.as_str())
        .filter(|tag| !regex!(r#"crs:Amount="0(\.0*)?""#).is_match(tag))
        .and_then(|tag| regex!(r#"crs:Name="([^"]*)""#).captures(tag))
        .map(|c| c[1].to_string());
    let own = without_look(xmp);
    let camera = regex!(r#"crs:CameraProfile="([^"]*)""#)
        .captures(&own)
        .map(|c| c[1].to_string());
    [look, camera]
        .into_iter()
        .flatten()
        .map(|name| {
            name.trim()
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&")
        })
        .find(|name| {
            !["", "Adobe Color", "Adobe Standard", "Embedded"]
                .iter()
                .any(|d| name.eq_ignore_ascii_case(d))
        })
}

/// Whether Lightroom's Lens Blur is switched on with an amount.
fn lens_blur_on(xmp: &str) -> bool {
    regex!(r#"<crs:LensBlur(?:>\s*<rdf:Description)?\s[^>]*>"#)
        .find(xmp)
        .is_some_and(|tag| {
            regex!(r#"(?i)crs:Active="true""#).is_match(tag.as_str())
                && !regex!(r#"crs:BlurAmount="0(\.0*)?""#).is_match(tag.as_str())
        })
}

/// Whether a tone curve (region or point curve) changes anything: without one
/// the curve's Refine Saturation has nothing to act on.
fn tone_curve_bends(xmp: &str, attrs: &HashMap<String, String>) -> bool {
    [
        "ParametricShadows",
        "ParametricDarks",
        "ParametricLights",
        "ParametricHighlights",
    ]
    .iter()
    .any(|key| get_attr_as_f64(attrs, key).is_some_and(|v| v != 0.0))
        || tone_curve_family(xmp, attrs).iter().any(|(curve, _)| {
            extract_tone_curve_points(xmp, curve)
                .is_some_and(|points| points.iter().any(|p| p["x"] != p["y"]))
        })
}

/// Whether local corrections in the form before Lightroom 11 (gradients,
/// radial filters, brushes) change the picture. Lightroom 11 and later keep
/// them as masks (`lightroom_masks`).
fn old_local_corrections(xmp: &str, attrs: &HashMap<String, String>) -> bool {
    if !xmp.contains("BasedCorrections") {
        return false;
    }
    let Ok(doc) = roxmltree::Document::parse(xmp) else {
        return false;
    };
    if doc
        .descendants()
        .any(|n| n.has_tag_name((CRS_NS, "MaskGroupBasedCorrections")))
    {
        return false;
    }
    [
        "GradientBasedCorrections",
        "CircularGradientBasedCorrections",
        "PaintBasedCorrections",
    ]
    .into_iter()
    .filter(|group| {
        !attrs
            .get(&format!("Enable{group}"))
            .is_some_and(|v| v.eq_ignore_ascii_case("false"))
    })
    .filter_map(|group| doc.descendants().find(|n| n.has_tag_name((CRS_NS, group))))
    .flat_map(seq_items_of)
    .any(|li| {
        let correction = described(li);
        let value = |v: &str| v.trim_start_matches('+').parse::<f64>().ok();
        let attr = |name: &str| correction.attribute((CRS_NS, name));
        attr("CorrectionActive") != Some("false")
            && attr("CorrectionAmount").and_then(value) != Some(0.0)
            && correction.attributes().any(|a| {
                // A toning hue without saturation tones nothing; Refine
                // Saturation rests at 100.
                a.namespace() == Some(CRS_NS)
                    && a.name().starts_with("Local")
                    && a.name() != "LocalToningHue"
                    && value(a.value()).is_some_and(|v| {
                        v != if a.name() == "LocalCurveRefineSaturation" {
                            100.0
                        } else {
                            0.0
                        }
                    })
            })
    })
}

/// Settings in a Lightroom photo or preset that `convert_xmp_to_preset` does
/// not translate, as codes the import reports name (`profile`, `calibration`,
/// `lensProfile`, `crop`, `upright`, `removeAreas`, `lensBlur`,
/// `curveSaturation`, `localCorrections`, …), and the profile's
/// name. Only settings that change the picture: defaults, zero values and
/// switched-off panels are not reported. AI Denoise is not detected: how
/// Lightroom records it as a develop setting is not documented and we hold no
/// catalog of Lightroom's own with it. A catalog import does translate or
/// name some of them itself (`library_import::LightroomLosses`).
pub fn untranslated_settings(xmp_content: &str) -> (Vec<&'static str>, Option<String>) {
    let own = without_look(xmp_content);
    let attrs = crs_attributes(&own);
    let nonzero = |key: &str| get_attr_as_f64(&attrs, key).is_some_and(|v| v != 0.0);
    let is = |key: &str, value: &str| {
        attrs
            .get(key)
            .is_some_and(|v| v.eq_ignore_ascii_case(value))
    };
    let profile = untranslated_profile(xmp_content);
    let mut out = legacy_untranslated(&attrs);
    if profile.is_some() {
        out.push("profile");
    }
    if !is("EnableCalibration", "false")
        && [
            "ShadowTint",
            "RedHue",
            "RedSaturation",
            "GreenHue",
            "GreenSaturation",
            "BlueHue",
            "BlueSaturation",
        ]
        .iter()
        .any(|k| nonzero(k))
    {
        out.push("calibration");
    }
    if is("LensProfileEnable", "1") {
        out.push("lensProfile");
    }
    if is("HasCrop", "True") {
        out.push("crop");
    }
    if nonzero("PerspectiveUpright") {
        out.push("upright");
    }
    if point_color_overflow(xmp_content) > 0 {
        out.push("colorEditor");
    }
    if let Some(warning) = tone_curve_warning(xmp_content) {
        out.push(if warning.contains("no explicit points") {
            "toneCurveMissingPoints"
        } else {
            "legacyToneCurve"
        });
    }
    if !is("EnableRetouch", "false") && lightroom_spots(xmp_content).1 > 0 {
        out.push("removeAreas");
    }
    if !is("EnableLensBlur", "false") && lens_blur_on(&own) {
        out.push("lensBlur");
    }
    if get_attr_as_f64(&attrs, "CurveRefineSaturation").is_some_and(|v| v != 100.0)
        && tone_curve_bends(&own, &attrs)
    {
        out.push("curveSaturation");
    }
    if old_local_corrections(xmp_content, &attrs) {
        out.push("localCorrections");
    }
    (out, profile)
}

#[cfg(test)]
mod tests {
    #[test]
    fn legacy_tone_curve_family_selection() {
        // Synthetic photographer edits, not a reproduction of a named Adobe curve.
        let legacy = "<crs:ToneCurve><rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>128, 110</rdf:li><rdf:li>255, 255</rdf:li></rdf:Seq></crs:ToneCurve>";
        let modern = legacy
            .replace("ToneCurve", "ToneCurvePV2012")
            .replace("128, 110", "128, 128");
        for (pv, name, curves, expected) in [
            ("5.7", "Strong Contrast", format!("{legacy}{modern}"), 110.0),
            ("6.7", "Medium Contrast", format!("{legacy}{modern}"), 128.0),
            ("5.0", "Custom", legacy.to_string(), 110.0),
            ("", "Custom", legacy.to_string(), 110.0),
            ("", "Custom", modern.clone(), 128.0),
            ("5.7", "Custom", modern.clone(), 128.0),
        ] {
            let process = if pv.is_empty() {
                String::new()
            } else {
                format!("crs:ProcessVersion=\"{pv}\"")
            };
            let xmp = format!(
                "<rdf:Description {process} crs:ToneCurveName=\"{name}\">{curves}</rdf:Description>"
            );
            let preset = super::convert_xmp_to_preset(&xmp).unwrap();
            let c = &preset.adjustments["curves"];
            assert!(
                (rendered(c["luma"].as_array().unwrap(), 128.0) - expected).abs() < 0.3,
                "{xmp}"
            );
            assert_eq!(
                c["version"],
                rawtonic_engine::point_curve::WIDE_CURVE_VERSION
            );
        }
        for pv in ["5.7", "6.7"] {
            let lua = format!(
                "s = {{ ProcessVersion = \"{pv}\", ToneCurve = {{0, 0, 128, 110, 255, 255}}, ToneCurvePV2012 = {{0, 0, 128, 128, 255, 255}}, ToneCurveRed = {{0, 0, 128, 150, 255, 255}}, ToneCurvePV2012Red = {{0, 0, 255, 255}} }}"
            );
            let xmp = rawtonic_interop::lightroom_settings::to_xmp(&lua).unwrap();
            let preset = super::convert_xmp_to_preset(&xmp).unwrap();
            let expected = if pv == "5.7" { 110.0 } else { 128.0 };
            assert!(
                (rendered(
                    preset.adjustments["curves"]["luma"].as_array().unwrap(),
                    128.0
                ) - expected)
                    .abs()
                    < 0.3
            );
            let red = if pv == "5.7" { 150.0 } else { 128.0 };
            assert!(
                (rendered(
                    preset.adjustments["curves"]["red"].as_array().unwrap(),
                    128.0
                ) - red)
                    .abs()
                    < 0.3
            );
        }
    }

    #[test]
    fn legacy_default_is_omitted_and_unversioned_edits_keep_their_curve() {
        let lua = r#"s = { Exposure = 1, ToneCurveName = "Medium Contrast", ToneCurve = {0,0,128,110,255,255}, ToneCurvePV2012 = {0,0,255,255} }"#;
        let xmp = rawtonic_interop::lightroom_settings::to_xmp(lua).unwrap();
        assert!(
            super::convert_xmp_to_preset(&xmp)
                .unwrap()
                .adjustments
                .get("curves")
                .is_none()
        );
        assert!(super::tone_curve_warning(&xmp).is_none());
        for name in ["Custom", "Strong Contrast", "Linear"] {
            let edit = xmp.replace("Medium Contrast", name);
            let preset = super::convert_xmp_to_preset(&edit).unwrap();
            assert!(
                (rendered(
                    preset.adjustments["curves"]["luma"].as_array().unwrap(),
                    128.0
                ) - 110.0)
                    .abs()
                    < 0.3
            );
            assert!(
                super::tone_curve_warning(&edit)
                    .unwrap()
                    .contains("old Lightroom process")
            );
            assert!(
                super::untranslated_settings(&edit)
                    .0
                    .contains(&"legacyToneCurve")
            );
        }
        let rgb = r#"s = { ProcessVersion = "5.7", ToneCurveName = "Custom", ToneCurveRed = {0,0,128,140,255,255} }"#;
        let rgb = rawtonic_interop::lightroom_settings::to_xmp(rgb).unwrap();
        assert!(
            !super::tone_curve_warning(&rgb)
                .unwrap()
                .contains("no explicit points")
        );
    }

    #[test]
    fn named_tone_curve_without_points_is_reported() {
        for (pv, key) in [("5.7", "ToneCurveName"), ("6.7", "ToneCurveName2012")] {
            let xmp =
                format!("<rdf:Description crs:ProcessVersion=\"{pv}\" crs:{key}=\"Custom\"/>");
            assert!(
                super::convert_xmp_to_preset(&xmp)
                    .unwrap()
                    .adjustments
                    .get("curves")
                    .is_none()
            );
            assert!(super::tone_curve_warning(&xmp).unwrap().contains("Custom"));
            assert!(
                super::untranslated_settings(&xmp)
                    .0
                    .contains(&"toneCurveMissingPoints")
            );
        }
    }

    #[test]
    fn legacy_process_exposure_and_warnings_from_lua_and_xmp() {
        for version in [Some("5.0"), Some("5.7"), None] {
            for modern in ["", "Exposure2012 = 0, Contrast2012 = 0, Clarity2012 = 0,"] {
                let process = version
                    .map(|v| format!("ProcessVersion = \"{v}\", "))
                    .unwrap_or_default();
                let lua = format!(
                    "s = {{ {process}{modern} Exposure = 1.25, Brightness = 60, Contrast = 30, FillLight = 12, HighlightRecovery = 10, Shadows = 8, Clarity = 20, Temperature = 4500, Tint = 8, WhiteBalance = \"Custom\", Sharpness = 40, LuminanceSmoothing = 15, HueAdjustmentRed = 10, ToneCurvePV2012 = {{0, 0, 128, 100, 255, 255}} }}"
                );
                let xmp = rawtonic_interop::lightroom_settings::to_xmp(&lua).unwrap();
                let preset = super::convert_xmp_to_preset(&xmp).unwrap();
                let a = &preset.adjustments;
                assert_eq!(a["exposure"], 1.25, "{lua}");
                assert!(a.get("contrast").is_none());
                assert!(a.get("clarity").is_none());
                assert_eq!(a["sharpness"], 40.0);
                assert_eq!(
                    a["hsl"][rawtonic_recipe::color::HSL_CHANNELS[0].name()]["hue"],
                    10.0
                );
                assert_eq!(a[rawtonic_recipe::detail::LUMA_NOISE_REDUCTION.name()], 15);
                assert_eq!(a[rawtonic_recipe::color::WB_TEMPERATURE.name()], 4500.0);
                assert!(
                    (rendered(a["curves"]["luma"].as_array().unwrap(), 128.0) - 100.0).abs() < 0.01
                );
                assert_eq!(
                    super::legacy_process_warning(&xmp).unwrap(),
                    "Lightroom process before 2012: could not convert Brightness, Contrast, FillLight, HighlightRecovery, Shadows, Clarity (no measured mapping)."
                );
                let (untranslated, _) = super::untranslated_settings(&xmp);
                assert_eq!(
                    untranslated,
                    super::LEGACY_CONTROLS.map(|(key, _)| key).to_vec()
                );
                // The exact same path reads a sidecar packet; these are not
                // catalog-only aliases inserted by the Lua writer.
                assert!(xmp.contains("crs:Exposure=\"1.25\""));
                assert!(
                    a.get(rawtonic_recipe::color::WB_TEMPERATURE.name())
                        .is_some(),
                    "{a}"
                );
            }
        }
    }

    #[test]
    fn pv2012_boundary_and_stale_legacy_keys_keep_modern_behavior() {
        // The PV2012 boundary is 6.7; stale legacy controls stay inactive.
        for version in ["6.7", "15.4"] {
            for exposure in [0.0, 0.75] {
                let xmp = format!(
                    r#"<rdf:Description crs:ProcessVersion="{version}" crs:Exposure="2" crs:Exposure2012="{exposure}" crs:Brightness="50" crs:Contrast="25" crs:Contrast2012="10"/>"#
                );
                let a = super::convert_xmp_to_preset(&xmp).unwrap().adjustments;
                assert_eq!(a["exposure"], exposure);
                assert_eq!(a["contrast"], 10);
                assert!(super::legacy_process_warning(&xmp).is_none());
            }
        }
        let modern = r#"crs:Exposure="2" crs:Exposure2012="0.75" crs:Brightness="50""#;
        assert_eq!(
            super::convert_xmp_to_preset(modern).unwrap().adjustments["exposure"],
            0.75
        );
        assert!(super::legacy_process_warning(modern).is_none());
        assert!(
            super::legacy_process_warning(
                r#"crs:ProcessVersion="5.7" crs:Exposure="1" crs:Brightness="50""#
            )
            .is_none()
        );
    }

    #[test]
    fn untouched_old_process_records_report_nothing() {
        // Real Lightroom Classic 15.6 records (2026-11-16): the old-process
        // defaults are written into every record, also unedited ones.
        let defaults = r#"crs:ProcessVersion="5.7" crs:Exposure="0.00" crs:Brightness="+50" crs:Contrast="+25" crs:Shadows="5" crs:FillLight="0" crs:HighlightRecovery="0" crs:Clarity="0""#;
        assert!(super::legacy_process_warning(defaults).is_none());
        let changed = defaults.replace(r#"crs:Shadows="5""#, r#"crs:Shadows="9""#);
        assert!(
            super::legacy_process_warning(&changed)
                .unwrap()
                .contains("could not convert Shadows (")
        );
        // Without a version, defaults alone do not make a record old-process.
        let unversioned = r#"crs:Exposure2012="0" crs:Brightness="+50" crs:Contrast="+25" crs:Shadows="5" crs:Temperature="5000""#;
        assert!(super::legacy_process_warning(unversioned).is_none());
        assert!(!super::legacy_process(&super::crs_attributes(unversioned)));
    }

    /// Converts every preset listed in `XMP_PRESET_LIST` (one path per line)
    /// and counts what the import report names; checks that real presets
    /// convert. `cargo test -p rawtonic-app --lib converts_real_presets --
    /// --ignored --nocapture`.
    #[test]
    #[ignore]
    fn converts_real_presets() {
        let list = std::fs::read_to_string(std::env::var("XMP_PRESET_LIST").unwrap()).unwrap();
        let (mut ok, mut failed) = (0, 0);
        let mut reports = std::collections::BTreeMap::<String, usize>::new();
        let mut profiles = std::collections::BTreeMap::<String, usize>::new();
        for path in list.lines().filter(|l| !l.is_empty()) {
            let Ok(xmp) = std::fs::read_to_string(path) else {
                continue;
            };
            match super::convert_xmp_to_preset(&xmp) {
                Ok(_) => ok += 1,
                Err(_) => failed += 1,
            }
            let (codes, profile) = super::untranslated_settings(&xmp);
            for code in codes {
                *reports.entry(code.to_string()).or_default() += 1;
            }
            if let Some(p) = profile {
                *profiles.entry(p).or_default() += 1;
            }
        }
        println!("converted {ok}, failed {failed}, untranslated {reports:?}");
        println!(
            "profiles {:?}",
            profiles.iter().take(12).collect::<Vec<_>>()
        );
    }

    fn rendered(curve: &[serde_json::Value], x: f64) -> f64 {
        let points: Vec<(f32, f32)> = curve
            .iter()
            .map(|p| {
                (
                    p["x"].as_f64().unwrap() as f32,
                    p["y"].as_f64().unwrap() as f32,
                )
            })
            .collect();
        rawtonic_engine::point_curve::curve_value(&points, (x / 255.0) as f32) as f64 * 255.0
    }

    #[test]
    fn lightroom_point_curves_follow_lightroom_spline() {
        let seq = |pts: &[(u32, u32)]| {
            let items: String = pts
                .iter()
                .map(|(x, y)| format!("<rdf:li>{x}, {y}</rdf:li>"))
                .collect();
            format!("<crs:ToneCurvePV2012><rdf:Seq>{items}</rdf:Seq></crs:ToneCurvePV2012>")
        };
        // Camera Raw, 2026-10-21 (neutral medians): 3-point 96 -> 125.3,
        // overshoot past (64,128)-(128,128): 96 -> 135.2, flat beyond moved ends.
        for (pts, x, camera_raw) in [
            (vec![(0, 0), (128, 160), (255, 255)], 96.0, 125.3),
            (vec![(0, 0), (64, 128), (128, 128), (255, 255)], 96.0, 135.2),
            (vec![(32, 0), (128, 128), (224, 255)], 16.0, 0.0),
            // A jump within one level: right at integers, off between them.
            (vec![(0, 0), (127, 0), (128, 255), (255, 255)], 64.0, -1.0),
            // Steep transitions over a few levels: no closer fit on whole
            // levels (2.3 and 12.3 levels left, logged); still sorted.
            (vec![(0, 0), (120, 30), (130, 200), (255, 255)], 64.0, -1.0),
            (vec![(0, 0), (126, 0), (129, 255), (255, 255)], 64.0, -1.0),
        ] {
            let curve = super::extract_tone_curve_points(&seq(&pts), "ToneCurvePV2012").unwrap();
            for &(px, py) in &pts {
                assert!(
                    curve
                        .iter()
                        .any(|p| p["x"] == px as f64 && p["y"] == py as f64),
                    "{pts:?}"
                );
            }
            // Whole-level knots, sorted and at least one level apart, as the
            // curve editor keeps them.
            let xs: Vec<f64> = curve.iter().map(|p| p["x"].as_f64().unwrap()).collect();
            assert!(xs.iter().all(|x| x.fract() == 0.0), "{xs:?}");
            assert!(xs.windows(2).all(|w| w[1] - w[0] >= 1.0), "{xs:?}");
            if camera_raw < 0.0 {
                continue; // a jump within one level: no closer fit exists
            }
            // Within a quarter level at every eighth input level.
            for k in 0..=255 * 8 {
                let x = k as f64 / 8.0;
                let spline = super::natural_spline(
                    &pts.iter()
                        .map(|&(a, b)| (a as f64, b as f64))
                        .collect::<Vec<_>>(),
                    x,
                )
                .clamp(0.0, 255.0);
                assert!(
                    (rendered(&curve, x) - spline).abs() <= 0.26,
                    "{pts:?} at {x}"
                );
            }
            assert!(
                (rendered(&curve, x) - camera_raw).abs() < 1.5,
                "{pts:?}: {}",
                rendered(&curve, x)
            );
            assert!(curve.len() <= 16, "{pts:?}: {} points", curve.len());
        }
    }

    #[test]
    fn lightroom_channel_curves_import_in_camera_raws_working_space() {
        // Camera Raw evaluates every point curve in ProPhoto primaries with
        // the sRGB curve (red 128 -> 160 shows grey 128 as R 186 / G 119;
        // notes: reference/point-curve.md): imports render there.
        let xmp = r#"<rdf:Description crs:ProcessVersion="15.4"><crs:ToneCurvePV2012Red><rdf:Seq>
            <rdf:li>0, 0</rdf:li><rdf:li>128, 160</rdf:li><rdf:li>255, 255</rdf:li>
            </rdf:Seq></crs:ToneCurvePV2012Red></rdf:Description>"#;
        let curves = &super::convert_xmp_to_preset(xmp).unwrap().adjustments["curves"];
        assert_eq!(
            curves["version"],
            rawtonic_engine::point_curve::WIDE_CURVE_VERSION
        );
        assert_eq!(rawtonic_engine::point_curve::curve_space(curves), 1);
        assert!((rendered(curves["red"].as_array().unwrap(), 128.0) - 160.0).abs() < 0.3);
    }

    #[test]
    fn reports_untranslated_settings_and_the_profile_name() {
        let plain = r#"<rdf:Description crs:Exposure2012="+0.50" crs:RedHue="0"
            crs:LensProfileEnable="0" crs:HasCrop="False" crs:PerspectiveUpright="0">
            <crs:Look crs:Name="Adobe Color" crs:Amount="1"/></rdf:Description>"#;
        assert_eq!(super::untranslated_settings(plain), (vec![], None));
        let preset = r#"<rdf:Description crs:CameraProfile="Adobe Standard" crs:RedHue="+12"
            crs:LensProfileEnable="1" crs:HasCrop="True" crs:PerspectiveUpright="2">
            <crs:Look><rdf:Description crs:Name="Vivid &amp; Blue" crs:Amount="1"/></crs:Look>
            </rdf:Description>"#;
        assert_eq!(
            super::untranslated_settings(preset),
            (
                vec!["profile", "calibration", "lensProfile", "crop", "upright"],
                Some("Vivid & Blue".to_string())
            )
        );
    }

    use super::{
        convert_xmp_to_preset, point_color_overflow, point_color_overflow_warning,
        untranslated_settings,
    };
    use serde_json::json;

    #[test]
    fn lightroom_tone_and_presence_map_onto_calibrated_controls() {
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:Shadows2012="+60"
            crs:Contrast2012="-30" crs:Clarity2012="+25" crs:Texture="+40"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        // Lightroom's +60 in our travel (+50 → +50, +100 → +95).
        assert_eq!(adjustments["shadows"], 59.0);
        assert_eq!(adjustments["contrast"], -30);
        assert_eq!(adjustments["clarity"], 25);
        // Lightroom's Texture is fine-detail contrast, Rawtonic's Structure.
        assert_eq!(adjustments["structure"], 40);
    }

    /// Camera Raw's Dehaze + acts as about 0.6 of ours at the same value
    /// (notes: benchmark-results/impt1-2026-11-28/REPORT.md).
    #[test]
    fn lightroom_dehaze_translates_into_our_travel() {
        let dehaze = |v: &str| {
            let xmp = format!(
                r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:Dehaze="{v}"/></rdf:RDF></x:xmpmeta>"#
            );
            convert_xmp_to_preset(&xmp).unwrap().adjustments["dehaze"].clone()
        };
        assert_eq!(dehaze("+50"), 35.0);
        assert_eq!(dehaze("+100"), 95.0);
        assert_eq!(dehaze("+25"), 18.0);
        assert_eq!(dehaze("+75"), 65.0);
        // Dehaze − keeps Lightroom's value (its best value was the same).
        assert_eq!(dehaze("-50"), -50.0);
        assert_eq!(dehaze("-100"), -100.0);
        // With the response the knots were measured with.
        let xmp =
            r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:Dehaze="+50"/></rdf:RDF></x:xmpmeta>"#;
        assert_eq!(
            convert_xmp_to_preset(xmp).unwrap().adjustments["dehazeVersion"],
            json!(rawtonic_engine::image_processing::DEHAZE_VERSION)
        );
    }

    #[test]
    fn lightroom_shadows_and_whites_translate_into_our_travel() {
        let xmp = |attrs: &str| {
            convert_xmp_to_preset(&format!(
                r#"<x:xmpmeta><rdf:RDF><rdf:Description {attrs}/></rdf:RDF></x:xmpmeta>"#
            ))
            .unwrap()
            .adjustments
        };
        let a = xmp(r#"crs:Shadows2012="+100" crs:Whites2012="+50""#);
        assert_eq!(a["shadows"], 95.0);
        assert_eq!(a["whites"], 100.0);
        let a = xmp(r#"crs:Shadows2012="+50" crs:Whites2012="+25""#);
        assert_eq!(a["shadows"], 50.0);
        assert_eq!(a["whites"], 25.0);
        let a = xmp(r#"crs:Shadows2012="+75" crs:Whites2012="+40""#);
        assert_eq!(a["shadows"], 73.0);
        assert_eq!(a["whites"], 70.0);
        // The negative sides keep Lightroom's value.
        let a = xmp(r#"crs:Shadows2012="-100" crs:Whites2012="-60""#);
        assert_eq!(a["shadows"], -100.0);
        assert_eq!(a["whites"], -60.0);
    }

    /// A mask's Dehaze runs through the photo's operator, so it translates
    /// alike, after Lightroom's Amount.
    #[test]
    fn lightroom_mask_dehaze_translates_like_the_photos() {
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/">
            <crs:MaskGroupBasedCorrections><rdf:Seq><rdf:li><rdf:Description crs:What="Correction" crs:CorrectionAmount="1" crs:CorrectionActive="true" crs:LocalDehaze="0.5" crs:LocalShadows2012="-0.4">
            <crs:CorrectionMasks><rdf:Seq><rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="1" crs:Radius="0.05" crs:Flow="1" crs:CenterWeight="0"><crs:Dabs><rdf:Seq><rdf:li>d 0.300000 0.500000</rdf:li></rdf:Seq></crs:Dabs></rdf:Description></rdf:li></rdf:Seq></crs:CorrectionMasks>
            </rdf:Description></rdf:li></rdf:Seq></crs:MaskGroupBasedCorrections></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (masks, _) = super::lightroom_masks(xmp);
        assert_eq!(masks.len(), 1);
        assert_eq!(masks[0]["adjustments"]["dehaze"], 35.0);
        assert_eq!(masks[0]["adjustments"]["shadows"], -40.0);
    }

    #[test]
    fn lightroom_sharpening_reads_with_the_current_response() {
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:Sharpness="80"
            crs:SharpenDetail="100"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        assert_eq!(adjustments["sharpness"], 80.0);
        assert_eq!(adjustments["sharpenDetail"], 100);
        assert_eq!(
            adjustments["sharpenVersion"],
            rawtonic_engine::image_processing::SHARPEN_VERSION
        );
        // Lightroom's range ends at 150, as Rawtonic's.
        for (lightroom, rawtonic) in [(150.0, 150.0), (120.0, 120.0), (180.0, 150.0)] {
            let xmp = format!(
                r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:Sharpness="{lightroom}"/></rdf:RDF></x:xmpmeta>"#
            );
            let adjustments = convert_xmp_to_preset(&xmp).unwrap().adjustments;
            assert_eq!(adjustments["sharpness"], rawtonic);
        }
        let none = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:Exposure2012="+0.5"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(none).unwrap().adjustments;
        assert!(adjustments.get("sharpenVersion").is_none());
        // A layer's sharpening alone counts too.
        let local = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/">
  <crs:MaskGroupBasedCorrections><rdf:Seq>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Sharper" crs:LocalSharpness="0.5">
     <crs:CorrectionMasks><rdf:Seq>
      <rdf:li crs:What="Mask/Gradient" crs:ZeroX="0.5" crs:ZeroY="0.4" crs:FullX="0.5" crs:FullY="0.1"/>
     </rdf:Seq></crs:CorrectionMasks>
   </rdf:Description></rdf:li>
  </rdf:Seq></crs:MaskGroupBasedCorrections>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(local).unwrap().adjustments;
        assert!(adjustments.get("sharpness").is_none());
        assert_ne!(
            adjustments["masks"][0]["adjustments"]["sharpness"],
            json!(0)
        );
        assert_eq!(
            adjustments["sharpenVersion"],
            rawtonic_engine::image_processing::SHARPEN_VERSION
        );
    }

    #[test]
    fn lightroom_grain_becomes_film_grain() {
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:GrainAmount="35"
            crs:GrainSize="30" crs:GrainFrequency="60"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        assert_eq!(adjustments["grainAmount"], 35);
        assert_eq!(adjustments["grainRoughness"], 60);
        assert!(adjustments.get("grainStructure").is_none());
        assert_eq!(adjustments["grainColor"], 0);
        assert_eq!(
            adjustments["grainVersion"],
            rawtonic_engine::image_processing::GRAIN_VERSION
        );
        let none =
            r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:GrainAmount="0"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(none).unwrap().adjustments;
        assert!(adjustments.get("grainColor").is_none());
        assert!(adjustments.get("grainVersion").is_none());
    }

    #[test]
    fn lightroom_manual_lens_vignetting_maps_one_to_one() {
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:VignetteAmount="+20"
            crs:VignetteMidpoint="35"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        assert_eq!(adjustments["lensManualVignetteAmount"], 20.0);
        assert_eq!(adjustments["lensManualVignetteMidpoint"], 35.0);
        // The default midpoint is left out; no amount, no keys.
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:VignetteAmount="-40"
            crs:VignetteMidpoint="50"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        assert_eq!(adjustments["lensManualVignetteAmount"], -40.0);
        assert!(adjustments.get("lensManualVignetteMidpoint").is_none());
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:VignetteAmount="0"
            crs:VignetteMidpoint="20"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        assert!(adjustments.get("lensManualVignetteAmount").is_none());
        assert!(adjustments.get("lensManualVignetteMidpoint").is_none());
    }

    #[test]
    fn manual_transform_sliders_map_one_to_one() {
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:PerspectiveVertical="-35"
            crs:PerspectiveHorizontal="+12" crs:PerspectiveRotate="-1.5" crs:PerspectiveAspect="+20"
            crs:PerspectiveScale="95" crs:PerspectiveX="4" crs:PerspectiveY="-6"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        assert_eq!(adjustments["transformVertical"], -35);
        assert_eq!(adjustments["transformHorizontal"], 12);
        assert_eq!(adjustments["transformRotate"], -1.5);
        assert_eq!(adjustments["transformAspect"], 20);
        assert_eq!(adjustments["transformScale"], 95);
        assert_eq!(adjustments["transformXOffset"], 4);
        assert_eq!(adjustments["transformYOffset"], -6);
    }

    #[test]
    fn noise_reduction_refinements_map_one_to_one() {
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:LuminanceSmoothing="30"
            crs:LuminanceNoiseReductionDetail="70" crs:LuminanceNoiseReductionContrast="20"
            crs:ColorNoiseReductionDetail="40" crs:ColorNoiseReductionSmoothness="60"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        assert_eq!(adjustments["lumaNoiseDetail"], 70);
        assert_eq!(adjustments["lumaNoiseContrast"], 20);
        assert_eq!(adjustments["colorNoiseDetail"], 40);
        assert_eq!(adjustments["colorNoiseSmoothness"], 60);
    }

    #[test]
    fn black_and_white_mix_and_defringe_map_one_to_one() {
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:ConvertToGrayscale="True"
            crs:GrayMixerRed="-20" crs:GrayMixerBlue="+35" crs:DefringePurpleAmount="5"
            crs:DefringePurpleHueLo="25" crs:AutoLateralCA="1"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        assert_eq!(adjustments["autoChromaticAberration"], true);
        assert_eq!(adjustments["blackAndWhite"], true);
        assert_eq!(adjustments["grayMixer"]["red"], -20.0);
        assert_eq!(adjustments["grayMixer"]["blue"], 35.0);
        assert!(adjustments["grayMixer"].get("green").is_none());
        assert_eq!(
            adjustments["bwVersion"],
            rawtonic_engine::image_processing::BW_VERSION
        );
        assert_eq!(adjustments["defringePurpleAmount"], 5);
        assert_eq!(adjustments["defringePurpleHueLo"], 25);
    }

    #[test]
    fn region_curve_maps_one_to_one() {
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:ParametricShadows="-15"
            crs:ParametricLights="+20" crs:ParametricMidtoneSplit="45"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        assert_eq!(adjustments["regionCurve"]["shadows"], -15.0);
        assert_eq!(adjustments["regionCurve"]["lights"], 20.0);
        assert_eq!(adjustments["regionCurve"]["midtoneSplit"], 45.0);
    }

    /// Converts every `*.xmp` in `$PRESET_XMP_DIR` to `*.json` adjustments
    /// next to it (reference measurements, notes: reference/point-color.md).
    #[test]
    #[ignore = "tool: needs PRESET_XMP_DIR"]
    fn convert_xmp_directory() {
        let dir = std::path::PathBuf::from(std::env::var("PRESET_XMP_DIR").unwrap());
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "xmp") {
                let xmp = std::fs::read_to_string(&path).unwrap();
                let adjustments = convert_xmp_to_preset(&xmp).unwrap().adjustments;
                std::fs::write(path.with_extension("json"), adjustments.to_string()).unwrap();
            }
        }
    }

    /// Lightroom's Landscape mask (Classic 15 / Camera Raw): each part is a
    /// `Mask/Image` component with `MaskSubType` 0 and the part in
    /// `MaskSubCategoryID` (50001 architecture … 50008 snow; written here
    /// from the keys Lightroom Classic 15 saved for its own Landscape masks,
    /// notes: benchmark-results/lsm2-2026-11-21/REPORT.md).
    #[test]
    fn landscape_masks_become_landscape_parts_detected_on_open() {
        // As Lightroom Classic 15 writes them: the component's attributes on
        // its `rdf:li` (`extra`: name="value" … in place of the usual ones).
        let part = |id: u32, extra: &str| {
            let mut attributes = vec![
                ("What", "Mask/Image".to_string()),
                ("MaskActive", "true".into()),
                ("MaskBlendMode", "0".into()),
                ("MaskInverted", "false".into()),
                ("MaskValue", "1".into()),
                ("MaskSubType", "0".into()),
                ("MaskSubCategoryID", id.to_string()),
                ("MaskVersion", "1".into()),
                ("ReferencePoint", "0.5 0.5".into()),
            ];
            for pair in extra.split_whitespace() {
                let (name, value) = pair.split_once('=').unwrap();
                let name = name.trim_start_matches("crs:");
                let value = value.trim_matches('"').to_string();
                attributes.iter_mut().find(|(n, _)| *n == name).unwrap().1 = value;
            }
            let attributes: Vec<String> = attributes
                .iter()
                .map(|(n, v)| format!(r#"crs:{n}="{v}""#))
                .collect();
            format!("<rdf:li {}/>", attributes.join(" "))
        };
        let correction = |name: &str, parts: &[String]| {
            format!(
                r#"<rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="{name}" crs:LocalExposure2012="-0.25"><crs:CorrectionMasks><rdf:Seq>{}</rdf:Seq></crs:CorrectionMasks></rdf:Description></rdf:li>"#,
                parts.concat()
            )
        };
        let xmp = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/">
  <crs:MaskGroupBasedCorrections><rdf:Seq>{}{}{}{}</rdf:Seq></crs:MaskGroupBasedCorrections>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#,
            correction("Mountains and water", &[part(50002, ""), part(50007, "")]),
            correction(
                "Ground but not the road",
                &[
                    part(50004, ""),
                    part(50003, r#"crs:MaskBlendMode="1""#),
                    part(50001, r#"crs:MaskValue="0.5""#),
                ]
            ),
            correction(
                "All the others",
                &[part(50005, ""), part(50006, r#"crs:MaskInverted="true""#)]
            ),
            correction("Snow", &[part(50008, "")]),
        );
        let (layers, skipped) = super::lightroom_masks(&xmp);
        assert_eq!(skipped, vec!["Snow".to_string()]);
        assert_eq!(layers.len(), 3);
        let parts = |layer: &serde_json::Value| -> Vec<(String, serde_json::Value, bool, f64)> {
            layer["subMasks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|sub| {
                    assert_eq!(sub["type"], "ai-landscape", "{sub}");
                    // Detected for the photo when it is opened or exported.
                    assert!(sub["parameters"]["maskDataBase64"].is_null(), "{sub}");
                    // A new edit: the current Landscape mask.
                    assert_eq!(
                        sub["parameters"]["landscapeVersion"],
                        rawtonic_segment::LANDSCAPE_VERSION,
                        "{sub}"
                    );
                    (
                        sub["mode"].as_str().unwrap().to_string(),
                        sub["parameters"]["parts"].clone(),
                        sub["invert"].as_bool().unwrap(),
                        sub["opacity"].as_f64().unwrap(),
                    )
                })
                .collect()
        };
        let add = |p: &str| ("additive".to_string(), json!([p]), false, 100.0);
        assert_eq!(parts(&layers[0]), vec![add("mountains"), add("water")]);
        assert_eq!(layers[0]["name"], "Mountains and water");
        assert_eq!(layers[0]["adjustments"]["exposure"], json!(-1.0));
        assert_eq!(
            parts(&layers[1]),
            vec![
                add("naturalGround"),
                (
                    "intersect".to_string(),
                    json!(["artificialGround"]),
                    true,
                    100.0
                ),
                ("additive".to_string(), json!(["architecture"]), false, 50.0),
            ]
        );
        assert_eq!(
            parts(&layers[2]),
            vec![
                add("vegetation"),
                ("additive".to_string(), json!(["sky"]), true, 100.0)
            ]
        );
        assert!(crate::library_import::has_ai_masks_on_open(
            &json!({"masks": layers})
        ));
    }

    /// Imports Camera Raw mask XML fragments the way the app does and writes
    /// the placed adjustments (reference measurements, notes:
    /// benchmark-results/msk4-2026-11-21): `$MASK_IMPORTS` is a JSON list of
    /// `{xml, w, h, out}`.
    #[test]
    #[ignore = "tool: needs MASK_IMPORTS"]
    fn import_mask_fragments() {
        let list: Vec<serde_json::Value> = serde_json::from_str(
            &std::fs::read_to_string(std::env::var("MASK_IMPORTS").unwrap()).unwrap(),
        )
        .unwrap();
        for item in list {
            let xmp = format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/">{}</rdf:Description></rdf:RDF></x:xmpmeta>"#,
                item["xml"].as_str().unwrap()
            );
            let (layers, _) = super::lightroom_masks(&xmp);
            let mut adjustments = json!({ "masks": layers });
            let (w, h) = (item["w"].as_f64().unwrap(), item["h"].as_f64().unwrap());
            super::place_lightroom_geometry(&mut adjustments, w, h, 1);
            // Never overwrites: a mistaken `out` must not truncate a file.
            let out = std::path::Path::new(item["out"].as_str().unwrap());
            assert!(
                out.extension().is_some_and(|e| e == "json"),
                "{out:?}: not a .json"
            );
            rawtonic_export::output::write_new_output(out, adjustments.to_string()).unwrap();
        }
    }

    #[test]
    fn adaptive_sky_and_subject_masks_become_layers() {
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="+0.20">
  <crs:MaskGroupBasedCorrections><rdf:Seq>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionAmount="0.5" crs:CorrectionName="Sky darker"
       crs:LocalExposure2012="-0.6" crs:LocalSaturation="0.2" crs:LocalDehaze="0.3" crs:LocalHue="0.5" crs:LocalDefringe="-0.4">
     <crs:MainCurve><rdf:Seq><rdf:li>0,0</rdf:li><rdf:li>128,148</rdf:li><rdf:li>255,255</rdf:li></rdf:Seq></crs:MainCurve>
     <crs:CorrectionMasks><rdf:Seq>
      <rdf:li crs:What="Mask/Image" crs:MaskSubType="2" crs:MaskValue="1" crs:MaskInverted="false" crs:MaskBlendMode="0"/>
     </rdf:Seq></crs:CorrectionMasks>
   </rdf:Description></rdf:li>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Background" crs:LocalExposure2012="-0.3">
     <crs:CorrectionMasks><rdf:Seq>
      <rdf:li crs:What="Mask/Image" crs:MaskSubType="1" crs:MaskInverted="true"/>
     </rdf:Seq></crs:CorrectionMasks>
   </rdf:Description></rdf:li>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Graduated" crs:LocalExposure2012="-0.5">
     <crs:CorrectionMasks><rdf:Seq>
      <rdf:li crs:What="Mask/Gradient" crs:ZeroX="0.5" crs:ZeroY="0.4" crs:FullX="0.5" crs:FullY="0.1"/>
     </rdf:Seq></crs:CorrectionMasks>
   </rdf:Description></rdf:li>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Teeth" crs:LocalExposure2012="0.2">
     <crs:CorrectionMasks><rdf:Seq>
      <rdf:li crs:What="Mask/Image" crs:MaskSubType="3" crs:MaskSubCategoryID="7"/>
     </rdf:Seq></crs:CorrectionMasks>
   </rdf:Description></rdf:li>
  </rdf:Seq></crs:MaskGroupBasedCorrections>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (layers, skipped) = super::lightroom_masks(xmp);
        assert_eq!(skipped, vec!["Teeth".to_string()]);
        assert_eq!(layers.len(), 3);
        assert_eq!(layers[2]["subMasks"][0]["type"], "linear");
        assert_eq!(
            layers[2]["subMasks"][0]["parameters"]["lrNormalized"]["fullY"],
            json!(0.1)
        );
        // New imports take the current gradient falloff.
        assert_eq!(
            layers[2]["subMasks"][0]["parameters"]["lrNormalized"]
                [rawtonic_engine::recipe_versions::gradient::KEY],
            json!(rawtonic_engine::recipe_versions::gradient::BELL)
        );
        let sky = &layers[0];
        assert_eq!(sky["name"], "Sky darker");
        assert_eq!(sky["subMasks"][0]["type"], "ai-sky");
        // A new import keeps the fitted sky where the network sees sky.
        assert_eq!(
            sky["subMasks"][0]["parameters"]["skyVersion"],
            rawtonic_segment::SKY_VERSION
        );
        // Amount 0.5 halves every setting and the curve's lift; local
        // exposure is stored as EV / 4.
        assert_eq!(sky["adjustments"]["exposure"], json!(-1.2));
        assert_eq!(sky["adjustments"]["saturation"], json!(10.0));
        // Hue ±1 is ±180°, scaled by the Amount (0.5).
        assert_eq!(sky["adjustments"]["hue"], json!(45.0));
        assert_eq!(sky["adjustments"]["defringe"], json!(-20.0));
        // Dehaze 0.3 × 0.5 is Lightroom's +15, our travel's +10.5.
        assert!((sky["adjustments"]["dehaze"].as_f64().unwrap() - 10.5).abs() < 1e-9);
        assert_eq!(
            sky["adjustments"]["curves"]["luma"][1],
            json!({"x": 128.0, "y": 138.0})
        );
        let background = &layers[1];
        assert_eq!(background["subMasks"][0]["type"], "ai-foreground");
        assert_eq!(background["subMasks"][0]["invert"], true);
        // A new import computes the subject in focus.
        assert_eq!(
            background["subMasks"][0]["parameters"]["subjectVersion"],
            rawtonic_segment::SUBJECT_VERSION
        );
        let preset = convert_xmp_to_preset(xmp).unwrap();
        assert_eq!(preset.include_masks, Some(true));
        assert_eq!(preset.adjustments["masks"].as_array().unwrap().len(), 3);
    }

    /// Compares the coordinate size used to place gradients (fast decode
    /// scaled back) with the full decode for `$DIM_FILES` (`;`-separated).
    #[test]
    #[ignore = "tool: needs DIM_FILES"]
    fn fast_decode_size_matches_full_decode() {
        let settings = crate::app_settings::AppSettings::default();
        for path in std::env::var("DIM_FILES").unwrap().split(';') {
            let bytes = std::fs::read(path).unwrap();
            let fast = crate::image_loader::load_base_image_from_bytes(
                &bytes, path, true, &settings, None,
            )
            .unwrap();
            let factor = crate::raw_processing::get_fast_demosaic_scale_factor(
                &bytes,
                fast.width(),
                fast.height(),
                crate::image_loader::stored_decode_variant(path).frame,
            );
            let full = crate::image_loader::load_base_image_from_bytes(
                &bytes, path, false, &settings, None,
            )
            .unwrap();
            println!(
                "{}\tfast/{factor} {:.0}x{:.0}\tfull {}x{}",
                path.rsplit('/').next().unwrap(),
                fast.width() as f32 / factor,
                fast.height() as f32 / factor,
                full.width(),
                full.height()
            );
        }
    }

    /// Converts `$PLACE_XMP` and places it for `$PLACE_FILE` as
    /// `apply_adjustments_to_paths` does, writing the recipe to `$PLACE_OUT`.
    #[test]
    #[ignore = "tool: needs PLACE_XMP, PLACE_FILE and PLACE_OUT"]
    fn place_preset_for_file() {
        let var = |k: &str| std::env::var(k).unwrap();
        let mut adjustments =
            convert_xmp_to_preset(&std::fs::read_to_string(var("PLACE_XMP")).unwrap())
                .unwrap()
                .adjustments;
        let path = var("PLACE_FILE");
        let bytes = std::fs::read(&path).unwrap();
        let settings = crate::app_settings::AppSettings::default();
        let image =
            crate::image_loader::load_base_image_from_bytes(&bytes, &path, true, &settings, None)
                .unwrap();
        let factor = crate::raw_processing::get_fast_demosaic_scale_factor(
            &bytes,
            image.width(),
            image.height(),
            crate::image_loader::stored_decode_variant(&path).frame,
        ) as f64;
        super::place_lightroom_geometry(
            &mut adjustments,
            image.width() as f64 / factor,
            image.height() as f64 / factor,
            crate::image_loader::source_orientation(&bytes, &path),
        );
        std::fs::write(var("PLACE_OUT"), adjustments.to_string()).unwrap();
    }

    #[test]
    fn lightroom_gradients_are_placed_in_photo_pixels() {
        let mut adjustments = json!({"masks": [{"subMasks": [
            {"type": "linear", "parameters": {"lrNormalized":
                {"zeroX": 0.55, "zeroY": 0.4, "fullX": 0.5, "fullY": 0.1}}},
            {"type": "radial", "parameters": {"lrNormalized":
                {"top": 0.2, "left": 0.3, "bottom": 0.6, "right": 0.7, "angle": 15.0, "feather": 80.0}}},
            {"type": "brush", "parameters": {"lines": []}}
        ]}]});
        assert!(super::place_lightroom_geometry(
            &mut adjustments,
            6000.0,
            4000.0,
            1
        ));
        let subs = &adjustments["masks"][0]["subMasks"];
        let p = &subs[0]["parameters"];
        let (sx, sy, ex, ey, range) = (
            p["startX"].as_f64().unwrap(),
            p["startY"].as_f64().unwrap(),
            p["endX"].as_f64().unwrap(),
            p["endY"].as_f64().unwrap(),
            p["range"].as_f64().unwrap(),
        );
        // Rawtonic's linear mask at Lightroom's 100 % point.
        let (lx, ly) = (ex - sx, ey - sy);
        let len = lx.hypot(ly);
        let dist = (3000.0 - sx) * (-ly / len) + (400.0 - sy) * (lx / len);
        assert!((0.5 - dist / range * 0.5 - 1.0).abs() < 1e-3);
        // The corners span the ellipse's rectangle turned by 15°: the
        // diagonal (2400, 1600) projects to 2732 and 924 on its axes.
        let r = &subs[1]["parameters"];
        assert_eq!(r["centerX"], json!(3000.0));
        assert_eq!(r["centerY"], json!(1600.0));
        assert!((r["radiusX"].as_f64().unwrap() - 1366.2).abs() < 0.1, "{r}");
        assert!((r["radiusY"].as_f64().unwrap() - 462.2).abs() < 0.1, "{r}");
        assert_eq!(r["rotation"], json!(15.0));
        // Placed on the photo's own frame, whatever its turns now.
        let own = json!({"width": 6000.0, "height": 4000.0, "rotation": 0.0,
            "flipHorizontal": false, "flipVertical": false, "orientationSteps": 0});
        assert_eq!((&p["frame"], &r["frame"]), (&own, &own));
        assert_eq!(subs[2]["parameters"], json!({"lines": []}));
        assert!(!super::place_lightroom_geometry(
            &mut adjustments,
            6000.0,
            4000.0,
            1
        ));
    }

    #[test]
    fn lightroom_geometry_follows_the_photo_orientation() {
        // Orientation 8 (displayed turned 90° counter-clockwise): Camera Raw
        // shows a dab at raw (0.3, 0.5) at (0.5, 0.7) and a radial with raw
        // corners (0.1, 0.3)–(0.3, 0.5) over x 0.3–0.5, y 0.7–0.9.
        let mut adjustments = json!({"masks": [{"subMasks": [
            {"type": "radial", "parameters": {"lrNormalized":
                {"top": 0.3, "left": 0.1, "bottom": 0.5, "right": 0.3, "angle": 0.0, "feather": 0.0}}},
            {"type": "brush", "parameters": {"lrNormalized": {"strokes": [
                {"dabs": [[0.3, 0.5], [0.31, 0.5]], "radius": 0.05, "flow": 0.5, "centerWeight": 1.0}]}}}
        ]}]});
        assert!(super::place_lightroom_geometry(
            &mut adjustments,
            4000.0,
            6000.0,
            8
        ));
        let subs = &adjustments["masks"][0]["subMasks"];
        let r = &subs[0]["parameters"];
        assert_eq!(
            (r["centerX"].clone(), r["centerY"].clone()),
            (json!(1600.0), json!(4800.0))
        );
        // Raw width 0.2 of a 6000 px raw side: 600 px, now vertical.
        let (rx, ry, rot) = (
            r["radiusX"].as_f64().unwrap(),
            r["radiusY"].as_f64().unwrap(),
            r["rotation"].as_f64().unwrap(),
        );
        assert!((rx - 600.0).abs() < 0.1 && (ry - 400.0).abs() < 0.1, "{r}");
        assert!((rot.abs() - 90.0).abs() < 1e-6, "{r}");
        let line = &subs[1]["parameters"]["lines"][0];
        assert_eq!(line["points"][0], json!({"x": 2000.0, "y": 4200.0}));
        assert_eq!(line["points"][1], json!({"x": 2000.0, "y": 4140.0}));
        // Radius 0.05 of the 6000 px long side; Flow 0.5 → 0.105 per dab.
        assert_eq!(line["brushSize"], json!(600.0));
        assert!(
            (line["flow"].as_f64().unwrap() - 10.96).abs() < 0.01,
            "{line}"
        );
        assert_eq!(line["lrCenterWeight"], json!(1.0));
        assert_eq!(line["frame"]["width"], json!(4000.0));
        assert_eq!(line["frame"]["orientationSteps"], json!(0));
    }

    #[test]
    fn a_wide_lightroom_description_and_dense_brush_can_be_imported_and_merged() {
        use std::fmt::Write;
        // Exercise a packet shaped like a Lightroom edit with many global
        // settings and a dense, pretty-printed CorrectionMasks/Dabs array.
        let mut attributes = String::new();
        for index in 0..400 {
            write!(attributes, r#" crs:SyntheticSetting{index}="0""#).unwrap();
        }
        let dab_count = 50_000;
        let dabs = "      <rdf:li>d 0.300000 0.500000</rdf:li>\n".repeat(dab_count);
        let mask = format!(
            r#"<crs:MaskGroupBasedCorrections><rdf:Seq>
  <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Dodge" crs:LocalExposure2012="0.25">
    <crs:CorrectionMasks><rdf:Seq>
      <rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="1" crs:Radius="0.05">
        <crs:Dabs><rdf:Seq>
{dabs}        </rdf:Seq></crs:Dabs>
      </rdf:Description></rdf:li>
    </rdf:Seq></crs:CorrectionMasks>
  </rdf:Description></rdf:li>
</rdf:Seq></crs:MaskGroupBasedCorrections>"#
        );
        let packet = format!(
            r#"<rdf:RDF xmlns:rdf="{rdf}"><rdf:Description xmlns:crs="{crs}" crs:ProcessVersion="15.6" crs:Exposure2012="0.5"{attributes}>
{mask}
</rdf:Description></rdf:RDF>"#,
            rdf = rawtonic_metadata::RDF,
            crs = super::CRS_NS,
        );
        let preset = super::convert_xmp_to_preset(&packet).unwrap();
        assert_eq!(preset.adjustments["exposure"], 0.5);
        let strokes =
            &preset.adjustments["masks"][0]["subMasks"][0]["parameters"]["lrNormalized"]["strokes"];
        assert_eq!(strokes[0]["dabs"].as_array().unwrap().len(), dab_count);

        let (mut metadata, _) = rawtonic_metadata::read_xmp(&packet).unwrap();
        metadata.rating = 3;
        let merged = rawtonic_metadata::merge_xmp(Some(&packet), &metadata, None).unwrap();
        assert!(merged.contains(&mask));
        assert!(merged.contains(&attributes));
        assert_eq!(rawtonic_metadata::read_xmp(&merged).unwrap().0.rating, 3);
    }

    #[test]
    fn imported_gradients_fold_with_screen_and_product() {
        use rawtonic_engine::mask_generation::{PhotoGeometry, generate_layer_mask};
        use rawtonic_engine::masks::{MaskDefinition, SubMaskMode};
        use serde_json::json;

        // (blend, inverted, MaskValue, expected mode, expected law)
        for (blend, inverted, value, mode, law) in [
            (0, false, "1", "additive", "screen"),
            (1, true, "0", "intersect", "product"),
            (1, true, "1", "intersect", "product"),
            // Lightroom's Subtract is a · (1 − b): Intersect with the inverse.
            (1, false, "1", "intersect", "complement"),
            // Camera Raw ignores a gradient's MaskValue: a "fractional"
            // Subtract is the full a · (1 − b), at every value (measured
            // 0, 0.25, 0.5, 0.75; MSK4), and so are Add and Intersect.
            (1, false, "0.5", "intersect", "complement"),
            (1, false, "0.25", "intersect", "complement"),
            (1, false, "0", "intersect", "complement"),
            (1, true, "0.5", "intersect", "product"),
            (0, false, "0.5", "additive", "screen"),
        ] {
            let xmp = format!(
                r#"<rdf:RDF xmlns:rdf="{rdf}" xmlns:crs="{crs}"><rdf:Description>
 <crs:MaskGroupBasedCorrections><rdf:Seq><rdf:li rdf:parseType="Resource">
  <crs:CorrectionMasks><rdf:Seq>
   <rdf:li crs:What="Mask/Gradient" crs:FullX="0.2" crs:FullY="0.5" crs:ZeroX="0.8" crs:ZeroY="0.5"/>
   <rdf:li crs:What="Mask/Gradient" crs:FullX="0.5" crs:FullY="0.2" crs:ZeroX="0.5" crs:ZeroY="0.8"
      crs:MaskBlendMode="{blend}" crs:MaskInverted="{inverted}" crs:MaskValue="{value}"/>
  </rdf:Seq></crs:CorrectionMasks>
 </rdf:li></rdf:Seq></crs:MaskGroupBasedCorrections>
</rdf:Description></rdf:RDF>"#,
                rdf = rawtonic_metadata::RDF,
                crs = super::CRS_NS,
            );
            let mut adjustments = super::convert_xmp_to_preset(&xmp).unwrap().adjustments;
            assert!(super::place_lightroom_geometry(
                &mut adjustments,
                64.0,
                64.0,
                1
            ));
            let layer: MaskDefinition =
                serde_json::from_value(adjustments["masks"][0].clone()).unwrap();
            assert_eq!(
                layer.mask_version,
                Some(rawtonic_engine::recipe_versions::mask::WARP_BY_GEOMETRY)
            );
            assert_eq!(adjustments["masks"][0]["subMasks"][1]["mode"], json!(mode));
            assert!(super::lightroom_subtract_warning(&xmp).is_none());

            let sample = |layer: &MaskDefinition| {
                let bitmap = generate_layer_mask(
                    layer,
                    64,
                    64,
                    1.0,
                    (0.0, 0.0),
                    &PhotoGeometry::default(),
                    None,
                )
                .unwrap();
                f32::from(bitmap.wide().unwrap()[32 * 64 + 32]) / 65535.0
            };
            let actual = sample(&layer);
            let mut single = layer.clone();
            single.sub_masks.truncate(1);
            let a = sample(&single);
            single.sub_masks[0] = layer.sub_masks[1].clone();
            single.sub_masks[0].mode = SubMaskMode::Additive;
            single.sub_masks[0].invert = false;
            single.sub_masks[0].opacity = 100.0;
            let b = sample(&single);
            assert!((0.4..0.6).contains(&a) && (0.4..0.6).contains(&b));
            let expected = match law {
                "screen" => a + b - a * b,
                "product" => a * b,
                _ => a * (1.0 - b),
            };
            assert!(
                (actual - expected).abs() <= 2.0 / 65535.0,
                "{law}: {actual} vs {expected}"
            );
        }
    }

    #[test]
    fn rawtonic_xmp_recipe_round_trip_preserves_older_mask_versions() {
        let recipe = serde_json::json!({
            "schema_version": 1,
            "adjustments": {"masks": [{"maskVersion": 4}, {}]}
        });
        let xmp = rawtonic_metadata::merge_xmp(
            None,
            &rawtonic_metadata::Metadata::default(),
            Some(&recipe),
        )
        .unwrap();
        let (_, imported) = rawtonic_metadata::read_xmp(&xmp).unwrap();
        assert_eq!(imported, Some(recipe));
    }

    #[test]
    fn lightroom_brushes_and_luminance_ranges_become_masks() {
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/">
  <crs:MaskGroupBasedCorrections><rdf:Seq>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Dodge" crs:LocalExposure2012="0.25">
    <crs:CorrectionMasks><rdf:Seq>
     <rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="1" crs:Radius="0.05" crs:Flow="1" crs:CenterWeight="0">
      <crs:Dabs><rdf:Seq><rdf:li>d 0.300000 0.500000</rdf:li><rdf:li>d 0.310000 0.500000</rdf:li>
       <rdf:li>r 0.080000</rdf:li><rdf:li>d 0.600000 0.400000</rdf:li></rdf:Seq></crs:Dabs>
     </rdf:Description></rdf:li>
     <rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="0" crs:Radius="0.02" crs:Flow="1" crs:CenterWeight="1">
      <crs:Dabs><rdf:Seq><rdf:li>d 0.305000 0.500000</rdf:li></rdf:Seq></crs:Dabs>
     </rdf:Description></rdf:li>
     <rdf:li><rdf:Description crs:What="Mask/RangeMask" crs:MaskValue="1" crs:MaskBlendMode="2">
      <crs:CorrectionRangeMask crs:Version="3" crs:Type="2" crs:LumRange="0.000000 0.000000 0.250000 0.400000"/>
     </rdf:Description></rdf:li>
    </rdf:Seq></crs:CorrectionMasks>
   </rdf:Description></rdf:li>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Colour" crs:LocalExposure2012="0.1">
    <crs:CorrectionMasks><rdf:Seq>
     <rdf:li><rdf:Description crs:What="Mask/RangeMask" crs:MaskValue="1">
      <crs:CorrectionRangeMask crs:Version="3" crs:Type="1"/>
     </rdf:Description></rdf:li>
    </rdf:Seq></crs:CorrectionMasks>
   </rdf:Description></rdf:li>
  </rdf:Seq></crs:MaskGroupBasedCorrections>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (layers, skipped) = super::lightroom_masks(xmp);
        assert_eq!(skipped, vec!["Colour".to_string()]);
        let subs = &layers[0]["subMasks"];
        assert_eq!(layers[0]["adjustments"]["exposure"], json!(1.0));
        let strokes = &subs[0]["parameters"]["lrNormalized"]["strokes"];
        assert_eq!(strokes.as_array().unwrap().len(), 2);
        assert_eq!(strokes[0]["dabs"], json!([[0.3, 0.5], [0.31, 0.5]]));
        assert_eq!(strokes[1]["radius"], json!(0.08));
        // The eraser stroke is a · (1 − e), as Camera Raw renders it.
        assert_eq!(subs[1]["mode"], "intersect");
        assert_eq!(subs[1]["invert"], json!(true));
        assert_eq!(subs[1]["opacity"], json!(100.0));
        assert_eq!(subs[2]["type"], "luma-range");
        assert_eq!(subs[2]["mode"], "intersect");
        assert_eq!(
            subs[2]["parameters"]["lrRange"],
            json!([0.0, 0.0, 0.25, 0.4])
        );
    }

    /// Lightroom Classic 15 wraps a brush's strokes in a `Mask/Aggregate`
    /// (as its catalog stores them, LC task 2026-10-31). Measured in
    /// Lightroom itself (MSK5, notes: benchmark-results/msk5-2026-11-23):
    /// the aggregate is one mask painted in order, whatever its own value.
    #[test]
    fn lightroom_15_aggregate_brushes_become_masks() {
        let brush = |blend: &str, inverted: &str| {
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/">
  <crs:MaskGroupBasedCorrections><rdf:Seq>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Brush" crs:LocalExposure2012="0.25">
    <crs:CorrectionMasks><rdf:Seq>
     <rdf:li><rdf:Description crs:What="Mask/Aggregate" crs:MaskBlendMode="{blend}" crs:MaskInverted="{inverted}" crs:MaskValue="1">
      <crs:Masks><rdf:Seq>
       <rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="1" crs:Radius="0.1" crs:Flow="1" crs:CenterWeight="0">
        <crs:Dabs><rdf:Seq><rdf:li>d 0.62 0.50</rdf:li><rdf:li>d 0.64 0.51</rdf:li></rdf:Seq></crs:Dabs>
       </rdf:Description></rdf:li>
       <rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="0" crs:Radius="0.02" crs:Flow="1" crs:CenterWeight="0">
        <crs:Dabs><rdf:Seq><rdf:li>d 0.63 0.50</rdf:li></rdf:Seq></crs:Dabs>
       </rdf:Description></rdf:li>
      </rdf:Seq></crs:Masks>
     </rdf:Description></rdf:li>
    </rdf:Seq></crs:CorrectionMasks>
   </rdf:Description></rdf:li>
  </rdf:Seq></crs:MaskGroupBasedCorrections>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#
            )
        };
        let subs_of = |xmp: &str| {
            let (layers, skipped) = super::lightroom_masks(xmp);
            assert!(skipped.is_empty(), "{skipped:?}");
            layers[0]["subMasks"].as_array().unwrap().clone()
        };
        // One brush component, strokes and eraser in painting order.
        let subs = subs_of(&brush("0", "false"));
        assert_eq!(subs.len(), 1);
        assert_eq!(
            (subs[0]["type"].as_str(), subs[0]["mode"].as_str()),
            (Some("brush"), Some("additive"))
        );
        let strokes = subs[0]["parameters"]["lrNormalized"]["strokes"]
            .as_array()
            .unwrap();
        assert_eq!(strokes.len(), 2);
        assert_eq!(strokes[0]["dabs"], json!([[0.62, 0.5], [0.64, 0.51]]));
        assert!(strokes[0].get("eraser").is_none());
        assert_eq!(strokes[1]["eraser"], json!(true));
        assert!(super::lightroom_subtract_warning(&brush("0", "false")).is_none());
        // Lightroom resets an aggregate's value on loading (AG50 read back as
        // 1) and renders it as if it were 1: ignored, switched off or on.
        let half = brush("0", "false").replace(
            r#"crs:MaskInverted="false" crs:MaskValue="1""#,
            r#"crs:MaskInverted="false" crs:MaskValue="0.5""#,
        );
        assert_eq!(subs_of(&half)[0]["opacity"], json!(100.0));
        let off = half.replace(
            r#"crs:MaskValue="0.5""#,
            r#"crs:MaskValue="0.5" crs:MaskActive="false""#,
        );
        assert_eq!(subs_of(&off)[0]["visible"], json!(false));
        // A stroke below value 1 scales its own coverage (PV50: 0.5 · a).
        let faint = brush("0", "false").replace(
            r#"crs:MaskValue="1" crs:Radius="0.1""#,
            r#"crs:MaskValue="0.5" crs:Radius="0.1""#,
        );
        assert_eq!(
            subs_of(&faint)[0]["parameters"]["lrNormalized"]["strokes"][0]["opacity"],
            json!(50.0)
        );
        // An aggregate that subtracts is a · (1 − b) with the whole
        // aggregate (eraser inside) as b; Intersect is a · b (BRsE, BLi).
        let subtract = subs_of(&brush("1", "false"));
        assert_eq!(
            (
                subtract[0]["mode"].as_str(),
                subtract[0]["invert"].as_bool()
            ),
            (Some("intersect"), Some(true))
        );
        assert_eq!(
            subtract[0]["parameters"]["lrNormalized"]["strokes"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let intersect = subs_of(&brush("1", "true").replace(
            r#"crs:MaskInverted="true" crs:MaskValue="1""#,
            r#"crs:MaskInverted="true" crs:MaskValue="0""#,
        ));
        assert_eq!(
            (
                intersect[0]["mode"].as_str(),
                intersect[0]["invert"].as_bool()
            ),
            (Some("intersect"), Some(false))
        );
        // After other components the aggregate keeps its place and its
        // erasers cut only its own strokes (T1 below, measured).
        let gradient = r#"<rdf:li><rdf:Description crs:What="Mask/Gradient" crs:MaskValue="1" crs:ZeroX="0.5" crs:ZeroY="0.5" crs:FullX="0.5" crs:FullY="0"/></rdf:li>
     <rdf:li><rdf:Description crs:What="Mask/Aggregate""#;
        let mixed = brush("0", "false").replacen(
            r#"<rdf:li><rdf:Description crs:What="Mask/Aggregate""#,
            gradient,
            1,
        );
        let modes: Vec<_> = subs_of(&mixed)
            .iter()
            .map(|s| {
                (
                    s["type"].as_str().unwrap().to_string(),
                    s["mode"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            modes,
            [
                ("linear".into(), "additive".into()),
                ("brush".into(), "additive".into())
            ]
        );
        // After a component that subtracts too.
        let after_subtract = mixed.replace(
            r#"crs:What="Mask/Gradient" crs:MaskValue="1""#,
            r#"crs:What="Mask/Gradient" crs:MaskBlendMode="1" crs:MaskValue="0""#,
        );
        assert_eq!(subs_of(&after_subtract).len(), 2);
        // Two aggregates with erasers, the second hidden or not: two
        // components, each with its own eraser.
        let aggregate = brush("0", "false")
            .split(r#"<rdf:li><rdf:Description crs:What="Mask/Aggregate""#)
            .nth(1)
            .unwrap()
            .split("</crs:Masks>")
            .next()
            .unwrap()
            .to_string();
        let doubled = brush("0", "false").replacen(
            "</crs:Masks>\n     </rdf:Description></rdf:li>",
            &format!(
                "</crs:Masks>\n     </rdf:Description></rdf:li>\n     <rdf:li><rdf:Description crs:What=\"Mask/Aggregate\"{aggregate}</crs:Masks>\n     </rdf:Description></rdf:li>"
            ),
            1,
        );
        assert_eq!(doubled.matches("Mask/Aggregate").count(), 2);
        let both = subs_of(&doubled);
        assert_eq!(both.len(), 2);
        assert!(both.iter().all(|s| s["visible"] == json!(true)));
        let hidden = doubled.replacen(
            r#"crs:MaskInverted="false" crs:MaskValue="1""#,
            r#"crs:MaskInverted="false" crs:MaskValue="1" crs:MaskActive="false""#,
            1,
        );
        let visible: Vec<_> = subs_of(&hidden)
            .iter()
            .map(|s| s["visible"].clone())
            .collect();
        assert_eq!(visible, [json!(false), json!(true)]);
        // An aggregate of other components: flat when it adds and does not erase.
        let mixed_children = brush("0", "false").replacen(
            r#"<rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="0" crs:Radius="0.02" crs:Flow="1" crs:CenterWeight="0">
        <crs:Dabs><rdf:Seq><rdf:li>d 0.63 0.50</rdf:li></rdf:Seq></crs:Dabs>
       </rdf:Description></rdf:li>"#,
            r#"<rdf:li><rdf:Description crs:What="Mask/Gradient" crs:MaskValue="1" crs:ZeroX="0.5" crs:ZeroY="0.5" crs:FullX="0.5" crs:FullY="0"/></rdf:li>"#,
            1,
        );
        assert_eq!(subs_of(&mixed_children).len(), 2);
        // An eraser with Auto Mask stays separate stroke components, the
        // eraser an Intersect with Invert gated like a brush (as before); the
        // group goes first when only additive components precede it.
        let auto_eraser = brush("0", "false").replace(
            "<rdf:li>d 0.63 0.50</rdf:li>",
            "<rdf:li>M 0.63 0.50</rdf:li>",
        );
        let subs = subs_of(&auto_eraser);
        assert_eq!(subs.len(), 2);
        assert_eq!(
            (subs[1]["mode"].as_str(), subs[1]["invert"].as_bool()),
            (Some("intersect"), Some(true))
        );
        assert_eq!(
            subs[1]["parameters"]["lrNormalized"]["strokes"][0]["autoMask"],
            json!(true)
        );
        let after_gradient = auto_eraser.replacen(
            r#"<rdf:li><rdf:Description crs:What="Mask/Aggregate""#,
            gradient,
            1,
        );
        let types: Vec<_> = subs_of(&after_gradient)
            .iter()
            .map(|s| s["type"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(types, ["brush", "brush", "linear"]);
        // After an inverted component: Add commutes, still first.
        let inverted_before = after_gradient.replace(
            r#"crs:What="Mask/Gradient" crs:MaskValue="1""#,
            r#"crs:What="Mask/Gradient" crs:MaskInverted="true" crs:MaskValue="1""#,
        );
        assert_eq!(subs_of(&inverted_before).len(), 3);
        // After a component that subtracts: left out and named.
        let after_subtract = after_gradient.replace(
            r#"crs:What="Mask/Gradient" crs:MaskValue="1""#,
            r#"crs:What="Mask/Gradient" crs:MaskBlendMode="1" crs:MaskValue="0""#,
        );
        let (layers, skipped) = super::lightroom_masks(&after_subtract);
        assert!(layers.is_empty() && skipped == vec!["Brush".to_string()]);
        let inverted_group = auto_eraser.replace(
            r#"crs:MaskInverted="false" crs:MaskValue="1""#,
            r#"crs:MaskInverted="true" crs:MaskValue="1""#,
        );
        let (layers, skipped) = super::lightroom_masks(&inverted_group);
        assert!(layers.is_empty() && skipped == vec!["Brush".to_string()]);
        // An active stroke without readable dabs is named, not dropped.
        let no_dabs = brush("0", "false").replace("<rdf:li>d 0.63 0.50</rdf:li>", "");
        let (layers, skipped) = super::lightroom_masks(&no_dabs);
        assert!(layers.is_empty() && skipped == vec!["Brush".to_string()]);
        let erasing = mixed_children.replace(
            r#"crs:What="Mask/Gradient" crs:MaskValue="1""#,
            r#"crs:What="Mask/Gradient" crs:MaskValue="0""#,
        );
        let (layers, skipped) = super::lightroom_masks(&erasing);
        assert!(layers.is_empty() && skipped == vec!["Brush".to_string()]);
    }

    /// Two erasing brush groups, one hidden, then both on: Lightroom's own
    /// rendering (MSK5, X-T30 and X-T5, 1500 px, coverage read back like
    /// MSK3) is screen(group 1, group 2) with each eraser cutting only its
    /// own group: law error 0.0000 on both photos, hidden group = the other
    /// one alone, no group = nothing. The importer used to leave the layer out.
    #[test]
    fn lightroom_erasing_groups_combine_like_lightroom_renders_them() {
        use rawtonic_engine::mask_generation::{PhotoGeometry, generate_layer_mask};
        use rawtonic_engine::masks::MaskDefinition;
        let (w, h) = (96u32, 64u32);
        let stroke = |points: &[(f64, f64)], radius: f64, value: f64| {
            // A dab every 0.2 radius along the polyline (the measured spacing).
            let step = 0.2 * radius * f64::from(w);
            let mut dabs = vec![points[0]];
            let mut carried = 0.0;
            for pair in points.windows(2) {
                let (dx, dy) = (
                    (pair[1].0 - pair[0].0) * f64::from(w),
                    (pair[1].1 - pair[0].1) * f64::from(h),
                );
                let length = dx.hypot(dy);
                let mut at = step - carried;
                while at <= length {
                    dabs.push((
                        pair[0].0 + (pair[1].0 - pair[0].0) * at / length,
                        pair[0].1 + (pair[1].1 - pair[0].1) * at / length,
                    ));
                    at += step;
                }
                carried = length - (at - step);
            }
            let dabs: String = dabs
                .iter()
                .map(|(x, y)| format!("<rdf:li>d {x:.6} {y:.6}</rdf:li>"))
                .collect();
            format!(
                r#"<rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="{value}" crs:Radius="{radius}" crs:Flow="1" crs:CenterWeight="0"><crs:Dabs><rdf:Seq>{dabs}</rdf:Seq></crs:Dabs></rdf:Description></rdf:li>"#
            )
        };
        let group = |active: bool, strokes: &[String]| {
            format!(
                r#"<rdf:li><rdf:Description crs:What="Mask/Aggregate" crs:MaskBlendMode="0" crs:MaskInverted="false" crs:MaskValue="1" crs:MaskActive="{active}"><crs:Masks><rdf:Seq>{}</rdf:Seq></crs:Masks></rdf:Description></rdf:li>"#,
                strokes.concat()
            )
        };
        // MSK5's geometry: brush 1 upper, eraser 1 across it, brush 2 lower
        // and eraser 2 across both brushes.
        let g1 = [
            stroke(&[(0.18, 0.33), (0.62, 0.33)], 0.09, 1.0),
            stroke(&[(0.40, 0.15), (0.40, 0.60)], 0.05, 0.0),
        ];
        let g2 = [
            stroke(&[(0.38, 0.58), (0.82, 0.58)], 0.09, 1.0),
            stroke(&[(0.56, 0.15), (0.56, 0.75)], 0.05, 0.0),
        ];
        let layer_of = |groups: String| -> MaskDefinition {
            let xmp = format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"><crs:MaskGroupBasedCorrections><rdf:Seq><rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="m" crs:LocalExposure2012="-0.375"><crs:CorrectionMasks><rdf:Seq>{groups}</rdf:Seq></crs:CorrectionMasks></rdf:Description></rdf:li></rdf:Seq></crs:MaskGroupBasedCorrections></rdf:Description></rdf:RDF></x:xmpmeta>"#
            );
            let (layers, skipped) = super::lightroom_masks(&xmp);
            assert!(skipped.is_empty(), "{skipped:?}");
            let mut adjustments = json!({ "masks": layers });
            assert!(super::place_lightroom_geometry(
                &mut adjustments,
                f64::from(w),
                f64::from(h),
                1
            ));
            serde_json::from_value(adjustments["masks"][0].clone()).unwrap()
        };
        let coverage = |layer: &MaskDefinition| -> Vec<f32> {
            let bitmap = generate_layer_mask(
                layer,
                w,
                h,
                1.0,
                (0.0, 0.0),
                &PhotoGeometry::default(),
                None,
            )
            .unwrap();
            match bitmap.wide().map(<[u16]>::to_vec) {
                Some(wide) => wide.iter().map(|v| f32::from(*v) / 65535.0).collect(),
                None => bitmap
                    .into_bytes()
                    .pixels()
                    .map(|p| f32::from(p[0]) / 255.0)
                    .collect(),
            }
        };
        let one = coverage(&layer_of(group(true, &g1)));
        let two = coverage(&layer_of(group(true, &g2)));
        let both = coverage(&layer_of(group(true, &g1) + &group(true, &g2)));
        let second_hidden = coverage(&layer_of(group(true, &g1) + &group(false, &g2)));
        let first_hidden = coverage(&layer_of(group(false, &g1) + &group(true, &g2)));
        let none = coverage(&layer_of(group(false, &g1) + &group(false, &g2)));
        let worst = |x: &[f32], y: &[f32]| {
            x.iter()
                .zip(y)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max)
        };
        let screen: Vec<f32> = one.iter().zip(&two).map(|(a, b)| a + b - a * b).collect();
        assert!(
            worst(&both, &screen) <= 4.0 / 255.0,
            "screen(g1, g2): {}",
            worst(&both, &screen)
        );
        assert!(worst(&second_hidden, &one) <= 4.0 / 255.0, "hidden second");
        assert!(worst(&first_hidden, &two) <= 4.0 / 255.0, "hidden first");
        assert!(none.iter().all(|v| *v <= 1.0 / 255.0), "both hidden");
        // Eraser 2 crosses brush 1 and leaves it (LR: 0.768 before and after),
        // eraser 1 crosses brush 2 and leaves it (0.846): the groups are
        // not one flat sequence.
        let at = |c: &[f32], x: f64, y: f64| {
            c[(y * f64::from(h)) as usize * w as usize + (x * f64::from(w)) as usize]
        };
        assert!(
            at(&both, 0.56, 0.33) > 0.5
                && (at(&both, 0.56, 0.33) - at(&one, 0.56, 0.33)).abs() <= 4.0 / 255.0
        );
        assert!(
            at(&both, 0.40, 0.58) > 0.5
                && (at(&both, 0.40, 0.58) - at(&two, 0.40, 0.58)).abs() <= 4.0 / 255.0
        );
        assert!(
            at(&both, 0.40, 0.33) < 0.05 && at(&both, 0.56, 0.58) < 0.05,
            "each eraser cuts its own group"
        );
    }

    #[test]
    fn lightroom_per_dab_radius_flow_and_hardness_are_kept() {
        // A pen stroke in Lightroom changes radius, flow and CenterWeight
        // between dabs ("r"/"f"/"h"); every dab keeps the settings it was
        // painted with (a stroke per run of equal settings, exact for
        // Lightroom's tip: a dab at every point, accumulated 1 − Π(1 − a)).
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/">
  <crs:MaskGroupBasedCorrections><rdf:Seq>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Pen" crs:LocalExposure2012="0.25">
    <crs:CorrectionMasks><rdf:Seq>
     <rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="1" crs:Radius="0.05" crs:Flow="1" crs:CenterWeight="0">
      <crs:Dabs><rdf:Seq><rdf:li>d 0.300000 0.500000</rdf:li><rdf:li>f 0.400000</rdf:li>
       <rdf:li>d 0.310000 0.500000</rdf:li><rdf:li>r 0.030000</rdf:li><rdf:li>f 0.700000</rdf:li>
       <rdf:li>d 0.320000 0.500000</rdf:li><rdf:li>h 0.500000</rdf:li><rdf:li>d 0.330000 0.500000</rdf:li>
       <rdf:li>d 0.340000 0.500000</rdf:li></rdf:Seq></crs:Dabs>
     </rdf:Description></rdf:li>
    </rdf:Seq></crs:CorrectionMasks>
   </rdf:Description></rdf:li>
  </rdf:Seq></crs:MaskGroupBasedCorrections>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (layers, _) = super::lightroom_masks(xmp);
        let strokes = layers[0]["subMasks"][0]["parameters"]["lrNormalized"]["strokes"]
            .as_array()
            .unwrap()
            .clone();
        let settings: Vec<(usize, f64, f64, f64)> = strokes
            .iter()
            .map(|s| {
                (
                    s["dabs"].as_array().unwrap().len(),
                    s["radius"].as_f64().unwrap(),
                    s["flow"].as_f64().unwrap(),
                    s["centerWeight"].as_f64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            settings,
            vec![
                (1, 0.05, 1.0, 0.0),
                (1, 0.05, 0.4, 0.0),
                (1, 0.03, 0.7, 0.0),
                (2, 0.03, 0.7, 0.5)
            ]
        );
    }

    #[test]
    fn lightroom_colour_ranges_keep_their_samples_and_refine() {
        // As Lightroom Classic 15.6 writes them (attributes on an inner
        // rdf:Description): two points and one area at Refine 25.
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"><crs:MaskGroupBasedCorrections><rdf:Seq>
  <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Maske 1" crs:CorrectionAmount="1" crs:LocalExposure2012="0.25">
   <crs:CorrectionMasks><rdf:Seq><rdf:li><rdf:Description crs:What="Mask/RangeMask" crs:MaskValue="1">
    <crs:CorrectionRangeMask><rdf:Description crs:Version="3" crs:Type="1" crs:ColorAmount="0.242424" crs:SampleType="1">
     <crs:PointModels><rdf:Seq>
      <rdf:li>0.383628 0.738703 0.775121 0.634097 0.622801 0</rdf:li>
      <rdf:li>0.772694 0.268705 0.405694 0.155845 0.146252 1</rdf:li>
     </rdf:Seq></crs:PointModels>
     <crs:AreaModels><rdf:Seq><rdf:li><rdf:Description
      crs:ColorRangeMaskAreaSampleInfo="0.877884 0.449306 0.838344 0.412638 0.916288 0.413707 0.838554 0.485430 0.916558 0.485595 2"/>
     </rdf:li></rdf:Seq></crs:AreaModels>
    </rdf:Description></crs:CorrectionRangeMask>
   </rdf:Description></rdf:li></rdf:Seq></crs:CorrectionMasks>
  </rdf:Description></rdf:li>
 </rdf:Seq></crs:MaskGroupBasedCorrections></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (layers, skipped) = super::lightroom_masks(xmp);
        assert!(skipped.is_empty(), "{skipped:?}");
        let mut adjustments = json!({ "masks": layers });
        assert!(super::place_lightroom_geometry(
            &mut adjustments,
            7728.0,
            5152.0,
            1
        ));
        let p = &adjustments["masks"][0]["subMasks"][0]["parameters"];
        assert_eq!(adjustments["masks"][0]["subMasks"][0]["type"], "color");
        assert_eq!(p["refine"], json!(25.0));
        let samples = p["samples"].as_array().unwrap();
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[0], json!({"x": 4900.3, "y": 3208.67}));
        assert_eq!(p["targetX"], json!(4900.3));
        // The area: its corners' bounding box.
        assert_eq!(samples[2]["x"], json!(6478.72));
        assert!((samples[2]["width"].as_f64().unwrap() - 0.078214 * 7728.0).abs() < 0.1);
    }

    #[test]
    fn auto_mask_dabs_keep_their_auto_mask() {
        // Lightroom writes Auto Mask dabs as "M x y" (Classic 15.6).
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"><crs:MaskGroupBasedCorrections><rdf:Seq>
  <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Maske 2" crs:CorrectionAmount="1" crs:LocalExposure2012="0.25">
   <crs:CorrectionMasks><rdf:Seq><rdf:li><rdf:Description crs:What="Mask/Paint" crs:MaskValue="1"
    crs:Radius="0.117352" crs:Flow="1" crs:CenterWeight="0">
    <crs:Dabs><rdf:Seq><rdf:li>M 0.547222 0.485417</rdf:li><rdf:li>M 0.570680 0.486590</rdf:li>
     <rdf:li>d 0.600000 0.486590</rdf:li></rdf:Seq></crs:Dabs>
   </rdf:Description></rdf:li></rdf:Seq></crs:CorrectionMasks>
  </rdf:Description></rdf:li>
 </rdf:Seq></crs:MaskGroupBasedCorrections></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (layers, skipped) = super::lightroom_masks(xmp);
        assert!(skipped.is_empty(), "{skipped:?}");
        let strokes = &layers[0]["subMasks"][0]["parameters"]["lrNormalized"]["strokes"];
        assert_eq!(strokes.as_array().unwrap().len(), 2);
        assert_eq!(strokes[0]["autoMask"], true);
        assert_eq!(strokes[0]["dabs"].as_array().unwrap().len(), 2);
        assert_eq!(strokes[1]["autoMask"], false);
        let mut adjustments = json!({ "masks": layers });
        assert!(super::place_lightroom_geometry(
            &mut adjustments,
            6240.0,
            4160.0,
            1
        ));
        let lines = &adjustments["masks"][0]["subMasks"][0]["parameters"]["lines"];
        assert_eq!(lines[0]["autoMask"], true);
        assert_eq!(lines[1]["autoMask"], false);
    }

    #[test]
    fn lightroom_heal_and_clone_spots_are_placed_in_the_photo() {
        // As Lightroom Classic 15.6 writes them: a clone spot, a Remove area
        // (its own fill, not translated) and a painted heal stroke.
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"><crs:RetouchAreas><rdf:Seq>
  <rdf:li><rdf:Description crs:SpotType="clone" crs:SourceState="sourceAutoComputed" crs:Method="gaussian"
    crs:SourceX="0.218483" crs:OffsetY="0.777244" crs:Opacity="1" crs:Feather="0">
   <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:MaskValue="1" crs:X="0.227778" crs:Y="0.829167"
    crs:SizeX="0.017424" crs:SizeY="0.017424"/></rdf:Seq></crs:Masks></rdf:Description></rdf:li>
  <rdf:li><rdf:Description crs:SpotType="heal_patchmatch" crs:Opacity="1">
   <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:X="0.17" crs:Y="0.12" crs:SizeX="0.017"/></rdf:Seq></crs:Masks>
  </rdf:Description></rdf:li>
  <rdf:li><rdf:Description crs:SpotType="heal" crs:SourceX="0.408333" crs:OffsetY="0.091587" crs:Opacity="0.5" crs:Feather="0.2">
   <crs:Masks><rdf:Seq><rdf:li><rdf:Description crs:What="Mask/Paint" crs:Radius="0.017424" crs:Flow="1" crs:CenterWeight="1">
    <crs:Dabs><rdf:Seq><rdf:li>d 0.408333 0.162500</rdf:li><rdf:li>d 0.475243 0.206812</rdf:li></rdf:Seq></crs:Dabs>
   </rdf:Description></rdf:li></rdf:Seq></crs:Masks></rdf:Description></rdf:li>
 </rdf:Seq></crs:RetouchAreas></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (spots, removals) = super::lightroom_spots(xmp);
        assert_eq!((spots.len(), removals), (2, 1));
        let mut adjustments = json!({ "spots": spots });
        assert!(super::place_lightroom_geometry(
            &mut adjustments,
            6240.0,
            4160.0,
            1
        ));
        let placed = adjustments["spots"].as_array().unwrap();
        let clone = &placed[0];
        assert_eq!(clone["mode"], "clone");
        assert_eq!(
            (clone["x"].clone(), clone["y"].clone()),
            (json!(1421.33), json!(3449.33))
        );
        assert_eq!(clone["sourceX"], json!(1363.33));
        assert_eq!(clone["radius"], json!(108.73));
        assert!(clone.get("lrNormalized").is_none() && clone["visible"] == true);
        let stroke = &placed[1];
        assert_eq!(
            (
                stroke["mode"].clone(),
                stroke["opacity"].clone(),
                stroke["feather"].clone()
            ),
            (json!("heal"), json!(50.0), json!(20.0))
        );
        assert_eq!(stroke["points"].as_array().unwrap().len(), 2);
        assert_eq!(stroke["x"], stroke["points"][0]["x"]);
        // A portrait (orientation 6): the radius is a share of the unrotated width.
        let mut turned = json!({ "spots": super::lightroom_spots(xmp).0 });
        super::place_lightroom_geometry(&mut turned, 4160.0, 6240.0, 6);
        assert_eq!(turned["spots"][0]["radius"], json!(108.73));
        // Older files: the RetouchInfo strings.
        let legacy = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"><crs:RetouchInfo><rdf:Seq>
  <rdf:li>centerX = 0.227778, centerY = 0.829167, radius = 0.017424, sourceState = sourceAutoComputed, sourceX = 0.218483, sourceY = 0.777244, spotType = clone</rdf:li>
 </rdf:Seq></crs:RetouchInfo></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let (old, _) = super::lightroom_spots(legacy);
        assert_eq!(old.len(), 1);
        assert_eq!(old[0]["lrNormalized"]["sourceY"], json!(0.777244));
    }

    #[test]
    fn lightroom_red_eyes_import_normalised_and_place_in_the_photo() {
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="+0.20"><crs:RedEyeInfo><rdf:Seq>
  <rdf:li>x = 0.520000, y = 0.340000, width = 0.013000, height = 0.019000, alpha = 0.000000, density = 0.500000, strength = 0.500000, redBias = 0.500000, pupilSize = 0.500000, pupilDarkenAmount = 0.700000, adaptivePupilColor = 0, gammaEncodeCorrection = 1, showPetEyeHighlight = 0, highlightX = 0.500000, highlightY = 0.500000</rdf:li>
  <rdf:li>x = 0.600000, y = 0.340000, width = 0.010000, height = 0.015000, alpha = 0.200000, pupilSize = 0.300000, pupilDarkenAmount = 0.500000, adaptivePupilColor = 1, showPetEyeHighlight = 1, highlightX = 0.591000, highlightY = 0.424000</rdf:li>
  <rdf:li>x = 0.6, y = 0.3, width = 0, height = 0.01</rdf:li>
 </rdf:Seq></crs:RedEyeInfo></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        let eyes = adjustments["redEyes"].as_array().unwrap();
        assert_eq!(eyes.len(), 2, "an empty ellipse is left out");
        assert_eq!(
            (
                eyes[0]["kind"].clone(),
                eyes[0]["darken"].clone(),
                eyes[0]["catchlight"].clone()
            ),
            (json!("red"), json!(70.0), json!(false))
        );
        assert_eq!(
            (
                eyes[1]["kind"].clone(),
                eyes[1]["pupilSize"].clone(),
                eyes[1]["catchlight"].clone()
            ),
            (json!("pet"), json!(30.0), json!(true))
        );
        assert_eq!(eyes[1]["lrNormalized"]["alpha"], json!(0.2));
        // Placed in a 6000 × 4000 photo (orientation 1): long-edge units.
        let mut placed = adjustments.clone();
        assert!(super::place_lightroom_geometry(
            &mut placed,
            6000.0,
            4000.0,
            1
        ));
        let eye = &placed["redEyes"][0];
        assert!(eye["id"].is_string() && eye.get("lrNormalized").is_none());
        assert!((eye["x"].as_f64().unwrap() - 0.52).abs() < 1e-12);
        assert!((eye["y"].as_f64().unwrap() - 0.34 * 4000.0 / 6000.0).abs() < 1e-12);
        assert_eq!(rawtonic_engine::red_eye::red_eyes(&placed).len(), 2);
    }

    #[test]
    fn point_colors_become_colour_ranges() {
        // Adobe's own preset format: a default-range orange swatch with hue
        // +15 and saturation −13, and one whose saturation lies outside its
        // plateau (Camera Raw ignores such swatches).
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description>
            <crs:PointColors><rdf:Seq>
            <rdf:li>0.500000, 0.700000, 0.300000, 0.150000, -0.130000, 0.000000, 0.500000, 0.000000, 0.333333, 0.666667, 1.000000, 0.000000, 0.520000, 1.000000, 1.000000, 0.000000, 0.400000, 0.760000, 1.000000</rdf:li>
            <rdf:li>3.700000, 0.300000, 0.300000, 0.000000, -1.000000, 0.000000, 0.500000, 0.000000, 0.333333, 0.666667, 1.000000, 0.500000, 0.600000, 1.000000, 1.000000, 0.000000, 0.400000, 0.760000, 1.000000</rdf:li>
            </rdf:Seq></crs:PointColors>
            <crs:ColorVariance><rdf:Seq><rdf:li>0.000000</rdf:li><rdf:li>0.000000</rdf:li></rdf:Seq></crs:ColorVariance>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(xmp).unwrap().adjustments;
        let ranges = adjustments["colorRanges"].as_array().unwrap();
        assert_eq!(ranges.len(), 1);
        // Pin every imported field; only the generated identifier varies.
        let mut pinned = ranges[0].clone();
        pinned.as_object_mut().unwrap().remove("id");
        assert_eq!(
            pinned,
            json!({"chroma":0.095,"chromaRange":67.484,"hue":52.186,"hueRange":38.27,"hueShift":15.294,"hueUniformity":0.0,"lightness":0.551,"lightnessRange":24.938,"lightnessShift":5.455,"lightnessUniformity":0.0,"saturation":-13.428,"saturationUniformity":0.0,"smoothness":55})
        );
        let range = &ranges[0];
        let hue = range["hue"].as_f64().unwrap();
        assert!((30.0..90.0).contains(&hue), "orange: {hue}");
        let shift = range["hueShift"].as_f64().unwrap();
        assert!((5.0..30.0).contains(&shift), "{shift}");
        let saturation = range["saturation"].as_f64().unwrap();
        assert!((-20.0..-3.0).contains(&saturation), "{saturation}");
        let width = range["hueRange"].as_f64().unwrap();
        assert!((10.0..60.0).contains(&width), "{width}");
    }

    #[test]
    fn negative_point_color_variance_becomes_measured_uniformities() {
        // Camera Raw 18.7 (PTC2, 4 photos, 10 swatches, Variance −0.25 / −0.5 /
        // −1): uniformity grows with the variance in the ratio hue 1 : chroma
        // 0.3 : lightness 0.15, not equally on all three (in a Python model
        // without shifts, the error against Camera Raw's change was 2.3–4.0
        // with equal axes on 8 of 10 swatches; 0.34–1.04 with this mapping on
        // the 6 hold-out swatches, 0.54–0.76 on the fitted ones). Positive variance has no mapping and stays at 0.
        let swatch = "0.500000, 0.700000, 0.300000, 0.000000, 0.000000, 0.000000, 0.500000, 0.000000, 0.333333, 0.666667, 1.000000, 0.000000, 0.520000, 1.000000, 1.000000, 0.000000, 0.400000, 0.760000, 1.000000".to_string();
        let uniformities = |variance: &str| {
            let ranges = super::point_color_ranges_from(
                std::slice::from_ref(&swatch),
                &[variance.to_string()],
            );
            [
                "hueUniformity",
                "saturationUniformity",
                "lightnessUniformity",
            ]
            .map(|key| ranges[0][key].as_f64().unwrap())
        };
        assert_eq!(uniformities("-0.250000"), [25.0, 7.5, 3.75]);
        assert_eq!(uniformities("-0.500000"), [50.0, 15.0, 7.5]);
        assert_eq!(uniformities("-1.000000"), [100.0, 30.0, 15.0]);
        assert_eq!(uniformities("-2.000000"), [100.0, 30.0, 15.0], "capped");
        assert_eq!(uniformities("0.500000"), [0.0, 0.0, 0.0]);
        assert_eq!(uniformities("NaN"), [0.0, 0.0, 0.0], "malformed");
    }

    /// Eight Point Color swatches of different hues (Lightroom's limit per
    /// photo and per mask), as `crs:PointColors` items.
    fn eight_swatches() -> Vec<String> {
        (0..8)
            .map(|i| {
                format!(
                    "{:.6}, 0.700000, 0.300000, 0.150000, -0.130000, 0.000000, 0.500000, 0.000000, 0.333333, 0.666667, 1.000000, 0.000000, 0.520000, 1.000000, 1.000000, 0.000000, 0.400000, 0.760000, 1.000000",
                    0.1 + 0.72 * i as f64
                )
            })
            .collect()
    }

    fn point_color_xmp(photo: &[String], layer: &[String], variance: &[&str]) -> String {
        let items = |list: &[&str]| -> String {
            list.iter()
                .map(|x| format!("<rdf:li>{x}</rdf:li>"))
                .collect()
        };
        fn strs(list: &[String]) -> Vec<&str> {
            list.iter().map(String::as_str).collect()
        }
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/">
  <crs:PointColors><rdf:Seq>{photo}</rdf:Seq></crs:PointColors>
  <crs:MaskGroupBasedCorrections><rdf:Seq>
   <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Left" crs:CorrectionAmount="1">
    <crs:CorrectionMasks><rdf:Seq>
     <rdf:li><rdf:Description crs:What="Mask/Gradient" crs:MaskValue="1" crs:ZeroX="0.6" crs:ZeroY="0.5" crs:FullX="0.4" crs:FullY="0.5"/></rdf:li>
    </rdf:Seq></crs:CorrectionMasks>
    <crs:LocalPointColors><rdf:Seq>{layer}</rdf:Seq></crs:LocalPointColors>
    <crs:LocalColorVariance><rdf:Seq>{variance}</rdf:Seq></crs:LocalColorVariance>
   </rdf:Description></rdf:li>
  </rdf:Seq></crs:MaskGroupBasedCorrections>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#,
            photo = items(&strs(photo)),
            layer = items(&strs(layer)),
            variance = items(variance),
        )
    }

    fn without_id(range: &serde_json::Value) -> serde_json::Value {
        let mut range = range.clone();
        range.as_object_mut().unwrap().remove("id");
        range
    }

    #[test]
    fn layer_point_colors_become_the_layers_colour_ranges() {
        // A mask's Point Color (`crs:LocalPointColors`, with its own
        // `crs:LocalColorVariance`) takes the photo's mapping, all eight
        // swatches Lightroom allows per mask, in order; swatches outside
        // their plateau are ignored.
        let ignored = "3.700000, 0.300000, 0.300000, 0.000000, -1.000000, 0.000000, 0.500000, 0.000000, 0.333333, 0.666667, 1.000000, 0.500000, 0.600000, 1.000000, 1.000000, 0.000000, 0.400000, 0.760000, 1.000000".to_string();
        let eight = eight_swatches();
        let layer: Vec<String> = std::iter::once(ignored).chain(eight.clone()).collect();
        let xmp = point_color_xmp(
            &eight,
            &layer,
            &["0", "-0.4", "0", "0", "0", "0", "0", "0", "0"],
        );
        let adjustments = convert_xmp_to_preset(&xmp).unwrap().adjustments;
        let photo = adjustments["colorRanges"].as_array().unwrap();
        let layer = adjustments["masks"][0]["adjustments"]["colorRanges"]
            .as_array()
            .unwrap();
        assert_eq!(photo.len(), 8, "all eight of the photo's swatches");
        assert_eq!(layer.len(), 8, "all eight of the layer's swatches");
        let hues: Vec<f64> = photo.iter().map(|r| r["hue"].as_f64().unwrap()).collect();
        assert!(
            hues.windows(2).all(|w| (w[0] - w[1]).abs() > 5.0),
            "distinct: {hues:?}"
        );
        // The first valid swatch carries the variance of its own position.
        let mut expected = without_id(&photo[0]);
        expected["hueUniformity"] = json!(40.0);
        expected["saturationUniformity"] = json!(12.0);
        expected["lightnessUniformity"] = json!(6.0);
        assert_eq!(without_id(&layer[0]), expected);
        for (range, photo) in layer[1..].iter().zip(&photo[1..]) {
            assert_eq!(without_id(range), without_id(photo));
        }
        assert_eq!(point_color_overflow(&xmp), 0);
        assert_eq!(point_color_overflow_warning(&xmp), None);
        assert!(!untranslated_settings(&xmp).0.contains(&"colorEditor"));
    }

    #[test]
    fn point_colors_beyond_eight_are_reported_not_dropped_silently() {
        // Lightroom takes eight; a record edited elsewhere may hold more.
        let mut ten = eight_swatches();
        ten.extend(eight_swatches().into_iter().take(2));
        let mut nine = eight_swatches();
        nine.push(ten[9].clone());
        let xmp = point_color_xmp(&ten, &nine, &[]);
        let adjustments = convert_xmp_to_preset(&xmp).unwrap().adjustments;
        assert_eq!(adjustments["colorRanges"].as_array().unwrap().len(), 8);
        assert_eq!(
            adjustments["masks"][0]["adjustments"]["colorRanges"]
                .as_array()
                .unwrap()
                .len(),
            8
        );
        assert_eq!(point_color_overflow(&xmp), 3);
        assert!(
            point_color_overflow_warning(&xmp)
                .unwrap()
                .contains("could not convert 3 swatch(es)")
        );
        assert!(untranslated_settings(&xmp).0.contains(&"colorEditor"));
    }

    #[test]
    fn split_toning_without_blending_renders_at_blending_100() {
        let legacy = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:SplitToningShadowHue="220"
            crs:SplitToningShadowSaturation="30"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(legacy).unwrap().adjustments;
        assert_eq!(adjustments["colorGrading"]["blending"], 100);
        let modern = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:SplitToningShadowHue="220"
            crs:SplitToningShadowSaturation="30" crs:ColorGradeBlending="50"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(modern).unwrap().adjustments;
        assert_eq!(adjustments["colorGrading"]["blending"], 50);
        // Lightroom's wheel values render with the response fitted to it.
        assert_eq!(
            adjustments["colorGradingVersion"],
            rawtonic_engine::image_processing::COLOR_GRADING_VERSION
        );
        let plain = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:Exposure2012="+0.20"/></rdf:RDF></x:xmpmeta>"#;
        let adjustments = convert_xmp_to_preset(plain).unwrap().adjustments;
        assert!(adjustments.get("colorGradingVersion").is_none());
    }
}
