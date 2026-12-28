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
//! of 1, 4 and 12 px); then purple and green fringes beside bright shapes
//! (for Defringe), narrow bright bars at ISO 6400, warm light glows and a
//! plaster texture at base ISO (VAUD1's three classes), flat noisy patches,
//! fine texture with an LED pixel grid, and smooth gradients. Each render goes through the export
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
//!   inside a stroke — beyond the reference's and beyond 3 × the column
//!   means' own noise (even rows against odd rows). Any monotonic tone
//!   change of a clean (or soft) edge gives 0.
//! - `outline`: on colourful sides, the largest Oklab ΔH (× 100) of the path
//!   from the side's plateau beyond the reference's at the same distance (a
//!   coloured fringe or outline).
//! - `blotch`: in flat noisy patches and textures, the rms ΔE76 of 12 and
//!   24 px block means beyond the reference's, scaled for rows that change
//!   tone by the edit's gain on the noise (structure at blotch scale, not
//!   noise brightened with the image; noise reduction, sharpening and the
//!   defaults get no such allowance).
//! - `mottle`: inside the narrow bars, the rms of 4 px block means beyond
//!   the reference's scaled by the edit's gain on a flat block of the same
//!   level.
//! - `band`: along smooth gradients, the largest ΔE76 between neighbouring
//!   columns beyond the reference's largest (a step); `reversal`, the largest
//!   L* drop against a monotonic gradient's direction beyond the reference's.
//! - `hue`: the Oklab ΔH (× 100) of each flat saturated patch's mean.
//! - `texture_loss`: on the plaster (noise reduction and default rows),
//!   1 − the gain of the edit's 2–16 px band-pass on the noise-free
//!   input's rendered bare (VAUD1/NRTX1: texture kept ≥ 80 %).
//! - `speckle`: on near-clipped raw flats, the pixels more than 10 ΔE76
//!   from their 5 × 5 median (VAUD1/HSPK1: none).
//! - `glow_hue`: along each warm glow's radius, inwards from a quarter of
//!   the clip level, while C* ≥ 10, the largest CIELAB hue turn (degrees)
//!   towards red and magenta, or past yellow (`GLOW_YELLOW`) towards green,
//!   beyond the input's own (clipped channels turn the input) — on the
//!   edit's own render (VAUD1/HLW1/PTW1: warm light must not turn pink on
//!   its way to white; turning towards yellow is the expected path, as with
//!   film and per-channel curves).
//! - `magenta`: on raw glows whose green photosites saturate softly (HLR2,
//!   the WB2000 sun), how far a ring mean along each glow's radius reaches
//!   into the magenta quarter (its chroma there, a* > 0 and b* < 0)
//!   beyond the unclipped ring where the walk starts (C* 3).
//!
//! A mask layer's row is measured for banding only (it changes the photo
//! locally by design); the Defringe rows run without the edge-fringe pass
//! (which removes the charts' fringes) against the defaults without it.
//! The test also checks that each Defringe slider takes its own fringe's
//! colour down and that the linear mask's feather crosses the measured rows.
//! A cell fails above its threshold (`THRESHOLDS`: provisional regression
//! limits from just-noticeable-difference and quantization estimates, not
//! a viewing test; the report gives the basis). Known failures are a ratchet
//! per cell (`tests/data/artefact_gate_known.tsv`): they may not get worse, every other cell keeps
//! the normal limit, and the test asks to drop an entry once it passes.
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
const THRESHOLDS: [(&str, f64); 11] = [
    ("rim", 1.0),
    ("outline", 2.0),
    ("blotch", 0.5),
    ("mottle", 0.5),
    ("band", 0.5),
    ("reversal", 0.3),
    ("hue", 2.0),
    ("glow_hue", 10.0),
    ("texture_loss", 0.2),
    ("speckle", 0.0),
    ("magenta", 3.0),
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

/// On the narrow bright bars (VAUD1/CLRIM1) every row keeps the normal rim
/// limit: a bar's edges standing out from its centre by more than 1 L* is
/// a rim there, not local contrast.
fn limit(row: &str, chart: &str, metric: &str) -> f64 {
    if metric == "rim"
        && chart != NARROW_BARS_CHART
        && LOCAL_CONTRAST.iter().any(|tool| row.contains(tool))
    {
        LOCAL_CONTRAST_RIM
    } else {
        threshold(metric)
    }
}

/// Known failures, a ratchet (`tests/data/artefact_gate_known.tsv`): task
/// or finding that fixes it, row, chart, metric, place, and its value on
/// main when recorded. Such a cell may fail up to the recorded value (plus
/// `slack`); worse fails, every other cell and place keeps the normal limit,
/// and a known cell that now passes fails the test too (drop its line then;
/// the task id names who does). Recorded 2026-11-28 on main 9c42a0888
/// (Apple M5 Pro, Metal). HLH1 and BLUE1 are the user reports this gate was
/// built for; HLW1, NRTX1 and WBLK1 fix VAUD1's classes (warm light changing
/// hue on its way to white, texture lost to noise reduction, custom white
/// balance at low Kelvin; CLRIM1's Clarity rims and mottle on narrow bright
/// structures are fixed by Clarity version 5, 2026-11-29); DHH1 holds the
/// Clarity + Dehaze cells, Dehaze's halo with Clarity's coarse contrast on
/// top (re-recorded by CLRIM1, notes: benchmark-results/clrim1-2026-11-29);
/// the `ARTG1-…` ids are the gate's own first findings (notes:
/// benchmark-results/artg1-2026-11-28). Tone version 27 (SHC1, 2026-12-10)
/// dropped 175 of raised Shadows' 682 `ARTG1-SH` cells and added none
/// (notes: benchmark-results/shc1-2026-12-10). Tone version 30 (model H8
/// with the near-white channel top, HLSH8/HLSH9, 2026-12-21) drops 116
/// cells (97 HLH1 rims of grey steps, clipped highlights and the sign with
/// Highlights −100 at +1 and +2 EV, 18 `ARTG1-SH`, one `ARTG1-WH`) and adds
/// none; two HLH1 sign rims stay, smaller (notes:
/// benchmark-results/hlsh9-2026-12-21).
const KNOWN_FILE: &str = include_str!("../tests/data/artefact_gate_known.tsv");
/// The same for `custom_white_balance_is_smooth_at_low_kelvin`, the chart
/// column holding the camera model.
const WB_KNOWN_FILE: &str = include_str!("../tests/data/artefact_gate_wb_known.tsv");

/// A known failure: task, row, chart, metric, place, value.
struct Known {
    task: String,
    row: String,
    chart: String,
    metric: String,
    place: String,
    value: f64,
}

/// The lines of a known-failures file (tab-separated; `#` starts a comment).
fn parse_known(text: &str) -> Vec<Known> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 6, "known failure line: {l}");
            Known {
                task: f[0].into(),
                row: f[1].into(),
                chart: f[2].into(),
                metric: f[3].into(),
                place: f[4].into(),
                value: f[5].parse().unwrap_or_else(|_| panic!("value in {l}")),
            }
        })
        .collect()
}

fn known_failures() -> &'static [Known] {
    static KNOWN: std::sync::OnceLock<Vec<Known>> = std::sync::OnceLock::new();
    KNOWN.get_or_init(|| parse_known(KNOWN_FILE))
}

fn known_wb_failures() -> &'static [Known] {
    static KNOWN: std::sync::OnceLock<Vec<Known>> = std::sync::OnceLock::new();
    KNOWN.get_or_init(|| parse_known(WB_KNOWN_FILE))
}

/// Slack over a recorded value, in the metric's own units: 5 % of the
/// value plus a tenth of the metric's limit. On one host the gate repeats
/// bit for bit (two full runs on the M5 Pro: every cell identical); the
/// slack is for other GPUs and backends, which round a little differently.
fn slack(metric: &str, recorded: f64) -> f64 {
    0.05 * recorded.abs() + 0.1 * threshold(metric)
}

fn expected(row: &str, chart: &str, metric: &str, place: &str) -> Option<&'static Known> {
    known_failures()
        .iter()
        .find(|e| e.row == row && e.chart == chart && e.metric == metric && e.place == place)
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

/// RWMK1 H2 regression row: an edge whose transition (10 to 90 %, 2.56
/// sigma) is one cell of the reduced Clarity/Dehaze level grid wide, 8 px
/// at this chart's 1080 px short side (`level_block_step` of 3 x the 40 px
/// large radius; 16 px on a 24 MP photo). Under Highlights +-100 a local
/// tone base upsampled badly across one cell shows as a solarisation band
/// (an L* turn) at such a bokeh edge; our base has no such upsampling, so
/// this row only guards it. Measured on the grey and clipped steps, where
/// the highlights tools act.
const GRID_CELL_PX: f32 = 8.0;
const CELL_EDGE_SIGMA: f32 = GRID_CELL_PX / 2.56;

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
    noise_gain: f32,
) -> DynamicImage {
    let share = foreground_share(sigma);
    chart(seed, noise_gain, |x, y| {
        let (bg, fg) = if y < H / 2 { top } else { bottom };
        let t = share[x as usize];
        [0, 1, 2].map(|c| bg[c] + (fg[c] - bg[c]) * t)
    })
}

/// Colour fringes the Defringe sliders are for: 3 px of purple outside each
/// bright shape's left edge and of green outside its right edge (axial
/// chromatic aberration), on the step layout, blurred like an edge in focus.
const PURPLE_FRINGE: [f32; 3] = [0.30, 0.05, 0.40];
const GREEN_FRINGE: [f32; 3] = [0.08, 0.30, 0.06];
const FRINGE_WIDTH: u32 = 3;
const FRINGED_EDGES: &str = "fringed edges";

/// The fringe columns: (purple, green).
fn fringe_columns() -> (Vec<u32>, Vec<u32>) {
    let (mut purple, mut green) = (Vec::new(), Vec::new());
    for (i, &(a, b)) in STEPS.iter().enumerate() {
        if i % 2 == 1 {
            purple.extend(a - FRINGE_WIDTH..a);
            green.extend(b..b + FRINGE_WIDTH);
        }
    }
    (purple, green)
}

fn fringed_edge_chart(seed: u64) -> DynamicImage {
    let (purple, green) = fringe_columns();
    let columns = |bg: f32, fg: f32| -> Vec<[f32; 3]> {
        (0..W)
            .map(|x| {
                if purple.contains(&x) {
                    PURPLE_FRINGE.map(|c| c * fg / 0.6)
                } else if green.contains(&x) {
                    GREEN_FRINGE.map(|c| c * fg / 0.6)
                } else if is_foreground(x) {
                    [fg; 3]
                } else {
                    [bg; 3]
                }
            })
            .collect()
    };
    let blur = |p: Vec<[f32; 3]>| -> Vec<[f32; 3]> {
        let weights = [0.054, 0.244, 0.403, 0.244, 0.054];
        (0..W as i32)
            .map(|x| {
                let mut sum = [0.0; 3];
                for (d, w) in (-2i32..=2).zip(weights) {
                    let v = p[(x + d).clamp(0, W as i32 - 1) as usize];
                    for c in 0..3 {
                        sum[c] += v[c] * w;
                    }
                }
                sum
            })
            .collect()
    };
    let (top, bottom) = (blur(columns(0.02, 0.6)), blur(columns(0.01, 0.25)));
    chart(seed, 1.0, |x, y| {
        if y < H / 2 {
            top[x as usize]
        } else {
            bottom[x as usize]
        }
    })
}

/// Mean Oklab chroma (× 100) of `columns` over `rows`.
fn mean_chroma(lab: &LabImage, columns: &[u32], rows: &std::ops::Range<u32>) -> f64 {
    let mut sum = 0.0;
    for &x in columns {
        let c = oklab(lab.mean(x..x + 1, rows.clone()));
        sum += c[1].hypot(c[2]);
    }
    sum / columns.len() as f64
}

/// VAUD1's first class (task CLRIM1): narrow bright structures next to
/// dark at high ISO. Bars of 20, 40 and 80 px (about L* 60 at the default
/// edit) on dark (about L* 8), a 300 px flat block of the bars' level (the
/// flat reference for their noise), ISO-6400-like noise, edges in focus.
const NARROW_BARS: [(u32, u32); 9] = [
    (0, 160),
    (160, 180),
    (180, 400),
    (400, 440),
    (440, 680),
    (680, 760),
    (760, 1060),
    (1060, 1360),
    (1360, W),
];
const NARROW_BARS_CHART: &str = "narrow bright bars, ISO 6400";
/// The noise gain of ISO 6400 over the low-ISO charts (variance).
const ISO_6400_GAIN: f32 = 64.0;

fn narrow_bar_chart(seed: u64) -> DynamicImage {
    let bright = |x: u32| {
        NARROW_BARS
            .iter()
            .position(|&(a, b)| x >= a && x < b)
            .is_some_and(|i| i % 2 == 1)
    };
    let weights = [0.054, 0.244, 0.403, 0.244, 0.054];
    let share: Vec<f32> = (0..W as i32)
        .map(|x| {
            (-2i32..=2)
                .zip(weights)
                .map(|(d, w)| {
                    if bright((x + d).clamp(0, W as i32 - 1) as u32) {
                        w
                    } else {
                        0.0
                    }
                })
                .sum()
        })
        .collect();
    chart(seed, ISO_6400_GAIN, |x, _| {
        let t = share[x as usize];
        [0.008 + (0.26 - 0.008) * t; 3]
    })
}

/// Mottle on the narrow bars: the rms of 4 px block means inside each bar
/// (3 px clear of its edges) beyond the reference's, scaled by the edit's
/// gain on the flat block's (so a tool that raises noise evenly is not
/// charged; one that makes narrow structures mottled is).
fn mottle_cells(
    band: &str,
    op: &LabImage,
    reference: &LabImage,
    rows: std::ops::Range<u32>,
    tone_row: bool,
    out: &mut Vec<Cell>,
) {
    let (fa, fb) = NARROW_BARS[7];
    let flat = fa + 40..fb - 40;
    let rms = |image: &LabImage, xs: std::ops::Range<u32>| block_rms(image, xs, rows.clone(), 4);
    let gain = if tone_row {
        (rms(op, flat.clone()) / rms(reference, flat).max(1e-6)).max(1.0)
    } else {
        1.0
    };
    for i in [1, 3, 5] {
        let (a, b) = NARROW_BARS[i];
        let xs = a + 3..b - 3;
        let (o, r) = (rms(op, xs.clone()), rms(reference, xs));
        out.push(Cell {
            metric: "mottle",
            place: format!("{band} {} px bar", b - a),
            value: o - gain * r,
            detail: format!("4px blocks {o:.3} vs {r:.3}, flat gain {gain:.2}"),
        });
    }
}

