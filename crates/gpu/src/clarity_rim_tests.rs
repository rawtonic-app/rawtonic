//! Clarity on narrow bright structures next to dark (VAUD1 finding F1,
//! notes: benchmark-results/clrim1-2026-11-29): bright bars of several
//! widths and a wide block on a dark ground (4.7 EV below) and on a
//! moderate one (1.6 EV below), with high-ISO-like noise, rendered through
//! the export path with a new RAW edit's recipe at the reference scale
//! (short side 1080) and at a 24 MP photo's (short side 4000).
//!
//! Per structure and edge softness (Gaussian σ 1 and 4 px):
//! - `rim`: the structure's column profile (mean L* over the rows) against
//!   the same chart at Clarity 0: the largest |ΔL*(x) − ΔL*(centre)| over
//!   its inside (the edge's own transition, 2σ + 1 px, left out): a band
//!   along the edges brightened or darkened against the centre;
//! - `outer`: the same on the ground beside it (up to 40 × scale px), against
//!   the ground further out;
//! - `mottle`: the variance of L* around the column profile in the edge
//!   bands (the 15 × scale px next to each edge, inside), per pixel and of
//!   4 px block means (blotches), over the same at Clarity 0 (the default
//!   sharpening and noise reduction already raise it near edges), against
//!   the same change in the wide block's inside (`flat_gain`).
//!
//! The current version must keep every bar's rim within 1 L* and its edge
//! bands' variance within 1.2 × the flat block's change (and within 1.2 ×
//! Clarity 0's where Clarity smooths) at ±50 and ±100, and the wide
//! block's rim (a structure wider than the base's rings: Clarity's ordinary
//! halo) within version 4's. Version 4 failed by up to 16 L* (rims) and
//! 2.3 × (edge-band variance against the flat's change). Lowered Clarity
//! (`clarity_lower`, CLDM1) flattens the medium scale by design, so its
//! rims are held to CLDM1's measured values instead (see `cap`), beside
//! Camera Raw's measured rims on the same charts (`camera_raw_rim`).
//!
//! Run: `cargo test -p rawtonic-gpu -- --ignored clarity_rim`;
//! `CLARITY_RIM_OUT=<file>` writes the measurement as JSON to a new file,
//! `CLARITY_RIM_VERSIONS=4,5` measures those versions only (no assertions).

use super::*;
use serde_json::{Value, json};

/// Scene levels of the bars (L* ≈ 60 in the render) and of the grounds: a
/// dark room (L* ≈ 8, a step of 4.7 EV) and a moderate step (1.6 EV).
const GROUNDS: [f32; 2] = [0.0075, 0.063];
const BAR: f32 = 0.19;
/// Noise: linear-light standard deviation sqrt(SHOT · Y + READ²), about
/// ISO 6400 on an APS-C sensor (SNR ≈ 8 at mid grey, ≈ 1.5 at the ground).
const SHOT: f32 = 0.0028;
const READ: f32 = 0.002;
const SOFTNESS: [f32; 2] = [1.0, 4.0];

struct Layout {
    width: u32,
    height: u32,
    scale: f32,
    /// Bars: first column and width.
    bars: Vec<(u32, u32)>,
    /// The flat bright block's columns.
    block: (u32, u32),
}

fn layout(short_side: u32, widths: &[u32]) -> Layout {
    let scale = short_side as f32 / 1080.0;
    let gap = (160.0 * scale) as u32;
    let mut x = gap;
    let mut bars = Vec::new();
    for &w in widths {
        bars.push((x, w));
        x += w + gap;
    }
    let block_width = (420.0 * scale) as u32;
    let block = (x, x + block_width);
    Layout {
        width: x + block_width + gap,
        height: short_side,
        scale,
        bars,
        block,
    }
}

fn normal_cdf(x: f32) -> f32 {
    // Abramowitz–Stegun 7.1.26 erf, |error| < 1.5e-7.
    let z = x / std::f32::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.3275911 * z.abs());
    let y = 1.0
        - (((((1.061_405_4 * t - 1.453_152_1) * t) + 1.421_413_8) * t - 0.284_496_74) * t
            + 0.254_829_6)
            * t
            * (-z * z).exp();
    0.5 * (1.0 + y.copysign(z))
}

