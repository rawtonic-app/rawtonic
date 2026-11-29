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
//! - `glow_hue`: along each warm glow's radius, inwards from a quarter of
//!   the clip level, the largest CIELAB hue departure (degrees) while
//!   C* ≥ 10, beyond the input's own (clipped channels turn the input) — on
//!   the edit's own render (VAUD1/HLW1: warm light must not turn pink on
//!   its way to white).
//!
//! A mask layer's row is measured for banding only (it changes the photo
//! locally by design); the Defringe rows run without the edge-fringe pass
//! (which removes the charts' fringes) against the defaults without it.
//! The test also checks that each Defringe slider takes its own fringe's
//! colour down and that the linear mask's feather crosses the measured rows.
//! A cell fails above its threshold (`THRESHOLDS`: provisional regression
//! limits from just-noticeable-difference and quantization estimates, not
//! a viewing test; the report gives the basis). Known failures are a ratchet
//! per cell (`EXPECTED`): they may not get worse, every other cell keeps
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
const THRESHOLDS: [(&str, f64); 9] = [
    ("rim", 1.0),
    ("outline", 2.0),
    ("blotch", 0.5),
    ("mottle", 0.5),
    ("band", 0.5),
    ("reversal", 0.3),
    ("hue", 2.0),
    ("glow_hue", 10.0),
    ("texture_loss", 0.2),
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

/// Known failures, a ratchet: (task or finding that fixes it, row, chart,
/// metric, its value on main when recorded). Such a cell may fail up to the
/// recorded value (plus `RATCHET_MARGIN`); worse fails, every other cell
/// keeps the normal limit, and a known cell that now passes fails the test
/// too (drop its entry then). The task id names who removes the entry.
/// Recorded 2026-11-28 on main 9c42a0888 (Apple M5 Pro, Metal). HLH1 and
/// BLUE1 are the user reports this gate was built for; CLRIM1, HLW1 and
/// NRTX1 fix VAUD1's three classes (Clarity rims and mottle on narrow bright
/// structures, warm light changing hue on its way to white, texture lost
/// to noise reduction); the
/// `ARTG1-…` ids are the gate's own first findings (notes:
/// benchmark-results/artg1-2026-11-28).
#[rustfmt::skip] // one known cell per line
const EXPECTED: &[(&str, &str, &str, &str, f64)] = &[
    ("ARTG1-BL", "blacks +100", "LED red / cyan wall / blur 1", "rim", 1.968),
    ("ARTG1-BL", "blacks +100", "clipped highlights / blur 1", "rim", 5.645),
    ("ARTG1-BL", "blacks +100", "fringed edges / blur 1", "rim", 2.142),
    ("ARTG1-BL", "blacks +100", "grey steps / blur 1", "rim", 2.726),
    ("ARTG1-BL", "blacks +100", "sign letters / blur 1", "rim", 2.654),
    ("ARTG1-BL", "blacks +50", "LED red / cyan wall / blur 1", "rim", 1.328),
    ("ARTG1-BL", "blacks +50", "clipped highlights / blur 1", "rim", 1.990),
    ("ARTG1-BL", "blacks +50", "fringed edges / blur 1", "rim", 1.666),
    ("ARTG1-BL", "blacks +50", "grey steps / blur 1", "rim", 1.651),
    ("ARTG1-BL", "blacks +50", "sign letters / blur 1", "rim", 1.777),
    ("ARTG1-DHZ", "clarity +50, dehaze +50", "LED blue wall / blur 12", "outline", 2.084),
    ("ARTG1-DHZ", "clarity +50, dehaze +50", "LED blue wall / blur 4", "outline", 2.260),
    ("ARTG1-DHZ", "clarity +50, dehaze +50", "flat patches", "hue", 2.274),
    ("ARTG1-DHZ", "clarity +50, dehaze +50", "raw: LED blue wall / blur 4", "outline", 3.325),
    ("ARTG1-DHZ", "dehaze +100", "LED blue wall / blur 1", "rim", 3.515),
    ("ARTG1-DHZ", "dehaze +100", "clipped highlights / blur 1", "rim", 16.058),
    ("ARTG1-DHZ", "dehaze +100", "clipped highlights / blur 12", "rim", 5.272),
    ("ARTG1-DHZ", "dehaze +100", "clipped highlights / blur 4", "rim", 13.250),
    ("ARTG1-DHZ", "dehaze +100", "flat patches", "hue", 4.616),
    ("ARTG1-DHZ", "dehaze +100", "fringed edges / blur 1", "rim", 10.111),
    ("ARTG1-DHZ", "dehaze +100", "gradients", "band", 0.522),
    ("ARTG1-DHZ", "dehaze +100", "grey steps / blur 1", "rim", 10.750),
    ("ARTG1-DHZ", "dehaze +100", "grey steps / blur 4", "rim", 6.368),
    ("ARTG1-DHZ", "dehaze +100", "narrow bright bars, ISO 6400", "mottle", 1.879),
    ("ARTG1-DHZ", "dehaze +100", "narrow bright bars, ISO 6400", "rim", 8.912),
    ("ARTG1-DHZ", "dehaze +100", "raw: LED blue wall / blur 4", "outline", 4.390),
    ("ARTG1-DHZ", "dehaze +100", "raw: LED blue wall / blur 4", "rim", 3.120),
    ("ARTG1-DHZ", "dehaze +100", "sign letters / blur 1", "rim", 8.231),
    ("ARTG1-DHZ", "dehaze +100", "sign letters / blur 4", "rim", 4.948),
    ("ARTG1-DHZ", "dehaze +50", "clipped highlights / blur 1", "rim", 10.347),
    ("ARTG1-DHZ", "dehaze +50", "clipped highlights / blur 4", "rim", 8.088),
    ("ARTG1-DHZ", "dehaze +50", "flat patches", "hue", 2.274),
    ("ARTG1-DHZ", "dehaze +50", "fringed edges / blur 1", "rim", 5.197),
    ("ARTG1-DHZ", "dehaze +50", "grey steps / blur 1", "rim", 4.945),
    ("ARTG1-DHZ", "dehaze +50", "narrow bright bars, ISO 6400", "mottle", 0.767),
    ("ARTG1-DHZ", "dehaze +50", "narrow bright bars, ISO 6400", "rim", 4.230),
    ("ARTG1-DHZ", "dehaze +50", "raw: LED blue wall / blur 4", "outline", 3.110),
    ("ARTG1-DHZ", "dehaze +50", "raw: LED blue wall / blur 4", "rim", 3.489),
    ("ARTG1-DHZ", "dehaze +50", "sign letters / blur 1", "rim", 4.171),
    ("ARTG1-DHZ", "dehaze -100", "flat patches", "hue", 3.951),
    ("ARTG1-DHZ", "dehaze -100", "narrow bright bars, ISO 6400", "mottle", 0.784),
    ("ARTG1-EXP", "exposure +2", "LED blue wall / blur 1", "rim", 1.319),
    ("ARTG1-EXP", "exposure +2", "narrow bright bars, ISO 6400", "rim", 1.580),
    ("ARTG1-EXP", "exposure +2", "raw: LED blue wall / blur 4", "rim", 2.503),
    ("ARTG1-HUE", "contrast +100", "flat patches", "hue", 4.159),
    ("ARTG1-HUE", "contrast +50", "flat patches", "hue", 2.076),
    ("ARTG1-HUE", "contrast -100", "flat patches", "hue", 3.677),
    ("ARTG1-HUE", "exposure +2", "flat patches", "hue", 2.340),
    ("ARTG1-HUE", "exposure +2, highlights -100", "flat patches", "hue", 2.007),
    ("ARTG1-HUE", "exposure -2", "flat patches", "hue", 2.751),
    ("ARTG1-HUE", "saturation +100", "flat patches", "hue", 4.583),
    ("ARTG1-HUE", "saturation +50", "flat patches", "hue", 2.195),
    ("ARTG1-MSK", "linear mask, exposure +2", "gradients", "band", 0.715),
    ("ARTG1-RAW", "contrast +100", "raw: LED blue wall / blur 4", "rim", 2.712),
    ("ARTG1-RAW", "contrast +50", "raw: LED blue wall / blur 4", "rim", 1.378),
    ("ARTG1-RAW", "defringePurpleAmount 10 (no edge-fringe pass)", "raw: LED blue wall / blur 4", "rim", 1.455),
    ("ARTG1-RAW", "defringePurpleAmount 20 (no edge-fringe pass)", "raw: LED blue wall / blur 4", "rim", 1.455),
    ("ARTG1-RAW", "saturation +100", "raw: LED blue wall / blur 4", "outline", 2.048),
    ("ARTG1-RAW", "saturation +50", "raw: LED blue wall / blur 4", "outline", 2.134),
    ("ARTG1-RAW", "saturation -100", "raw: LED blue wall / blur 4", "rim", 1.758),
    ("ARTG1-RAW", "whites +100", "raw: LED blue wall / blur 4", "rim", 1.239),
    ("ARTG1-SH", "exposure -2, shadows +100", "LED blue wall / blur 1", "rim", 2.247),
    ("ARTG1-SH", "exposure -2, shadows +100", "LED red / cyan wall / blur 1", "rim", 10.580),
    ("ARTG1-SH", "exposure -2, shadows +100", "clipped highlights / blur 1", "rim", 14.675),
    ("ARTG1-SH", "exposure -2, shadows +100", "fringed edges / blur 1", "rim", 7.205),
    ("ARTG1-SH", "exposure -2, shadows +100", "grey steps / blur 1", "rim", 11.603),
    ("ARTG1-SH", "exposure -2, shadows +100", "narrow bright bars, ISO 6400", "rim", 9.407),
    ("ARTG1-SH", "exposure -2, shadows +100", "sign letters / blur 1", "rim", 10.921),
    ("ARTG1-SH", "highlights -100, shadows +100", "LED red / cyan wall / blur 1", "rim", 2.334),
    ("ARTG1-SH", "highlights -100, shadows +100", "clipped highlights / blur 1", "rim", 9.033),
    ("ARTG1-SH", "highlights -100, shadows +100", "clipped highlights / blur 4", "rim", 1.590),
    ("ARTG1-SH", "highlights -100, shadows +100", "fringed edges / blur 1", "rim", 7.696),
    ("ARTG1-SH", "highlights -100, shadows +100", "grey steps / blur 1", "rim", 8.081),
    ("ARTG1-SH", "highlights -100, shadows +100", "grey steps / blur 4", "rim", 1.283),
    ("ARTG1-SH", "highlights -100, shadows +100", "narrow bright bars, ISO 6400", "rim", 3.959),
    ("ARTG1-SH", "highlights -100, shadows +100", "sign letters / blur 1", "rim", 4.058),
    ("ARTG1-SH", "highlights -100, shadows +100", "sign letters / blur 4", "rim", 1.798),
    ("ARTG1-SH", "shadows +100", "LED blue wall / blur 1", "rim", 1.637),
    ("ARTG1-SH", "shadows +100", "LED red / cyan wall / blur 1", "rim", 2.334),
    ("ARTG1-SH", "shadows +100", "clipped highlights / blur 1", "rim", 9.600),
    ("ARTG1-SH", "shadows +100", "clipped highlights / blur 4", "rim", 1.254),
    ("ARTG1-SH", "shadows +100", "fringed edges / blur 1", "rim", 7.690),
    ("ARTG1-SH", "shadows +100", "grey steps / blur 1", "rim", 8.503),
    ("ARTG1-SH", "shadows +100", "grey steps / blur 4", "rim", 1.179),
    ("ARTG1-SH", "shadows +100", "narrow bright bars, ISO 6400", "rim", 3.959),
    ("ARTG1-SH", "shadows +100", "sign letters / blur 1", "rim", 4.058),
    ("ARTG1-SH", "shadows +100", "sign letters / blur 4", "rim", 1.797),
    ("ARTG1-SH", "shadows +50", "LED red / cyan wall / blur 1", "rim", 2.157),
    ("ARTG1-SH", "shadows +50", "clipped highlights / blur 1", "rim", 3.419),
    ("ARTG1-SH", "shadows +50", "flat patches", "blotch", 0.515),
    ("ARTG1-SH", "shadows +50", "fringed edges / blur 1", "rim", 3.962),
    ("ARTG1-SH", "shadows +50", "grey steps / blur 1", "rim", 3.708),
    ("ARTG1-SH", "shadows +50", "narrow bright bars, ISO 6400", "rim", 1.995),
    ("ARTG1-SH", "shadows +50", "sign letters / blur 1", "rim", 3.591),
    ("ARTG1-SHP", "default part: sharpening", "flat patches", "blotch", 0.517),
    ("ARTG1-SHP", "sharpness 100", "clipped highlights / blur 1", "rim", 3.137),
    ("ARTG1-VIB", "saturation +50, vibrance +50", "flat patches", "hue", 2.658),
    ("ARTG1-VIB", "saturation +50, vibrance +50", "narrow bright bars, ISO 6400", "mottle", 0.565),
    ("ARTG1-VIB", "saturation +50, vibrance +50", "raw: LED blue wall / blur 4", "outline", 2.133),
    ("ARTG1-VIB", "vibrance +100", "LED blue beyond sRGB, ISO 800 / blur 4", "blotch", 1.001),
    ("ARTG1-VIB", "vibrance +100", "LED blue beyond sRGB, ISO 800 / blur 4", "outline", 4.311),
    ("ARTG1-VIB", "vibrance +100", "LED blue beyond sRGB, ISO 800 / blur 4", "rim", 18.503),
    ("ARTG1-VIB", "vibrance +100", "LED blue wall / blur 1", "rim", 33.595),
    ("ARTG1-VIB", "vibrance +100", "LED blue wall / blur 12", "outline", 2.645),
    ("ARTG1-VIB", "vibrance +100", "LED blue wall / blur 12", "rim", 35.702),
    ("ARTG1-VIB", "vibrance +100", "LED blue wall / blur 4", "outline", 5.471),
    ("ARTG1-VIB", "vibrance +100", "LED blue wall / blur 4", "rim", 40.492),
    ("ARTG1-VIB", "vibrance +100", "flat patches", "blotch", 0.654),
    ("ARTG1-VIB", "vibrance +100", "flat patches", "hue", 3.476),
    ("ARTG1-VIB", "vibrance +100", "narrow bright bars, ISO 6400", "mottle", 0.702),
    ("ARTG1-VIB", "vibrance +100", "raw: LED blue wall / blur 4", "outline", 2.698),
    ("ARTG1-VIB", "vibrance +100", "sign letters / blur 1", "rim", 1.135),
    ("ARTG1-WH", "whites -100", "clipped highlights / blur 1", "rim", 2.624),
    ("ARTG1-WH", "whites -100", "clipped highlights / blur 4", "rim", 1.624),
    ("ARTG1-WH", "whites -100", "fringed edges / blur 1", "rim", 2.407),
    ("ARTG1-WH", "whites -100", "sign letters / blur 1", "rim", 1.796),
    ("ARTG1-WH", "whites -100", "sign letters / blur 4", "rim", 1.266),
    ("ARTG1-WH", "whites -50", "fringed edges / blur 1", "rim", 1.357),
    ("BLUE1", "default part: colour NR", "LED blue beyond sRGB, ISO 800 / blur 4", "blotch", 0.917),
    ("BLUE1", "default part: colour NR", "LED blue beyond sRGB, ISO 800 / blur 4", "rim", 1.032),
    ("BLUE1", "default part: colour NR", "flat patches", "blotch", 2.171),
    ("BLUE1", "default part: colour NR", "flat patches", "hue", 4.705),
    ("BLUE1", "defaults", "flat patches", "hue", 4.597),
    ("CLRIM1", "clarity +100", "LED red / cyan wall / blur 4", "rim", 3.175),
    ("CLRIM1", "clarity +100", "fringed edges / blur 1", "rim", 24.253),
    ("CLRIM1", "clarity +100", "grey steps / blur 1", "rim", 24.006),
    ("CLRIM1", "clarity +100", "grey steps / blur 4", "rim", 5.344),
    ("CLRIM1", "clarity +100", "narrow bright bars, ISO 6400", "mottle", 2.808),
    ("CLRIM1", "clarity +100", "narrow bright bars, ISO 6400", "rim", 25.733),
    ("CLRIM1", "clarity +100", "sign letters / blur 1", "rim", 23.105),
    ("CLRIM1", "clarity +100", "sign letters / blur 4", "rim", 6.851),
    ("CLRIM1", "clarity +50", "fringed edges / blur 1", "rim", 18.289),
    ("CLRIM1", "clarity +50", "grey steps / blur 1", "rim", 13.782),
    ("CLRIM1", "clarity +50", "narrow bright bars, ISO 6400", "mottle", 1.408),
    ("CLRIM1", "clarity +50", "narrow bright bars, ISO 6400", "rim", 12.914),
    ("CLRIM1", "clarity +50", "sign letters / blur 1", "rim", 17.008),
    ("CLRIM1", "clarity +50, dehaze +50", "clipped highlights / blur 1", "rim", 11.242),
    ("CLRIM1", "clarity +50, dehaze +50", "clipped highlights / blur 4", "rim", 8.492),
    ("CLRIM1", "clarity +50, dehaze +50", "fringed edges / blur 1", "rim", 20.909),
    ("CLRIM1", "clarity +50, dehaze +50", "grey steps / blur 1", "rim", 17.060),
    ("CLRIM1", "clarity +50, dehaze +50", "grey steps / blur 4", "rim", 3.150),
    ("CLRIM1", "clarity +50, dehaze +50", "narrow bright bars, ISO 6400", "mottle", 1.636),
    ("CLRIM1", "clarity +50, dehaze +50", "narrow bright bars, ISO 6400", "rim", 16.354),
    ("CLRIM1", "clarity +50, dehaze +50", "raw: LED blue wall / blur 4", "rim", 4.111),
    ("CLRIM1", "clarity +50, dehaze +50", "sign letters / blur 1", "rim", 17.608),
    ("CLRIM1", "clarity +50, structure +50", "fringed edges / blur 1", "rim", 17.251),
    ("CLRIM1", "clarity +50, structure +50", "grey steps / blur 1", "rim", 13.299),
    ("CLRIM1", "clarity +50, structure +50", "narrow bright bars, ISO 6400", "mottle", 1.509),
    ("CLRIM1", "clarity +50, structure +50", "narrow bright bars, ISO 6400", "rim", 15.060),
    ("CLRIM1", "clarity +50, structure +50", "sign letters / blur 1", "rim", 12.557),
    ("CLRIM1", "clarity -100", "narrow bright bars, ISO 6400", "mottle", 1.286),
    ("CLRIM1", "exposure +1, clarity +50", "LED red / cyan wall / blur 1", "rim", 3.188),
    ("CLRIM1", "exposure +1, clarity +50", "LED red / cyan wall / blur 4", "rim", 3.572),
    ("CLRIM1", "exposure +1, clarity +50", "fringed edges / blur 1", "rim", 8.631),
    ("CLRIM1", "exposure +1, clarity +50", "grey steps / blur 1", "rim", 9.300),
    ("CLRIM1", "exposure +1, clarity +50", "narrow bright bars, ISO 6400", "mottle", 0.743),
    ("CLRIM1", "exposure +1, clarity +50", "narrow bright bars, ISO 6400", "rim", 7.250),
    ("CLRIM1", "exposure +1, clarity +50", "sign letters / blur 1", "rim", 8.915),
    ("HLH1", "exposure +1, highlights -100", "fringed edges / blur 1", "rim", 2.717),
    ("HLH1", "exposure +1, highlights -100", "grey steps / blur 4", "rim", 1.258),
    ("HLH1", "exposure +2, highlights -100", "LED blue wall / blur 1", "rim", 1.200),
    ("HLH1", "exposure +2, highlights -100", "LED red / cyan wall / blur 12", "rim", 1.158),
    ("HLH1", "exposure +2, highlights -100", "LED red / cyan wall / blur 4", "rim", 1.025),
    ("HLH1", "exposure +2, highlights -100", "clipped highlights / blur 4", "rim", 1.351),
    ("HLH1", "exposure +2, highlights -100", "gradients", "band", 2.607),
    ("HLH1", "exposure +2, highlights -100", "grey steps / blur 4", "rim", 1.819),
    ("HLH1", "exposure +2, highlights -100", "narrow bright bars, ISO 6400", "rim", 1.582),
    ("HLH1", "exposure +2, highlights -100, whites -50", "LED blue wall / blur 1", "rim", 1.200),
    ("HLH1", "exposure +2, highlights -100, whites -50", "clipped highlights / blur 4", "rim", 1.853),
    ("HLH1", "exposure +2, highlights -100, whites -50", "grey steps / blur 1", "rim", 2.489),
    ("HLH1", "exposure +2, highlights -100, whites -50", "grey steps / blur 4", "rim", 2.588),
    ("HLH1", "exposure +2, highlights -100, whites -50", "narrow bright bars, ISO 6400", "rim", 1.587),
    ("HLH1", "exposure +2, highlights -100, whites -50", "sign letters / blur 1", "rim", 1.331),
    ("HLH1", "highlights -100", "fringed edges / blur 1", "rim", 1.773),
    ("HLW1", "blacks +100", "raw: warm light glows", "glow_hue", 12.788),
    ("HLW1", "blacks +50", "raw: warm light glows", "glow_hue", 13.011),
    ("HLW1", "blacks -100", "raw: warm light glows", "glow_hue", 13.478),
    ("HLW1", "blacks -50", "raw: warm light glows", "glow_hue", 13.403),
    ("HLW1", "clarity +100", "raw: warm light glows", "glow_hue", 13.135),
    ("HLW1", "clarity +50", "raw: warm light glows", "glow_hue", 13.251),
    ("HLW1", "clarity +50, dehaze +50", "warm light glows", "glow_hue", 11.159),
    ("HLW1", "clarity +50, structure +50", "raw: warm light glows", "glow_hue", 13.254),
    ("HLW1", "clarity -100", "raw: warm light glows", "glow_hue", 13.375),
    ("HLW1", "clarity -50", "raw: warm light glows", "glow_hue", 13.364),
    ("HLW1", "colorNoiseReduction 100", "raw: warm light glows", "glow_hue", 13.329),
    ("HLW1", "colorNoiseReduction 50", "raw: warm light glows", "glow_hue", 13.343),
    ("HLW1", "contrast +100", "raw: warm light glows", "glow_hue", 16.800),
    ("HLW1", "contrast +100", "warm light glows", "glow_hue", 18.404),
    ("HLW1", "contrast +50", "raw: warm light glows", "glow_hue", 14.540),
    ("HLW1", "contrast +50", "warm light glows", "glow_hue", 11.227),
    ("HLW1", "contrast -100", "raw: warm light glows", "glow_hue", 19.856),
    ("HLW1", "contrast -50", "raw: warm light glows", "glow_hue", 14.447),
    ("HLW1", "default part: colour NR", "raw: warm light glows", "glow_hue", 14.017),
    ("HLW1", "default part: edge-fringe pass", "raw: warm light glows", "glow_hue", 13.743),
    ("HLW1", "default part: luminance NR", "raw: warm light glows", "glow_hue", 14.460),
    ("HLW1", "default part: sharpening", "raw: warm light glows", "glow_hue", 14.373),
    ("HLW1", "defaults", "raw: warm light glows", "glow_hue", 13.352),
    ("HLW1", "defringeGreenAmount 10 (no edge-fringe pass)", "raw: warm light glows", "glow_hue", 14.015),
    ("HLW1", "defringeGreenAmount 20 (no edge-fringe pass)", "raw: warm light glows", "glow_hue", 14.015),
    ("HLW1", "defringePurpleAmount 10 (no edge-fringe pass)", "raw: warm light glows", "glow_hue", 14.015),
    ("HLW1", "defringePurpleAmount 20 (no edge-fringe pass)", "raw: warm light glows", "glow_hue", 14.015),
    ("HLW1", "dehaze +100", "raw: warm light glows", "glow_hue", 10.336),
    ("HLW1", "dehaze +100", "warm light glows", "glow_hue", 27.711),
    ("HLW1", "dehaze +50", "warm light glows", "glow_hue", 11.283),
    ("HLW1", "dehaze -100", "warm light glows", "glow_hue", 14.528),
    ("HLW1", "dehaze -50", "warm light glows", "glow_hue", 10.998),
    ("HLW1", "exposure +1, highlights -100", "raw: warm light glows", "glow_hue", 10.940),
    ("HLW1", "exposure +2, highlights -100", "raw: warm light glows", "glow_hue", 10.388),
    ("HLW1", "exposure +2, highlights -100, whites -50", "raw: warm light glows", "glow_hue", 11.053),
    ("HLW1", "exposure -2", "raw: warm light glows", "glow_hue", 17.460),
    ("HLW1", "exposure -2", "warm light glows", "glow_hue", 12.909),
    ("HLW1", "exposure -2, shadows +100", "raw: warm light glows", "glow_hue", 13.168),
    ("HLW1", "highlights -50", "raw: warm light glows", "glow_hue", 12.120),
    ("HLW1", "lumaNoiseReduction 100", "raw: warm light glows", "glow_hue", 13.361),
    ("HLW1", "lumaNoiseReduction 50", "raw: warm light glows", "glow_hue", 13.354),
    ("HLW1", "raw decode (vs the scene)", "raw: LED blue wall / blur 4", "rim", 6.282),
    ("HLW1", "saturation +100", "warm light glows", "glow_hue", 22.142),
    ("HLW1", "saturation +50, vibrance +50", "raw: warm light glows", "glow_hue", 11.525),
    ("HLW1", "saturation +50, vibrance +50", "warm light glows", "glow_hue", 13.135),
    ("HLW1", "saturation -50", "warm light glows", "glow_hue", 17.522),
    ("HLW1", "shadows +100", "raw: warm light glows", "glow_hue", 12.698),
    ("HLW1", "shadows +50", "raw: warm light glows", "glow_hue", 12.970),
    ("HLW1", "shadows -100", "raw: warm light glows", "glow_hue", 14.344),
    ("HLW1", "shadows -50", "raw: warm light glows", "glow_hue", 13.854),
    ("HLW1", "sharpness 100", "raw: warm light glows", "glow_hue", 13.353),
    ("HLW1", "sharpness 70", "raw: warm light glows", "glow_hue", 13.353),
    ("HLW1", "structure +100", "raw: warm light glows", "glow_hue", 13.355),
    ("HLW1", "structure +50", "raw: warm light glows", "glow_hue", 13.354),
    ("HLW1", "structure -100", "raw: warm light glows", "glow_hue", 13.349),
    ("HLW1", "structure -50", "raw: warm light glows", "glow_hue", 13.350),
    ("HLW1", "vibrance +100", "raw: warm light glows", "glow_hue", 14.204),
    ("HLW1", "vibrance +100", "warm light glows", "glow_hue", 10.494),
    ("HLW1", "vibrance +50", "raw: warm light glows", "glow_hue", 12.328),
    ("HLW1", "vibrance +60", "raw: warm light glows", "glow_hue", 11.974),
    ("HLW1", "vibrance -100", "warm light glows", "glow_hue", 11.510),
    ("HLW1", "vibrance -50", "raw: warm light glows", "glow_hue", 14.062),
    ("HLW1", "vibrance -50", "warm light glows", "glow_hue", 10.880),
    ("HLW1", "whites +100", "raw: warm light glows", "glow_hue", 15.514),
    ("HLW1", "whites +100", "warm light glows", "glow_hue", 15.933),
    ("HLW1", "whites +50", "raw: warm light glows", "glow_hue", 12.463),
    ("HLW1", "whites +50", "warm light glows", "glow_hue", 12.578),
    ("HLW1", "whites +50, blacks -50", "raw: warm light glows", "glow_hue", 12.492),
    ("HLW1", "whites +50, blacks -50", "warm light glows", "glow_hue", 12.759),
    ("HLW1", "whites -100", "raw: warm light glows", "glow_hue", 18.034),
    ("HLW1", "whites -100", "warm light glows", "glow_hue", 20.030),
    ("HLW1", "whites -50", "raw: warm light glows", "glow_hue", 12.075),
    ("NRTX1", "lumaNoiseReduction 100", "plaster texture, base ISO", "texture_loss", 0.209),
    ("NRTX1", "lumaNoiseReduction 50", "plaster texture, base ISO", "texture_loss", 0.205),
];

/// Slack over a recorded worst value: other GPUs and backends round a
/// little differently (relative, absolute; whichever is larger).
const RATCHET_MARGIN: (f64, f64) = (0.1, 0.2);

type Known = (&'static str, &'static str, &'static str, &'static str, f64);

fn expected(row: &str, chart: &str, metric: &str) -> Option<&'static Known> {
    EXPECTED
        .iter()
        .find(|e| e.1 == row && e.2 == chart && e.3 == metric)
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
            place: format!("{} px bar", b - a),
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

/// Along each glow's radius, inwards from where the emitter is at a
/// quarter of the clip level: the largest CIELAB hue departure (degrees)
/// from the hue there while C* ≥ 10, beyond the input's own departure at
/// the same radius (a clipped channel turns the input itself; the GPU path
/// has no highlight reconstruction) — on the edit's own render.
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
            let turn =
                |p: [f64; 3], h0: f64| ((hue(p) - h0 + 180.0).rem_euclid(360.0) - 180.0).abs();
            // k exp(-r² / 2σ²) = 0.25.
            let start =
                (GLOW_SIGMA as f64 * (2.0 * (4.0 * *peak as f64).ln()).sqrt()).round() as u32;
            let h0 = hue(ring(start));
            let input_h0 = hue(input_ring(start));
            let mut worst = (0.0f64, start, 0.0);
            for r in (0..start).rev() {
                let p = ring(r);
                if p[1].hypot(p[2]) < 10.0 {
                    break;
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
            let value = camera_of(scene.get_pixel(x, y).0)[channel] * exposure(y);
            let noisy = value + f64::from(rng.normal()) * (2e-5 * value + 1e-7).sqrt();
            (256.0 + noisy.clamp(0.0, 1.0) * 3839.0).round() as u16
        })
        .collect();
    let bytes = rawtonic_rawdecode::fingerprint::synthetic::mosaic_dng(
        sw,
        sh,
        (2, 2),
        &[0, 1, 1, 2],
        &samples,
    );
    let source = "artefact-gate-synthetic.dng";
    let options =
        rawtonic_engine::image_loader::BaseImageOptions::default().for_recipe(&new_edit(), source);
    let (image, _) = rawtonic_engine::image_loader::load_base_image_measured(
        &bytes, source, false, &options, None,
    )
    .expect("the synthetic DNG develops");
    assert_eq!(
        (image.width(), image.height()),
        (W, H),
        "the DNG develops upright"
    );
    image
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
}