/// VAUD1's second class (task HLW1): bright warm light turning pink on its
/// way to white. Radial glows of an orange emitter (sRGB hue about 37°) on
/// dark, peaks 0.5×–8× the clip level in linear light (columns), unclipped,
/// with the red channel clipped at the white level, and with red and green
/// clipped (rows; clipped after the noise, as a sensor clips).
const GLOW_COLOUR: [f32; 3] = [1.0, 0.45, 0.04];
const GLOW_PEAKS: [f32; 5] = [0.5, 1.0, 2.0, 4.0, 8.0];
const GLOW_CLIPS: [&str; 3] = ["unclipped", "R clipped", "R+G clipped"];
const GLOW_CELL: (u32, u32) = (W / 5, H / 3);
/// The glow's Gaussian sigma (px).
const GLOW_SIGMA: f32 = 45.0;
const GLOW_CHART: &str = "warm light glows";

fn glow_chart(seed: u64) -> DynamicImage {
    let mut image = chart(seed, 1.0, |x, y| {
        let (column, row) = (x / GLOW_CELL.0, y / GLOW_CELL.1);
        let (cx, cy) = (
            column * GLOW_CELL.0 + GLOW_CELL.0 / 2,
            row * GLOW_CELL.1 + GLOW_CELL.1 / 2,
        );
        let r2 = (x as f32 - cx as f32).powi(2) + (y as f32 - cy as f32).powi(2);
        let k = GLOW_PEAKS[column as usize] * (-r2 / (2.0 * GLOW_SIGMA * GLOW_SIGMA)).exp();
        GLOW_COLOUR.map(|c| 0.005 + c * k)
    });
    if let DynamicImage::ImageRgb32F(buffer) = &mut image {
        for (_, y, p) in buffer.enumerate_pixels_mut() {
            let clipped = match y / GLOW_CELL.1 {
                0 => 0,
                1 => 1,
                _ => 2,
            };
            for c in &mut p.0[..clipped] {
                *c = c.min(1.0);
            }
        }
    }
    image
}

