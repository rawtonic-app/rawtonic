//! Artefact gate (ARTG1): every local operator at strong but ordinary
//! settings, on generated charts, checked for halos and rims at edges,
//! coloured outlines, blotches in flat areas, banding in smooth gradients
//! and hue shifts of flat saturated patches — the narrow, local faults a
//! whole-frame ΔE barely moves (notes: benchmark-results/artg1-2026-11-28/REPORT.md).
//!
//! The charts are generated here (no photographs) in linear scene values
//! (linear sRGB, negative channels for colours beyond sRGB, as the working
//! gamut keeps them), 1620 × 1080 so the short side is the shader's
//! reference dimension (`scale` 1: a radius of N px here is N × short side /
//! 1080 px on a photo), with sensor-like noise added in a camera space.
//! Step charts (bright shapes on dark, lit letters on navy, dark silhouettes
//! on LED blue, red and cyan walls, clipped highlights; bars of 12–160 px and
//! a 400 px block) come with edges in focus, soft and defocused (Gaussian
//! of 1, 4 and 12 px); then flat noisy patches, fine texture with an LED
//! pixel grid, and smooth gradients. Each render goes through the export
//! path (16 bit, `ReadbackShader::Export`) under the Camera Raw look every
//! RAW file gets, after the edge-fringe pass a new RAW edit runs before the
//! GPU (`edge_fringe::apply_for_recipe`), with the recipe of a new RAW edit
//! (its versions and detail defaults: Sharpening 40, Color NR 25, Luminance
//! NR 15). Stages before that (demosaicing, highlight reconstruction,
//! lateral CA) are not covered.
//!
//! Every edited render is measured against a reference render of the same
//! chart: a slider or combination against the new-edit defaults; the
//! defaults against the bare chart with the default sharpening; each part
//! of the defaults alone against the bare chart. So each row shows what its
//! own change adds. Metrics (CIELAB D65 of the sRGB output, and Oklab):
//!
//! - `rim`: along the path from each edge into each side up to the side's
//!   centre, the largest L* turn against the way from the neighbour's level
//!   to the side's — a light or dark band, an overshoot, an inner outline
//!   inside a stroke — beyond the reference's. Any monotonic tone change of
//!   a clean (or soft) edge gives 0.
//! - `outline`: on colourful sides, the largest Oklab ΔH (× 100) of the path
//!   from the side's plateau beyond the reference's at the same distance (a
//!   coloured fringe or outline).
//! - `blotch`: in flat noisy patches and textures, the rms ΔE76 of 12 and
//!   24 px block means beyond the reference's scaled by the edit's gain on
//!   the noise (structure at blotch scale, not brighter noise).
//! - `band`: along smooth gradients, the largest ΔE76 between neighbouring
//!   columns beyond the reference's largest (a step); `reversal`, the largest
//!   L* drop against a monotonic gradient's direction beyond the reference's.
//! - `hue`: the Oklab ΔH (× 100) of each flat saturated patch's mean.
//!
//! A mask layer's row is measured for banding only (it changes the photo
//! locally by design). A cell fails above its threshold (`THRESHOLDS`, from
//! what is invisible at 100 %; the report gives the basis). Known failures
//! are a ratchet (`EXPECTED`): they may not get worse, and the test asks to
//! drop an entry once its row passes.
//!
//! Run: `cargo test -p rawtonic-gpu --lib -- --ignored artefact_gate`
//! (about 2 min on an M5 Pro); `ARTEFACT_GATE_OUT=<file>` writes every
//! cell as JSON, `ARTEFACT_GATE_ROWS=a,b` measures only rows whose names
//! contain one of them, `ARTEFACT_GATE_DUMP=<dir>` writes the step charts'
//! profiles (CSV). `scripts/check.sh` runs it on hosts with a native GPU.

use super::*;

const W: u32 = 1620;
const H: u32 = 1080;

/// The metrics' thresholds (ΔE76 or L*).
const THRESHOLDS: [(&str, f64); 6] = [
    ("rim", 1.0),
    ("outline", 2.0),
    ("blotch", 0.5),
    ("band", 0.5),
    ("reversal", 0.3),
    ("hue", 2.0),
];

fn threshold(metric: &str) -> f64 {
    THRESHOLDS
        .iter()
        .find(|(m, _)| *m == metric)
        .map(|(_, t)| *t)
        .unwrap()
}

/// Rows whose tool adds local contrast by design (Sharpening, Clarity,
/// Texture, Dehaze): their edge overshoot is their effect, so their rim
/// limit is the level at which a band reads as a separate line.
const LOCAL_CONTRAST: [&str; 5] = ["sharpness", "sharpening", "clarity", "structure", "dehaze"];
const LOCAL_CONTRAST_RIM: f64 = 3.0;

fn limit(row: &str, metric: &str) -> f64 {
    if metric == "rim" && LOCAL_CONTRAST.iter().any(|tool| row.contains(tool)) {
        LOCAL_CONTRAST_RIM
    } else {
        threshold(metric)
    }
}

/// Known failures, a ratchet: (task or finding that fixes it, row, metric,
/// its worst value on main when recorded). A known row may fail that
/// metric on any chart up to the recorded value (plus `RATCHET_MARGIN`);
/// worse fails, and so does a row that now passes the metric everywhere
/// (drop its entry then). The task id names who removes the entry.
/// Recorded 2026-11-28 on main 9c42a0888 (Apple M5 Pro, Metal). HLH1 and
/// BLUE1 are the user reports this gate was built for; the `ARTG1-…` ids are
/// the gate's own first findings (notes: benchmark-results/artg1-2026-11-28).
const EXPECTED: &[(&str, &str, &str, f64)] = &[
    ("ARTG1-BL", "blacks +100", "rim", 5.68),
    ("ARTG1-BL", "blacks +50", "rim", 2.03),
    ("ARTG1-CLR", "clarity +100", "rim", 24.36),
    ("ARTG1-CLR", "clarity +50", "rim", 17.03),
    ("ARTG1-CLR", "clarity +50, structure +50", "rim", 13.57),
    ("ARTG1-CLR", "exposure +1, clarity +50", "rim", 9.44),
    ("ARTG1-DHZ", "clarity +50, dehaze +50", "hue", 2.27),
    ("ARTG1-DHZ", "clarity +50, dehaze +50", "outline", 2.25),
    ("ARTG1-DHZ", "clarity +50, dehaze +50", "rim", 17.63),
    ("ARTG1-DHZ", "dehaze +100", "band", 0.52),
    ("ARTG1-DHZ", "dehaze +100", "hue", 4.62),
    ("ARTG1-DHZ", "dehaze +100", "rim", 16.09),
    ("ARTG1-DHZ", "dehaze +50", "hue", 2.27),
    ("ARTG1-DHZ", "dehaze +50", "rim", 10.38),
    ("ARTG1-DHZ", "dehaze -100", "hue", 3.95),
    ("ARTG1-EXP", "exposure +2", "rim", 1.37),
    ("ARTG1-HUE", "contrast +100", "hue", 4.17),
    ("ARTG1-HUE", "contrast +50", "hue", 2.07),
    ("ARTG1-HUE", "contrast -100", "hue", 3.68),
    ("ARTG1-HUE", "exposure +2", "hue", 2.24),
    ("ARTG1-HUE", "exposure +2, highlights -100", "hue", 2.01),
    ("ARTG1-HUE", "exposure -2", "hue", 2.86),
    ("ARTG1-HUE", "saturation +100", "hue", 4.58),
    ("ARTG1-HUE", "saturation +50", "hue", 2.19),
    ("ARTG1-SH", "exposure -2, shadows +100", "rim", 14.70),
    ("ARTG1-SH", "highlights -100, shadows +100", "rim", 9.07),
    ("ARTG1-SH", "shadows +100", "rim", 9.63),
    ("ARTG1-SH", "shadows +50", "rim", 3.74),
    ("ARTG1-SHP", "sharpness 100", "rim", 3.30),
    ("ARTG1-VIB", "saturation +50, vibrance +50", "hue", 2.67),
    ("ARTG1-VIB", "vibrance +100", "blotch", 0.77),
    ("ARTG1-VIB", "vibrance +100", "hue", 2.87),
    ("ARTG1-VIB", "vibrance +100", "outline", 5.41),
    ("ARTG1-VIB", "vibrance +100", "rim", 41.81),
    ("ARTG1-WH", "whites -100", "rim", 2.63),
    ("BLUE1", "default part: colour NR", "hue", 4.71),
    ("BLUE1", "defaults", "hue", 4.61),
    ("HLH1", "exposure +1, highlights -100", "rim", 1.34),
    ("HLH1", "exposure +2, highlights -100", "band", 2.58),
    ("HLH1", "exposure +2, highlights -100", "rim", 1.89),
    (
        "HLH1",
        "exposure +2, highlights -100, whites -50",
        "rim",
        2.64,
    ),
];