fn charts() -> Vec<GateChart> {
    let make = |name: String, kind, image: DynamicImage, hash| {
        let key = rawtonic_rawdecode::image_key::measure(&image);
        let airlight = rawtonic_rawdecode::airlight::measure(&image);
        let noise = rawtonic_rawdecode::noise_level::measure(&image)
            .filter(|level| *level > 0.0)
            .unwrap_or_else(|| panic!("{name}: no noise level measured"));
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
            segments: &STEPS,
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
    out.push(make(
        GLOW_CHART.into(),
        Kind::Glows,
        glow_chart(11),
        0xA27C_100B,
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
                "endY": 1080, "range": 400}}),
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
    adjustments.global.noise_level = chart.noise;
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
/// Whether a row changes tone or colour (its noise gain is allowed).
fn changes_tone(row: &str) -> bool {
    !(row == "defaults"
        || row == RAW_DECODE_ROW
        || row.starts_with(DEFAULTS_PART)
        || row.contains("NoiseReduction")
        || row.starts_with("sharpness")
        || row.starts_with("defringe"))
}

/// `clean`: the noise-free twin rendered bare (the plaster).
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
                    mottle_cells(op, reference, band.rows.clone(), tone_row, &mut out);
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

/// Writes a diagnostic file through a temporary file published without
/// overwriting (`rawtonic_fs::no_clobber`): an existing file of that name is
/// an error, never replaced.
fn write_new(path: &std::path::Path, bytes: &[u8]) {
    use std::io::Write as _;
    let mut temp =
        rawtonic_fs::temp::file_for(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    rawtonic_fs::no_clobber::persist(temp, path)
        .unwrap_or_else(|e| panic!("{}: {e} (the gate never replaces a file)", path.display()));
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
    let mut measured_known: BTreeMap<(String, String, &str), bool> = BTreeMap::new();
    let mut table = Vec::new();
    for chart in &charts {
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
            let (op, reference) = if name == RAW_DECODE_ROW {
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
            // The worst cell per metric of this chart.
            let mut worst: BTreeMap<&str, Cell> = BTreeMap::new();
            // A mask layer changes the photo locally by design: only its
            // gradient's smoothness is an artefact.
            let mask_row = changes.get("masks").is_some();
            let dump = dump_dir.as_deref().map(|dir| (dir, name.as_str()));
            for cell in measure(chart, name, op, reference, clean_render.as_ref(), dump) {
                if mask_row && cell.metric != "band" {
                    continue;
                }
                if worst.get(cell.metric).is_none_or(|w| cell.value > w.value) {
                    worst.insert(cell.metric, cell);
                }
            }
            for cell in worst.into_values() {
                let limit = limit(name, &chart.name, cell.metric);
                let fails = cell.value > limit;
                let expected = expected(name, &chart.name, cell.metric);
                if expected.is_some() {
                    measured_known.insert((name.clone(), chart.name.clone(), cell.metric), fails);
                }
                let line = format!(
                    "{name} | {} | {} {:.2} (limit {limit}) at {} — {}",
                    chart.name, cell.metric, cell.value, cell.place, cell.detail
                );
                match (fails, expected) {
                    (true, Some(e))
                        if cell.value
                            <= (e.4 * (1.0 + RATCHET_MARGIN.0)).max(e.4 + RATCHET_MARGIN.1) =>
                    {
                        expected_seen.push(format!("[{}] {line}", e.0))
                    }
                    (true, Some(e)) => failures.push(format!(
                        "worse than the known failure [{}] (recorded {:.2}): {line}",
                        e.0, e.4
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
    for (task, row, chart, metric, _) in EXPECTED {
        let key = (row.to_string(), chart.to_string(), *metric);
        if measured_known.get(&key) == Some(&false) {
            failures.push(format!(
                "known failure [{task}] {row} | {chart} | {metric} passes now: drop its EXPECTED entry"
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
/// Limits: the largest ΔE76 between neighbouring grid points; a turn of b*
/// against rising Kelvin or of a* against rising Tint; grid points without
/// a balance (no multipliers, or a non-finite colour: the app falls back).
const WB_LIMITS: [(&str, f64); 3] = [("wb_jump", 2.0), ("wb_turn", 0.5), ("wb_fallback", 0.0)];
/// Known failures (task, camera model, metric, value on main 9c42a0888).
#[rustfmt::skip] // one known cell per line
const WB_EXPECTED: &[(&str, &str, &str, f64)] = &[
    ("WBLK1", "ILCE-7M4", "wb_jump", 574833.492),
    ("WBLK1", "ILCE-7M4", "wb_turn", 541548.946),
    ("WBLK1", "ILCE-7M4", "wb_fallback", 20.0),
    ("WBLK1", "NIKON Z 6", "wb_jump", 594787.880),
    ("WBLK1", "NIKON Z 6", "wb_turn", 560349.144),
    ("WBLK1", "NIKON Z 6", "wb_fallback", 16.0),
    ("WBLK1", "Canon EOS M200", "wb_jump", 590093.002),
    ("WBLK1", "Canon EOS M200", "wb_turn", 555925.891),
    ("WBLK1", "GFX100 II", "wb_jump", 581121.984),
    ("WBLK1", "GFX100 II", "wb_turn", 547473.466),
    ("WBLK1", "GFX100 II", "wb_fallback", 17.0),
];

/// The grey's colour at each grid point (None: no balance).
fn wb_grid(make: &str, model: &str) -> Vec<Vec<Option<[f64; 3]>>> {
    use rawtonic_rawdecode::color_calibration::white_balance_multipliers;
    use rawtonic_rawdecode::raw_processing::image_color_at;
    let calibrations = rawtonic_rawdecode::camera_matrices::corrected_color_matrix(make, model)
        .unwrap_or_else(|| panic!("{make} {model}: no calibrations"));
    let shot = white_balance_multipliers(&calibrations, None, 2500.0, 0.0, 1.0).expect("2500 K");
    // The camera's response to a grey under that light.
    let grey = [0, 1, 2].map(|c| 0.18 / f64::from(shot[c]));
    (0..=20)
        .map(|t| {
            (0..=60)
                .map(|i| {
                    let (temperature, tint) = (2000.0 + 50.0 * t as f64, -60.0 + 2.0 * i as f64);
                    let wb =
                        white_balance_multipliers(&calibrations, None, temperature, tint, 1.0)?;
                    let colour = image_color_at(&calibrations, false, wb)?;
                    let balanced = [0, 1, 2].map(|c| grey[c] * f64::from(wb[c]));
                    let rgb = colour.camera_to_srgb.map(|row| {
                        (0..3).map(|c| f64::from(row[c]) * balanced[c]).sum::<f64>() as f32
                    });
                    let lab = linear_to_lab(rgb);
                    lab.iter().all(|v| v.is_finite()).then_some(lab)
                })
                .collect()
        })
        .collect()
}

fn wb_cells(model: &str, grid: &[Vec<Option<[f64; 3]>>]) -> Vec<Cell> {
    let label = |t: usize, i: usize| format!("{} K / {:+}", 2000 + 50 * t, -60 + 2 * i as i32);
    let mut fallback = Vec::new();
    let (mut jump, mut turn) = ((0.0, String::new()), (0.0, String::new()));
    for (t, row) in grid.iter().enumerate() {
        for (i, point) in row.iter().enumerate() {
            let Some(p) = point else {
                fallback.push(label(t, i));
                continue;
            };
            // Rising Kelvin warms the render (b* up), rising Tint makes it
            // more magenta (a* up).
            for (next, axis) in [
                (grid.get(t + 1).and_then(|r| r[i]), 2),
                (row.get(i + 1).copied().flatten(), 1),
            ] {
                let Some(q) = next else { continue };
                let d = delta_e(*p, q);
                if d > jump.0 {
                    jump = (
                        d,
                        format!(
                            "{} → next {}",
                            label(t, i),
                            if axis == 2 { "Kelvin" } else { "Tint" }
                        ),
                    );
                }
                if p[axis] - q[axis] > turn.0 {
                    turn = (
                        p[axis] - q[axis],
                        format!(
                            "{} ({} turns back)",
                            label(t, i),
                            if axis == 2 { "b*" } else { "a*" }
                        ),
                    );
                }
            }
        }
    }
    vec![
        Cell {
            metric: "wb_jump",
            place: model.to_string(),
            value: jump.0,
            detail: jump.1,
        },
        Cell {
            metric: "wb_turn",
            place: model.to_string(),
            value: turn.0,
            detail: turn.1,
        },
        Cell {
            metric: "wb_fallback",
            place: model.to_string(),
            value: fallback.len() as f64,
            detail: fallback
                .iter()
                .take(6)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
        },
    ]
}

#[test]
fn custom_white_balance_is_smooth_at_low_kelvin() {
    let mut failures = Vec::new();
    let mut seen = Vec::new();
    for (make, model) in WB_CAMERAS {
        for cell in wb_cells(model, &wb_grid(make, model)) {
            let limit = WB_LIMITS.iter().find(|(m, _)| *m == cell.metric).unwrap().1;
            let known = WB_EXPECTED
                .iter()
                .find(|e| e.1 == model && e.2 == cell.metric);
            let line = format!(
                "{model} | {} {:.3} (limit {limit}) — {}",
                cell.metric, cell.value, cell.detail
            );
            println!("{line}");
            match (cell.value > limit, known) {
                (true, Some(e)) if cell.value <= e.3 * (1.0 + RATCHET_MARGIN.0) + 1e-9 => {
                    seen.push(format!("[{}] {line}", e.0))
                }
                (true, Some(e)) => failures.push(format!(
                    "worse than the known failure [{}] (recorded {:.3}): {line}",
                    e.0, e.3
                )),
                (true, None) => failures.push(line),
                (false, Some(e)) => failures.push(format!(
                    "known failure [{}] passes now: drop its WB_EXPECTED entry: {line}",
                    e.0
                )),
                (false, None) => {}
            }
        }
    }
    assert!(
        failures.is_empty(),
        "custom white balance at low Kelvin:\n{}",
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
    for (task, recipe, chart, metric, worst) in EXPECTED {
        assert!(rows.iter().any(|r| r == recipe), "{task}: no row {recipe}");
        assert!(
            THRESHOLDS.iter().any(|(m, _)| m == metric),
            "{task}: no metric {metric}"
        );
        assert!(
            *worst > limit(recipe, chart, metric),
            "{task}: {recipe} {chart} {metric} {worst} is no failure"
        );
        assert_eq!(
            EXPECTED
                .iter()
                .filter(|e| e.1 == *recipe && e.2 == *chart && e.3 == *metric)
                .count(),
            1,
            "{recipe} {chart} {metric} is listed twice"
        );
    }
}