/// The chart: the top half's edges blurred with σ = SOFTNESS[0], the
/// bottom half's with SOFTNESS[1]; grey noise per pixel.
fn chart(l: &Layout, ground: f32, seed: u64) -> DynamicImage {
    let profiles: Vec<Vec<f32>> = SOFTNESS
        .iter()
        .map(|&s| {
            (0..l.width)
                .map(|x| {
                    let x = x as f32 + 0.5;
                    let inside = |a: u32, b: u32| {
                        normal_cdf((x - a as f32) / s) - normal_cdf((x - b as f32) / s)
                    };
                    let mut c = inside(l.block.0, l.block.1);
                    for &(a, w) in &l.bars {
                        c += inside(a, a + w);
                    }
                    ground + (BAR - ground) * c
                })
                .collect()
        })
        .collect();
    let mut state = seed | 1;
    let mut uniform = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        ((state >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    let half = l.height / 2;
    DynamicImage::ImageRgb32F(ImageBuffer::from_fn(l.width, l.height, |x, y| {
        let v = profiles[(y >= half) as usize][x as usize];
        let (u1, u2) = (uniform(), uniform());
        let n = ((-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()) as f32;
        let v = (v + n * (SHOT * v + READ * READ).sqrt()).max(0.0);
        image::Rgb([v, v, v])
    }))
}

fn camera_raw_look() -> rawtonic_engine::baseline_exposure::BaseLook {
    rawtonic_engine::baseline_exposure::BaseLook {
        baseline_ev: 0.0,
        camera_raw: true,
        neutral_colour: true,
        profile_curve: None,
        no_black_render: false,
        phone_defaults: false,
        capture_gain_ev: 0.0,
    }
}

fn new_edit_recipe() -> Value {
    serde_json::from_str(include_str!(
        "../../engine/tests/fixtures/new-edit-recipe.raw.json"
    ))
    .unwrap()
}

/// L* of the render, row by row.
fn render_lstar(
    context: &GpuContext,
    slot: &GpuProcessorSlot,
    image: &DynamicImage,
    hash: u64,
    recipe: &Value,
    masks: &[Arc<MaskBitmap>],
) -> Vec<f32> {
    let mut adjustments = get_all_adjustments_from_json(recipe, true, None);
    camera_raw_look().apply(&mut adjustments.global);
    let key = rawtonic_rawdecode::image_key::measure(image);
    let [low, high, median] = key.unwrap_or([0.0; 3]);
    adjustments.global.image_key = high;
    adjustments.global.image_key_low = low;
    adjustments.global.image_key_median = median;
    adjustments.global.airlight = rawtonic_rawdecode::airlight::measure(image).unwrap_or(0.0);
    let output = process_and_get_dynamic_image_inner(
        context,
        slot,
        &Mutex::new(None),
        RenderSource::Image {
            image,
            transform_hash: hash,
        },
        RenderRequest {
            adjustments,
            mask_bitmaps: masks,
            lut: None,
            roi: None,
        },
        "clarity_rim_test",
        RenderOutputPrecision::SixteenBit,
        false,
        None,
        None,
        ReadbackShader::Export,
    )
    .unwrap();
    output
        .to_rgb32f()
        .pixels()
        .map(|p| {
            let lin = p.0.map(|e| {
                if e <= 0.04045 {
                    e / 12.92
                } else {
                    ((e + 0.055) / 1.055).powf(2.4)
                }
            });
            let y = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
            if y > 0.008856 {
                116.0 * y.cbrt() - 16.0
            } else {
                903.3 * y
            }
        })
        .collect()
}

/// Column means of L* over `rows`.
fn profile(l: &Layout, lstar: &[f32], rows: std::ops::Range<u32>) -> Vec<f64> {
    let n = rows.len() as f64;
    (0..l.width)
        .map(|x| {
            rows.clone()
                .map(|y| f64::from(lstar[(y * l.width + x) as usize]))
                .sum::<f64>()
                / n
        })
        .collect()
}

/// Variance of L* around the column profile over `columns` × `rows`, per
/// pixel and of `block` × `block` means.
fn residual_variance(
    l: &Layout,
    lstar: &[f32],
    prof: &[f64],
    columns: &[u32],
    rows: std::ops::Range<u32>,
    block: u32,
) -> f64 {
    let mut sum = 0.0;
    let mut n = 0.0;
    let ys: Vec<u32> = rows.step_by(block as usize).collect();
    for &y0 in &ys[..ys.len() - 1] {
        for chunk in columns.chunks(block as usize) {
            if chunk.len() < block as usize {
                continue;
            }
            let mut m = 0.0;
            for y in y0..y0 + block {
                for &x in chunk {
                    m += f64::from(lstar[(y * l.width + x) as usize]) - prof[x as usize];
                }
            }
            m /= f64::from(block * block);
            sum += m * m;
            n += 1.0;
        }
    }
    sum / n
}

#[derive(Debug, Clone)]
struct BarMeasure {
    width: u32,
    softness: f32,
    rim: f64,
    /// Signed: ΔL* of the edge band's extreme minus the centre's.
    rim_signed: f64,
    outer: f64,
    centre_dl: f64,
    mottle: f64,
    mottle_block: f64,
    mottle_reference: f64,
    mottle_block_reference: f64,
    /// The flat block's variance at this setting over Clarity 0's, per pixel
    /// and of 4 px block means.
    flat_gain: f64,
    flat_gain_block: f64,
}

fn measure(l: &Layout, reference: &[f32], edit: &[f32]) -> (Vec<BarMeasure>, [f64; 2]) {
    let mut out = Vec::new();
    let half = l.height / 2;
    let margin = (24.0 * l.scale) as u32;
    let mut plateaus = [0.0; 2];
    for (k, &softness) in SOFTNESS.iter().enumerate() {
        let rows = if k == 0 {
            margin..half - margin
        } else {
            half + margin..l.height - margin
        };
        let p0 = profile(l, reference, rows.clone());
        let p1 = profile(l, edit, rows.clone());
        let d: Vec<f64> = p1.iter().zip(&p0).map(|(a, b)| a - b).collect();
        let skip = (2.0 * softness).ceil() as u32 + 1;
        // The flat block's inside: beyond the large blur's radius.
        let inset = (60.0 * l.scale) as u32;
        let flat: Vec<u32> = (l.block.0 + inset..l.block.1 - inset).collect();
        let flat_var = |lstar: &[f32], prof: &[f64], block: u32| {
            residual_variance(l, lstar, prof, &flat, rows.clone(), block)
        };
        plateaus[k] = flat.iter().map(|&x| p0[x as usize]).sum::<f64>() / flat.len() as f64;
        // The bars, then the wide block (a structure wider than every ring).
        let block = (l.block.0, l.block.1 - l.block.0);
        for &(x0, w) in l.bars.iter().chain(std::iter::once(&block)) {
            let inside: Vec<u32> = (x0 + skip..x0 + w - skip).collect();
            if inside.is_empty() {
                continue;
            }
            let c = x0 + w / 2;
            let centre: f64 = (c - 1..=c).map(|x| d[x as usize]).sum::<f64>() / 2.0;
            let (mut rim, mut rim_signed) = (0.0f64, 0.0f64);
            for &x in &inside {
                let e = d[x as usize] - centre;
                if e.abs() > rim {
                    rim = e.abs();
                    rim_signed = e;
                }
            }
            let reach = (40.0 * l.scale) as u32;
            let far: f64 = (x0 - reach - 8..x0 - reach)
                .map(|x| d[x as usize])
                .sum::<f64>()
                / 8.0;
            let outer = (x0 - reach..x0 - skip)
                .chain(x0 + w + skip..x0 + w + reach)
                .map(|x| (d[x as usize] - far).abs())
                .fold(0.0, f64::max);
            let band = ((15.0 * l.scale) as u32).min(w / 2).max(1);
            let edge_band: Vec<u32> = inside
                .iter()
                .copied()
                .filter(|&x| x < x0 + skip + band || x >= x0 + w - skip - band)
                .collect();
            let var = |lstar: &[f32], prof: &[f64], block: u32| {
                residual_variance(l, lstar, prof, &edge_band, rows.clone(), block)
                    / flat_var(lstar, prof, block)
            };
            out.push(BarMeasure {
                width: w,
                softness,
                rim,
                rim_signed,
                outer,
                centre_dl: centre,
                mottle: var(edit, &p1, 1),
                mottle_block: var(edit, &p1, 4),
                mottle_reference: var(reference, &p0, 1),
                mottle_block_reference: var(reference, &p0, 4),
                flat_gain: flat_var(edit, &p1, 1) / flat_var(reference, &p0, 1),
                flat_gain_block: flat_var(edit, &p1, 4) / flat_var(reference, &p0, 4),
            });
        }
    }
    (out, plateaus)
}

/// Camera Raw 18.7's largest rim (L*, the wide block) at lowered Clarity
/// `amount` on this chart, written as a DNG of our own with every level
/// scaled so that a RAW renders its bars at this chart's L* (about 60):
/// CLDRIM1, notes: benchmark-results/cldrim1-2026-12-12.
fn camera_raw_rim(short_side: u32, dark: bool, amount: i32) -> f64 {
    match (short_side > 1080, dark, amount <= -100) {
        (false, true, false) => 6.7,
        (false, true, true) => 11.7,
        (true, true, false) => 7.3,
        (true, true, true) => 12.8,
        (false, false, false) => 4.3,
        (false, false, true) => 7.5,
        (true, false, false) => 4.7,
        (true, false, true) => 8.2,
    }
}

/// A layer covering the whole photo with Clarity +100 and nothing else.
fn clarity_layer(recipe: &mut Value) {
    recipe["masks"] = json!([{"id": "all", "name": "all", "visible": true, "invert": false, "opacity": 100,
        "subMasks": [{"id": "all", "type": "all", "visible": true, "mode": "additive", "parameters": {}}],
        "adjustments": {"clarity": 100}}]);
}

#[test]
#[ignore = "requires a native GPU; Clarity rims and mottle on narrow bright bars (CLRIM1)"]
fn clarity_rim() {
    let context = context();
    let slot = GpuProcessorSlot::new(None);
    let current = rawtonic_engine::image_processing::CLARITY_VERSION;
    let chosen: Option<Vec<u64>> = std::env::var("CLARITY_RIM_VERSIONS")
        .ok()
        .map(|v| v.split(',').map(|s| s.trim().parse().unwrap()).collect());
    let versions = chosen.clone().unwrap_or_else(|| vec![4, current]);
    let mut report = serde_json::Map::new();
    let mut failures = Vec::new();
    for (short_side, widths) in [
        (1080u32, vec![8u32, 12, 20, 40, 80]),
        (4000, vec![20, 40, 80, 160]),
    ] {
        for (g, &ground) in GROUNDS.iter().enumerate() {
            let l = layout(short_side, &widths);
            let image = chart(&l, ground, 0x5EED_0000 + u64::from(short_side));
            let hash = 0xC1A0_0000 + u64::from(short_side) + 16 * g as u64;
            let base = new_edit_recipe();
            let reference = render_lstar(&context, &slot, &image, hash, &base, &[]);
            for amount in [50, 100, -50, -100] {
                // The wide block's rim at version 4 (Clarity's ordinary
                // halo, which the current version must not exceed).
                let mut version_4_halo = [f64::MAX; 2];
                for &version in &versions {
                    let mut recipe = base.clone();
                    recipe["clarity"] = json!(amount);
                    recipe["clarityVersion"] = json!(version);
                    let edit = render_lstar(&context, &slot, &image, hash, &recipe, &[]);
                    let (bars, plateaus) = measure(&l, &reference, &edit);
                    let key = format!("{short_side} ground {ground} v{version} clarity {amount:+}");
                    eprintln!("{key}: plateau L* {:.1}/{:.1}", plateaus[0], plateaus[1]);
                    for b in &bars {
                        eprintln!(
                            "  {:>4} px σ{}: rim {:5.2} ({:+5.2}) outer {:5.2} centre ΔL* {:+5.2} mottle {:4.2} ({:4.2}) block {:4.2} ({:4.2})",
                            b.width,
                            b.softness,
                            b.rim,
                            b.rim_signed,
                            b.outer,
                            b.centre_dl,
                            b.mottle,
                            b.mottle_reference,
                            b.mottle_block,
                            b.mottle_block_reference
                        );
                        let wide = b.width >= l.block.1 - l.block.0;
                        let s = (b.softness > 1.0) as usize;
                        if version == 4 && wide {
                            version_4_halo[s] = b.rim;
                        }
                        if chosen.is_some() || version != current {
                            continue;
                        }
                        // The edge bands' variance over Clarity 0's: at most
                        // 1.2 × the flat block's change (grain raised alike),
                        // and never more than 1.2 × where Clarity smooths.
                        let mottle = b.mottle / b.mottle_reference * b.flat_gain;
                        let blotch = b.mottle_block / b.mottle_block_reference * b.flat_gain_block;
                        let mottled = mottle > 1.2 * b.flat_gain.max(1.0)
                            || (blotch.is_finite() && blotch > 1.2 * b.flat_gain_block.max(1.0));
                        let (bad, bar) = if amount < 0 {
                            // Lowered Clarity (`clarity_lower`) flattens the
                            // medium scale (2.5 % of the long edge) the way
                            // Camera Raw's does, so a structure that wide
                            // darkens towards its edges by design: its photos'
                            // Halo90 stays below Camera Raw's in the median
                            // (CLDM1, notes: benchmark-results/
                            // cldm1-2026-12-11). The rims may not grow beyond
                            // CLDM1's (largest at the wide block: 2.7 / 5.3
                            // L* on the dark ground, 5.6 / 9.4 on the moderate
                            // one at −50 / −100). Camera Raw's on these charts
                            // (`camera_raw_rim`, CLDRIM1) do not replace the
                            // caps: on the dark ground ours stay below half of
                            // Camera Raw's (the ground's noise keeps the
                            // guided filters at the edge; a better result is
                            // kept, not loosened to Camera Raw's), on the
                            // moderate ground they are 0.6 to 1.1 L* above
                            // Camera Raw's, a gap a pixel change must close
                            // (G06) before the caps can move down to it.
                            let cap = match (ground < 0.01, amount <= -100) {
                                (true, false) => 3.0,
                                (true, true) => 5.8,
                                (false, false) => 6.1,
                                (false, true) => 10.3,
                            };
                            let camera_raw = camera_raw_rim(short_side, ground < 0.01, amount);
                            (
                                b.rim > cap || (!wide && mottled),
                                format!("cap {cap:.1}, Camera Raw's {camera_raw:.1}"),
                            )
                        } else {
                            let halo = version_4_halo[s];
                            let bad = if wide {
                                b.rim > halo + 0.05
                            } else {
                                b.rim > 1.0 || mottled
                            };
                            (bad, format!("version 4's wide halo {halo:.2}"))
                        };
                        if bad {
                            failures.push(format!(
                                "{key}, {} px σ{}: rim {:.2} ({bar}), edge-band variance × {mottle:.2} (flat × {:.2}), blotches × {blotch:.2} (flat × {:.2})",
                                b.width, b.softness, b.rim, b.flat_gain, b.flat_gain_block
                            ));
                        }
                    }
                    report.insert(
                        key,
                        Value::Array(
                            bars.iter()
                                .map(|b| {
                                    json!({"width": b.width, "softness": b.softness, "rim": b.rim,
                                        "rim_signed": b.rim_signed, "outer": b.outer, "centre_dl": b.centre_dl,
                                        "mottle": b.mottle, "mottle_block": b.mottle_block,
                                        "mottle_reference": b.mottle_reference,
                                        "mottle_block_reference": b.mottle_block_reference,
                                        "flat_gain": b.flat_gain, "flat_gain_block": b.flat_gain_block})
                                })
                                .collect(),
                        ),
                    );
                }
            }
            // Local Clarity takes the same response: a layer over the whole
            // photo renders as the photo's own slider.
            if chosen.is_none() && g == 0 {
                let mut global = base.clone();
                global["clarity"] = json!(100);
                let mut local = base.clone();
                clarity_layer(&mut local);
                let all = vec![1.0f32; (l.width * l.height) as usize];
                let mask = [Arc::new(MaskBitmap::from_coverage(l.width, l.height, &all))];
                let a = render_lstar(&context, &slot, &image, hash, &global, &[]);
                let b = render_lstar(&context, &slot, &image, hash, &local, &mask);
                let worst = a
                    .iter()
                    .zip(&b)
                    .map(|(p, q)| (p - q).abs())
                    .fold(0.0f32, f32::max);
                assert!(
                    worst < 0.01,
                    "{short_side}: a Clarity layer differs from the slider by {worst} L*"
                );
            }
        }
    }
    // Smooth gradients stay smooth: a noiseless log ramp (−10 to +1 EV
    // across the width) changes by a slowly varying amount, never swinging
    // with the level between the fields' reference levels (review r1: the
    // first interpolation swung by ±0.08 EV, ±0.7 L* on the slider ramp).
    {
        let (w, h) = (1620u32, 1080u32);
        let ramp = DynamicImage::ImageRgb32F(ImageBuffer::from_fn(w, h, |x, _| {
            let v = (-10.0 + 11.0 * x as f32 / (w - 1) as f32).exp2();
            image::Rgb([v, v, v])
        }));
        let reference = render_lstar(&context, &slot, &ramp, 0xC1A0_7A70, &new_edit_recipe(), &[]);
        for amount in [100, -100] {
            let mut recipe = new_edit_recipe();
            recipe["clarity"] = json!(amount);
            recipe["clarityVersion"] = json!(current);
            let edit = render_lstar(&context, &slot, &ramp, 0xC1A0_7A70, &recipe, &[]);
            let row = h / 2;
            let d: Vec<f64> = (0..w)
                .map(|x| {
                    f64::from(edit[(row * w + x) as usize] - reference[(row * w + x) as usize])
                })
                .collect();
            // The largest swing of ΔL* about its 61-column running mean,
            // away from the photo's borders.
            let swing = (100..w as usize - 100)
                .map(|x| {
                    let mean = d[x - 30..=x + 30].iter().sum::<f64>() / 61.0;
                    (d[x] - mean).abs()
                })
                .fold(0.0, f64::max);
            eprintln!("log ramp clarity {amount:+}: ΔL* swing {swing:.3}");
            if std::env::var("CLARITY_RAMP_DUMP").is_ok() {
                eprintln!(
                    "ramp {amount:+}: {}",
                    d.iter()
                        .step_by(8)
                        .map(|v| format!("{v:.2}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            if chosen.is_none() && swing > 0.2 {
                failures.push(format!(
                    "log ramp clarity {amount:+}: ΔL* swings by {swing:.3}"
                ));
            }
        }
    }
    if let Ok(path) = std::env::var("CLARITY_RIM_OUT") {
        write_new(
            std::path::Path::new(&path),
            serde_json::to_string_pretty(&report).unwrap().as_bytes(),
        );
    }
    assert!(
        failures.is_empty(),
        "Clarity rims or mottle:\n{}",
        failures.join("\n")
    );
}

/// Writes a diagnostic file through a synced temporary file published in
/// one atomic step without overwriting (`rawtonic_fs::no_clobber::
/// persist_atomic`), as the artefact gate does: an existing file of that
/// name is an error, never replaced.
fn write_new(path: &std::path::Path, bytes: &[u8]) {
    use std::io::Write as _;
    let mut temp =
        rawtonic_fs::temp::file_for(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    rawtonic_fs::no_clobber::persist_atomic(temp, path)
        .unwrap_or_else(|e| panic!("{}: {e} (never replaces a file)", path.display()));
}

// ---- VAUD2 guards: a clipped lamp disc at night and noise between black
// shapes (notes: benchmark-results/vaud2-2026-11-29, finding C1). Version 4
// drew a star-shaped lattice of its ring samples inside clipped discs, a
// blocky halo around them and bright clumps in noisy gaps between dark
// leaves; each chart is rendered with and without its noise, so what the
// noise turns into (the difference) is measured apart from the scene.

const GUARD_W: u32 = 1620;
const GUARD_H: u32 = 1080;

fn xorshift_normal(state: &mut u64) -> f32 {
    let mut uniform = || {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        ((*state >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    let (u1, u2) = (uniform(), uniform());
    ((-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()) as f32
}

/// A chart from a scene function, with ISO-800-like noise or none.
fn guard_chart(scene: impl Fn(u32, u32) -> f32, noise: Option<(f32, f32, u64)>) -> DynamicImage {
    let mut state = noise.map_or(1, |n| n.2 | 1);
    DynamicImage::ImageRgb32F(ImageBuffer::from_fn(GUARD_W, GUARD_H, |x, y| {
        let mut v = scene(x, y);
        if let Some((shot, read, _)) = noise {
            v = (v + xorshift_normal(&mut state) * (shot * v.min(1.0) + read * read).sqrt())
                .max(0.0);
        }
        image::Rgb([v, v, v])
    }))
}

/// Discs of radius 40 and 120 px at 1.5 and 4 × white with a 20 px falloff
/// to a night ground.
fn disc_scene(x: u32, y: u32) -> f32 {
    let discs = [
        (400.0f32, 540.0f32, 120.0f32, 4.0f32),
        (1100.0, 300.0, 40.0, 1.5),
        (1150.0, 760.0, 120.0, 1.5),
        (700.0, 850.0, 40.0, 4.0),
    ];
    let mut v = 0.004f32;
    for (cx, cy, r, level) in discs {
        let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
        let t = ((d - r) / 20.0).clamp(0.0, 1.0);
        // Smooth falloff in log luminance from the core to the ground.
        v = v
            .max((level.ln() * (1.0 - t) + 0.004f32.ln() * t).exp() * f32::from(u8::from(t < 1.0)));
    }
    v
}

/// A grey sky (L* ≈ 40) seen through black blobs (leaves), or without them.
fn gap_scene(blobs: bool) -> impl Fn(u32, u32) -> f32 {
    let mut state = 0xB10B_5EEDu64;
    let mut centres = Vec::new();
    for _ in 0..260 {
        let mut u = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f32 / (1u64 << 53) as f32
        };
        centres.push((u() * GUARD_W as f32, u() * GUARD_H as f32, 8.0 + 28.0 * u()));
    }
    move |x, y| {
        let inside = blobs
            && centres
                .iter()
                .any(|&(cx, cy, r)| (x as f32 - cx).powi(2) + (y as f32 - cy).powi(2) < r * r);
        if inside { 0.002 } else { 0.11 }
    }
}

/// Mean of `block` × `block` blocks of `values` (row by row, GUARD_W wide)
/// over the blocks whose pixels all pass `keep`.
fn block_means(values: &[f32], block: u32, keep: &dyn Fn(u32, u32) -> bool) -> Vec<f64> {
    let mut out = Vec::new();
    for by in (0..GUARD_H - block).step_by(block as usize) {
        for bx in (0..GUARD_W - block).step_by(block as usize) {
            let mut sum = 0.0;
            let mut ok = true;
            for y in by..by + block {
                for x in bx..bx + block {
                    ok &= keep(x, y);
                    sum += f64::from(values[(y * GUARD_W + x) as usize]);
                }
            }
            if ok {
                out.push(sum / f64::from(block * block));
            }
        }
    }
    out
}

fn std_dev(v: &[f64]) -> f64 {
    let m = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}

/// Gaussian blur (separable, σ) of a GUARD_W × GUARD_H field.
fn gauss(values: &[f32], sigma: f32) -> Vec<f32> {
    let r = (3.0 * sigma).ceil() as i32;
    let k: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let ks: f32 = k.iter().sum();
    let (w, h) = (GUARD_W as i32, GUARD_H as i32);
    let pass = |src: &[f32], dx: i32, dy: i32| -> Vec<f32> {
        let mut out = vec![0.0; src.len()];
        for y in 0..h {
            for x in 0..w {
                let mut s = 0.0;
                for (j, kv) in k.iter().enumerate() {
                    let o = j as i32 - r;
                    let xx = (x + o * dx).clamp(0, w - 1);
                    let yy = (y + o * dy).clamp(0, h - 1);
                    s += kv * src[(yy * w + xx) as usize];
                }
                out[(y * w + x) as usize] = s / ks;
            }
        }
        out
    };
    pass(&pass(values, 1, 0), 0, 1)
}

#[test]
#[ignore = "requires a native GPU; Clarity on a clipped lamp disc and on noise between black shapes (VAUD2)"]
fn clarity_vaud2_guards() {
    let context = context();
    let slot = GpuProcessorSlot::new(None);
    let current = rawtonic_engine::image_processing::CLARITY_VERSION;
    let iso800 = (0.00035f32, 0.0007f32, 0x1504_0800u64);
    let render = |image: &DynamicImage, hash: u64, clarity: i32, version: u64| {
        let mut recipe = new_edit_recipe();
        recipe["clarity"] = json!(clarity);
        recipe["clarityVersion"] = json!(version);
        render_lstar(&context, &slot, image, hash, &recipe, &[])
    };
    let mut failures = Vec::new();
    // (a) The clipped discs: the core stays flat (4 px blocks within 1 L*
    // of their median), and the noise in the falloff ring (5 × 5 blocks of
    // the noisy render minus the clean one) at most 1.2 × Clarity 0's.
    let discs = [
        (400.0f32, 540.0f32, 120.0f32),
        (1100.0, 300.0, 40.0),
        (1150.0, 760.0, 120.0),
        (700.0, 850.0, 40.0),
    ];
    let distance = |x: u32, y: u32| {
        discs
            .iter()
            .map(|&(cx, cy, r)| ((x as f32 - cx).hypot(y as f32 - cy) - r, r))
            .fold((f32::MAX, 0.0), |a, b| if b.0 < a.0 { b } else { a })
    };
    let noisy = guard_chart(disc_scene, Some(iso800));
    let clean = guard_chart(disc_scene, None);
    let in_core = |x: u32, y: u32| distance(x, y).0 < -5.0;
    let in_ring = |x: u32, y: u32| (0.0..20.0).contains(&distance(x, y).0);
    let ring_noise = |clarity: i32, version: u64| {
        let (a, b) = (
            render(&noisy, 0xD15C_0001, clarity, version),
            render(&clean, 0xD15C_0002, clarity, version),
        );
        let diff: Vec<f32> = a.iter().zip(&b).map(|(p, q)| p - q).collect();
        (a, std_dev(&block_means(&diff, 5, &in_ring)))
    };
    let (_, ring0) = ring_noise(0, current);
    for version in [4, current] {
        for clarity in [50, 100] {
            let (lstar, ring) = ring_noise(clarity, version);
            let core = block_means(&lstar, 4, &in_core);
            let mut sorted = core.clone();
            sorted.sort_by(f64::total_cmp);
            let median = sorted[sorted.len() / 2];
            let core_spread = core.iter().map(|v| (v - median).abs()).fold(0.0, f64::max);
            eprintln!(
                "lamp discs v{version} clarity +{clarity}: core spread {core_spread:.2} L*, falloff noise {:.2} (Clarity 0 {ring0:.2})",
                ring
            );
            if version == current && (core_spread > 1.0 || ring > 1.2 * ring0) {
                failures.push(format!("lamp discs clarity +{clarity}: core {core_spread:.2}, falloff noise {ring:.2} vs {ring0:.2}"));
            }
        }
    }
    // (b) Noise in a grey sky between black blobs: its 8–24 px band-pass
    // (what reads as clumps) at most 1.3 × that of the same noise on the
    // open sky, both at the same setting, away from the blobs' edges.
    let leaves = gap_scene(true);
    let open = gap_scene(false);
    let gap_noise = |scene: &dyn Fn(u32, u32) -> f32, hash: u64, clarity: i32, version: u64| {
        let noisy = guard_chart(scene, Some((0.0028, 0.002, 0x6A90_0001)));
        let clean = guard_chart(scene, None);
        let (a, b) = (
            render(&noisy, hash, clarity, version),
            render(&clean, hash + 1, clarity, version),
        );
        let diff: Vec<f32> = a.iter().zip(&b).map(|(p, q)| p - q).collect();
        let bp: Vec<f32> = gauss(&diff, 8.0)
            .iter()
            .zip(gauss(&diff, 24.0))
            .map(|(p, q)| p - q)
            .collect();
        // Sky pixels at least 4 px from a blob (the blob scene's edges).
        let sky = |x: u32, y: u32| {
            [(0i32, 0i32), (4, 0), (-4, 0), (0, 4), (0, -4)]
                .iter()
                .all(|(dx, dy)| {
                    let xx = (x as i32 + dx).clamp(0, GUARD_W as i32 - 1) as u32;
                    let yy = (y as i32 + dy).clamp(0, GUARD_H as i32 - 1) as u32;
                    leaves(xx, yy) > 0.05
                })
        };
        let vals: Vec<f64> = (0..GUARD_H)
            .flat_map(|y| (0..GUARD_W).map(move |x| (x, y)))
            .filter(|&(x, y)| sky(x, y))
            .map(|(x, y)| f64::from(bp[(y * GUARD_W + x) as usize]))
            .collect();
        std_dev(&vals)
    };
    for version in [4, current] {
        for clarity in [50, 100] {
            let gap = gap_noise(&leaves, 0x6A90_0010, clarity, version);
            let flat = gap_noise(&open, 0x6A90_0020, clarity, version);
            eprintln!(
                "noisy gaps v{version} clarity +{clarity}: band-pass {gap:.3} vs open sky {flat:.3} ({:.2} ×)",
                gap / flat
            );
            if version == current && gap > 1.3 * flat {
                failures.push(format!(
                    "noisy gaps clarity +{clarity}: {gap:.3} vs {flat:.3}"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "VAUD2 guards:\n{}",
        failures.join("\n")
    );
}
