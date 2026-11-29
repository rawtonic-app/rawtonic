//! Hue constancy of saturated colours under the tone and colour sliders
//! (BTEAL1; notes: benchmark-results/bteal1-2026-11-29/REPORT.md): flat
//! patches of saturated primaries (red, LED red, blue, the dark spectral
//! blue beyond ProPhoto, cyan, magenta, green, yellow) plus skin and grey
//! at four levels, each slider setting against the defaults. Each render is
//! read back in ProPhoto (the working gamut, nothing clipped at sRGB) and
//! measured in Oklab: hue turn in degrees, chroma ratio, lightness change.
//!
//! Run: `HUE_CONSTANCY_OUT=<file.tsv> cargo test -p rawtonic-gpu --lib --
//! --ignored hue_constancy --nocapture`. A measurement, not a gate: it
//! asserts nothing beyond the render's shape.

use super::*;
use rawtonic_engine::output_color_space::OutputColorSpace;

/// The patches' colours at full level (linear sRGB, largest channel 1;
/// negative channels lie beyond sRGB).
const HUES: [(&str, [f32; 3]); 10] = [
    ("red", [1.0, 0.03, 0.02]),
    ("LED red", [1.0, 0.025, 0.0125]),
    ("blue", [0.02, 0.05, 1.0]),
    ("spectral blue", [0.077, -0.097, 1.0]),
    ("blue beyond sRGB", [0.01, -0.056, 1.0]),
    ("cyan", [0.02, 0.69, 1.0]),
    ("magenta", [0.88, 0.035, 1.0]),
    ("green", [0.05, 1.0, 0.04]),
    ("skin", [1.0, 0.63, 0.43]),
    ("grey", [1.0, 1.0, 1.0]),
];
/// Scene levels of the largest channel.
const LEVELS: [f32; 4] = [0.04, 0.12, 0.35, 0.8];
const COLS: u32 = HUES.len() as u32;
const ROWS: u32 = LEVELS.len() as u32;
const INSET: u32 = 40;

fn patch_of(x: u32, y: u32) -> (usize, usize) {
    (
        ((x * COLS) / W).min(COLS - 1) as usize,
        ((y * ROWS) / H).min(ROWS - 1) as usize,
    )
}

fn hue_chart() -> DynamicImage {
    chart(0xB7EA1, 1.0, |x, y| {
        let (h, l) = patch_of(x, y);
        HUES[h].1.map(|c| c * LEVELS[l])
    })
}

/// The rows: (name, changes on the new edit).
fn rows() -> Vec<(String, Value)> {
    let mut rows = vec![];
    for ev in [-2.0, -1.0, 1.0, 2.0] {
        rows.push((format!("exposure {ev:+}"), json!({ "exposure": ev })));
    }
    for (slider, amounts) in [
        ("contrast", vec![-100, -50, 50, 100]),
        ("saturation", vec![-50, 50, 100]),
        ("vibrance", vec![-50, 60, 100]),
        ("temperature", vec![-50, -100, 50]),
        ("highlights", vec![-100]),
        ("shadows", vec![100]),
        ("whites", vec![50]),
        ("blacks", vec![-50]),
    ] {
        for a in amounts {
            rows.push((format!("{slider} {a:+}"), json!({ slider: a })));
        }
    }
    rows.push((
        "temperature -100, vibrance +60".into(),
        json!({"temperature": -100, "vibrance": 60}),
    ));
    rows
}

/// Linear sRGB → Oklab (× 100).
fn lin_oklab(c: [f64; 3]) -> [f64; 3] {
    let l = 0.4122214708 * c[0] + 0.5363325363 * c[1] + 0.0514459929 * c[2];
    let m = 0.2119034982 * c[0] + 0.6806995451 * c[1] + 0.1073969566 * c[2];
    let s = 0.0883024619 * c[0] + 0.2817188376 * c[1] + 0.6299787005 * c[2];
    let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        100.0 * (0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s),
        100.0 * (1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s),
        100.0 * (0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s),
    ]
}

fn hue_deg(lab: [f64; 3]) -> f64 {
    lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0)
}

fn chroma(lab: [f64; 3]) -> f64 {
    lab[1].hypot(lab[2])
}