/// CIELAB (D65) of a linear sRGB colour, unclipped (L* may pass 100).
fn linear_to_lab(c: [f32; 3]) -> [f64; 3] {
    let lin = c.map(f64::from);
    let x = 0.4124564 * lin[0] + 0.3575761 * lin[1] + 0.1804375 * lin[2];
    let y = 0.2126729 * lin[0] + 0.7151522 * lin[1] + 0.0721750 * lin[2];
    let z = 0.0193339 * lin[0] + 0.1191920 * lin[1] + 0.9503041 * lin[2];
    let f = |t: f64| {
        if t > (6.0f64 / 29.0).powi(3) {
            t.cbrt()
        } else {
            t / (3.0 * (6.0f64 / 29.0).powi(2)) + 4.0 / 29.0
        }
    };
    let (fx, fy, fz) = (f(x / 0.95047), f(y), f(z / 1.08883));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// The CIELAB hue (degrees) of sRGB yellow (1, 1, 0): a warm glow may turn
/// towards it on its way to white, not past it towards green.
const GLOW_YELLOW: f64 = 102.9;

/// How far (degrees) hue `h` lies outside the arc a warm glow starting at
/// hue `h0` may turn through: from `h0` up to `GLOW_YELLOW` (none when `h0`
/// is already past it). The shortest circular distance to that arc, so a
/// turn towards red or magenta and one past yellow towards green, cyan or
/// blue count the same way and the score is continuous all round.
fn glow_turn(h: f64, h0: f64) -> f64 {
    let rel = (h - h0).rem_euclid(360.0);
    let arc = ((GLOW_YELLOW - h0 + 180.0).rem_euclid(360.0) - 180.0).max(0.0);
    if rel <= arc {
        0.0
    } else {
        (rel - arc).min(360.0 - rel)
    }
}

#[test]
fn glow_turn_counts_red_and_past_yellow_alike_and_continuously() {
    // Towards yellow is the expected path.
    assert_eq!(glow_turn(90.0, 60.0), 0.0);
    assert_eq!(glow_turn(102.9, 60.0), 0.0);
    // Towards red, and past yellow towards green.
    assert!((glow_turn(50.0, 60.0) - 10.0).abs() < 1e-9);
    assert!((glow_turn(112.9, 60.0) - 10.0).abs() < 1e-9);
    // A core turned to blue (cool core) is far outside, from either side.
    assert!(glow_turn(210.0, 60.0) > 100.0);
    assert!((glow_turn(239.9, 60.0) - glow_turn(240.1, 60.0)).abs() < 0.5);
    for step in 0..3600 {
        let h = step as f64 / 10.0;
        assert!(
            (glow_turn(h, 60.0) - glow_turn(h + 0.1, 60.0)).abs() <= 0.1 + 1e-9,
            "{h}"
        );
    }
    // A start already past yellow allows only no turn.
    assert!((glow_turn(115.0, 110.0) - 5.0).abs() < 1e-9);
}

/// Along each glow's radius, inwards from where the emitter is at a
/// quarter of the clip level: the largest CIELAB hue turn (degrees) from
/// the hue there towards red and magenta, or past `GLOW_YELLOW`, while
/// C* ≥ 10, beyond the input's own at the same radius (a clipped channel
/// turns the input itself; the GPU path has no highlight reconstruction) —
/// on the edit's own render. A turn towards yellow is the expected path to
/// white (PTW1), not a departure.
fn glow_cells(op: &LabImage, input: &DynamicImage, labels: &[&str; 3], out: &mut Vec<Cell>) {
    let input = input.to_rgb32f();
    let input_at = |x: u32, y: u32| linear_to_lab(input.get_pixel(x, y).0);
    for (row, clip) in labels.iter().enumerate() {
        for (column, peak) in GLOW_PEAKS.iter().enumerate() {
            let (cx, cy) = (
                column as u32 * GLOW_CELL.0 + GLOW_CELL.0 / 2,
                row as u32 * GLOW_CELL.1 + GLOW_CELL.1 / 2,
            );
            // The mean colour of the ring [r, r + 1).
            let ring_of = |at: &dyn Fn(u32, u32) -> [f64; 3], r: u32| {
                let (mut sum, mut n) = ([0.0; 3], 0.0);
                let reach = r as i32 + 1;
                for dy in -reach..=reach {
                    for dx in -reach..=reach {
                        let d = ((dx * dx + dy * dy) as f64).sqrt();
                        if d >= r as f64 && d < r as f64 + 1.0 {
                            let p = at((cx as i32 + dx) as u32, (cy as i32 + dy) as u32);
                            for c in 0..3 {
                                sum[c] += p[c];
                            }
                            n += 1.0;
                        }
                    }
                }
                sum.map(|s| s / n)
            };
            let ring = |r: u32| ring_of(&|x, y| op.at(x, y), r);
            let input_ring = |r: u32| ring_of(&input_at, r);
            let hue = |p: [f64; 3]| p[2].atan2(p[1]).to_degrees();
            let turn = |p: [f64; 3], h0: f64| glow_turn(hue(p), h0);
            // k exp(-r² / 2σ²) = 0.25.
            let start =
                (GLOW_SIGMA as f64 * (2.0 * (4.0 * *peak as f64).ln()).sqrt()).round() as u32;
            let h0 = hue(ring(start));
            let input_h0 = hue(input_ring(start));
            let mut worst = (0.0f64, start, 0.0);
            for r in (0..start).rev() {
                let p = ring(r);
                // Near-grey rings have no hue to keep; rings inside them
                // still count (a glow may go grey, then pink at its core).
                if p[1].hypot(p[2]) < 10.0 {
                    continue;
                }
                let d = turn(p, h0) - turn(input_ring(r), input_h0);
                if d > worst.0 {
                    worst = (d, r, hue(p));
                }
            }
            out.push(Cell {
                metric: "glow_hue",
                place: format!("{clip}, peak {peak}x clip"),
                value: worst.0,
                detail: format!(
                    "hue {:.1} at r {} px vs {:.1} at r {start} (quarter of clip)",
                    worst.2, worst.1, h0
                ),
            });
        }
    }
}

/// VAUD1's third class (task NRTX1): low-contrast texture at base ISO, as on
/// a plastered wall. A fractal (1/f-like) luminance texture around grey
/// 0.18, about 1.5 L* rms (left half) and 3 L* rms (right half), with
/// base-ISO noise of about 0.5–1 L*; and its noise-free twin.
const PLASTER_CHART: &str = "plaster texture, base ISO";
const PLASTER_EV: [f32; 2] = [0.09, 0.18];
const PLASTER_NOISE_GAIN: f32 = 3.0;

/// Box blur of radius `r` (clamped at the borders), row-major `w` × `h`.
fn box_blur(field: &[f64], w: usize, h: usize, r: usize) -> Vec<f64> {
    let pass = |src: &[f64], horizontal: bool| -> Vec<f64> {
        let mut out = vec![0.0; src.len()];
        let (n, lines) = if horizontal { (w, h) } else { (h, w) };
        for line in 0..lines {
            let at = |i: usize| {
                if horizontal {
                    line * w + i
                } else {
                    i * w + line
                }
            };
            let mut prefix = vec![0.0; n + 1];
            for i in 0..n {
                prefix[i + 1] = prefix[i] + src[at(i)];
            }
            for i in 0..n {
                let (a, b) = (i.saturating_sub(r), (i + r + 1).min(n));
                out[at(i)] = (prefix[b] - prefix[a]) / (b - a) as f64;
            }
        }
        out
    };
    pass(&pass(field, true), false)
}

/// Unit-rms fractal field: white noise blurred at 1, 2, 4 and 8 px, summed
/// with weights growing as the square root of the scale.
fn fractal_field(seed: u64) -> Vec<f32> {
    let (w, h) = (W as usize, H as usize);
    let mut rng = Rng(seed);
    let white: Vec<f64> = (0..w * h).map(|_| f64::from(rng.normal())).collect();
    let mut field = vec![0.0; w * h];
    for r in [1usize, 2, 4, 8] {
        let octave = box_blur(&white, w, h, r);
        let rms = (octave.iter().map(|v| v * v).sum::<f64>() / octave.len() as f64).sqrt();
        for (f, o) in field.iter_mut().zip(&octave) {
            *f += (r as f64).sqrt() * o / rms;
        }
    }
    let rms = (field.iter().map(|v| v * v).sum::<f64>() / field.len() as f64).sqrt();
    field.iter().map(|v| (v / rms) as f32).collect()
}

fn plaster_chart(seed: u64, noise_gain: f32) -> DynamicImage {
    let field = fractal_field(seed);
    chart(seed ^ 0x5EED, noise_gain, |x, y| {
        let ev = PLASTER_EV[(x >= W / 2) as usize];
        [0.18 * (ev * field[(y * W + x) as usize]).exp2(); 3]
    })
}

/// The rows whose texture loss on the plaster is measured: the noise
/// reduction and the defaults (other sliders change the texture's contrast
/// by design).
fn measures_texture_loss(row: &str) -> bool {
    row == "defaults"
        || row.starts_with(DEFAULTS_PART)
        || row.starts_with("lumaNoiseReduction")
        || row.starts_with("colorNoiseReduction")
}

/// Texture loss on the plaster: 1 − the gain of the edit's 2–16 px
/// band-pass (box 1 px − box 8 px of L*) on the noise-free input's band-pass
/// rendered bare (regression through the origin: noise, uncorrelated with
/// the texture, does not count as texture kept).
fn texture_cells(op: &LabImage, clean: &LabImage, out: &mut Vec<Cell>) {
    for (half, xs) in [
        ("1.5 L* texture", PATCH_INSET..W / 2 - PATCH_INSET),
        ("3 L* texture", W / 2 + PATCH_INSET..W - PATCH_INSET),
    ] {
        let ys = PATCH_INSET..H - PATCH_INSET;
        let (w, h) = (xs.len(), ys.len());
        let band = |lab: &LabImage| {
            let l: Vec<f64> = ys
                .clone()
                .flat_map(|y| xs.clone().map(move |x| (x, y)))
                .map(|(x, y)| lab.at(x, y)[0])
                .collect();
            let (fine, coarse) = (box_blur(&l, w, h, 1), box_blur(&l, w, h, 8));
            fine.iter()
                .zip(&coarse)
                .map(|(f, c)| f - c)
                .collect::<Vec<f64>>()
        };
        let (o, c) = (band(op), band(clean));
        let kept = o.iter().zip(&c).map(|(o, c)| o * c).sum::<f64>()
            / c.iter().map(|c| c * c).sum::<f64>().max(1e-12);
        let rms = (c.iter().map(|c| c * c).sum::<f64>() / c.len() as f64).sqrt();
        out.push(Cell {
            metric: "texture_loss",
            place: half.to_string(),
            value: 1.0 - kept,
            detail: format!(
                "band-pass kept {:.0} % of the noise-free input's ({rms:.2} L* rms)",
                100.0 * kept
            ),
        });
    }
}

// ---- raw-domain charts: a Bayer DNG through the app's decode ---------------

/// The synthetic DNG's colour (`rawtonic_rawdecode::fingerprint::synthetic::
/// mosaic_dng`): its ColorMatrix1 (XYZ → camera, D65) and AsShotNeutral.
const DNG_COLOR_MATRIX: [[f64; 3]; 3] =
    [[0.8, -0.25, -0.08], [-0.4, 1.2, 0.18], [-0.05, 0.15, 0.6]];
const DNG_NEUTRAL: [f64; 3] = [0.5, 1.0, 2.0 / 3.0];

fn linear_srgb_to_xyz(v: [f32; 3]) -> [f64; 3] {
    let v = v.map(f64::from);
    [
        0.4124564 * v[0] + 0.3575761 * v[1] + 0.1804375 * v[2],
        0.2126729 * v[0] + 0.7151522 * v[1] + 0.0721750 * v[2],
        0.0193339 * v[0] + 0.1191920 * v[1] + 0.9503041 * v[2],
    ]
}

/// A scene colour (linear sRGB) as that camera records it: its XYZ adapted
/// from D65 to the white the AsShotNeutral stands for (scaled in XYZ),
/// through the ColorMatrix; a photosite records nothing below zero.
fn camera_of(v: [f32; 3]) -> [f64; 3] {
    let m = DNG_COLOR_MATRIX.map(|r| r.map(|c| c as f32));
    let inv = inverse(&m);
    let white = multiply(&inv, DNG_NEUTRAL.map(|c| c as f32)).map(f64::from);
    let white = white.map(|c| c / white[1]);
    let d65 = [0.95047, 1.0, 1.08883];
    let xyz = linear_srgb_to_xyz(v);
    let adapted = [0, 1, 2].map(|i| xyz[i] * white[i] / d65[i]);
    [0, 1, 2].map(|r| {
        (DNG_COLOR_MATRIX[r][0] * adapted[0]
            + DNG_COLOR_MATRIX[r][1] * adapted[1]
            + DNG_COLOR_MATRIX[r][2] * adapted[2])
            .max(0.0)
    })
}

/// A scene shot as a Bayer (RGGB) DNG and developed by the app's RAW path
/// (`BaseImageOptions::default().for_recipe` with a new edit, as the CLI
/// does; demosaicing and highlight reconstruction included): camera values
/// × `exposure(y)`, shot and read noise per photosite, clipped at the white
/// level. The DNG is stored rotated (its Orientation is 6), so the
/// developed image is the scene upright.
fn raw_developed(scene: &DynamicImage, exposure: impl Fn(u32) -> f64, seed: u64) -> DynamicImage {
    let scene = scene.to_rgb32f();
    raw_mosaic_developed(
        |x, y| camera_of(scene.get_pixel(x, y).0).map(|c| c * exposure(y)),
        |_, _, _, value| value,
        seed,
    )
    .0
}

/// [`raw_developed`] of camera values given directly (in units of the
/// declared white level) at each upright pixel; `record(x, y, channel,
/// value)` is what a photosite records of its noisy value (a sensor's
/// saturation), clipped at the declared white level (1) after it. Also
/// which colours the decode's clip detector finds clipped in the mosaic
/// (`highlight_reconstruction::detect_clip_levels`, as the decode calls it).
fn raw_mosaic_developed(
    camera: impl Fn(u32, u32) -> [f64; 3],
    record: impl Fn(u32, u32, usize, f64) -> f64,
    seed: u64,
) -> (DynamicImage, [bool; 3]) {
    raw_mosaic_developed_with(
        camera,
        record,
        |value| (2e-5 * value + 1e-7).sqrt(),
        0.0,
        &new_edit(),
        seed,
    )
}

/// [`raw_mosaic_developed`] with the noise's spread at a value given, the
/// samples kept down to `floor` (below 0: the DNG's black pedestal, 256 of
/// 4095, holds read noise below black, as a sensor's does) and the decode
/// made for `recipe`.
fn raw_mosaic_developed_with(
    camera: impl Fn(u32, u32) -> [f64; 3],
    record: impl Fn(u32, u32, usize, f64) -> f64,
    spread: impl Fn(f64) -> f64,
    floor: f64,
    recipe: &Value,
    seed: u64,
) -> (DynamicImage, [bool; 3]) {
    // Stored W' = H, H' = W; display (x, y) = stored (y, W - 1 - x).
    let (sw, sh) = (H, W);
    let mut rng = Rng(seed);
    let samples: Vec<u16> = (0..sh)
        .flat_map(|ys| (0..sw).map(move |xs| (xs, ys)))
        .map(|(xs, ys)| {
            let (x, y) = (sh - 1 - ys, xs);
            let channel = match (ys % 2, xs % 2) {
                (0, 0) => 0,
                (1, 1) => 2,
                _ => 1,
            };
            let value = camera(x, y)[channel];
            let noisy = value + f64::from(rng.normal()) * spread(value);
            let clipped = record(x, y, channel, noisy).clamp(floor, 1.0);
            (256.0 + clipped * 3839.0).round() as u16
        })
        .collect();
    let clipped = rawtonic_rawdecode::highlight_reconstruction::detect_clip_levels(
        &samples,
        sw as usize,
        (0, 0, sw as usize, sh as usize),
        &rawler::CFA::new("RGGB"),
        4095.0,
        256.0,
    )
    .map_or([false; 3], |levels| levels.thresholds.map(|t| t.is_some()));
    let bytes = rawtonic_rawdecode::fingerprint::synthetic::mosaic_dng(
        sw,
        sh,
        (2, 2),
        &[0, 1, 1, 2],
        &samples,
    );
    let source = "artefact-gate-synthetic.dng";
    let options =
        rawtonic_engine::image_loader::BaseImageOptions::default().for_recipe(recipe, source);
    let (image, _) = rawtonic_engine::image_loader::load_base_image_measured(
        &bytes, source, false, &options, None,
    )
    .expect("the synthetic DNG develops");
    assert_eq!(
        (image.width(), image.height()),
        (W, H),
        "the DNG develops upright"
    );
    (image, clipped)
}

/// BLUE1's wall colour in the user's file (linear sRGB, unclipped, beyond
/// sRGB in red and green), and the chart with it.
const BEYOND_BLUE: [f32; 3] = [-0.06, -0.01, 0.58];
const BEYOND_BLUE_CHART: &str = "LED blue beyond sRGB, ISO 800 / blur 4";

/// The orange glows without clipping (the scene a raw file records).
fn glow_scene() -> DynamicImage {
    DynamicImage::ImageRgb32F(ImageBuffer::from_fn(W, H, |x, y| {
        let (column, row) = (x / GLOW_CELL.0, y / GLOW_CELL.1);
        let (cx, cy) = (
            column * GLOW_CELL.0 + GLOW_CELL.0 / 2,
            row * GLOW_CELL.1 + GLOW_CELL.1 / 2,
        );
        let r2 = (x as f32 - cx as f32).powi(2) + (y as f32 - cy as f32).powi(2);
        let k = GLOW_PEAKS[column as usize] * (-r2 / (2.0 * GLOW_SIGMA * GLOW_SIGMA)).exp();
        image::Rgb(GLOW_COLOUR.map(|c| 0.005 + c * k))
    }))
}

/// Rows of the raw glows: the peak (× the emitter's level) at which the
/// red photosites reach the white level.
const RAW_GLOW_CLIPS: [f64; 3] = [0.5, 1.0, 2.0];
const RAW_GLOW_LABELS: [&str; 3] = [
    "raw R clips at 0.5x",
    "raw R clips at 1x",
    "raw R clips at 2x",
];
const RAW_GLOW_CHART: &str = "raw: warm light glows";

fn raw_glow_chart(seed: u64) -> (DynamicImage, DynamicImage) {
    let scene = glow_scene();
    let red = camera_of(GLOW_COLOUR)[0];
    let developed = raw_developed(
        &scene,
        |y| 1.0 / (RAW_GLOW_CLIPS[(y / GLOW_CELL.1) as usize] * red),
        seed,
    );
    (developed, scene)
}

/// BLUE1's wall as a raw file: dark silhouettes (defocused, blur 4) on a
/// dim spectral blue (top, unclipped) and on a bright blue whose blue
/// photosites clip (bottom, 1.15 × the white level).
const RAW_BLUE_CHART: &str = "raw: LED blue wall / blur 4";

fn raw_blue_chart(seed: u64) -> (DynamicImage, DynamicImage) {
    let (dim, bright) = ([0.024, -0.030, 0.31], [0.015, 0.045, 0.80]);
    let scene = step_chart(seed, 4.0, (dim, [0.012; 3]), (bright, [0.012; 3]), 0.0);
    let exposure = 1.15 / camera_of(bright)[2];
    (raw_developed(&scene, |_| exposure, seed), scene)
}

/// VAUD1's sixth class (task HSPK1): coloured single-pixel speckle in
/// near-clipped bright areas, where a camera's photosites saturate a few
/// percent below the white level its file declares. Two decode paths: with
/// the white 3 % high the brightest samples (≈ 4048 of 4095) still pass
/// highlight reconstruction's clip cutoff (`NOMINAL_FRACTION`, 0.98 of the
/// white level, ≈ 4013), so every channel counts as clipped and is rebuilt;
/// with it 5 % high they top out at ≈ 3976 and bypass reconstruction
/// (`speckle_chart` asserts the decode's own detector's per-colour verdict). Bright flat patches with each channel at 0.97–1.03
/// × the true saturation (columns); rows: all channels there, green only
/// (red and blue at 0.7), red and blue only (green at 0.8); the declared
/// white 3 % (one chart) and 5 % (another) above the true saturation.
const SPECKLE_LEVELS: [f64; 6] = [0.97, 0.99, 1.0, 1.01, 1.02, 1.03];
const SPECKLE_ROWS: [&str; 3] = ["all channels", "green", "red and blue"];
const SPECKLE_CELL: (u32, u32) = (W / 6, H / 3);
const SPECKLE_OFFSETS: [f64; 2] = [0.03, 0.05];

fn speckle_chart_name(offset: f64) -> String {
    format!(
        "raw: near-clipped flats, white {:.0} % high",
        offset * 100.0
    )
}

fn speckle_chart(offset: f64, seed: u64) -> DynamicImage {
    // In units of the declared white level.
    let saturation = 1.0 / (1.0 + offset);
    let (image, clipped) = raw_mosaic_developed(
        |x, y| {
            let k = SPECKLE_LEVELS[(x / SPECKLE_CELL.0) as usize] * saturation;
            match y / SPECKLE_CELL.1 {
                0 => [k; 3],
                1 => [0.7 * saturation, k, 0.7 * saturation],
                _ => [k, 0.8 * saturation, k],
            }
        },
        // Photosites saturate a little unevenly (about 1 %, a fixed
        // pattern), as real sensors do.
        |x, y, _, value| {
            let mut h = (u64::from(x) << 32 | u64::from(y)) ^ 0x9E37_79B9_7F4A_7C15;
            h ^= h >> 33;
            h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
            h ^= h >> 33;
            let u = (h >> 11) as f64 / (1u64 << 53) as f64;
            value.min(saturation * (1.0 + SPECKLE_FULL_WELL_SPREAD * (2.0 * u - 1.0) * 3f64.sqrt()))
        },
        seed,
    );
    // The path each chart is for: rebuilt in every colour, or not at all.
    assert_eq!(
        clipped,
        [offset < 0.04; 3],
        "white {offset} high: the clip detector finds {clipped:?} clipped"
    );
    image
}

/// Task HLR2 (DECOV1's Samsung WB2000 sun): green photosites whose response
/// bends over 3.2 % below the white level (from 0.968 of it they rise a
/// twentieth as fast as the light, reaching white at 1.61 × it; WB2000's
/// green falls to about 0.75 of its ratio to red and blue there), while red
/// and blue clip hard. Near-white glows (rows: neutral, warm white, orange-white
/// light; peaks 0.5×–8× green's white, columns) in a bright sky of the same
/// light that rises from 0.6 to 0.93 of the white level top to bottom;
/// as-shot white balance 2 / 1 / 1.5, so green saturates first. As in the
/// WB2000 file, the bent samples pile up only about 3× above the sky's
/// density below them. Read as recorded, the low greens turned the light
/// around the clip magenta.
const SOFT_TINTS: [[f32; 3]; 3] = [[1.0, 1.0, 1.0], [1.0, 0.9, 0.75], [1.0, 0.8, 0.5]];
const SOFT_LABELS: [&str; 3] = ["neutral light", "warm white light", "orange-white light"];
const SOFT_SKY: (f64, f64) = (0.6, 0.93);
const SOFT_KNEE: f64 = 0.968;
const SOFT_SLOPE: f64 = 0.05;
const SOFT_CHART: &str = "raw: soft green saturation glows";

fn soft_clip_chart(seed: u64) -> DynamicImage {
    let cameras = SOFT_TINTS.map(|tint| {
        let camera = camera_of(tint);
        camera.map(|c| c / camera[1])
    });
    let (image, clipped) = raw_mosaic_developed(
        |x, y| {
            let (column, row) = (x / GLOW_CELL.0, y / GLOW_CELL.1);
            let (cx, cy) = (
                column * GLOW_CELL.0 + GLOW_CELL.0 / 2,
                row * GLOW_CELL.1 + GLOW_CELL.1 / 2,
            );
            let r2 =
                (f64::from(x) - f64::from(cx)).powi(2) + (f64::from(y) - f64::from(cy)).powi(2);
            let sigma = f64::from(GLOW_SIGMA);
            let sky = SOFT_SKY.0 + (SOFT_SKY.1 - SOFT_SKY.0) * f64::from(y) / f64::from(H);
            let k = f64::from(GLOW_PEAKS[column as usize]) * (-r2 / (2.0 * sigma * sigma)).exp();
            cameras[row as usize].map(|c| c * (sky + k))
        },
        |_, _, channel, value| {
            if channel == 1 && value > SOFT_KNEE {
                SOFT_KNEE + SOFT_SLOPE * (value - SOFT_KNEE)
            } else {
                value
            }
        },
        seed,
    );
    assert_eq!(clipped, [true; 3], "every colour clips on the soft chart");
    image
}

/// Along each soft-saturation glow's radius, inwards from where the glow
/// adds 2 % of the white level to the sky: how far a ring's mean reaches into the
/// magenta quarter (its CIELAB chroma there, a* > 0 and b* < 0; 0
/// elsewhere) beyond the ring where the walk starts — on the edit's own
/// render. The light keeps its colour on the way to the clip.
fn soft_clip_cells(op: &LabImage, out: &mut Vec<Cell>) {
    for (row, label) in SOFT_LABELS.iter().enumerate() {
        for (column, peak) in GLOW_PEAKS.iter().enumerate() {
            let (cx, cy) = (
                column as u32 * GLOW_CELL.0 + GLOW_CELL.0 / 2,
                row as u32 * GLOW_CELL.1 + GLOW_CELL.1 / 2,
            );
            // k exp(-r² / 2σ²) = 0.02: the sky lit a little, below the
            // knee all round the ring (sky ≤ 0.93 + 0.02).
            let start =
                (GLOW_SIGMA as f64 * (2.0 * (50.0 * *peak as f64).ln()).sqrt()).round() as u32;
            let magenta = |p: [f64; 3]| {
                if p[1] > 0.0 && p[2] < 0.0 {
                    p[1].hypot(p[2])
                } else {
                    0.0
                }
            };
            let mut rings = Vec::with_capacity(start as usize + 1);
            for r in 0..=start {
                let (mut sum, mut n) = ([0.0; 3], 0.0);
                let reach = r as i32 + 1;
                for dy in -reach..=reach {
                    for dx in -reach..=reach {
                        let d = ((dx * dx + dy * dy) as f64).sqrt();
                        if d >= r as f64 && d < r as f64 + 1.0 {
                            let p = op.at((cx as i32 + dx) as u32, (cy as i32 + dy) as u32);
                            for c in 0..3 {
                                sum[c] += p[c];
                            }
                            n += 1.0;
                        }
                    }
                }
                rings.push(sum.map(|s| s / n));
            }
            let base = magenta(rings[start as usize]);
            let mut worst = (0.0f64, start, rings[start as usize]);
            for (r, p) in rings.iter().enumerate() {
                if magenta(*p) - base > worst.0 {
                    worst = (magenta(*p) - base, r as u32, *p);
                }
            }
            out.push(Cell {
                metric: "magenta",
                place: format!("{label}, peak {peak}x white"),
                value: worst.0,
                detail: format!(
                    "L* {:.1} a* {:.1} b* {:.1} at r {} px",
                    worst.2[0], worst.2[1], worst.2[2], worst.1
                ),
            });
        }
    }
}

/// The photosites' spread of saturation (rms, relative).
const SPECKLE_FULL_WELL_SPREAD: f64 = 0.01;

/// Speckle: in the centre (120 × 120 px) of each patch, the pixels more
/// than 10 ΔE76 from their 5 × 5 median (per CIELAB channel); the cell's
/// value is their count (any one fails), its detail the largest distance.
fn speckle_cells(op: &LabImage, out: &mut Vec<Cell>) {
    for (row, label) in SPECKLE_ROWS.iter().enumerate() {
        for (column, level) in SPECKLE_LEVELS.iter().enumerate() {
            let (cx, cy) = (
                column as u32 * SPECKLE_CELL.0 + SPECKLE_CELL.0 / 2,
                row as u32 * SPECKLE_CELL.1 + SPECKLE_CELL.1 / 2,
            );
            let (mut count, mut largest) = (0u32, 0.0f64);
            for y in cy - 60..cy + 60 {
                for x in cx - 60..cx + 60 {
                    let mut median = [0.0; 3];
                    let mut window = [0.0f64; 25];
                    for (c, m) in median.iter_mut().enumerate() {
                        for (k, value) in window.iter_mut().enumerate() {
                            *value = op.at(x + k as u32 % 5 - 2, y + k as u32 / 5 - 2)[c];
                        }
                        *m = *window.select_nth_unstable_by(12, f64::total_cmp).1;
                    }
                    let d = delta_e(op.at(x, y), median);
                    largest = largest.max(d);
                    if d > SPECKLE_DE {
                        count += 1;
                    }
                }
            }
            out.push(Cell {
                metric: "speckle",
                place: format!("{label} at {level} x saturation"),
                value: f64::from(count),
                detail: format!("largest {largest:.1} ΔE from the 5 × 5 median"),
            });
        }
    }
}

/// A speckle: a pixel this far (ΔE76) from its 5 × 5 median.
const SPECKLE_DE: f64 = 10.0;

/// Same, with clipped channels (a sensor's white level, 1.0) after the noise.
fn clipped_step_chart(seed: u64, sigma: f32) -> DynamicImage {
    let mut image = step_chart(
        seed,
        sigma,
        ([0.08, 0.1, 0.13], [0.62, 0.86, 1.0]),
        ([0.08, 0.1, 0.13], [1.0, 1.0, 1.0]),
        1.0,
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
    Glows,
    Plaster,
    Speckle,
    SoftClip,
}

struct GateChart {
    name: String,
    kind: Kind,
    image: DynamicImage,
    /// After the new edit's edge-fringe pass.
    fringed: DynamicImage,
    /// A noise-free twin (the plaster), rendered bare as the texture's
    /// reference.
    clean: Option<DynamicImage>,
    /// A raw chart's scene before the camera (its glows' reference hue).
    scene: Option<DynamicImage>,
    /// Measure blotches on the step chart's flat right-hand background.
    wall_blotch: bool,
    hash: u64,
    key: Option<[f32; 3]>,
    airlight: Option<f32>,
    /// The step layout (`Kind::Steps`).
    segments: &'static [(u32, u32)],
    /// The decode's noise measurement (`noise_level::measure`), which RAW
    /// exports hand Sharpening 8's noise gate and Luminance NR.
    noise: f32,
    /// Its block level (`noise_level::measure_blocks`), which Luminance NR
    /// of `lumaNoiseVersion` 3 takes.
    block_noise: Option<f32>,
}

/// A chart with the measures a decode hands its renders (image key,
/// airlight, noise levels) and its edge-fringe twin.
fn gate_chart(name: String, kind: Kind, image: DynamicImage, hash: u64) -> GateChart {
    let key = rawtonic_rawdecode::image_key::measure(&image);
    let airlight = rawtonic_rawdecode::airlight::measure(&image);
    // The near-clipped flats have no flat noise the estimator can
    // measure: their level is 0, as `apply_base_look` sets it then;
    // every other chart must have one.
    let noise = match rawtonic_rawdecode::noise_level::measure(&image) {
        Some(level) if level > 0.0 => level,
        _ if kind == Kind::Speckle => 0.0,
        _ => panic!("{name}: no noise level measured"),
    };
    let block_noise = rawtonic_rawdecode::noise_level::measure_blocks(&image);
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
        clean: None,
        scene: None,
        wall_blotch: false,
        hash,
        key,
        airlight,
        noise,
        block_noise,
        segments: &STEPS,
    }
}

fn charts() -> Vec<GateChart> {
    let make = gate_chart;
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
    // BLUE1's cause (colour NR's colour ratio on colours beyond sRGB): an
    // unclipped wall with negative red and green, ISO-800-like noise, dark
    // defocused silhouettes; the wall's own blotches are measured too.
    let mut beyond = make(
        BEYOND_BLUE_CHART.into(),
        Kind::Steps,
        step_chart(
            15,
            4.0,
            (BEYOND_BLUE, [0.012; 3]),
            (BEYOND_BLUE.map(|c| c * 0.4), [0.012; 3]),
            8.0,
        ),
        0xA27C_100F,
    );
    beyond.wall_blotch = true;
    out.push(beyond);
    let mut hash = 0xA27C_0000u64;
    for sigma in STEP_SIGMAS {
        for (i, (name, top, bottom)) in steps.iter().enumerate() {
            hash += 1;
            out.push(make(
                step_name(name, sigma),
                Kind::Steps,
                step_chart(i as u64 + 1, sigma, *top, *bottom, 1.0),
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
    for (i, (name, top, bottom)) in steps.iter().take(1).enumerate() {
        hash += 1;
        out.push(make(
            step_name(name, CELL_EDGE_SIGMA),
            Kind::Steps,
            step_chart(i as u64 + 1, CELL_EDGE_SIGMA, *top, *bottom, 1.0),
            hash,
        ));
    }
    hash += 1;
    out.push(make(
        step_name("clipped highlights", CELL_EDGE_SIGMA),
        Kind::Steps,
        clipped_step_chart(5, CELL_EDGE_SIGMA),
        hash,
    ));
    let mut narrow = make(
        NARROW_BARS_CHART.into(),
        Kind::Steps,
        narrow_bar_chart(10),
        0xA27C_100A,
    );
    narrow.segments = &NARROW_BARS;
    out.push(narrow);
    out.push(make(
        step_name(FRINGED_EDGES, 1.0),
        Kind::Steps,
        fringed_edge_chart(9),
        0xA27C_1009,
    ));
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
    let mut plaster = make(
        PLASTER_CHART.into(),
        Kind::Plaster,
        plaster_chart(12, PLASTER_NOISE_GAIN),
        0xA27C_100C,
    );
    plaster.clean = Some(plaster_chart(12, 0.0));
    out.push(plaster);
    let (developed, scene) = raw_glow_chart(13);
    let mut raw_glows = make(RAW_GLOW_CHART.into(), Kind::Glows, developed, 0xA27C_100D);
    raw_glows.scene = Some(scene);
    out.push(raw_glows);
    let (developed, scene) = raw_blue_chart(14);
    let mut raw_blue = make(RAW_BLUE_CHART.into(), Kind::Steps, developed, 0xA27C_100E);
    raw_blue.wall_blotch = true;
    raw_blue.scene = Some(scene);
    out.push(raw_blue);
    for (i, offset) in SPECKLE_OFFSETS.iter().enumerate() {
        out.push(make(
            speckle_chart_name(*offset),
            Kind::Speckle,
            speckle_chart(*offset, 16 + i as u64),
            0xA27C_1010 + i as u64,
        ));
    }
    out.push(make(
        GLOW_CHART.into(),
        Kind::Glows,
        glow_chart(11),
        0xA27C_100B,
    ));
    out.push(make(
        SOFT_CHART.into(),
        Kind::SoftClip,
        soft_clip_chart(18),
        0xA27C_1012,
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

/// The falloff of new linear and radial gradients (`GRADIENT_VERSION` in
/// src/utils/maskUtils.ts, checked by `mask_rows_use_the_new_gradient_falloff`).
const GRADIENT_VERSION: u32 = 2;

/// A mask layer of a new edit with `adjustments`.
fn layer(sub_mask: Value, adjustments: Value) -> Value {
    json!({"id": "gate", "name": "gate", "visible": true, "invert": false, "opacity": 100,
        "maskVersion": 6, "subMasks": [sub_mask], "adjustments": adjustments})
}

/// The settings grid: (name, recipe changes on the new edit). Each slider
/// alone at ±50 and ±100 (Exposure ±2 EV, Sharpening and noise reduction
/// raised from their defaults, Defringe at 10 and 20 of 20), then the common
/// combinations and two mask layers.
fn grid() -> Vec<(String, Value)> {
    let mut rows: Vec<(String, Value)> = vec![
        ("defaults".to_string(), json!({})),
        // Raw charts only: the developed DNG against its own scene, both
        // bare (what the decode adds: demosaicing, highlight
        // reconstruction).
        (RAW_DECODE_ROW.to_string(), json!({})),
    ];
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
    // Lowered Clarity's own operator (`clarity_lower`) at a gentle setting
    // too (CLDM1).
    rows.push(("clarity -25".to_string(), json!({ "clarity": -25 })));
    for (slider, amounts) in [
        ("sharpness", [70, 100]),
        ("lumaNoiseReduction", [50, 100]),
        ("colorNoiseReduction", [50, 100]),
    ] {
        for amount in amounts {
            rows.push((format!("{slider} {amount}"), json!({ slider: amount })));
        }
    }
    // Defringe acts on what the edge-fringe pass leaves; that pass removes
    // the charts' fringes entirely, so these rows run without it (measured
    // against the defaults without it).
    for slider in ["defringePurpleAmount", "defringeGreenAmount"] {
        for amount in [10, 20] {
            rows.push((
                format!("{slider} {amount} (no edge-fringe pass)"),
                json!({ slider: amount, (rawtonic_engine::edge_fringe::VERSION_KEY): 0 }),
            ));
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
        ("vibrance +60", json!({"vibrance": 60})),
    ] {
        rows.push((name.to_string(), changes));
    }
    rows.push((
        "linear mask, exposure +2".to_string(),
        json!({"masks": [layer(
            json!({"id": "l", "type": "linear", "visible": true, "invert": false, "opacity": 100,
                "mode": "additive", "parameters": {"startX": 810, "startY": 0, "endX": 810,
                "endY": 1080, "range": 400, "gradientVersion": GRADIENT_VERSION}}),
            json!({"exposure": 2.0}),
        )]}),
    ));
    rows.push((
        "radial mask, exposure -1.5".to_string(),
        json!({"masks": [layer(
            json!({"id": "r", "type": "radial", "visible": true, "invert": false, "opacity": 100,
                "mode": "additive", "parameters": {"centerX": 810, "centerY": 540,
                "radiusX": 500, "radiusY": 400, "rotation": 0, "feather": 0.5,
                "gradientVersion": GRADIENT_VERSION}}),
            json!({"exposure": -1.5}),
        )]}),
    ));
    rows
}

/// The row that measures a raw chart's decode against its scene.
const RAW_DECODE_ROW: &str = "raw decode (vs the scene)";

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
    /// Each column mean's noise over `rows` (L*): half the difference of
    /// the means over the even and the odd rows (signal-free).
    fn profile_noise(&self, rows: &std::ops::Range<u32>) -> Vec<f64> {
        (0..W)
            .map(|x| {
                let (mut even, mut odd) = (0.0, 0.0);
                for y in rows.clone() {
                    let l = self.at(x, y)[0];
                    if y % 2 == 0 { even += l } else { odd += l }
                }
                let half = (rows.len() / 2) as f64;
                ((even - odd) / half).abs() / 2.0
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
    render_lab_with_correction(context, slot, chart, recipe, true)
}

fn render_lab_with_correction(
    context: &GpuContext,
    slot: &GpuProcessorSlot,
    chart: &GateChart,
    recipe: &Value,
    correct: bool,
) -> LabImage {
    let fringe = rawtonic_engine::edge_fringe::version_of(recipe) > 0;
    let (image, hash) = if fringe {
        (&chart.fringed, chart.hash ^ 0xF000_0000)
    } else {
        (&chart.image, chart.hash)
    };
    let mut adjustments = get_all_adjustments_from_json(recipe, true, None);
    if !correct {
        // Sample the input of the Highlights/Shadows correction.
        adjustments.uniforms.highlights_shadows = [1., 0., 0., 0.];
    }
    camera_raw_look().apply(&mut adjustments.global);
    let [low, high, median] = chart.key.unwrap_or([0.0; 3]);
    adjustments.global.image_key = high;
    adjustments.global.image_key_low = low;
    adjustments.global.image_key_median = median;
    adjustments.global.airlight = chart.airlight.unwrap_or(0.0);
    adjustments
        .global
        .set_noise_levels(chart.noise, chart.block_noise);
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
    /// The profile's own noise along the path (L*): the rms of the column
    /// means' noise estimate.
    noise: f64,
}

/// A turn within this many times the profile's own noise is noise (column
/// means of a high-ISO dark area brightened by a slider wander by more
/// than 1 L*).
const RIM_NOISE_ALLOWANCE: f64 = 3.0;

/// Sides whose plateau is less colourful than this (CIELAB C*, in the edit
/// and the reference) have no hue to keep; their outline is not measured.
const OUTLINE_MIN_CHROMA: f64 = 20.0;

fn walk(
    p: &[[f64; 3]],
    noise: &[f64],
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
    let noise = (xs.iter().map(|&x| noise[x as usize].powi(2)).sum::<f64>()
        / xs.len().max(1) as f64)
        .sqrt();
    Path {
        reversal,
        noise,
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
/// `noise`: each column's noise of the edit's column mean (L*; zeros for a
/// noiseless profile).
fn rim_cells(
    name: &str,
    segments: &[(u32, u32)],
    op: &[[f64; 3]],
    noise: &[f64],
    reference: &[[f64; 3]],
    out: &mut Vec<Cell>,
) {
    let zeros = vec![0.0; reference.len()];
    for (i, &segment) in segments.iter().enumerate() {
        let (a, b) = segment;
        let centre = (a + b) / 2;
        let side = if i % 2 == 1 {
            "bar/block"
        } else {
            "background"
        };
        let mut paths: Vec<(&str, (u32, u32), Vec<u32>)> = Vec::new();
        if i > 0 {
            paths.push(("left edge", segments[i - 1], (a..centre).collect()));
        }
        if i + 1 < segments.len() {
            paths.push((
                "right edge",
                segments[i + 1],
                (centre + 1..b).rev().collect(),
            ));
        }
        for (edge, neighbour, xs) in paths {
            let chroma = |p: &[[f64; 3]]| {
                let c = plateau(p, segment);
                c[1].hypot(c[2])
            };
            let colourful = chroma(op).min(chroma(reference)) >= OUTLINE_MIN_CHROMA;
            let (o, r) = (
                walk(op, noise, segment, neighbour, &xs, colourful),
                walk(reference, &zeros, segment, neighbour, &xs, colourful),
            );
            let place = format!("{name} {side} {a}-{b} {edge}");
            out.push(Cell {
                metric: "rim",
                place: place.clone(),
                value: o.reversal.0 - r.reversal.0 - RIM_NOISE_ALLOWANCE * o.noise,
                detail: format!(
                    "L* turn {:.2} at {} px from the edge vs {:.2}, profile noise {:.2}",
                    o.reversal.0, o.reversal.1, r.reversal.0, o.noise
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
    tone_row: bool,
) -> Cell {
    let rms = |image: &LabImage, block| block_rms(image, xs.clone(), ys.clone(), block);
    let gain = if tone_row {
        (rms(op, 4) / rms(reference, 4).max(1e-6)).max(1.0)
    } else {
        1.0
    };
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

/// The width of the pieces a gradient's steps are judged in.
const BAND_PIECE: usize = 64;

fn gradient_cells(
    name: &str,
    monotonic: bool,
    op: &[[f64; 3]],
    reference: &[[f64; 3]],
    out: &mut Vec<Cell>,
) {
    // 8 px clear of the frame.
    let span = 8..W as usize - 8;
    // Each step against the reference's step at the same place, judged in
    // 64 px pieces (a known step allows nothing elsewhere on the strip).
    let step = |p: &[[f64; 3]], x: usize| delta_e(p[x], p[x - 1]);
    for start in (span.start + 1..span.end).step_by(BAND_PIECE) {
        let end = (start + BAND_PIECE).min(span.end);
        let (excess, x) = (start..end)
            .map(|x| (step(op, x) - step(reference, x), x))
            .fold((f64::MIN, start), |m, v| if v.0 > m.0 { v } else { m });
        out.push(Cell {
            metric: "band",
            place: format!("{name} x {start}-{}", end - 1),
            value: excess,
            detail: format!(
                "step {:.3} at x {x} vs {:.3}",
                step(op, x),
                step(reference, x)
            ),
        });
    }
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

/// Whether a row changes tone or colour (its noise gain is allowed).
fn changes_tone(row: &str) -> bool {
    !(row == "defaults"
        || row == RAW_DECODE_ROW
        || row.starts_with(DEFAULTS_PART)
        || row.contains("NoiseReduction")
        || row.starts_with("sharpness")
        || row.starts_with("defringe"))
}

/// `clean`: the noise-free twin rendered bare (the plaster); `dump`: a
/// folder and the row's name, to write the step charts' profiles to.
fn measure(
    chart: &GateChart,
    row: &str,
    op: &LabImage,
    reference: &LabImage,
    clean: Option<&LabImage>,
    dump: Option<(&str, &str)>,
) -> Vec<Cell> {
    let mut out = Vec::new();
    // Only a row that changes tone may brighten noise along with the
    // image; noise reduction, sharpening, Defringe, the defaults and the
    // decode must not add any.
    let tone_row = changes_tone(row);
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
                    write_new(&std::path::Path::new(dir.0).join(file), text.as_bytes());
                }
                if chart.wall_blotch {
                    let (a, b) = chart.segments[chart.segments.len() - 1];
                    out.push(blotch_cell(
                        format!("{} wall", band.name),
                        op,
                        reference,
                        a + 40..b - 40,
                        band.rows.clone(),
                        &[12, 24],
                        tone_row,
                    ));
                }
                if chart.name == NARROW_BARS_CHART {
                    mottle_cells(
                        band.name,
                        op,
                        reference,
                        band.rows.clone(),
                        tone_row,
                        &mut out,
                    );
                }
                rim_cells(
                    band.name,
                    chart.segments,
                    &op.profile(&band.rows),
                    &op.profile_noise(&band.rows),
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
                    tone_row,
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
                    tone_row,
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
        // A mask row is judged on banding only.
        Kind::Speckle if row.contains("mask") => {}
        Kind::Speckle => speckle_cells(op, &mut out),
        Kind::SoftClip if row.contains("mask") => {}
        Kind::SoftClip => soft_clip_cells(op, &mut out),
        Kind::Glows => {
            // A raw chart's reference hue is its scene's (unclipped).
            let (input, labels) = match &chart.scene {
                Some(scene) => (scene, &RAW_GLOW_LABELS),
                None => (&chart.image, &GLOW_CLIPS),
            };
            glow_cells(op, input, labels, &mut out);
        }
        Kind::Plaster => {
            if measures_texture_loss(row) {
                texture_cells(op, clean.expect("the plaster's clean render"), &mut out);
            }
        }
    }
    out
}

// ---- the gate ---------------------------------------------------------------

/// Writes a diagnostic file through a synced temporary file published whole
/// without overwriting (`rawtonic_fs::no_clobber::persist`): an existing
/// file of that name is an error, never replaced.
fn write_new(path: &std::path::Path, bytes: &[u8]) {
    use std::io::Write as _;
    let mut temp =
        rawtonic_fs::temp::file_for(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    temp.write_all(bytes)
        .and_then(|()| rawtonic_fs::sync_file(temp.as_file()))
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    rawtonic_fs::no_clobber::persist(temp, path)
        .unwrap_or_else(|e| panic!("{}: {e} (the gate never replaces a file)", path.display()));
}

/// Whether tone version 30's Highlights/Shadows correction acts on a row
/// (lowered Highlights or raised Shadows, no mask layer).
fn hlsh_row(changes: &Value) -> bool {
    let at = |k: &str| changes.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    changes.get("masks").is_none() && (at("highlights") < 0.0 || at("shadows") > 0.0)
}

/// For fitting tone version 30's correction against the rim limits
/// (`ARTEFACT_GATE_HLSH`, HLSH8): on a step chart, what the correction
/// reads, rendered with a zero guard step — per read band every fourth row's
/// pixels as (L*, a*, b*) of the edit, L* of the defaults (Z) and L* of the
/// defaults at the row's Exposure (X), f32 little-endian (rows, W, 5) — and
/// one JSON line per band in `<row>_<chart>.index.jsonl` with the
/// reference's L* profile, the edit's profile noise and the segments.
#[allow(clippy::too_many_arguments)]
fn dump_hlsh(
    dir: &str,
    context: &GpuContext,
    slot: &GpuProcessorSlot,
    chart: &GateChart,
    base: &Value,
    row: &str,
    changes: &Value,
    defaults: &LabImage,
) {
    let edit =
        render_lab_with_correction(context, slot, chart, &with_changes(base, changes), false);
    let ev = changes.get("exposure").cloned().unwrap_or(json!(0.0));
    let exposed = render_lab(
        context,
        slot,
        chart,
        &with_changes(base, &json!({"exposure":ev})),
    );
    let mut index = String::new();
    for band in &STEP_BANDS {
        let rows: Vec<u32> = band.rows.clone().step_by(4).collect();
        let mut bytes = Vec::with_capacity(rows.len() * W as usize * 5 * 4);
        for &y in &rows {
            for x in 0..W {
                let (u, z, x_) = (edit.at(x, y), defaults.at(x, y), exposed.at(x, y));
                for v in [u[0], u[1], u[2], z[0], x_[0]] {
                    bytes.extend_from_slice(&(v as f32).to_le_bytes());
                }
            }
        }
        let file = format!("{row} {} {}.f32", chart.name, band.name).replace(['/', ' ', ','], "_");
        write_new(&std::path::Path::new(dir).join(&file), &bytes);
        let reference: Vec<f64> = defaults.profile(&band.rows).iter().map(|p| p[0]).collect();
        index += &serde_json::to_string(&json!({
            "row": row, "chart": chart.name, "band": band.name, "file": file,
            "rows": rows.len(), "width": W, "changes": changes,
            "segments": chart.segments, "reference_l": reference,
            "noise": edit.profile_noise(&band.rows),
        }))
        .unwrap();
        index.push('\n');
    }
    // One index per row and chart, written as the band files are (never
    // appended to or replacing a file).
    let file = format!("{row} {}.index.jsonl", chart.name).replace(['/', ' ', ','], "_");
    write_new(&std::path::Path::new(dir).join(file), index.as_bytes());
}

/// Whether a row's tool reached what the gate measures it on: each
/// Defringe slider must take at least 30 % of the chroma off its own
/// fringe, the linear mask's feather must cross the gradients' read rows.
fn reach_problem(
    row: &str,
    chart: &GateChart,
    op: &LabImage,
    reference: &LabImage,
) -> Option<String> {
    if chart.name == step_name(FRINGED_EDGES, 1.0) {
        let (purple, green) = fringe_columns();
        let own = if row.starts_with("defringePurpleAmount") {
            purple
        } else if row.starts_with("defringeGreenAmount") {
            green
        } else {
            return None;
        };
        let rows = &STEP_BANDS[0].rows;
        let (o, r) = (
            mean_chroma(op, &own, rows),
            mean_chroma(reference, &own, rows),
        );
        return (o > 0.7 * r).then(|| {
            format!(
                "{row} | {}: its fringe keeps Oklab chroma {o:.1} of {r:.1} (the slider does not reach it)",
                chart.name
            )
        });
    }
    if chart.kind == Kind::Gradients && row.starts_with("linear mask") {
        let rows = &GRADIENT_BANDS[2].rows;
        let lift = |xs: std::ops::Range<u32>| {
            op.mean(xs.clone(), rows.clone())[0] - reference.mean(xs, rows.clone())[0]
        };
        let (left, right) = (lift(100..200), lift(1420..1520));
        return ((left - right).abs() < 5.0).then(|| {
            format!(
                "{row} | {}: the feather does not cross the read rows (ΔL* {left:.1} vs {right:.1})",
                chart.name
            )
        });
    }
    None
}

// ---- lifted high-ISO blacks (BLKB1) ----------------------------------------

/// Grey levels (green photosites, fraction of the white level) of the dark
/// bands of `black_chart`, and the reference band's.
const BLACK_BANDS: [f64; 4] = [0.002, 0.005, 0.01, 0.02];
const BLACK_REFERENCE: f64 = 0.10;
/// Read noise of `black_chart` (fraction of the white level, every
/// photosite, both signs around black).
const BLACK_READ_NOISE: f64 = 0.015;

/// VAUD2's F5 pattern (Sony α7C at ISO 204 800 with Shadows and Blacks
/// raised): a Bayer DNG of five neutral bands, four dark ones at 0.2-2 % of
/// white and a reference at 10 %, with Gaussian read noise of 1.5 % of white
/// on every photosite, both signs around black (the DNG's black pedestal
/// holds the negative half), as-shot balance R 2.0 / B 1.5
/// (`DNG_NEUTRAL`). Developed for `recipe`; band `i` is rows
/// `i * H / 5 .. (i + 1) * H / 5`.
fn black_chart(recipe: &Value, seed: u64) -> DynamicImage {
    let grey = camera_of([1.0; 3]);
    let level = |y: u32| {
        let band = (y * 5 / H) as usize;
        BLACK_BANDS.get(band).copied().unwrap_or(BLACK_REFERENCE)
    };
    raw_mosaic_developed_with(
        |_, y| grey.map(|c| c / grey[1] * level(y)),
        |_, _, _, value| value,
        |_| BLACK_READ_NOISE,
        -256.0 / 3839.0,
        recipe,
        seed,
    )
    .0
}

/// `black_chart`'s noise on a scene with an edge: the left half a bright
/// grey (`EDGE_BRIGHT` of white), the right half `EDGE_DARK`, developed for
/// `recipe`.
const EDGE_BRIGHT: f64 = 0.2;
const EDGE_DARK: f64 = 0.002;

fn black_edge_chart(recipe: &Value, seed: u64) -> DynamicImage {
    let grey = camera_of([1.0; 3]);
    raw_mosaic_developed_with(
        |x, _| {
            let level = if x < W / 2 { EDGE_BRIGHT } else { EDGE_DARK };
            grey.map(|c| c / grey[1] * level)
        },
        |_, _, _, value| value,
        |_| BLACK_READ_NOISE,
        -256.0 / 3839.0,
        recipe,
        seed,
    )
    .0
}

/// The mean CIELAB colour of `image` over the columns `xs` (all rows but 24
/// at the top and bottom).
fn mean_lab(image: &LabImage, xs: std::ops::Range<u32>) -> [f64; 3] {
    let mut sum = [0.0; 3];
    let mut n = 0.0;
    for y in 24..H - 24 {
        for x in xs.clone() {
            let p = image.at(x, y);
            for k in 0..3 {
                sum[k] += p[k];
            }
            n += 1.0;
        }
    }
    sum.map(|v| v / n)
}

/// The mean CIELAB difference of `b` from `a` over the columns `xs` (all
/// rows but 24 at the top and bottom).
fn mean_lab_shift(a: &LabImage, b: &LabImage, xs: std::ops::Range<u32>) -> [f64; 3] {
    let mut sum = [0.0; 3];
    let mut n = 0.0;
    for y in 24..H - 24 {
        for x in xs.clone() {
            let (p, q) = (a.at(x, y), b.at(x, y));
            for k in 0..3 {
                sum[k] += q[k] - p[k];
            }
            n += 1.0;
        }
    }
    sum.map(|v| v / n)
}

/// Per band of `black_chart` (inner part, 24 px from its edges): the mean
/// a* and b*, and the rms of the 8-24 px band (box means over 9 px less
/// those over 25 px) of chroma (a*, b*) over that of L*.
fn black_bands(lab: &LabImage) -> Vec<([f64; 2], f64)> {
    let (w, h) = (W as usize, H as usize);
    let channel = |k: usize| -> Vec<f64> { lab.0.iter().map(|p| p[k]).collect() };
    let band_pass = |field: Vec<f64>| -> Vec<f64> {
        let fine = box_blur(&field, w, h, 4);
        let coarse = box_blur(&field, w, h, 12);
        fine.iter().zip(&coarse).map(|(f, c)| f - c).collect()
    };
    let (l, a, b) = (
        band_pass(channel(0)),
        band_pass(channel(1)),
        band_pass(channel(2)),
    );
    (0..5u32)
        .map(|band| {
            let (y0, y1) = (band * H / 5 + 24, (band + 1) * H / 5 - 24);
            let (mut n, mut mean, mut chroma, mut luma) = (0.0, [0.0; 2], 0.0, 0.0);
            for y in y0..y1 {
                for x in 24..W - 24 {
                    let i = (y * W + x) as usize;
                    let p = lab.0[i];
                    mean[0] += p[1];
                    mean[1] += p[2];
                    chroma += a[i] * a[i] + b[i] * b[i];
                    luma += l[i] * l[i];
                    n += 1.0;
                }
            }
            (
                mean.map(|m| m / n),
                (chroma / n).sqrt() / (luma / n).sqrt().max(1e-9),
            )
        })
        .collect()
}

/// Known failures of `lifted_high_iso_blacks_stay_neutral` (a ratchet as
/// the gate's `EXPECTED`): (task, row, band, metric, recorded value). The
/// renderVersion 26 decode keeps the bands' means within 2-7 % of neutral;
/// the green shift of the 2 % band comes from the render (25
/// shows it too), and the chroma band stays above 1.3 times the
/// reference's in most bands (BLKB1 follow-up, notes:
/// parity-gaps/BLKB1-lifted-black-colour.md). Tone version 27 (SHC1) raised
/// the three chroma bands of the Shadows row (2.08, 1.49, 2.77 before)
/// through the reference band alone: it keeps more of its luminance grain
/// (8-24 px band 0.43 → 0.51 L*; 0.62 at Shadows 0), so the reference's
/// ratio fell from 0.18 to 0.15, while the dark bands' own chroma and
/// luminance bands stayed within 0.5 % (0.2 % band: chroma 0.404 → 0.405,
/// luminance 1.079 → 1.080). Tone version 28 (SHC2) raised the 2.0 % band's
/// ratio (3.29 → 3.76) through its luminance band alone (8-24 px luminance
/// 1.355 → 1.192 L* while chroma stayed 0.652 → 0.660 L* and a* stayed
/// −3.11): without version 27's step bound the 2.0 % band follows the
/// finer `from_own` level. Tone version 30 (model H5, HLSH6) raised the
/// Shadows row's chroma bands (0.2 % 2.51 → 3.28, 1.0 % 1.78 → 2.37, 2.0 %
/// 3.76 → 5.26; a* of the 2.0 % band −3.11 unchanged): its raised Shadows
/// lifts these near-black bands' L* towards Camera Raw's, and the chroma
/// grain they carry with it (notes: benchmark-results/hlsh6-2026-12-20).
const BLACK_KNOWN: &[(&str, &str, usize, &str, f64)] = &[
    ("BLKB1", "defaults", 0, "chroma band", 3.12),
    ("BLKB1", "defaults", 1, "chroma band", 1.71),
    ("BLKB1", "defaults", 2, "chroma band", 1.84),
    ("BLKB1", "defaults", 3, "a*", 1.56),
    ("BLKB1", "defaults", 3, "chroma band", 2.39),
    ("HLSH6", "shadows +100 / blacks +30", 0, "chroma band", 3.28),
    ("HLSH6", "shadows +100 / blacks +30", 2, "chroma band", 2.37),
    ("BLKB1", "shadows +100 / blacks +30", 3, "a*", 3.11),
    ("HLSH6", "shadows +100 / blacks +30", 3, "chroma band", 5.26),
];

/// Lifted high-ISO blacks stay neutral and grain-like (BLKB1, VAUD2 F5):
/// on `black_chart`, at the new edit's defaults and with Shadows +100 and
/// Blacks +30, every dark band's mean |a*| and |b*| stays below 1.5 and its
/// 8-24 px chroma band (relative to its luminance band) at most 1.3 times
/// the reference band's: restoring the shadows' means over 3 × 3 blocks
/// (renderVersion 8-25) followed the noise and broke such shadows into
/// coloured patches (0.2 % band: 8.5 times the reference's at the
/// defaults). A place in `BLACK_KNOWN` may fail by up to its recorded value
/// (5 % plus a tenth of the limit more, for other GPUs) and must be dropped
/// once it passes. `BLACK_CHART_PRINT=1` also prints renderVersion 25's
/// values and the decode's band means.
#[test]
#[ignore = "requires a native GPU; lifted high-ISO blacks on a generated Bayer DNG (BLKB1)"]
fn lifted_high_iso_blacks_stay_neutral() {
    let context = context();
    let _drain = DrainCompiles;
    rawtonic_engine::edge_fringe::gpu::register(context.device.clone(), context.queue.clone());
    let slot = GpuProcessorSlot::new(None);
    let print = std::env::var("BLACK_CHART_PRINT").is_ok();
    let versions: &[u64] = if print {
        &[25, rawtonic_engine::image_processing::RENDER_VERSION]
    } else {
        &[rawtonic_engine::image_processing::RENDER_VERSION]
    };
    let mut failures = Vec::new();
    for &version in versions {
        let base = with_changes(&new_edit(), &json!({ "renderVersion": version }));
        let chart = gate_chart(
            format!("lifted black, renderVersion {version}"),
            Kind::Patches,
            black_chart(&base, 21),
            0xB1AC_0000 + version,
        );
        if print {
            let rgb = chart.image.to_rgb32f();
            for band in 0..5u32 {
                let mut m = [0.0f64; 3];
                let mut n = 0.0;
                for y in band * H / 5 + 24..(band + 1) * H / 5 - 24 {
                    for x in 24..W - 24 {
                        let p = rgb.get_pixel(x, y).0;
                        for k in 0..3 {
                            m[k] += f64::from(p[k]);
                        }
                        n += 1.0;
                    }
                }
                let m = m.map(|v| v / n);
                println!(
                    "v{version} decode band {band}: linear RGB {:.5} {:.5} {:.5} (R/G {:.3}, B/G {:.3})",
                    m[0],
                    m[1],
                    m[2],
                    m[0] / m[1],
                    m[2] / m[1]
                );
            }
        }
        for (row, changes) in [
            ("defaults", json!({})),
            (
                "shadows +100 / blacks +30",
                json!({"shadows": 100, "blacks": 30}),
            ),
        ] {
            let bands = black_bands(&render_lab(
                &context,
                &slot,
                &chart,
                &with_changes(&base, &changes),
            ));
            let reference = bands[4].1;
            if print {
                println!(
                    "v{version} {row}, reference band: a* {:+.2} b* {:+.2}",
                    bands[4].0[0], bands[4].0[1]
                );
            }
            for (i, ([a, b], ratio)) in bands.iter().take(4).enumerate() {
                let line = format!(
                    "v{version} {row}, band {:.1} %: a* {a:+.2} b* {b:+.2}, chroma/luma band {ratio:.2} (reference {reference:.2}, {:.2}x)",
                    100.0 * BLACK_BANDS[i],
                    ratio / reference
                );
                if print {
                    println!("{line}");
                }
                if version != rawtonic_engine::image_processing::RENDER_VERSION {
                    continue;
                }
                for (metric, value, limit) in [
                    ("a*", a.abs(), 1.5),
                    ("b*", b.abs(), 1.5),
                    ("chroma band", ratio / reference, 1.3),
                ] {
                    let known = BLACK_KNOWN
                        .iter()
                        .find(|k| k.1 == row && k.2 == i && k.3 == metric);
                    match known {
                        Some(_) if value < limit => failures.push(format!(
                            "{line}: {metric} passes now, drop its line in BLACK_KNOWN"
                        )),
                        Some(k) if value > k.4 * 1.05 + 0.1 * limit => failures.push(format!(
                            "{line}: {metric} {value:.2} worse than recorded {:.2} ({})",
                            k.4, k.0
                        )),
                        None if value >= limit => {
                            failures.push(format!("{line}: {metric} {value:.2} >= {limit}"))
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    // The wider window (renderVersion 26) must leave a bright subject beside
    // deep shadow as 25 had it, and add no rim on either side: the mean
    // colour of the 160 px next to the edge on the bright side, and on each
    // side a 16 px strip next to the edge relative to the same side's far
    // part (200-360 px out), move from 25 to 26 by less than 0.5 (CIELAB,
    // each of L*, a*, b*). The dark side's level itself changes (the fix).
    let renders = [25, rawtonic_engine::image_processing::RENDER_VERSION].map(|version| {
        let base = with_changes(&new_edit(), &json!({ "renderVersion": version }));
        let chart = gate_chart(
            format!("black edge, renderVersion {version}"),
            Kind::Patches,
            black_edge_chart(&base, 22),
            0xB1AE_0000 + version,
        );
        [json!({}), json!({"shadows": 100, "blacks": 30})]
            .map(|changes| render_lab(&context, &slot, &chart, &with_changes(&base, &changes)))
    });
    for (i, row) in ["defaults", "shadows +100 / blacks +30"].iter().enumerate() {
        let (old, new) = (&renders[0][i], &renders[1][i]);
        let bright = mean_lab_shift(old, new, W / 2 - 160..W / 2 - 4);
        // Each version's own rim: a strip next to the edge less the same
        // side's far part (the scene is flat on each side).
        let own_rim = |image: &LabImage, near: std::ops::Range<u32>, far: std::ops::Range<u32>| {
            let (n, f) = (mean_lab(image, near), mean_lab(image, far));
            [0, 1, 2].map(|k| n[k] - f[k])
        };
        let sides = [
            ("bright", W / 2 - 20..W / 2 - 4, W / 2 - 360..W / 2 - 200),
            ("dark", W / 2 + 4..W / 2 + 20, W / 2 + 200..W / 2 + 360),
        ];
        if print {
            println!("edge {row}: 26 - 25 bright side {bright:+.3?}");
        }
        if bright.iter().any(|d| d.abs() >= 0.5) {
            failures.push(format!("edge {row}: bright side moved {bright:.3?}"));
        }
        for (side, near, far) in sides {
            let (r25, r26) = (
                own_rim(old, near.clone(), far.clone()),
                own_rim(new, near, far),
            );
            if print {
                println!("edge {row}: {side} rim (strip - far) 25 {r25:+.3?} 26 {r26:+.3?}");
            }
            if (0..3).any(|k| r26[k].abs() > r25[k].abs().max(0.5) + 0.2) {
                failures.push(format!(
                    "edge {row}: {side} rim {r26:.3?} beyond 25's {r25:.3?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// `ARTEFACT_GATE_SHARD=I/N` (`scripts/artefact_gate.sh I/N`, CI): the gate
/// measures every N-th chart of `charts()` from the I-th (1-based), so N jobs
/// together measure every chart once. Unset: every chart.
fn chart_shard(value: Option<&str>) -> (usize, usize) {
    let Some(value) = value else { return (1, 1) };
    value
        .split_once('/')
        .and_then(|(i, n)| Some((i.parse().ok()?, n.parse().ok()?)))
        .filter(|&(i, n)| 1 <= i && i <= n)
        .unwrap_or_else(|| panic!("ARTEFACT_GATE_SHARD={value}: want I/N with 1 <= I <= N"))
}

fn in_shard(chart: usize, (i, n): (usize, usize)) -> bool {
    chart % n == i - 1
}

#[test]
fn artefact_shards_measure_every_chart_once() {
    assert_eq!(chart_shard(None), (1, 1));
    assert_eq!(chart_shard(Some("2/6")), (2, 6));
    for bad in ["", "3", "0/6", "7/6", "1/0"] {
        assert!(
            std::panic::catch_unwind(|| chart_shard(Some(bad))).is_err(),
            "{bad:?} must not name a shard"
        );
    }
    for n in 1..=8 {
        for chart in 0..60 {
            let shards = (1..=n).filter(|&i| in_shard(chart, (i, n))).count();
            assert_eq!(shards, 1, "chart {chart} of {n} shards");
        }
    }
}

#[test]
#[ignore = "requires a native GPU; every local operator at strong ordinary settings on generated charts (ARTG1)"]
fn artefact_gate() {
    let started = Instant::now();
    let shard = chart_shard(std::env::var("ARTEFACT_GATE_SHARD").ok().as_deref());
    let context = context();
    let _drain = DrainCompiles;
    rawtonic_engine::edge_fringe::gpu::register(context.device.clone(), context.queue.clone());
    let slot = GpuProcessorSlot::new(None);
    let charts = charts();
    // Luminance NR's edge-preserving pass fades in from a measured noise of
    // 0.005 to 0.008 (shader `LUMA_NR_EDGE_NOISE`): the noisy charts must
    // switch it on, one of them fully, or the NR rows would not cover it.
    let noisy = ["flat patches", NARROW_BARS_CHART, BEYOND_BLUE_CHART].map(|name| {
        let chart = charts.iter().find(|c| c.name == name).unwrap();
        assert!(
            chart.noise > 0.005,
            "{name}: noise level {} leaves Luminance NR's edge pass off",
            chart.noise
        );
        chart.noise
    });
    assert!(
        noisy.iter().any(|n| *n >= 0.008),
        "no chart turns Luminance NR's edge pass fully on: {noisy:?}"
    );
    // And the rows that raise it must reach the shader with it on.
    for (name, changes) in grid()
        .iter()
        .filter(|(n, _)| n.starts_with("lumaNoiseReduction"))
    {
        let prepared =
            get_all_adjustments_from_json(&with_changes(&new_edit(), changes), true, None);
        assert!(
            prepared.global.luma_noise_reduction > 0.0,
            "{name}: Luminance NR off"
        );
    }
    let base = new_edit();
    let rows = grid();
    // Only the rows whose names contain one of these (comma-separated).
    let filter = std::env::var("ARTEFACT_GATE_ROWS").ok();
    // A folder for the step charts' profiles (CSV), for looking at a cell.
    let dump_dir = std::env::var("ARTEFACT_GATE_DUMP").ok();
    // A folder for what tone version 30's correction reads (`dump_hlsh`).
    let hlsh_dump = std::env::var("ARTEFACT_GATE_HLSH").ok();

    if let Some(f) = &filter {
        assert!(
            rows.iter()
                .any(|(name, _)| f.split(',').any(|f| name.contains(f))),
            "ARTEFACT_GATE_ROWS={f} names no row"
        );
    }
    let mut failures = Vec::new();
    let mut expected_seen = Vec::new();
    // Known cells measured, and whether they still fail.
    let mut measured_known: BTreeMap<(String, String, &'static str, String), bool> =
        BTreeMap::new();
    let mut table = Vec::new();
    let mine: Vec<&GateChart> = charts
        .iter()
        .enumerate()
        .filter(|&(i, _)| in_shard(i, shard))
        .map(|(_, chart)| chart)
        .collect();
    for &chart in &mine {
        let defaults = render_lab(&context, &slot, chart, &base);
        let bare_render = render_lab(&context, &slot, chart, &bare());
        // The defaults' own row is measured against the bare chart with the
        // default sharpening (whose overshoot is measured in its own row at
        // the local-contrast limit): what the noise reduction and the
        // edge-fringe pass add.
        // The noise-free twin, bare (the plaster's texture reference).
        let clean_render = chart.clean.as_ref().map(|image| {
            let twin = GateChart {
                name: chart.name.clone(),
                kind: chart.kind,
                image: image.clone(),
                fringed: image.clone(),
                clean: None,
                scene: None,
                wall_blotch: false,
                hash: chart.hash ^ 0xC1EA_0000,
                key: chart.key,
                airlight: chart.airlight,
                noise: chart.noise,
                block_noise: chart.block_noise,
                segments: chart.segments,
            };
            render_lab(&context, &slot, &twin, &bare())
        });
        // The defaults without the edge-fringe pass (the Defringe rows'
        // reference), rendered when first needed.
        let mut without_fringe: Option<LabImage> = None;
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
            let (op, reference) = if name == RAW_DECODE_ROW && chart.kind == Kind::Speckle {
                // The decode alone: bare, 2 EV down so the flats lie in
                // the output range (at the default they render near white).
                part = render_lab(
                    &context,
                    &slot,
                    chart,
                    &with_changes(&bare(), &json!({"exposure": -2.0})),
                );
                (&part, &part)
            } else if name == RAW_DECODE_ROW {
                let Some(scene) = chart.scene.as_ref().filter(|_| chart.kind == Kind::Steps) else {
                    continue;
                };
                let twin = GateChart {
                    name: chart.name.clone(),
                    kind: chart.kind,
                    image: scene.clone(),
                    fringed: scene.clone(),
                    clean: None,
                    scene: None,
                    wall_blotch: false,
                    hash: chart.hash ^ 0x5CE0_0000,
                    key: chart.key,
                    airlight: chart.airlight,
                    noise: chart.noise,
                    block_noise: chart.block_noise,
                    segments: chart.segments,
                };
                part = render_lab(&context, &slot, &twin, &bare());
                (&bare_render, &part)
            } else if name == "defaults" {
                (&defaults, &sharpened_bare)
            } else if name.starts_with(DEFAULTS_PART) {
                part = render_lab(&context, &slot, chart, &with_changes(&bare(), changes));
                (&part, &bare_render)
            } else if changes.get(rawtonic_engine::edge_fringe::VERSION_KEY) == Some(&json!(0)) {
                let unfringed = without_fringe.get_or_insert_with(|| {
                    let recipe = json!({ (rawtonic_engine::edge_fringe::VERSION_KEY): 0 });
                    render_lab(&context, &slot, chart, &with_changes(&base, &recipe))
                });
                part = render_lab(&context, &slot, chart, &with_changes(&base, changes));
                (&part, &*unfringed)
            } else {
                (
                    &render_lab(&context, &slot, chart, &with_changes(&base, changes)),
                    &defaults,
                )
            };
            // The tools the grid claims to cover must reach their target.
            if let Some(problem) = reach_problem(name, chart, op, reference) {
                failures.push(problem);
            }
            if let Some(dir) = hlsh_dump.as_deref()
                && chart.kind == Kind::Steps
                && hlsh_row(changes)
            {
                dump_hlsh(dir, &context, &slot, chart, &base, name, changes, &defaults);
            }
            // A mask layer changes the photo locally by design: only its
            // gradient's smoothness is an artefact.
            let mask_row = changes.get("masks").is_some();
            let dump = dump_dir.as_deref().map(|dir| (dir, name.as_str()));
            // Every measured place is judged on its own: a known failure's
            // allowance holds only where it was recorded.
            for cell in measure(chart, name, op, reference, clean_render.as_ref(), dump) {
                if mask_row && cell.metric != "band" {
                    continue;
                }
                let limit = limit(name, &chart.name, cell.metric);
                let fails = cell.value > limit;
                let expected = expected(name, &chart.name, cell.metric, &cell.place);
                if expected.is_some() {
                    measured_known.insert(
                        (
                            name.clone(),
                            chart.name.clone(),
                            cell.metric,
                            cell.place.clone(),
                        ),
                        fails,
                    );
                }
                let line = format!(
                    "{name} | {} | {} {:.3} (limit {limit}) at {} — {}",
                    chart.name, cell.metric, cell.value, cell.place, cell.detail
                );
                match (fails, expected) {
                    (true, Some(e)) if cell.value <= e.value + slack(cell.metric, e.value) => {
                        expected_seen.push(format!("[{}] {line}", e.task))
                    }
                    (true, Some(e)) => failures.push(format!(
                        "worse than the known failure [{}] (recorded {:.3}): {line}",
                        e.task, e.value
                    )),
                    (true, None) => failures.push(line.clone()),
                    (false, _) => {}
                }
                table.push(json!({
                    "recipe": name, "chart": chart.name, "metric": cell.metric,
                    "value": cell.value, "limit": limit,
                    "fails": fails, "expected": expected.map(|e| e.task.clone()),
                    "place": cell.place, "detail": cell.detail,
                }));
            }
        }
    }
    for e in known_failures() {
        // Another shard's chart is that shard's to check; a name no chart has
        // fails in every shard.
        if charts.iter().any(|c| c.name == e.chart) && !mine.iter().any(|c| c.name == e.chart) {
            continue;
        }
        let key = (
            e.row.clone(),
            e.chart.clone(),
            e.metric.as_str(),
            e.place.clone(),
        );
        let selected = filter
            .as_ref()
            .is_none_or(|f| f.split(',').any(|f| e.row.contains(f)));
        if selected && !measured_known.contains_key(&key) {
            failures.push(format!(
                "known failure [{}] {} | {} | {} at {} was not measured (renamed, or no longer emitted): fix its line in tests/data/artefact_gate_known.tsv",
                e.task, e.row, e.chart, e.metric, e.place
            ));
        }
        if measured_known.get(&key) == Some(&false) {
            failures.push(format!(
                "known failure [{}] {} | {} | {} at {} passes now: drop its line in tests/data/artefact_gate_known.tsv",
                e.task, e.row, e.chart, e.metric, e.place
            ));
        }
    }
    println!(
        "artefact gate: {} cells of {} charts in {:.1} s",
        table.len(),
        mine.len(),
        started.elapsed().as_secs_f64()
    );
    println!(
        "artefact gate shard {}/{} of {} charts: {}",
        shard.0,
        shard.1,
        charts.len(),
        mine.iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    );
    if let Ok(path) = std::env::var("ARTEFACT_GATE_OUT") {
        let text = serde_json::to_string_pretty(&json!({
            "versions": versions(), "thresholds": THRESHOLDS.iter().map(|(m, t)| json!([m, t])).collect::<Vec<_>>(),
            "adapter": adapter_name(), "cells": table,
        }))
        .unwrap();
        write_new(std::path::Path::new(&path), text.as_bytes());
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

// ---- custom white balance at low Kelvin (no GPU) ----------------------------

/// VAUD1's fourth class (task WBLK1): a custom white balance at low Kelvin
/// with a tint must render the neutral axis smoothly. Grid: 2000–3000 K in
/// 50 K steps × Tint −60…+60 in steps of 2, on the A/D65 calibrations of
/// four cameras (`camera_matrices::corrected_color_matrix`), through the
/// decode's own steps (`white_balance_multipliers`, then `image_color_at`):
/// a grey shot under 2500 K light (the camera's neutral there), at scene
/// level 0.18, rendered at each grid point.
const WB_CAMERAS: [(&str, &str); 4] = [
    ("SONY", "ILCE-7M4"),
    ("NIKON CORPORATION", "NIKON Z 6"),
    ("Canon", "Canon EOS M200"),
    ("FUJIFILM", "GFX100 II"),
];
/// Limits: a step between neighbouring grid points beyond twice its line's
/// median step (ΔE76); a turn of b*
/// against rising Kelvin or of a* against rising Tint; grid points without
/// a balance (no multipliers, or a non-finite colour: the app falls back).
const WB_LIMITS: [(&str, f64); 3] = [("wb_jump", 2.0), ("wb_turn", 0.5), ("wb_fallback", 0.0)];

/// The grey's colour at each grid point (None: no balance).
fn wb_grid(make: &str, model: &str) -> Vec<Vec<Option<[f64; 3]>>> {
    use rawtonic_rawdecode::color_calibration::{WhiteLimits, white_balance_multipliers};
    use rawtonic_rawdecode::raw_processing::{BalanceOverride, image_color_at};
    // New edits solve Kelvin with limits (`renderVersion` 23, WBLK1).
    let limits = WhiteLimits::DngSdk;
    let calibrations = rawtonic_rawdecode::camera_matrices::corrected_color_matrix(make, model)
        .unwrap_or_else(|| panic!("{make} {model}: no calibrations"));
    let solve = |temperature, tint| {
        white_balance_multipliers(&calibrations, None, temperature, tint, 1.0, limits)
    };
    wb_grid_of(&solve, &|wb, balanced| {
        let colour = image_color_at(&calibrations, false, BalanceOverride { wb, limits })?;
        Some(
            colour
                .camera_to_srgb
                .map(|row| (0..3).map(|c| f64::from(row[c]) * balanced[c]).sum::<f64>() as f32),
        )
    })
}

/// The grid of `wb_grid` for any solve (Temp and Tint → multipliers) and
/// render (multipliers and the white-balanced grey → linear sRGB): a grey
/// shot under 2500 K light (the solve's neutral there) at scene level 0.18.
fn wb_grid_of(
    solve: &dyn Fn(f64, f64) -> Option<[f32; 4]>,
    render: &dyn Fn([f32; 4], [f64; 3]) -> Option<[f32; 3]>,
) -> Vec<Vec<Option<[f64; 3]>>> {
    let shot = solve(2500.0, 0.0).expect("2500 K");
    // The camera's response to a grey under that light.
    let grey = [0, 1, 2].map(|c| 0.18 / f64::from(shot[c]));
    (0..=20)
        .map(|t| {
            (0..=60)
                .map(|i| {
                    let (temperature, tint) = (2000.0 + 50.0 * t as f64, -60.0 + 2.0 * i as f64);
                    let wb = solve(temperature, tint)?;
                    let balanced = [0, 1, 2].map(|c| grey[c] * f64::from(wb[c]));
                    let lab = linear_to_lab(render(wb, balanced)?);
                    lab.iter().all(|v| v.is_finite()).then_some(lab)
                })
                .collect()
        })
        .collect()
}

/// WBLK1 r3 (task WBLK2): a camera profile whose one matrix is unlike the
/// camera's own at low Kelvin (each camera's D65 calibration as a
/// matrix-only profile; Codex found it on an EOS R5): rendered through the
/// profile (`camera_profile::rendering`) at the balance a recipe of
/// `renderVersion` 24 solves with the profile's own matrix. Chart names
/// "<model> + D65-only profile". The EOS R5's A/D65 matrices are the
/// decoder's (as in rawdecode's `kelvin_white_balance` test), the Z 6's
/// `camera_matrices::corrected_color_matrix`.
const R5_A: [f32; 9] = [
    1.16, -0.6048, 0.0405, -0.3331, 1.0643, 0.3113, -0.0007, 0.0513, 0.6109,
];
const R5_D65: [f32; 9] = [
    0.9766, -0.2953, -0.1254, -0.4276, 1.2116, 0.2433, -0.0437, 0.1336, 0.5131,
];

/// The chart name of a D65-only profile chart.
fn wb_profile_chart(camera: &str) -> String {
    format!("{camera} + D65-only profile")
}

fn wb_profile_cameras() -> Vec<(
    &'static str,
    std::collections::HashMap<rawler::imgop::xyz::Illuminant, Vec<f32>>,
)> {
    use rawler::imgop::xyz::Illuminant;
    vec![
        (
            "Canon EOS R5",
            std::collections::HashMap::from([
                (Illuminant::A, R5_A.to_vec()),
                (Illuminant::D65, R5_D65.to_vec()),
            ]),
        ),
        (
            "NIKON Z 6",
            rawtonic_rawdecode::camera_matrices::corrected_color_matrix(
                "NIKON CORPORATION",
                "NIKON Z 6",
            )
            .expect("Z 6 calibrations"),
        ),
    ]
}

/// The grid of `wb_grid` through a D65-only profile of the camera's own
/// D65 matrix; `profile_matrices`: the profile's matrix solves the balance
/// (`renderVersion` 24), else the camera's (23).
fn wb_profile_grid(
    calibrations: &std::collections::HashMap<rawler::imgop::xyz::Illuminant, Vec<f32>>,
    profile_matrices: bool,
) -> Vec<Vec<Option<[f64; 3]>>> {
    use rawler::imgop::xyz::Illuminant;
    use rawtonic_engine::camera_profile::{KelvinSolve, Profile, kelvin_matrices, rendering_with};
    use rawtonic_rawdecode::color_calibration::{WhiteLimits, white_balance_multipliers};
    use rawtonic_rawdecode::raw_processing::{BalanceOverride, image_color_at};
    let limits = WhiteLimits::DngSdk;
    let d65 = &calibrations[&Illuminant::D65];
    let profile = Profile {
        illuminants: (21, 0),
        color_matrix: [
            Some(std::array::from_fn(|r| {
                std::array::from_fn(|c| f64::from(d65[r * 3 + c]))
            })),
            None,
        ],
        ..Default::default()
    };
    let own = kelvin_matrices(&profile).expect("profile matrices");
    let solve = |temperature, tint| {
        if profile_matrices {
            own.multipliers(None, temperature, tint, 1.0, limits)
        } else {
            white_balance_multipliers(calibrations, None, temperature, tint, 1.0, limits)
        }
    };
    wb_grid_of(&solve, &|wb, balanced| {
        let colour = image_color_at(calibrations, false, BalanceOverride { wb, limits })?;
        let solve = KelvinSolve {
            limits,
            profile_matrices,
        };
        let to_profile = rendering_with(&profile, &colour, solve).ok()?.matrix;
        let decoded = colour
            .camera_to_srgb
            .map(|row| (0..3).map(|c| f64::from(row[c]) * balanced[c]).sum::<f64>());
        Some(
            to_profile
                .map(|row| (0..3).map(|c| f64::from(row[c]) * decoded[c]).sum::<f64>() as f32),
        )
    })
}

/// One cell per grid point and step: `wb_fallback` (1 where the point has
/// no balance), and for each step to the next Kelvin and the next Tint
/// `wb_jump` (ΔE76 beyond twice the median step along that Kelvin or Tint
/// line: at 2000 K one 50 K step moves a grey by about 2 ΔE, which is the
/// scale, not a jump) and `wb_turn` (b* or a* falling back).
fn wb_cells(grid: &[Vec<Option<[f64; 3]>>]) -> Vec<Cell> {
    let label = |t: usize, i: usize| format!("{} K / {:+}", 2000 + 50 * t, -60 + 2 * i as i32);
    let step = |t: usize, i: usize, kelvin: bool| -> Option<f64> {
        let p = grid.get(t)?.get(i).copied().flatten()?;
        let q = if kelvin {
            grid.get(t + 1)?.get(i).copied().flatten()?
        } else {
            grid[t].get(i + 1).copied().flatten()?
        };
        Some(delta_e(p, q))
    };
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(0.0)
    };
    let (rows, columns) = (grid.len(), grid[0].len());
    // Per Tint column the median Kelvin step, per Kelvin row the median Tint step.
    let kelvin_median: Vec<f64> = (0..columns)
        .map(|i| median((0..rows).filter_map(|t| step(t, i, true)).collect()))
        .collect();
    let tint_median: Vec<f64> = (0..rows)
        .map(|t| median((0..columns).filter_map(|i| step(t, i, false)).collect()))
        .collect();
    let mut out = Vec::new();
    for (t, row) in grid.iter().enumerate() {
        for (i, point) in row.iter().enumerate() {
            out.push(Cell {
                metric: "wb_fallback",
                place: label(t, i),
                value: if point.is_none() { 1.0 } else { 0.0 },
                detail: String::new(),
            });
            let Some(p) = point else { continue };
            // Rising Kelvin warms the render (b* up), rising Tint makes it
            // more magenta (a* up).
            for (kelvin, axis, name, typical) in [
                (true, 2, "Kelvin", kelvin_median[i]),
                (false, 1, "Tint", tint_median[t]),
            ] {
                let Some(d) = step(t, i, kelvin) else {
                    continue;
                };
                let q = if kelvin { grid[t + 1][i] } else { row[i + 1] }.unwrap();
                let place = format!("{} → next {name}", label(t, i));
                out.push(Cell {
                    metric: "wb_jump",
                    place: place.clone(),
                    value: d - 2.0 * typical,
                    detail: format!("ΔE {d:.2}, median step {typical:.2}"),
                });
                out.push(Cell {
                    metric: "wb_turn",
                    place,
                    value: p[axis] - q[axis],
                    detail: String::new(),
                });
            }
        }
    }
    out
}

/// Prints, for each D65-only profile chart, the gate's failing cells by
/// metric (count, worst) with the balance solved by the camera's matrices
/// (`renderVersion` 23) and by the profile's own (24), and the grey's worst
/// distance from neutral (a*, b* at the 2500 K point's own balance is 0 by
/// construction, so the cast is read off each grid point's rendered
/// neutral: the white the solve balances, rendered). WBLK2 evidence.
#[test]
#[ignore = "tool: WBLK2 before/after of the profile charts"]
fn print_profile_wb_grid_before_after() {
    use rawtonic_engine::camera_profile::{KelvinSolve, Profile, kelvin_matrices, rendering_with};
    use rawtonic_rawdecode::color_calibration::{WhiteLimits, white_balance_multipliers};
    use rawtonic_rawdecode::raw_processing::{BalanceOverride, image_color_at};
    for (name, calibrations) in wb_profile_cameras() {
        for profile_matrices in [false, true] {
            let cells = wb_cells(&wb_profile_grid(&calibrations, profile_matrices));
            let mut line = format!(
                "{name} + D65-only profile, {} matrices:",
                if profile_matrices {
                    "profile"
                } else {
                    "camera"
                }
            );
            for (metric, limit) in WB_LIMITS {
                let failing: Vec<f64> = cells
                    .iter()
                    .filter(|c| c.metric == metric && c.value > limit)
                    .map(|c| c.value)
                    .collect();
                let worst = failing.iter().copied().fold(0.0, f64::max);
                line += &format!(" {metric} {} (worst {worst:.2})", failing.len());
            }
            // The solved neutral rendered: how far from grey (max |a*|, |b*|).
            let d65 = &calibrations[&rawler::imgop::xyz::Illuminant::D65];
            let profile = Profile {
                illuminants: (21, 0),
                color_matrix: [
                    Some(std::array::from_fn(|r| {
                        std::array::from_fn(|c| f64::from(d65[r * 3 + c]))
                    })),
                    None,
                ],
                ..Default::default()
            };
            let own = kelvin_matrices(&profile).unwrap();
            let limits = WhiteLimits::DngSdk;
            let (mut cast, mut dropped) = (0.0f64, 0);
            for t in (2000..=3000).step_by(50) {
                for tint in (-60..=150).step_by(2) {
                    let (t, tint) = (f64::from(t), f64::from(tint));
                    let wb = if profile_matrices {
                        own.multipliers(None, t, tint, 1.0, limits)
                    } else {
                        white_balance_multipliers(&calibrations, None, t, tint, 1.0, limits)
                    };
                    let Some(wb) = wb else {
                        dropped += 1;
                        continue;
                    };
                    let Some(colour) =
                        image_color_at(&calibrations, false, BalanceOverride { wb, limits })
                    else {
                        dropped += 1;
                        continue;
                    };
                    let solve = KelvinSolve {
                        limits,
                        profile_matrices,
                    };
                    let Ok(r) = rendering_with(&profile, &colour, solve) else {
                        dropped += 1;
                        continue;
                    };
                    let white = r.matrix.map(|row| 0.18 * row.iter().sum::<f32>());
                    let lab = linear_to_lab(white);
                    cast = cast.max(lab[1].abs()).max(lab[2].abs());
                }
            }
            println!(
                "{line}; neutral 2000–3000 K × Tint −60…+150: worst |a*|,|b*| {cast:.2}, profile dropped at {dropped} points"
            );
        }
    }
}

#[test]
fn custom_white_balance_is_smooth_at_low_kelvin() {
    let mut failures = Vec::new();
    let mut known_seen = 0;
    let charts = WB_CAMERAS
        .iter()
        .map(|(make, model)| (model.to_string(), wb_grid(make, model)))
        .chain(
            wb_profile_cameras()
                .into_iter()
                .map(|(name, calibrations)| {
                    (wb_profile_chart(name), wb_profile_grid(&calibrations, true))
                }),
        );
    for (model, grid) in charts {
        for cell in wb_cells(&grid) {
            let limit = WB_LIMITS.iter().find(|(m, _)| *m == cell.metric).unwrap().1;
            let known = known_wb_failures()
                .iter()
                .find(|e| e.chart == model && e.metric == cell.metric && e.place == cell.place);
            let line = format!(
                "{model} | {} | {} | {:.3} (limit {limit})",
                cell.metric, cell.place, cell.value
            );
            // `WB_GRID_PRINT=1` prints the failing cells as lines of the
            // known-failures file (task WBLK1).
            if cell.value > limit && std::env::var("WB_GRID_PRINT").is_ok() {
                println!(
                    "WBLK1\t\t{model}\t{}\t{}\t{:.3}",
                    cell.metric, cell.place, cell.value
                );
            }
            match (cell.value > limit, known) {
                (true, Some(e)) if cell.value <= e.value + 0.05 * e.value.abs() + 0.1 * limit => {
                    known_seen += 1
                }
                (true, Some(e)) => failures.push(format!(
                    "worse than the known failure [{}] (recorded {:.3}): {line}",
                    e.task, e.value
                )),
                (true, None) => failures.push(line),
                (false, Some(e)) => failures.push(format!(
                    "known failure [{}] passes now: drop its line in tests/data/artefact_gate_wb_known.tsv: {line}",
                    e.task
                )),
                (false, None) => {}
            }
        }
    }
    println!("{known_seen} known failures as recorded");
    assert!(
        failures.is_empty(),
        "custom white balance at low Kelvin ({} cells):\n{}",
        failures.len(),
        failures
            .iter()
            .take(60)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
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
    rim_cells("t", &STEPS, &clean, &[0.0; W as usize], &clean, &mut cells);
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
    rim_cells("t", &STEPS, &toned, &[0.0; W as usize], &soft, &mut cells);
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
    rim_cells("t", &STEPS, &rimmed, &[0.0; W as usize], &clean, &mut cells);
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
    rim_cells(
        "t",
        &STEPS,
        &outlined,
        &[0.0; W as usize],
        &clean,
        &mut cells,
    );
    let rim = worst(&cells, "rim");
    assert!(
        rim.place.contains("252-276") && (rim.value - 2.5).abs() < 1e-9,
        "{rim:?}"
    );

    // What the reference already has is not charged to the edit.
    let mut cells = Vec::new();
    rim_cells(
        "t",
        &STEPS,
        &rimmed,
        &[0.0; W as usize],
        &rimmed,
        &mut cells,
    );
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
    rim_cells(
        "t",
        &STEPS,
        &fringed,
        &[0.0; W as usize],
        &plain,
        &mut cells,
    );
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
        let cell = worst(&cells, metric);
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
    let mut seen = std::collections::HashSet::new();
    for e in known_failures() {
        assert!(rows.contains(&e.row), "{}: no row {}", e.task, e.row);
        assert!(
            THRESHOLDS.iter().any(|(m, _)| *m == e.metric),
            "{}: no metric {}",
            e.task,
            e.metric
        );
        assert!(
            e.value > limit(&e.row, &e.chart, &e.metric),
            "{}: {} {} {} {} {} is no failure",
            e.task,
            e.row,
            e.chart,
            e.metric,
            e.place,
            e.value
        );
        assert!(
            seen.insert((&e.row, &e.chart, &e.metric, &e.place)),
            "{} {} {} {} is listed twice",
            e.row,
            e.chart,
            e.metric,
            e.place
        );
    }
    let profile_charts: Vec<String> = wb_profile_cameras()
        .into_iter()
        .map(|(name, _)| wb_profile_chart(name))
        .collect();
    for e in known_wb_failures() {
        assert!(
            WB_CAMERAS.iter().any(|(_, m)| *m == e.chart) || profile_charts.contains(&e.chart),
            "no camera {}",
            e.chart
        );
        assert!(
            WB_LIMITS.iter().any(|(m, _)| *m == e.metric),
            "no metric {}",
            e.metric
        );
    }
}

#[test]
fn a_quantized_mask_feather_trips_the_banding_check() {
    // The linear mask row's own coverage (gradientVersion 2, generated as
    // the app does), lifting a ramp by up to 20 L*: as generated it passes;
    // quantized to 12 levels it bands.
    let recipe = grid()
        .into_iter()
        .find(|(n, _)| n.starts_with("linear mask"))
        .map(|(_, changes)| with_changes(&new_edit(), &changes))
        .unwrap();
    let mask = masks_for(&recipe).pop().unwrap();
    let y = GRADIENT_BANDS[0].rows.start;
    let coverage: Vec<f64> = match mask.wide() {
        Some(wide) => (0..W)
            .map(|x| f64::from(wide[(y * W + x) as usize]) / 65535.0)
            .collect(),
        None => (0..W)
            .map(|x| f64::from(mask.get_pixel(x, y).0[0]) / 255.0)
            .collect(),
    };
    assert!(
        coverage[100] < 0.01 && coverage[1500] > 0.99,
        "the feather crosses the strip"
    );
    let ramp = |x: u32| 30.0 + 0.02 * x as f64;
    let reference = flat_profile(ramp);
    let smooth = flat_profile(|x| ramp(x) + 20.0 * coverage[x as usize]);
    let stepped = flat_profile(|x| ramp(x) + 20.0 * (coverage[x as usize] * 12.0).round() / 12.0);
    for (profile, fails) in [(&smooth, false), (&stepped, true)] {
        let mut cells = Vec::new();
        gradient_cells("t", true, profile, &reference, &mut cells);
        let band = worst(&cells, "band");
        assert_eq!(band.value > threshold("band"), fails, "{band:?}");
    }
}

#[test]
fn mask_rows_use_the_new_gradient_falloff() {
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src/utils/maskUtils.ts"
    ))
    .expect("src/utils/maskUtils.ts");
    let declared = source
        .lines()
        .find_map(|l| l.strip_prefix("export const GRADIENT_VERSION = "))
        .and_then(|v| v.trim_end_matches(';').trim().parse::<u32>().ok())
        .expect("GRADIENT_VERSION in maskUtils.ts");
    assert_eq!(
        declared, GRADIENT_VERSION,
        "new gradients' falloff changed: update the gate"
    );
    for (name, changes) in grid() {
        if let Some(layers) = changes.get("masks") {
            let version = &layers[0]["subMasks"][0]["parameters"]["gradientVersion"];
            assert_eq!(version, &json!(GRADIENT_VERSION), "{name}");
        }
    }
}

#[test]
fn glow_metric_sees_a_pink_core_inside_a_grey_ring() {
    // Cell (unclipped, 0.5x): orange outside, grey from 25 to 40 px, pink
    // inside; every other cell orange throughout.
    let orange = [60.0, 30.0, 50.0];
    let (cx, cy) = (GLOW_CELL.0 / 2, GLOW_CELL.1 / 2);
    let lab = LabImage(
        (0..H)
            .flat_map(|y| (0..W).map(move |x| (x, y)))
            .map(|(x, y)| {
                if x >= GLOW_CELL.0 || y >= GLOW_CELL.1 {
                    return orange;
                }
                let r = ((x as f64 - cx as f64).powi(2) + (y as f64 - cy as f64).powi(2)).sqrt();
                if r < 25.0 {
                    [80.0, 40.0, -5.0]
                } else if r < 40.0 {
                    [70.0, 1.0, 1.0]
                } else {
                    orange
                }
            })
            .collect(),
    );
    let input = DynamicImage::ImageRgb32F(ImageBuffer::from_pixel(
        W,
        H,
        image::Rgb(GLOW_COLOUR.map(|c| 0.3 * c)),
    ));
    let mut cells = Vec::new();
    glow_cells(&lab, &input, &GLOW_CLIPS, &mut cells);
    let pink = &cells[0];
    assert!(pink.value > 45.0, "{pink:?}");
    assert!(cells[1..].iter().all(|c| c.value.abs() < 1e-9), "{cells:?}");
}

/// Rec. 709 luminance of a linear sRGB pixel.
fn luminance_of(px: &[f32]) -> f64 {
    0.2126 * px[0] as f64 + 0.7152 * px[1] as f64 + 0.0722 * px[2] as f64
}

/// CIE L* of a luminance (white 1).
fn lightness(y: f64) -> f64 {
    let t = y.max(0.0);
    if t > 216.0 / 24389.0 {
        116.0 * t.cbrt() - 16.0
    } else {
        t * 24389.0 / 27.0
    }
}

/// The luminance change the edge-fringe pass makes on each chart, for
/// `fringeVersion` 6 and the current version (task FRG7): of the changed
/// pixels, the mean and 1st percentile of Y after / Y before; of 16 × 16
/// blocks, the largest L* change of the block mean after Exposure +2
/// (Y × 4, clipped at 1) — the dark bands the gate's Exposure +2 rows show.
#[test]
#[ignore = "tool: FRG7 luminance change of the edge-fringe pass per version"]
fn print_edge_fringe_luminance_change() {
    let context = context();
    rawtonic_engine::edge_fringe::gpu::register(context.device.clone(), context.queue.clone());
    let current = rawtonic_engine::edge_fringe::VERSION;
    for chart in charts() {
        let Some(input) = chart.image.as_rgb32f() else {
            continue;
        };
        let (w, h) = (input.width() as usize, input.height() as usize);
        let before = input.as_raw();
        let mut line = format!("{:<44}", chart.name);
        for version in [6, current] {
            let out = rawtonic_engine::edge_fringe::apply_for_recipe(
                std::borrow::Cow::Borrowed(&chart.image),
                &json!({ (rawtonic_engine::edge_fringe::VERSION_KEY): version }),
                1.0,
            )
            .expect("the edge-fringe pass")
            .into_owned();
            let after = out.as_rgb32f().unwrap().as_raw();
            let mut ratios: Vec<f64> = before
                .as_chunks::<3>()
                .0
                .iter()
                .zip(after.as_chunks::<3>().0)
                .filter(|(a, b)| a != b)
                .map(|(a, b)| {
                    let y0 = luminance_of(a);
                    if y0 > 1e-6 { luminance_of(b) / y0 } else { 1.0 }
                })
                .collect();
            ratios.sort_by(f64::total_cmp);
            let changed = ratios.len();
            let mean = ratios.iter().sum::<f64>() / changed.max(1) as f64;
            let p01 = ratios.get(changed / 100).copied().unwrap_or(1.0);
            let mut worst = 0.0f64;
            for by in 0..h / 16 {
                for bx in 0..w / 16 {
                    let (mut y0, mut y1) = (0.0, 0.0);
                    for y in by * 16..by * 16 + 16 {
                        for x in bx * 16..bx * 16 + 16 {
                            let i = (y * w + x) * 3;
                            y0 += luminance_of(&before[i..i + 3]);
                            y1 += luminance_of(&after[i..i + 3]);
                        }
                    }
                    let d = lightness((4.0 * y1 / 256.0).min(1.0))
                        - lightness((4.0 * y0 / 256.0).min(1.0));
                    if d.abs() > worst.abs() {
                        worst = d;
                    }
                }
            }
            line += &format!(
                " | v{version}: changed {:>5.2} %, Y ratio mean {mean:.4} p1 {p01:.4}, 16 px block at +2 EV {worst:+.2} L*",
                100.0 * changed as f64 / (w * h) as f64
            );
        }
        println!("{line}");
    }
}