/// Slack over a recorded worst value: other GPUs and backends round a
/// little differently (relative, absolute; whichever is larger).
const RATCHET_MARGIN: (f64, f64) = (0.1, 0.2);

fn expected(
    row: &str,
    metric: &str,
) -> Option<&'static (&'static str, &'static str, &'static str, f64)> {
    EXPECTED.iter().find(|e| e.1 == row && e.2 == metric)
}

// ---- charts ---------------------------------------------------------------

/// A chart's region in which a profile is read: rows, and the input's
/// segments along x (start, end), alternating background / foreground.
struct Band {
    name: &'static str,
    rows: std::ops::Range<u32>,
}

/// The step layout: background, then bars of 12, 24, 48 and 160 px and a
/// 400 px block, each followed by background (gaps of 140–236 px).
const STEPS: [(u32, u32); 11] = [
    (0, 100),
    (100, 112),
    (112, 252),
    (252, 276),
    (276, 416),
    (416, 464),
    (464, 624),
    (624, 784),
    (784, 984),
    (984, 1384),
    (1384, W),
];

fn is_foreground(x: u32) -> bool {
    STEPS
        .iter()
        .position(|&(a, b)| x >= a && x < b)
        .is_some_and(|i| i % 2 == 1)
}

/// The step chart's two halves' read rows (120 px clear of the halves'
/// border and the frame).
const STEP_BANDS: [Band; 2] = [
    Band {
        name: "top",
        rows: 120..420,
    },
    Band {
        name: "bottom",
        rows: 660..960,
    },
];

/// Fixed-seed xorshift.
struct Rng(u64);
impl Rng {
    fn uniform(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    /// About unit variance (sum of four uniforms).
    fn normal(&mut self) -> f32 {
        let s: f32 = (0..4).map(|_| self.uniform()).sum();
        (s - 2.0) * 3f32.sqrt()
    }
}

/// A generic camera-to-linear-sRGB matrix of the usual shape (rows sum to
/// 1; made up for these charts, no camera's or editor's data): noise is
/// added in camera space and carried through it, so saturated colours get
/// the amplified, correlated noise a real file has.
const CAMERA_TO_SRGB: [[f32; 3]; 3] = [[1.8, -0.7, -0.1], [-0.2, 1.6, -0.4], [0.0, -0.5, 1.5]];

fn multiply(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

fn inverse(m: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let c = |r: usize, k: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (k1, k2) = ((k + 1) % 3, (k + 2) % 3);
        m[r1][k1] * m[r2][k2] - m[r1][k2] * m[r2][k1]
    };
    let det: f32 = (0..3).map(|k| m[0][k] * c(0, k)).sum();
    [0, 1, 2].map(|r| [0, 1, 2].map(|k| c(k, r) / det))
}

/// Sensor-like noise: shot noise plus a read floor per camera channel
/// (`gain` 1 is a low-ISO frame), in linear sRGB.
fn noisy(v: [f32; 3], rng: &mut Rng, gain: f32, to_camera: &[[f32; 3]; 3]) -> [f32; 3] {
    let camera =
        multiply(to_camera, v).map(|c| c + rng.normal() * (gain * (2e-5 * c.abs() + 1e-7)).sqrt());
    multiply(&CAMERA_TO_SRGB, camera)
}

fn chart(seed: u64, gain: f32, f: impl Fn(u32, u32) -> [f32; 3]) -> DynamicImage {
    let mut rng = Rng(seed);
    let to_camera = inverse(&CAMERA_TO_SRGB);
    DynamicImage::ImageRgb32F(ImageBuffer::from_fn(W, H, |x, y| {
        image::Rgb(noisy(f(x, y), &mut rng, gain, &to_camera))
    }))
}

/// The optical softness of the step charts' edges: a Gaussian of this
/// sigma (px) across each step, mixed in linear light as a lens blurs —
/// an edge in focus, a soft one, and a defocused one (a person in front of
/// a lit wall at f/2: BLUE1's heads are about 15 px at 4672 px, 3.5 here).
const STEP_SIGMAS: [f32; 3] = [1.0, 4.0, 12.0];

/// The foreground's share of each column after the edge blur.
fn foreground_share(sigma: f32) -> Vec<f32> {
    let hard: Vec<f32> = (0..W)
        .map(|x| if is_foreground(x) { 1.0 } else { 0.0 })
        .collect();
    if sigma <= 0.0 {
        return hard;
    }
    let reach = (4.0 * sigma).ceil() as i32;
    let weights: Vec<f32> = (-reach..=reach)
        .map(|d| (-(d * d) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    (0..W as i32)
        .map(|x| {
            (-reach..=reach)
                .zip(&weights)
                .map(|(d, w)| hard[(x + d).clamp(0, W as i32 - 1) as usize] * w)
                .sum::<f32>()
                / total
        })
        .collect()
}

/// A step chart: foreground on background, one pair per half.
fn step_chart(
    seed: u64,
    sigma: f32,
    top: ([f32; 3], [f32; 3]),
    bottom: ([f32; 3], [f32; 3]),
) -> DynamicImage {
    let share = foreground_share(sigma);
    chart(seed, 1.0, |x, y| {
        let (bg, fg) = if y < H / 2 { top } else { bottom };
        let t = share[x as usize];
        [0, 1, 2].map(|c| bg[c] + (fg[c] - bg[c]) * t)
    })
}

/// Same, with clipped channels (a sensor's white level, 1.0) after the noise.
fn clipped_step_chart(seed: u64, sigma: f32) -> DynamicImage {
    let mut image = step_chart(
        seed,
        sigma,
        ([0.08, 0.1, 0.13], [0.62, 0.86, 1.0]),
        ([0.08, 0.1, 0.13], [1.0, 1.0, 1.0]),
    );
    if let DynamicImage::ImageRgb32F(buffer) = &mut image {
        for p in buffer.pixels_mut() {
            for c in &mut p.0 {
                *c = c.min(1.0);
            }
        }
    }
    image
}

/// Flat patches: 4 columns × 2 rows of 405 × 540 px.
const PATCHES: [(&str, [f32; 3]); 8] = [
    ("grey 0.03", [0.03, 0.03, 0.03]),
    ("grey 0.18", [0.18, 0.18, 0.18]),
    ("skin", [0.35, 0.22, 0.15]),
    ("LED blue, dark", [0.024, -0.030, 0.31]),
    ("sky", [0.12, 0.2, 0.45]),
    ("LED blue", [0.015, 0.045, 0.8]),
    ("LED blue beyond sRGB", [0.0085, -0.0475, 0.85]),
    ("LED red", [0.8, 0.02, 0.01]),
];
const PATCH: (u32, u32) = (W / 4, H / 2);
/// Inset of a patch's read area from its borders (clear of Clarity's
/// large blur, radius 40 px at this size).
const PATCH_INSET: u32 = 60;

fn patch_chart(seed: u64) -> DynamicImage {
    // ISO 800-like noise: something for noise reduction to work on.
    chart(seed, 8.0, |x, y| {
        PATCHES[((y / PATCH.1) * 4 + x / PATCH.0) as usize].1
    })
}

/// Fine texture: left half band-limited grey texture (±0.3 EV around 0.18),
/// right half an LED wall's pixel grid (2 × 2 px blue dots every 4 px).
fn texture_chart(seed: u64) -> DynamicImage {
    let mut rng = Rng(seed ^ 0xA5A5);
    let (w, h) = (W as usize, H as usize);
    let mut field: Vec<f32> = (0..w * h).map(|_| rng.uniform() - 0.5).collect();
    for _ in 0..2 {
        let source = field.clone();
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0.0;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let xx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                        let yy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                        sum += source[yy * w + xx];
                    }
                }
                field[y * w + x] = sum / 9.0;
            }
        }
    }
    let rms = (field.iter().map(|v| v * v).sum::<f32>() / field.len() as f32).sqrt();
    chart(seed, 1.0, |x, y| {
        if x < W / 2 {
            let s = (field[(y * W + x) as usize] / rms * 0.5).clamp(-1.0, 1.0);
            [0.18 * (0.3 * s).exp2(); 3]
        } else if x % 4 < 2 && y % 4 < 2 {
            [0.02, 0.06, 1.2]
        } else {
            [0.002, 0.004, 0.05]
        }
    })
}