/// Patch means (linear sRGB, from the ProPhoto export), per (hue, level).
fn render_means(
    context: &GpuContext,
    slot: &GpuProcessorSlot,
    image: &DynamicImage,
    hash: u64,
    key: Option<[f32; 3]>,
    noise: f32,
    recipe: &Value,
) -> Vec<Vec<[f64; 3]>> {
    let space = OutputColorSpace::ProPhoto;
    let mut adjustments = get_all_adjustments_from_json(recipe, true, None);
    camera_raw_look().apply(&mut adjustments.global);
    let [low, high, median] = key.unwrap_or([0.0; 3]);
    adjustments.global.image_key = high;
    adjustments.global.image_key_low = low;
    adjustments.global.image_key_median = median;
    adjustments.global.noise_level = noise;
    adjustments.global.output_space[0] = space.shader_code();
    adjustments.global.output_matrix =
        crate::image_processing::gpu_mat3_from_rows(space.from_linear_srgb_f32());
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
            mask_bitmaps: &[],
            lut: None,
            roi: None,
        },
        "hue_constancy_test",
        RenderOutputPrecision::SixteenBit,
        false,
        None,
        None,
        ReadbackShader::Export,
    )
    .unwrap();
    let rgb = output.to_rgb32f();
    let to_srgb = space.to_linear_srgb();
    let curve = space.transfer();
    let (pw, ph) = (W / COLS, H / ROWS);
    (0..HUES.len())
        .map(|h| {
            (0..LEVELS.len())
                .map(|l| {
                    let mut sum = [0.0f64; 3];
                    let mut n = 0.0;
                    for y in l as u32 * ph + INSET..(l as u32 + 1) * ph - INSET {
                        for x in h as u32 * pw + INSET..(h as u32 + 1) * pw - INSET {
                            let p = rgb.get_pixel(x, y).0;
                            for c in 0..3 {
                                sum[c] += curve.to_linear(p[c] as f64);
                            }
                            n += 1.0;
                        }
                    }
                    let pro = sum.map(|s| s / n);
                    [0, 1, 2].map(|r| (0..3).map(|k| to_srgb[r][k] * pro[k]).sum())
                })
                .collect()
        })
        .collect()
}

#[test]
#[ignore = "requires a native GPU; a measurement of hue constancy across the tone and colour sliders (BTEAL1)"]
fn hue_constancy() {
    let context = context();
    let _limit = DeviceCompileLimit::set(&context);
    let slot = GpuProcessorSlot::new(None);
    let image = hue_chart();
    let key = rawtonic_rawdecode::image_key::measure(&image);
    let noise = rawtonic_rawdecode::noise_level::measure(&image).unwrap_or(0.0);
    let base = bare();
    // Extra recipe changes on every row and the defaults (e.g. a version).
    let extra: Value = std::env::var("HUE_CONSTANCY_BASE")
        .ok()
        .map(|s| serde_json::from_str(&s).expect("HUE_CONSTANCY_BASE is JSON"))
        .unwrap_or(json!({}));
    let base = with_changes(&base, &extra);
    let defaults = render_means(&context, &slot, &image, 0xB7EA1, key, noise, &base);
    let mut text = String::from(
        "row\tpatch\tlevel\tL\tC\th\tdh_deg\tC_ratio\tdL\tscene_h\tdefault_h\n",
    );
    for (h, (name, scene)) in HUES.iter().enumerate() {
        for (l, level) in LEVELS.iter().enumerate() {
            let d = lin_oklab(defaults[h][l]);
            let s = lin_oklab(scene.map(|c| (c * level) as f64));
            text += &format!(
                "defaults\t{name}\t{level}\t{:.2}\t{:.2}\t{:.1}\t{:+.1}\t1\t0\t{:.1}\t{:.1}\n",
                d[0],
                chroma(d),
                hue_deg(d),
                0.0,
                hue_deg(s),
                hue_deg(d)
            );
        }
    }
    let filter = std::env::var("HUE_CONSTANCY_ROWS").ok();
    for (row, changes) in rows() {
        if filter
            .as_ref()
            .is_some_and(|f| !f.split(',').any(|f| row.contains(f)))
        {
            continue;
        }
        let recipe = with_changes(&base, &changes);
        let means = render_means(&context, &slot, &image, 0xB7EA1, key, noise, &recipe);
        for (h, (name, _)) in HUES.iter().enumerate() {
            for (l, level) in LEVELS.iter().enumerate() {
                let (o, d) = (lin_oklab(means[h][l]), lin_oklab(defaults[h][l]));
                let dh = (hue_deg(o) - hue_deg(d) + 180.0).rem_euclid(360.0) - 180.0;
                text += &format!(
                    "{row}\t{name}\t{level}\t{:.2}\t{:.2}\t{:.1}\t{:+.1}\t{:.3}\t{:+.2}\t\t{:.1}\n",
                    o[0],
                    chroma(o),
                    hue_deg(o),
                    if chroma(o).min(chroma(d)) < 2.0 { 0.0 } else { dh },
                    chroma(o) / chroma(d).max(1e-9),
                    o[0] - d[0],
                    hue_deg(d)
                );
            }
        }
    }
    match std::env::var("HUE_CONSTANCY_OUT") {
        Ok(path) => write_new(std::path::Path::new(&path), text.as_bytes()),
        Err(_) => println!("{text}"),
    }
}