/// Smooth gradients, four bands of 270 rows along x: a grey log ramp
/// (2^-8 to 2^1), grey to LED blue, a sky from light to dark, and a hue
/// sweep at high chroma from red through magenta to blue.
const GRADIENT_BANDS: [Band; 4] = [
    Band {
        name: "grey log ramp",
        rows: 85..185,
    },
    Band {
        name: "grey to LED blue",
        rows: 355..455,
    },
    Band {
        name: "sky ramp",
        rows: 625..725,
    },
    Band {
        name: "red-magenta-blue sweep",
        rows: 895..995,
    },
];
/// Whether a gradient band's L* is monotonic along x (reversals measured).
const GRADIENT_MONOTONIC: [bool; 4] = [true, false, true, false];

fn gradient_chart(seed: u64) -> DynamicImage {
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
    chart(seed, 1.0, |x, y| {
        let t = x as f32 / (W - 1) as f32;
        match y / (H / 4) {
            0 => [(-8.0 + 9.0 * t).exp2(); 3],
            1 => mix([0.1, 0.1, 0.1], [0.015, 0.045, 0.8], t),
            2 => mix([0.5, 0.6, 0.8], [0.05, 0.07, 0.15], t),
            _ => {
                if t < 0.5 {
                    mix([0.8, 0.02, 0.02], [0.45, 0.02, 0.45], 2.0 * t)
                } else {
                    mix([0.45, 0.02, 0.45], [0.02, 0.02, 0.8], 2.0 * t - 1.0)
                }
            }
        }
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Steps,
    Patches,
    Texture,
    Gradients,
}

struct GateChart {
    name: String,
    kind: Kind,
    image: DynamicImage,
    /// After the new edit's edge-fringe pass.
    fringed: DynamicImage,
    hash: u64,
    key: Option<[f32; 3]>,
    airlight: Option<f32>,
}

fn charts() -> Vec<GateChart> {
    let make = |name: String, kind, image: DynamicImage, hash| {
        let key = rawtonic_rawdecode::image_key::measure(&image);
        let airlight = rawtonic_rawdecode::airlight::measure(&image);
        let fringed = rawtonic_engine::edge_fringe::apply_for_recipe(
            std::borrow::Cow::Borrowed(&image),
            &json!({ (rawtonic_engine::edge_fringe::VERSION_KEY): rawtonic_engine::edge_fringe::VERSION }),
            1.0,
        )
        .expect("the edge-fringe pass")
        .into_owned();
        GateChart {
            name,
            kind,
            image,
            fringed,
            hash,
            key,
            airlight,
        }
    };
    type Pair = ([f32; 3], [f32; 3]);
    // (name, top half, bottom half): background, foreground.
    let steps: [(&str, Pair, Pair); 4] = [
        ("grey steps", ([0.012; 3], [0.45; 3]), ([0.05; 3], [0.2; 3])),
        // HLH1's lit sign: light-blue letters on navy, bright and dimmer.
        (
            "sign letters",
            ([0.006, 0.010, 0.030], [0.30, 0.55, 0.85]),
            ([0.006, 0.010, 0.030], [0.105, 0.19, 0.30]),
        ),
        // BLUE1's LED wall: dark silhouettes on a dim wall of spectral LED
        // blue (beyond sRGB, top) and on a bright one near sRGB's edge.
        (
            "LED blue wall",
            ([0.024, -0.030, 0.31], [0.012; 3]),
            ([0.015, 0.045, 0.80], [0.012; 3]),
        ),
        (
            "LED red / cyan wall",
            ([0.80, 0.02, 0.01], [0.012; 3]),
            ([-0.04, 0.45, 0.60], [0.012; 3]),
        ),
    ];
    let mut out = Vec::new();
    let mut hash = 0xA27C_0000u64;
    for sigma in STEP_SIGMAS {
        for (i, (name, top, bottom)) in steps.iter().enumerate() {
            hash += 1;
            out.push(make(
                step_name(name, sigma),
                Kind::Steps,
                step_chart(i as u64 + 1, sigma, *top, *bottom),
                hash,
            ));
        }
        hash += 1;
        out.push(make(
            step_name("clipped highlights", sigma),
            Kind::Steps,
            clipped_step_chart(5, sigma),
            hash,
        ));
    }
    out.push(make(
        "flat patches".into(),
        Kind::Patches,
        patch_chart(6),
        0xA27C_1006,
    ));
    out.push(make(
        "fine texture".into(),
        Kind::Texture,
        texture_chart(7),
        0xA27C_1007,
    ));
    out.push(make(
        "gradients".into(),
        Kind::Gradients,
        gradient_chart(8),
        0xA27C_1008,
    ));
    out
}

fn step_name(name: &str, sigma: f32) -> String {
    format!("{name} / blur {sigma}")
}

// ---- recipes --------------------------------------------------------------

/// A new RAW edit's recipe (`initialAdjustmentsFor(true)`): the slider
/// charts' base plus the detail defaults and their versions.
fn new_edit() -> Value {
    use rawtonic_engine::image_processing as ip;
    let mut recipe = base_recipe();
    recipe["sharpness"] = json!(40);
    recipe["colorNoiseReduction"] = json!(25);
    recipe["lumaNoiseReduction"] = json!(15);
    recipe["sharpenVersion"] = json!(ip::SHARPEN_VERSION);
    recipe["lumaNoiseVersion"] = json!(ip::LUMA_NOISE_VERSION);
    recipe["defringeVersion"] = json!(ip::DEFRINGE_VERSION);
    recipe[rawtonic_engine::edge_fringe::VERSION_KEY] =
        json!(rawtonic_engine::edge_fringe::VERSION);
    recipe
}

/// The chart as it is: no sharpening, noise reduction or edge-fringe pass.
fn bare() -> Value {
    let mut recipe = new_edit();
    recipe["sharpness"] = json!(0);
    recipe["colorNoiseReduction"] = json!(0);
    recipe["lumaNoiseReduction"] = json!(0);
    recipe[rawtonic_engine::edge_fringe::VERSION_KEY] = json!(0);
    recipe
}

/// A mask layer of a new edit with `adjustments`.
fn layer(sub_mask: Value, adjustments: Value) -> Value {
    json!({"id": "gate", "name": "gate", "visible": true, "invert": false, "opacity": 100,
        "maskVersion": 6, "subMasks": [sub_mask], "adjustments": adjustments})
}

/// The settings grid: (name, recipe changes on the new edit). Each slider
/// alone at ±50 and ±100 (Exposure ±2 EV, Sharpening and noise reduction
/// raised from their defaults, Defringe at 50 and 100), then the common
/// combinations and two mask layers.
fn grid() -> Vec<(String, Value)> {
    let mut rows: Vec<(String, Value)> = vec![("defaults".to_string(), json!({}))];
    // Each part of the defaults alone on the bare chart (rows named
    // `DEFAULTS_PART …` are measured against the bare chart).
    for (part, changes) in [
        ("sharpening", json!({"sharpness": 40})),
        ("luminance NR", json!({"lumaNoiseReduction": 15})),
        ("colour NR", json!({"colorNoiseReduction": 25})),
        (
            "edge-fringe pass",
            json!({ (rawtonic_engine::edge_fringe::VERSION_KEY): rawtonic_engine::edge_fringe::VERSION }),
        ),
    ] {
        rows.push((format!("{DEFAULTS_PART} {part}"), changes));
    }
    for ev in [-2.0, 2.0] {
        rows.push((format!("exposure {ev:+}"), json!({ "exposure": ev })));
    }
    for slider in [
        "contrast",
        "highlights",
        "shadows",
        "whites",
        "blacks",
        "clarity",
        "structure",
        "dehaze",
        "vibrance",
        "saturation",
    ] {
        for amount in [-100, -50, 50, 100] {
            rows.push((format!("{slider} {amount:+}"), json!({ slider: amount })));
        }
    }
    for (slider, amounts) in [
        ("sharpness", [70, 100]),
        ("lumaNoiseReduction", [50, 100]),
        ("colorNoiseReduction", [50, 100]),
        ("defringePurpleAmount", [50, 100]),
        ("defringeGreenAmount", [50, 100]),
    ] {
        for amount in amounts {
            rows.push((format!("{slider} {amount}"), json!({ slider: amount })));
        }
    }
    for (name, changes) in [
        (
            "exposure +2, highlights -100",
            json!({"exposure": 2.0, "highlights": -100}),
        ),
        (
            "exposure +1, highlights -100",
            json!({"exposure": 1.0, "highlights": -100}),
        ),
        (
            "exposure -2, shadows +100",
            json!({"exposure": -2.0, "shadows": 100}),
        ),
        (
            "highlights -100, shadows +100",
            json!({"highlights": -100, "shadows": 100}),
        ),
        (
            "exposure +2, highlights -100, whites -50",
            json!({"exposure": 2.0, "highlights": -100, "whites": -50}),
        ),
        (
            "whites +50, blacks -50",
            json!({"whites": 50, "blacks": -50}),
        ),
        (
            "clarity +50, dehaze +50",
            json!({"clarity": 50, "dehaze": 50}),
        ),
        (
            "clarity +50, structure +50",
            json!({"clarity": 50, "structure": 50}),
        ),
        (
            "exposure +1, clarity +50",
            json!({"exposure": 1.0, "clarity": 50}),
        ),
        (
            "saturation +50, vibrance +50",
            json!({"saturation": 50, "vibrance": 50}),
        ),
    ] {
        rows.push((name.to_string(), changes));
    }
    rows.push((
        "linear mask, exposure +2".to_string(),
        json!({"masks": [layer(
            json!({"id": "l", "type": "linear", "visible": true, "invert": false, "opacity": 100,
                "mode": "additive", "parameters": {"startX": 300, "startY": 540, "endX": 1300,
                "endY": 540, "range": 50}}),
            json!({"exposure": 2.0}),
        )]}),
    ));
    rows.push((
        "radial mask, exposure -1.5".to_string(),
        json!({"masks": [layer(
            json!({"id": "r", "type": "radial", "visible": true, "invert": false, "opacity": 100,
                "mode": "additive", "parameters": {"centerX": 810, "centerY": 540,
                "radiusX": 500, "radiusY": 400, "rotation": 0, "feather": 0.5}}),
            json!({"exposure": -1.5}),
        )]}),
    ));
    rows
}

/// The prefix of the rows that are one part of the defaults on the bare chart.
const DEFAULTS_PART: &str = "default part:";

fn with_changes(base: &Value, changes: &Value) -> Value {
    let mut recipe = base.clone();
    for (key, value) in changes.as_object().unwrap() {
        recipe[key] = value.clone();
    }
    recipe
}

// ---- rendering ------------------------------------------------------------

/// A render's CIELAB, row by row.
struct LabImage(Vec<[f64; 3]>);

impl LabImage {
    fn at(&self, x: u32, y: u32) -> [f64; 3] {
        self.0[(y * W + x) as usize]
    }
    /// Column means over `rows`.
    fn profile(&self, rows: &std::ops::Range<u32>) -> Vec<[f64; 3]> {
        (0..W)
            .map(|x| {
                let mut sum = [0.0; 3];
                for y in rows.clone() {
                    let p = self.at(x, y);
                    for c in 0..3 {
                        sum[c] += p[c];
                    }
                }
                sum.map(|s| s / rows.len() as f64)
            })
            .collect()
    }
    fn mean(&self, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> [f64; 3] {
        let mut sum = [0.0; 3];
        for y in ys.clone() {
            for x in xs.clone() {
                let p = self.at(x, y);
                for c in 0..3 {
                    sum[c] += p[c];
                }
            }
        }
        sum.map(|s| s / (xs.len() * ys.len()) as f64)
    }
}

fn delta_e(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn masks_for(recipe: &Value) -> Vec<Arc<MaskBitmap>> {
    let Some(layers) = recipe.get("masks") else {
        return Vec::new();
    };
    let definitions: Vec<MaskDefinition> = serde_json::from_value(layers.clone()).unwrap();
    definitions
        .iter()
        .map(|def| {
            Arc::new(
                generate_layer_mask(def, W, H, 1.0, (0.0, 0.0), &PhotoGeometry::default(), None)
                    .expect("a mask"),
            )
        })
        .collect()
}

fn render_lab(
    context: &GpuContext,
    slot: &GpuProcessorSlot,
    chart: &GateChart,
    recipe: &Value,
) -> LabImage {
    let fringe = rawtonic_engine::edge_fringe::version_of(recipe) > 0;
    let (image, hash) = if fringe {
        (&chart.fringed, chart.hash ^ 0xF000_0000)
    } else {
        (&chart.image, chart.hash)
    };
    let mut adjustments = get_all_adjustments_from_json(recipe, true, None);
    camera_raw_look().apply(&mut adjustments.global);
    let [low, high, median] = chart.key.unwrap_or([0.0; 3]);
    adjustments.global.image_key = high;
    adjustments.global.image_key_low = low;
    adjustments.global.image_key_median = median;
    adjustments.global.airlight = chart.airlight.unwrap_or(0.0);
    let masks = masks_for(recipe);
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
            mask_bitmaps: &masks,
            lut: None,
            roi: None,
        },
        "artefact_gate_test",
        RenderOutputPrecision::SixteenBit,
        false,
        None,
        None,
        ReadbackShader::Export,
    )
    .unwrap();
    assert_eq!((output.width(), output.height()), (W, H));
    let rgb = output.to_rgb32f();
    LabImage(
        rgb.as_raw()
            .par_chunks(3)
            .map(|p| srgb_to_lab([p[0], p[1], p[2]]))
            .collect(),
    )
}

// ---- metrics --------------------------------------------------------------

/// One measured value: where, how much, and (rims) how far and which way.
#[derive(Clone, Debug)]
struct Cell {
    metric: &'static str,
    place: String,
    value: f64,
    detail: String,
}

/// The mean colour of a segment's centre (its plateau).
fn plateau(p: &[[f64; 3]], (a, b): (u32, u32)) -> [f64; 3] {
    let centre = (a + b) / 2;
    let half = ((b - a) / 4).clamp(1, 10);
    let r = centre - half..centre + half + 1;
    let mut sum = [0.0; 3];
    for x in r.clone() {
        for c in 0..3 {
            sum[c] += p[x as usize][c];
        }
    }
    sum.map(|s| s / r.len() as f64)
}

/// ΔH* of two CIELAB colours: 2 sqrt(C1 C2) sin(Δh / 2), unsigned.
fn delta_h(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (ca, cb) = (a[1].hypot(a[2]), b[1].hypot(b[2]));
    let dh = a[2].atan2(a[1]) - b[2].atan2(b[1]);
    (2.0 * (ca * cb).sqrt() * (dh / 2.0).sin()).abs()
}

/// What one path from an edge into a segment shows: its largest L* turn
/// against the way from the neighbour's level to the segment's (and where),
/// and its largest ΔH* from the segment's plateau at each distance.
struct Path {
    reversal: (f64, u32),
    hue: Vec<f64>,
}

/// Sides whose plateau is less colourful than this (CIELAB C*, in the edit
/// and the reference) have no hue to keep; their outline is not measured.
const OUTLINE_MIN_CHROMA: f64 = 20.0;

fn walk(
    p: &[[f64; 3]],
    segment: (u32, u32),
    neighbour: (u32, u32),
    xs: &[u32],
    colourful: bool,
) -> Path {
    let own = plateau(p, segment);
    let own_ok = oklab(own);
    let direction = (own[0] - plateau(p, neighbour)[0]).signum();
    let mut peak = f64::MIN;
    let mut reversal = (0.0, 0);
    for (d, &x) in xs.iter().enumerate() {
        let v = direction * p[x as usize][0];
        peak = peak.max(v);
        if peak - v > reversal.0 {
            reversal = (peak - v, d as u32);
        }
    }
    Path {
        reversal,
        hue: xs
            .iter()
            .map(|&x| {
                if colourful {
                    delta_h(oklab(p[x as usize]), own_ok)
                } else {
                    0.0
                }
            })
            .collect(),
    }
}

/// Each edge seen from each side: the path from the side's first pixel at
/// the edge to its centre. `rim`: the largest L* turn against the expected
/// way (a light or dark band, an overshoot, an inner outline) beyond the
/// reference's; `outline`: the largest ΔH (Oklab × 100) from the side's plateau beyond
/// the reference's at the same distance (a coloured fringe or outline).
fn rim_cells(name: &str, op: &[[f64; 3]], reference: &[[f64; 3]], out: &mut Vec<Cell>) {
    for (i, &segment) in STEPS.iter().enumerate() {
        let (a, b) = segment;
        let centre = (a + b) / 2;
        let side = if i % 2 == 1 {
            "bar/block"
        } else {
            "background"
        };
        let mut paths: Vec<(&str, (u32, u32), Vec<u32>)> = Vec::new();
        if i > 0 {
            paths.push(("left edge", STEPS[i - 1], (a..centre).collect()));
        }
        if i + 1 < STEPS.len() {
            paths.push(("right edge", STEPS[i + 1], (centre + 1..b).rev().collect()));
        }
        for (edge, neighbour, xs) in paths {
            let chroma = |p: &[[f64; 3]]| {
                let c = plateau(p, segment);
                c[1].hypot(c[2])
            };
            let colourful = chroma(op).min(chroma(reference)) >= OUTLINE_MIN_CHROMA;
            let (o, r) = (
                walk(op, segment, neighbour, &xs, colourful),
                walk(reference, segment, neighbour, &xs, colourful),
            );
            let place = format!("{name} {side} {a}-{b} {edge}");
            out.push(Cell {
                metric: "rim",
                place: place.clone(),
                value: o.reversal.0 - r.reversal.0,
                detail: format!(
                    "L* turn {:.2} at {} px from the edge vs {:.2}",
                    o.reversal.0, o.reversal.1, r.reversal.0
                ),
            });
            let (d, excess) = o
                .hue
                .iter()
                .zip(&r.hue)
                .map(|(o, r)| o - r)
                .enumerate()
                .fold((0, f64::MIN), |m, (d, e)| if e > m.1 { (d, e) } else { m });
            out.push(Cell {
                metric: "outline",
                place,
                value: excess,
                detail: format!(
                    "Oklab dH {:.2} at {d} px from the edge vs {:.2}",
                    o.hue[d], r.hue[d]
                ),
            });
        }
    }
}

/// Rms ΔE of `block` × `block` means from the mean over a rectangle.
fn block_rms(
    lab: &LabImage,
    xs: std::ops::Range<u32>,
    ys: std::ops::Range<u32>,
    block: u32,
) -> f64 {
    let mean = lab.mean(xs.clone(), ys.clone());
    let (mut sum, mut n) = (0.0, 0.0);
    let mut y = ys.start;
    while y + block <= ys.end {
        let mut x = xs.start;
        while x + block <= xs.end {
            let m = lab.mean(x..x + block, y..y + block);
            sum += delta_e(m, mean).powi(2);
            n += 1.0;
            x += block;
        }
        y += block;
    }
    (sum / n).sqrt()
}

/// Blotches: the rms of 12 and 24 px block means beyond the reference's,
/// after scaling the reference by the edit's gain on its noise (rms of
/// 4 px block means, at least 1): a slider that brightens noise along with
/// the patch is no blotch, structure it adds at blotch scale is.
fn blotch_cell(
    place: String,
    op: &LabImage,
    reference: &LabImage,
    xs: std::ops::Range<u32>,
    ys: std::ops::Range<u32>,
    blocks: &[u32],
) -> Cell {
    let rms = |image: &LabImage, block| block_rms(image, xs.clone(), ys.clone(), block);
    let gain = (rms(op, 4) / rms(reference, 4).max(1e-6)).max(1.0);
    let mut detail = format!("noise gain {gain:.2}; ");
    let mut value = f64::MIN;
    for &block in blocks {
        let (o, r) = (rms(op, block), rms(reference, block));
        value = value.max(o - gain * r);
        write!(detail, "{block}px {o:.3} vs {r:.3}; ").unwrap();
    }
    Cell {
        metric: "blotch",
        place,
        value,
        detail,
    }
}

/// Oklab (× 100) of a CIELAB (D65) colour.
fn oklab(lab: [f64; 3]) -> [f64; 3] {
    let fy = (lab[0] + 16.0) / 116.0;
    let (fx, fz) = (fy + lab[1] / 500.0, fy - lab[2] / 200.0);
    let inv = |t: f64| {
        if t > 6.0 / 29.0 {
            t * t * t
        } else {
            3.0 * (6.0f64 / 29.0).powi(2) * (t - 4.0 / 29.0)
        }
    };
    let xyz = [0.95047 * inv(fx), inv(fy), 1.08883 * inv(fz)];
    const M1: [[f64; 3]; 3] = [
        [0.8189330101, 0.3618667424, -0.1288597137],
        [0.0329845436, 0.9293118715, 0.0361456387],
        [0.0482003018, 0.2643662691, 0.6338517070],
    ];
    const M2: [[f64; 3]; 3] = [
        [0.2104542553, 0.7936177850, -0.0040720468],
        [1.9779984951, -2.4285922050, 0.4505937099],
        [0.0259040371, 0.7827717662, -0.8086757660],
    ];
    let lms = M1.map(|r| (r[0] * xyz[0] + r[1] * xyz[1] + r[2] * xyz[2]).cbrt());
    M2.map(|r| 100.0 * (r[0] * lms[0] + r[1] * lms[1] + r[2] * lms[2]))
}

/// The hue change of a flat patch's mean colour: ΔH in Oklab × 100
/// (Oklab's hue lines are straighter than CIELAB's in blue).
/// Below this Oklab chroma (× 100) in the edit or the reference a patch
/// has gone (nearly) grey, by clipping to white or by a slider: its hue is
/// not kept, and its chroma change is no hue shift.
const HUE_MIN_CHROMA: f64 = 8.0;

fn hue_cell(place: String, op: [f64; 3], reference: [f64; 3]) -> Cell {
    let (op, reference) = (oklab(op), oklab(reference));
    let chroma = op[1].hypot(op[2]).min(reference[1].hypot(reference[2]));
    let dh = op[2].atan2(op[1]) - reference[2].atan2(reference[1]);
    let dh = (dh + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
    Cell {
        metric: "hue",
        place,
        value: if chroma < HUE_MIN_CHROMA {
            0.0
        } else {
            delta_h(op, reference)
        },
        detail: format!(
            "dh {:+.1} deg, Oklab C {:.1} vs {:.1}",
            dh.to_degrees(),
            op[1].hypot(op[2]),
            reference[1].hypot(reference[2])
        ),
    }
}

fn gradient_cells(
    name: &str,
    monotonic: bool,
    op: &[[f64; 3]],
    reference: &[[f64; 3]],
    out: &mut Vec<Cell>,
) {
    // 8 px clear of the frame.
    let span = 8..W as usize - 8;
    let max_step = |p: &[[f64; 3]]| {
        span.clone()
            .skip(1)
            .map(|x| (delta_e(p[x], p[x - 1]), x))
            .fold((0.0, 0), |m, v| if v.0 > m.0 { v } else { m })
    };
    let (so, x) = max_step(op);
    let (sr, _) = max_step(reference);
    out.push(Cell {
        metric: "band",
        place: name.to_string(),
        value: so - sr,
        detail: format!("step {so:.3} at x {x} vs {sr:.3}"),
    });
    if monotonic {
        let direction = (reference[span.end - 1][0] - reference[span.start][0]).signum();
        let reversal = |p: &[[f64; 3]]| {
            let mut peak = f64::MIN;
            let mut worst = (0.0, 0);
            for x in span.clone() {
                let v = direction * p[x][0];
                peak = peak.max(v);
                if peak - v > worst.0 {
                    worst = (peak - v, x);
                }
            }
            worst
        };
        let (ro, x) = reversal(op);
        let (rr, _) = reversal(reference);
        out.push(Cell {
            metric: "reversal",
            place: name.to_string(),
            value: ro - rr,
            detail: format!("L* drop {ro:.3} at x {x} vs {rr:.3}"),
        });
    }
}

/// `dump`: a folder and the row's name, to write the step charts' profiles to.
fn measure(
    chart: &GateChart,
    op: &LabImage,
    reference: &LabImage,
    dump: Option<(&str, &str)>,
) -> Vec<Cell> {
    let mut out = Vec::new();
    match chart.kind {
        Kind::Steps => {
            for band in &STEP_BANDS {
                if let Some(dir) = dump {
                    let (o, r) = (op.profile(&band.rows), reference.profile(&band.rows));
                    let mut text = String::from("x,L,a,b,L_ref,a_ref,b_ref\n");
                    for x in 0..W as usize {
                        let (o, r) = (o[x], r[x]);
                        text += &format!(
                            "{x},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3}\n",
                            o[0], o[1], o[2], r[0], r[1], r[2]
                        );
                    }
                    let file = format!("{} {} {}.csv", dir.1, chart.name, band.name)
                        .replace(['/', ' ', ','], "_");
                    std::fs::write(std::path::Path::new(dir.0).join(file), text).unwrap();
                }
                rim_cells(
                    band.name,
                    &op.profile(&band.rows),
                    &reference.profile(&band.rows),
                    &mut out,
                );
            }
        }
        Kind::Patches => {
            for (i, (patch, _)) in PATCHES.iter().enumerate() {
                let (cx, cy) = (i as u32 % 4 * PATCH.0, i as u32 / 4 * PATCH.1);
                let xs = cx + PATCH_INSET..cx + PATCH.0 - PATCH_INSET;
                let ys = cy + PATCH_INSET..cy + PATCH.1 - PATCH_INSET;
                out.push(blotch_cell(
                    patch.to_string(),
                    op,
                    reference,
                    xs.clone(),
                    ys.clone(),
                    &[12, 24],
                ));
                out.push(hue_cell(
                    patch.to_string(),
                    op.mean(xs.clone(), ys.clone()),
                    reference.mean(xs, ys),
                ));
            }
        }
        Kind::Texture => {
            // The LED grid's period is 4 px: its blocks are multiples of it.
            for (half, xs) in [
                ("grey texture", PATCH_INSET..W / 2 - PATCH_INSET),
                ("LED grid", W / 2 + PATCH_INSET..W - PATCH_INSET),
            ] {
                out.push(blotch_cell(
                    half.to_string(),
                    op,
                    reference,
                    xs,
                    PATCH_INSET..H - PATCH_INSET,
                    &[12, 24],
                ));
            }
        }
        Kind::Gradients => {
            for (band, monotonic) in GRADIENT_BANDS.iter().zip(GRADIENT_MONOTONIC) {
                gradient_cells(
                    band.name,
                    monotonic,
                    &op.profile(&band.rows),
                    &reference.profile(&band.rows),
                    &mut out,
                );
            }
        }
    }
    out
}

// ---- the gate ---------------------------------------------------------------

#[test]
#[ignore = "requires a native GPU; every local operator at strong ordinary settings on generated charts (ARTG1)"]
fn artefact_gate() {
    let started = Instant::now();
    let context = context();
    let _limit = DeviceCompileLimit::set(&context);
    rawtonic_engine::edge_fringe::gpu::register(context.device.clone(), context.queue.clone());
    let slot = GpuProcessorSlot::new(None);
    let charts = charts();
    let base = new_edit();
    let rows = grid();
    // Only the rows whose names contain one of these (comma-separated).
    let filter = std::env::var("ARTEFACT_GATE_ROWS").ok();
    // A folder for the step charts' profiles (CSV), for looking at a cell.
    let dump_dir = std::env::var("ARTEFACT_GATE_DUMP").ok();

    let mut failures = Vec::new();
    let mut expected_seen = Vec::new();
    // Failing cells per (row, metric), for the ratchet's other side.
    let mut row_fails: BTreeMap<(String, &str), usize> = BTreeMap::new();
    let mut table = Vec::new();
    for chart in &charts {
        let defaults = render_lab(&context, &slot, chart, &base);
        let bare_render = render_lab(&context, &slot, chart, &bare());
        // The defaults' own row is measured against the bare chart with the
        // default sharpening (whose overshoot is measured in its own row at
        // the local-contrast limit): what the noise reduction and the
        // edge-fringe pass add.
        let sharpened_bare = render_lab(
            &context,
            &slot,
            chart,
            &with_changes(&bare(), &json!({"sharpness": 40})),
        );
        for (name, changes) in &rows {
            if filter
                .as_ref()
                .is_some_and(|f| !f.split(',').any(|f| name.contains(f)))
            {
                continue;
            }
            let part;
            let (op, reference) = if name == "defaults" {
                (&defaults, &sharpened_bare)
            } else if name.starts_with(DEFAULTS_PART) {
                part = render_lab(&context, &slot, chart, &with_changes(&bare(), changes));
                (&part, &bare_render)
            } else {
                (
                    &render_lab(&context, &slot, chart, &with_changes(&base, changes)),
                    &defaults,
                )
            };
            // The worst cell per metric of this chart.
            let mut worst: BTreeMap<&str, Cell> = BTreeMap::new();
            // A mask layer changes the photo locally by design: only its
            // gradient's smoothness is an artefact.
            let mask_row = changes.get("masks").is_some();
            let dump = dump_dir.as_deref().map(|dir| (dir, name.as_str()));
            for cell in measure(chart, op, reference, dump) {
                if mask_row && cell.metric != "band" {
                    continue;
                }
                if worst.get(cell.metric).is_none_or(|w| cell.value > w.value) {
                    worst.insert(cell.metric, cell);
                }
            }
            for cell in worst.into_values() {
                let limit = limit(name, cell.metric);
                let fails = cell.value > limit;
                let expected = expected(name, cell.metric);
                if fails {
                    *row_fails.entry((name.clone(), cell.metric)).or_insert(0) += 1;
                }
                let line = format!(
                    "{name} | {} | {} {:.2} (limit {limit}) at {} — {}",
                    chart.name, cell.metric, cell.value, cell.place, cell.detail
                );
                match (fails, expected) {
                    (true, Some(e))
                        if cell.value
                            <= (e.3 * (1.0 + RATCHET_MARGIN.0)).max(e.3 + RATCHET_MARGIN.1) =>
                    {
                        expected_seen.push(format!("[{}] {line}", e.0))
                    }
                    (true, Some(e)) => failures.push(format!(
                        "worse than the known failure [{}] (recorded {:.2}): {line}",
                        e.0, e.3
                    )),
                    (true, None) => failures.push(line.clone()),
                    (false, _) => {}
                }
                table.push(json!({
                    "recipe": name, "chart": chart.name, "metric": cell.metric,
                    "value": (cell.value * 1000.0).round() / 1000.0, "limit": limit,
                    "fails": fails, "expected": expected.map(|e| e.0),
                    "place": cell.place, "detail": cell.detail,
                }));
            }
        }
    }
    for (task, row, metric, _) in EXPECTED {
        let measured = rows.iter().any(|(name, _)| {
            name == row
                && filter
                    .as_ref()
                    .is_none_or(|f| f.split(',').any(|f| name.contains(f)))
        });
        if measured && !row_fails.contains_key(&(row.to_string(), *metric)) {
            failures.push(format!(
                "known failure [{task}] {row} | {metric} passes on every chart now: drop its EXPECTED entry"
            ));
        }
    }
    println!(
        "artefact gate: {} cells of {} charts in {:.1} s",
        table.len(),
        charts.len(),
        started.elapsed().as_secs_f64()
    );
    if let Ok(path) = std::env::var("ARTEFACT_GATE_OUT") {
        let text = serde_json::to_string_pretty(&json!({
            "versions": versions(), "thresholds": THRESHOLDS.iter().map(|(m, t)| json!([m, t])).collect::<Vec<_>>(),
            "adapter": adapter_name(), "cells": table,
        }))
        .unwrap();
        std::fs::write(&path, text).unwrap();
        println!("wrote {path}");
    }
    for line in &expected_seen {
        println!("expected: {line}");
    }
    assert!(
        failures.is_empty(),
        "{} artefact gate cells fail (thresholds in artefact_gate_tests.rs; notes: benchmark-results/artg1-2026-11-28/REPORT.md):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ---- the metrics on known profiles (no GPU) --------------------------------

fn flat_profile(f: impl Fn(u32) -> f64) -> Vec<[f64; 3]> {
    (0..W).map(|x| [f(x), 0.0, 0.0]).collect()
}

fn step_level(x: u32, dark: f64, bright: f64) -> f64 {
    if is_foreground(x) { bright } else { dark }
}

fn worst<'a>(cells: &'a [Cell], metric: &str) -> &'a Cell {
    cells
        .iter()
        .filter(|c| c.metric == metric)
        .max_by(|a, b| a.value.total_cmp(&b.value))
        .unwrap()
}

#[test]
fn rim_metric_is_zero_for_clean_steps_and_finds_rims() {
    let clean = flat_profile(|x| step_level(x, 10.0, 80.0));
    let mut cells = Vec::new();
    rim_cells("t", &clean, &clean, &mut cells);
    assert!(cells.iter().all(|c| c.value.abs() < 1e-9), "{cells:?}");

    // A soft edge under any monotonic tone change is no rim.
    let soft = flat_profile(|x| {
        let share = foreground_share(6.0)[x as usize] as f64;
        10.0 + 70.0 * share
    });
    let toned: Vec<[f64; 3]> = soft
        .iter()
        .map(|p| [100.0 * (p[0] / 100.0).powf(0.6), 0.0, 0.0])
        .collect();
    let mut cells = Vec::new();
    rim_cells("t", &toned, &soft, &mut cells);
    assert!(cells.iter().all(|c| c.value.abs() < 1e-9), "{cells:?}");

    // A 3 L* light band 4-9 px outside the 400 px block's left edge.
    let rimmed = flat_profile(|x| {
        let base = step_level(x, 10.0, 80.0);
        if (974..980).contains(&x) {
            base + 3.0
        } else {
            base
        }
    });
    let mut cells = Vec::new();
    rim_cells("t", &rimmed, &clean, &mut cells);
    let rim = worst(&cells, "rim");
    assert!((rim.value - 3.0).abs() < 1e-9, "{rim:?}");
    assert!(rim.place.contains("784-984 right edge"), "{rim:?}");

    // An inner outline: the 24 px bar's inside 2.5 L* darker next to its edges.
    let outlined = flat_profile(|x| {
        let base = step_level(x, 10.0, 80.0);
        if (255..259).contains(&x) || (269..273).contains(&x) {
            base - 2.5
        } else {
            base
        }
    });
    let mut cells = Vec::new();
    rim_cells("t", &outlined, &clean, &mut cells);
    let rim = worst(&cells, "rim");
    assert!(
        rim.place.contains("252-276") && (rim.value - 2.5).abs() < 1e-9,
        "{rim:?}"
    );

    // What the reference already has is not charged to the edit.
    let mut cells = Vec::new();
    rim_cells("t", &rimmed, &rimmed, &mut cells);
    assert!(cells.iter().all(|c| c.value.abs() < 1e-9));

    // A coloured outline: a blue background whose hue turns 20 degrees
    // 4-9 px from the block.
    let blue = |x: u32, turn: f64| {
        if is_foreground(x) {
            [10.0, 0.0, 0.0]
        } else {
            let h = (-80f64 + turn).to_radians();
            [35.0, 60.0 * h.cos(), 60.0 * h.sin()]
        }
    };
    let plain: Vec<[f64; 3]> = (0..W).map(|x| blue(x, 0.0)).collect();
    let fringed: Vec<[f64; 3]> = (0..W)
        .map(|x| blue(x, if (974..980).contains(&x) { 20.0 } else { 0.0 }))
        .collect();
    let mut cells = Vec::new();
    rim_cells("t", &fringed, &plain, &mut cells);
    let outline = worst(&cells, "outline");
    assert!(outline.value > threshold("outline"), "{outline:?}");
    assert!(outline.place.contains("784-984 right edge"), "{outline:?}");
}

#[test]
fn gradient_metrics_find_steps_and_reversals() {
    let ramp = flat_profile(|x| 20.0 + 60.0 * x as f64 / W as f64);
    let mut cells = Vec::new();
    gradient_cells("t", true, &ramp, &ramp, &mut cells);
    assert!(cells.iter().all(|c| c.value.abs() < 1e-9));

    let stepped =
        flat_profile(|x| 20.0 + 60.0 * x as f64 / W as f64 + if x >= 800 { 1.0 } else { 0.0 });
    let turned = flat_profile(|x| {
        20.0 + 60.0 * x as f64 / W as f64 - if (800..820).contains(&x) { 0.8 } else { 0.0 }
    });
    for (profile, metric) in [(&stepped, "band"), (&turned, "reversal")] {
        let mut cells = Vec::new();
        gradient_cells("t", true, profile, &ramp, &mut cells);
        let cell = cells.iter().find(|c| c.metric == metric).unwrap();
        assert!(cell.value > threshold(metric), "{cell:?}");
    }
}

#[test]
fn hue_metrics_are_delta_h() {
    // 10 degrees at C* 50: ΔH* = 2 * 50 * sin(5 deg).
    let a = [50.0, 50.0, 0.0];
    let h = 10f64.to_radians();
    let b = [50.0, 50.0 * h.cos(), 50.0 * h.sin()];
    assert!((delta_h(b, a) - 100.0 * 5f64.to_radians().sin()).abs() < 1e-9);
    // Oklab of white is (100, 0, 0); a patch's own colour has no hue change.
    let white = oklab([100.0, 0.0, 0.0]);
    assert!(
        (white[0] - 100.0).abs() < 0.05 && white[1].abs() < 0.05 && white[2].abs() < 0.05,
        "{white:?}"
    );
    assert!(hue_cell("t".into(), b, b).value.abs() < 1e-9);
    assert!(hue_cell("t".into(), b, a).value > threshold("hue"));
}

#[test]
fn known_failures_name_rows_that_fail() {
    let rows: Vec<String> = grid().into_iter().map(|(n, _)| n).collect();
    for (task, recipe, metric, worst) in EXPECTED {
        assert!(rows.iter().any(|r| r == recipe), "{task}: no row {recipe}");
        assert!(
            THRESHOLDS.iter().any(|(m, _)| m == metric),
            "{task}: no metric {metric}"
        );
        assert!(
            *worst > limit(recipe, metric),
            "{task}: {recipe} {metric} {worst} is no failure"
        );
        assert_eq!(
            EXPECTED
                .iter()
                .filter(|e| e.1 == *recipe && e.2 == *metric)
                .count(),
            1,
            "{recipe} {metric} is listed twice"
        );
    }
}
