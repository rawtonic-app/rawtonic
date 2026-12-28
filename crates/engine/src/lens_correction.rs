use fuzzy_matcher::FuzzyMatcher;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs;
use walkdir::WalkDir;

mod lensfun_profile;
pub use lensfun_profile::{CONVENTION, MODEL_PTLENS_UNSCALED};

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct Distortion {
    #[serde(rename = "@model")]
    pub model: String,
    #[serde(rename = "@focal")]
    pub focal: f32,
    #[serde(rename = "@real-focal")]
    pub real_focal: Option<f32>,
    #[serde(rename = "@k1")]
    pub k1: Option<f32>,
    #[serde(rename = "@k2")]
    pub k2: Option<f32>,
    #[serde(rename = "@k3")]
    pub k3: Option<f32>,
    #[serde(rename = "@a")]
    pub a: Option<f32>,
    #[serde(rename = "@b")]
    pub b: Option<f32>,
    #[serde(rename = "@c")]
    pub c: Option<f32>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct Tca {
    #[serde(rename = "@model")]
    pub model: String,
    #[serde(rename = "@focal")]
    pub focal: f32,
    #[serde(rename = "@vr")]
    pub vr: Option<f32>,
    #[serde(rename = "@vb")]
    pub vb: Option<f32>,
    #[serde(rename = "@cr")]
    pub cr: Option<f32>,
    #[serde(rename = "@cb")]
    pub cb: Option<f32>,
    #[serde(rename = "@br")]
    pub br: Option<f32>,
    #[serde(rename = "@bb")]
    pub bb: Option<f32>,
    #[serde(rename = "@kr")]
    pub kr: Option<f32>,
    #[serde(rename = "@kb")]
    pub kb: Option<f32>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct Vignetting {
    #[serde(rename = "@model")]
    pub model: String,
    #[serde(rename = "@focal")]
    pub focal: f32,
    #[serde(rename = "@aperture")]
    pub aperture: f32,
    #[serde(rename = "@distance")]
    pub distance: Option<f32>,
    #[serde(rename = "@k1")]
    pub k1: Option<f32>,
    #[serde(rename = "@k2")]
    pub k2: Option<f32>,
    #[serde(rename = "@k3")]
    pub k3: Option<f32>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum CalibrationElement {
    Distortion(Distortion),
    Tca(Tca),
    Vignetting(Vignetting),
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct Calibration {
    #[serde(rename = "$value", default)]
    pub elements: Vec<CalibrationElement>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct Focal {
    #[serde(rename = "@value")]
    pub value: Option<f32>,
    #[serde(rename = "@min")]
    pub min: Option<f32>,
    #[serde(rename = "@max")]
    pub max: Option<f32>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct Aperture {
    #[serde(rename = "@min")]
    pub min: Option<f32>,
    #[serde(rename = "@max")]
    pub max: Option<f32>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub struct Lens {
    #[serde(default)]
    pub maker: Vec<MultiName>,
    #[serde(default)]
    pub model: Vec<MultiName>,
    #[serde(default)]
    pub mount: Vec<String>,
    pub cropfactor: Option<f32>,
    pub calibration: Option<Calibration>,
    #[serde(rename = "type")]
    pub type_: Option<String>,
    pub focal: Option<Focal>,
    pub aspect_ratio: Option<String>,
    pub center: Option<String>,
    pub compat: Option<String>,
    pub notes: Option<String>,
    pub aperture: Option<Aperture>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub struct Camera {
    pub maker: Vec<MultiName>,
    pub model: Vec<MultiName>,
    pub mount: String,
    pub cropfactor: f32,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct LensDatabase {
    #[serde(rename = "camera", default)]
    pub cameras: Vec<Camera>,
    #[serde(rename = "lens", default)]
    pub lenses: Vec<Lens>,
    /// Lensfun's mounts with the mounts whose lenses fit them (EF-S takes
    /// EF lenses), for lens detection (`lens_detect`).
    #[serde(rename = "mount", default)]
    pub mounts: Vec<Mount>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct Mount {
    /// The mount's name, and translations (`lang`).
    #[serde(default)]
    pub name: Vec<MultiName>,
    #[serde(default)]
    pub compat: Vec<String>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct MultiName {
    #[serde(rename = "@lang")]
    pub(crate) lang: Option<String>,
    #[serde(rename = "$value")]
    pub(crate) value: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LensDistortionParams {
    k1: f64,
    k2: f64,
    k3: f64,
    model: u32,
    tca_vr: f64,
    tca_vb: f64,
    vig_k1: f64,
    vig_k2: f64,
    vig_k3: f64,
    /// Minimum zoom of the corrected frame: the camera's own framing for
    /// models that crop inside the sensor corners (Panasonic, Olympus).
    #[serde(default = "unit_zoom", skip_serializing_if = "is_unit_zoom")]
    zoom: f64,
    /// The zoom is the camera's framing itself, not only its minimum: the
    /// frame's edges are checked after it, without the warp's margin
    /// (`cameraGeometryVersion` 1; parameters without it keep the warp's
    /// framing).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    exact_zoom: bool,
    /// Growth of the red and blue scales with the squared radius relative
    /// to the half diagonal (the camera's own CA data, embedded_lens.rs;
    /// lensfun's poly3 lateral CA, `to_warp_tca`).
    #[serde(default, skip_serializing_if = "is_zero")]
    tca_vr2: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    tca_vb2: f64,
    /// Model 2 (`radial_table`): the distortion factor at uniform knots from
    /// the centre to `table_end`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    table: Vec<f64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    table_end: f64,
    /// Model 3 (`knot_table`): the radii of `table`'s knots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    table_radii: Vec<f64>,
    /// The distortion's centre, offset from the frame's centre (x right, y
    /// down in the developed frame, relative to its half diagonal): the
    /// distortion and the framing zoom run about it (Nikon Z's per-shot
    /// optical centre, `cameraGeometryVersion` 8; notes: parity-gaps/G71).
    /// Applied only with `exact_zoom`.
    #[serde(default, skip_serializing_if = "is_zero")]
    centre_x: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    centre_y: f64,
    /// Growth of the red and blue scales with the radius itself (relative
    /// to the half diagonal): lensfun's poly3 lateral CA linear term
    /// (`convention` 1; earlier resolutions fitted it into the others).
    #[serde(default, skip_serializing_if = "is_zero")]
    tca_vr1: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    tca_vb1: f64,
    /// How a lensfun database profile was resolved: absent (0) as
    /// `Lens::get_distortion_params` (a PTLens fit mapping corner to corner,
    /// lateral CA without its linear term, nearest aperture and distance,
    /// the frame filled from eight points with a margin); 1 under lensfun's
    /// own conventions (`Lens::profile_params`, 2026-11-12), framed by the
    /// warp's exact fill (`image_processing::compute_lens_auto_crop_scale`).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    convention: u32,
}

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

/// The warp's tabulated radial distortion (lens model 2): an output radius
/// r (relative to the half diagonal, before the zoom) samples r T(r), with
/// T given at uniform knots from the centre (r = 0) to `end` and
/// interpolated piecewise-cubic and shape-preserving between them (PCHIP:
/// Fritsch–Carlson slopes, the harmonic mean of the neighbouring secants
/// inside, zero at a local extreme, the three-point formula at the ends),
/// linearly beyond `end`. A camera's own knot table is applied as it is
/// instead of a fitted formula, which cannot follow every table (Sony,
/// `cameraGeometryVersion` 6; notes: parity-gaps/G71).
///
/// Lens model 3 (`RadialTable::knots`): T given at the knots' own radii,
/// linear in r² between them and along the last segment beyond them, as
/// Fujifilm's cameras read their table (knots at √(i / 8) on the nine-knot
/// bodies; `cameraGeometryVersion` 7, notes: parity-gaps/G71).
#[derive(Debug, Clone, PartialEq)]
pub struct RadialTable {
    step: f64,
    values: Vec<f64>,
    slopes: Vec<f64>,
    /// Model 3: the knots' radii, ascending (empty for uniform knots).
    radii: Vec<f64>,
}

impl RadialTable {
    /// The table of `values` at uniform knots from 0 to `end`; `None` for
    /// fewer than two knots or a non-positive or non-finite end or value.
    pub fn new(values: &[f64], end: f64) -> Option<Self> {
        let n = values.len();
        if n < 2 || !(end.is_finite() && end > 0.0) || values.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let step = end / (n - 1) as f64;
        let secants: Vec<f64> = values.windows(2).map(|w| (w[1] - w[0]) / step).collect();
        let mut slopes = vec![0.0; n];
        for i in 1..n - 1 {
            let (before, after) = (secants[i - 1], secants[i]);
            if before * after > 0.0 {
                slopes[i] = 2.0 / (1.0 / before + 1.0 / after);
            }
        }
        // The ends: the three-point estimate, kept to the end secant's sign
        // and at most three times it.
        let edge = |first: f64, second: f64| {
            let slope = (3.0 * first - second) / 2.0;
            if slope.signum() != first.signum() {
                0.0
            } else if first.signum() != second.signum() && slope.abs() > 3.0 * first.abs() {
                3.0 * first
            } else {
                slope
            }
        };
        if n == 2 {
            slopes = vec![secants[0]; 2];
        } else {
            slopes[0] = edge(secants[0], secants[1]);
            slopes[n - 1] = edge(secants[n - 2], secants[n - 3]);
        }
        Some(Self {
            step,
            values: values.to_vec(),
            slopes,
            radii: Vec::new(),
        })
    }

    /// The table of `values` at the knots `radii` (lens model 3), linear in
    /// r² between them; `None` for fewer than two knots, unequal lengths,
    /// radii that are negative, non-finite or not strictly ascending, or a
    /// non-finite value.
    pub fn knots(radii: &[f64], values: &[f64]) -> Option<Self> {
        let n = values.len();
        if n < 2
            || radii.len() != n
            || values.iter().any(|v| !v.is_finite())
            || !radii.iter().all(|r| r.is_finite() && *r >= 0.0)
            || radii.windows(2).any(|w| w[1] <= w[0])
        {
            return None;
        }
        Some(Self {
            step: 0.0,
            values: values.to_vec(),
            slopes: Vec::new(),
            radii: radii.to_vec(),
        })
    }

    /// T(r).
    pub fn at(&self, r: f64) -> f64 {
        self.with_slope(r).0
    }

    /// T(r) and its derivative dT/dr.
    pub fn with_slope(&self, r: f64) -> (f64, f64) {
        if !self.radii.is_empty() {
            return self.squared_with_slope(r);
        }
        let last = self.values.len() - 1;
        let x = r.max(0.0) / self.step;
        if x >= last as f64 {
            let slope = self.slopes[last];
            return (
                self.values[last] + slope * (r - last as f64 * self.step),
                slope,
            );
        }
        let i = x as usize;
        let t = x - i as f64;
        let (y0, y1) = (self.values[i], self.values[i + 1]);
        let (m0, m1) = (self.slopes[i] * self.step, self.slopes[i + 1] * self.step);
        let (t2, t3) = (t * t, t * t * t);
        let value = (2.0 * t3 - 3.0 * t2 + 1.0) * y0
            + (t3 - 2.0 * t2 + t) * m0
            + (-2.0 * t3 + 3.0 * t2) * y1
            + (t3 - t2) * m1;
        let slope = ((6.0 * t2 - 6.0 * t) * y0
            + (3.0 * t2 - 4.0 * t + 1.0) * m0
            + (-6.0 * t2 + 6.0 * t) * y1
            + (3.0 * t2 - 2.0 * t) * m1)
            / self.step;
        (value, slope)
    }

    /// Model 3's T(r) and dT/dr: linear in r² on the segment around r (the
    /// first below the first knot, the last beyond the last).
    fn squared_with_slope(&self, r: f64) -> (f64, f64) {
        let r = r.max(0.0);
        let last = self.radii.len() - 1;
        let i = self.radii.partition_point(|&x| x <= r).clamp(1, last);
        let (r0, r1) = (self.radii[i - 1], self.radii[i]);
        let (y0, y1) = (self.values[i - 1], self.values[i]);
        let per_square = (y1 - y0) / (r1 * r1 - r0 * r0);
        (y0 + per_square * (r * r - r0 * r0), 2.0 * r * per_square)
    }
}

/// [`RadialTable`] in f32 for the warp of `renderVersion` 6
/// (`image_processing::F32_WARP_RENDER_VERSION`): the same knots, values
/// and slopes (each slope times the knot step, as the curve uses it)
/// rounded to f32, the curve evaluated in f32 throughout, as the GPU warp
/// evaluates it.
#[derive(Debug, Clone, PartialEq)]
pub struct RadialTable32 {
    pub step: f32,
    pub values: Vec<f32>,
    /// Slopes times `step` (uniform knots).
    pub tangents: Vec<f32>,
    /// The last knot's slope, which continues the curve beyond it.
    pub end_slope: f32,
    /// Model 3's knot radii (empty for uniform knots).
    pub radii: Vec<f32>,
}

impl RadialTable {
    /// The table in f32 ([`RadialTable32`]).
    pub fn single(&self) -> RadialTable32 {
        RadialTable32 {
            step: self.step as f32,
            values: self.values.iter().map(|&v| v as f32).collect(),
            tangents: self
                .slopes
                .iter()
                .map(|&m| (m * self.step) as f32)
                .collect(),
            end_slope: self.slopes.last().copied().unwrap_or(0.0) as f32,
            radii: self.radii.iter().map(|&r| r as f32).collect(),
        }
    }
}

impl RadialTable32 {
    /// T(r) as [`RadialTable::at`] computes it, in f32: beyond the last
    /// uniform knot along its tangent, model 3 linear in r² between knots.
    pub fn at(&self, r: f32) -> f32 {
        let r = r.max(0.0);
        let last = self.values.len() - 1;
        if !self.radii.is_empty() {
            let i = self.radii.partition_point(|&x| x <= r).clamp(1, last);
            let (r0, r1) = (self.radii[i - 1], self.radii[i]);
            let (y0, y1) = (self.values[i - 1], self.values[i]);
            let per_square = (y1 - y0) / (r1 * r1 - r0 * r0);
            return y0 + per_square * (r * r - r0 * r0);
        }
        let x = r / self.step;
        if x >= last as f32 {
            return self.values[last] + self.end_slope * (r - last as f32 * self.step);
        }
        let i = x as usize;
        let t = x - i as f32;
        let (y0, y1) = (self.values[i], self.values[i + 1]);
        let (m0, m1) = (self.tangents[i], self.tangents[i + 1]);
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * y0
            + (t3 - 2.0 * t2 + t) * m0
            + (-2.0 * t3 + 3.0 * t2) * y1
            + (t3 - t2) * m1
    }
}

fn is_zero(value: &f64) -> bool {
    value.abs() < 1e-12
}

fn unit_zoom() -> f64 {
    1.0
}

fn is_unit_zoom(zoom: &f64) -> bool {
    (*zoom - 1.0).abs() < 1e-9
}

impl LensDistortionParams {
    /// A PTLens distortion (model 1) with pa-model vignetting and no TCA, as
    /// fitted from a camera's own correction data (embedded_lens.rs).
    pub fn ptlens(a: f64, b: f64, c: f64, vignetting: [f64; 3]) -> Self {
        Self {
            k1: a,
            k2: b,
            k3: c,
            model: 1,
            tca_vr: 1.0,
            tca_vb: 1.0,
            vig_k1: vignetting[0],
            vig_k2: vignetting[1],
            vig_k3: vignetting[2],
            zoom: 1.0,
            exact_zoom: false,
            tca_vr2: 0.0,
            tca_vb2: 0.0,
            table: Vec::new(),
            table_end: 0.0,
            table_radii: Vec::new(),
            centre_x: 0.0,
            centre_y: 0.0,
            tca_vr1: 0.0,
            tca_vb1: 0.0,
            convention: 0,
        }
    }

    /// A tabulated distortion (model 2, `RadialTable`): the factor `values`
    /// at uniform knots from the centre to `end`, with pa-model vignetting
    /// and no TCA (a camera's own knot table, embedded_lens.rs).
    pub fn radial_table(values: Vec<f64>, end: f64, vignetting: [f64; 3]) -> Self {
        Self {
            model: 2,
            table: values,
            table_end: end,
            ..Self::ptlens(0.0, 0.0, 0.0, vignetting)
        }
    }

    /// A tabulated distortion at the knots' own radii (model 3,
    /// `RadialTable::knots`): the factor `values` at `radii`, linear in r²
    /// between them, with pa-model vignetting and no TCA (Fujifilm's knot
    /// table, embedded_lens.rs).
    pub fn knot_table(radii: Vec<f64>, values: Vec<f64>, vignetting: [f64; 3]) -> Self {
        Self {
            model: 3,
            table: values,
            table_radii: radii,
            ..Self::ptlens(0.0, 0.0, 0.0, vignetting)
        }
    }

    /// The warp's polynomial distortion (model 0): an output radius r
    /// samples r (1 + k1 r² + k2 r⁴ + k3 r⁶), radii relative to the half
    /// diagonal, with pa-model vignetting and no TCA (Samsung's own model,
    /// embedded_lens.rs `samsung_curve`).
    pub fn polynomial(k1: f64, k2: f64, k3: f64, vignetting: [f64; 3]) -> Self {
        Self {
            model: 0,
            ..Self::ptlens(k1, k2, k3, vignetting)
        }
    }

    /// The same parameters with lateral CA: red and blue scaled to green by
    /// `1 + a + b r²` ((a, b) per channel, r relative to the half diagonal).
    pub fn with_tca(mut self, red: (f64, f64), blue: (f64, f64)) -> Self {
        self.tca_vr = 1.0 + red.0;
        self.tca_vr2 = red.1;
        self.tca_vb = 1.0 + blue.0;
        self.tca_vb2 = blue.1;
        self
    }

    /// The same parameters without lateral CA.
    pub fn without_tca(self) -> Self {
        Self {
            tca_vr: 1.0,
            tca_vb: 1.0,
            tca_vr2: 0.0,
            tca_vb2: 0.0,
            tca_vr1: 0.0,
            tca_vb1: 0.0,
            ..self
        }
    }

    /// No distortion, vignetting, CA or zoom: the warp leaves the image as
    /// it is.
    pub fn is_identity(&self) -> bool {
        [
            self.k1,
            self.k2,
            self.k3,
            self.vig_k1,
            self.vig_k2,
            self.vig_k3,
        ]
        .iter()
        .all(|v| v.abs() < 1e-12)
            && (self.tca_vr - 1.0).abs() < 1e-12
            && (self.tca_vb - 1.0).abs() < 1e-12
            && self.tca_vr2.abs() < 1e-12
            && self.tca_vb2.abs() < 1e-12
            && self.tca_vr1.abs() < 1e-12
            && self.tca_vb1.abs() < 1e-12
            && is_unit_zoom(&self.zoom)
            && self.table.iter().all(|t| (t - 1.0).abs() < 1e-12)
    }

    /// The same parameters with a minimum zoom (at least 1).
    pub fn with_zoom(mut self, zoom: f64) -> Self {
        self.zoom = if zoom.is_finite() { zoom.max(1.0) } else { 1.0 };
        self
    }

    /// The same parameters framed so the corrected photo keeps the
    /// uncorrected one's scale at its centre (its focal length), zoomed in
    /// further only where the frame would not fill, never wider: how a
    /// camera's built-in correction frames. For a PTLens fit mapping corner
    /// to corner (`get_distortion_params`, model 1) that is a minimum zoom of
    /// its constant term d = 1 − a − b − c, the centre's scale; a
    /// pincushion's d below 1 keeps the fill as it is. Others unchanged.
    pub fn keeping_centre_scale(self) -> Self {
        if self.model == 1 && self.convention == 0 {
            let d = 1.0 - self.k1 - self.k2 - self.k3;
            let zoom = self.zoom.max(d);
            self.with_zoom(zoom)
        } else {
            self
        }
    }

    /// The same parameters with the zoom as the camera's framing itself
    /// (`exact`) or as its minimum.
    pub fn with_exact_zoom(mut self, exact: bool) -> Self {
        self.exact_zoom = exact;
        self
    }

    /// The same parameters with the distortion's centre at (`x`, `y`) from
    /// the frame's centre, relative to its half diagonal (`centre_x`).
    pub fn with_centre(mut self, [x, y]: [f64; 2]) -> Self {
        let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
        self.centre_x = finite(x);
        self.centre_y = finite(y);
        self
    }
}

fn strip_maker_prefix(name: &str, maker: &str) -> String {
    if name.to_lowercase().starts_with(&maker.to_lowercase())
        && let Some(rest) = name.get(maker.len()..)
    {
        let trimmed = rest.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    name.to_string()
}

fn pick_name(names: &[MultiName], fallback: &str) -> String {
    names
        .iter()
        .find(|n| n.lang.as_deref() == Some("en"))
        .or_else(|| names.first())
        .map(|n| n.value.clone())
        .unwrap_or_else(|| fallback.to_string())
}

fn any_name_matches(names: &[MultiName], needle: &str) -> bool {
    names
        .iter()
        .any(|n| n.value.trim().eq_ignore_ascii_case(needle))
}

impl Camera {
    pub fn get_maker(&self) -> String {
        pick_name(&self.maker, "Misc")
    }

    pub fn get_model(&self) -> String {
        pick_name(&self.model, "Unknown Model")
    }
}

impl Lens {
    pub fn get_full_model_name(&self) -> String {
        self.model
            .iter()
            .find(|m| m.lang.as_deref() == Some("en"))
            .or_else(|| self.model.first())
            .map(|m| m.value.clone())
            .unwrap_or_else(|| "Unknown Model".to_string())
    }

    pub fn get_canonical_model_name(&self) -> String {
        self.model
            .iter()
            .find(|m| m.lang.is_none())
            .or_else(|| self.model.first())
            .map(|m| m.value.clone())
            .unwrap_or_else(|| "Unknown Model".to_string())
    }

    pub fn get_name(&self) -> String {
        let raw_name = self.get_full_model_name();
        let maker = self.get_maker();

        if raw_name.to_lowercase().starts_with(&maker.to_lowercase())
            && let Some(rest) = raw_name.get(maker.len()..)
        {
            let stripped = rest.trim();
            if !stripped.is_empty() {
                return stripped.to_string();
            }
        }

        raw_name
    }

    pub fn get_maker(&self) -> String {
        self.maker
            .iter()
            .find(|m| m.lang.as_deref() == Some("en"))
            .or_else(|| self.maker.first())
            .map(|m| m.value.clone())
            .unwrap_or_else(|| "Misc".to_string())
    }

    pub fn get_display_name(&self, all_maker_lenses: &[&Lens]) -> String {
        let my_short = self.get_name();
        let short_count = all_maker_lenses
            .iter()
            .filter(|l| l.get_name() == my_short)
            .count();

        if short_count <= 1 {
            return my_short;
        }

        let maker = self.get_maker();
        let my_canonical_short = strip_maker_prefix(&self.get_canonical_model_name(), &maker);

        let canonical_short_count = all_maker_lenses
            .iter()
            .filter(|l| {
                strip_maker_prefix(&l.get_canonical_model_name(), &l.get_maker())
                    == my_canonical_short
            })
            .count();

        if canonical_short_count <= 1 {
            return my_canonical_short;
        }

        let my_canonical = self.get_canonical_model_name();
        let canonical_count = all_maker_lenses
            .iter()
            .filter(|l| l.get_canonical_model_name() == my_canonical)
            .count();

        if canonical_count <= 1 {
            return my_canonical;
        }

        if let Some(cf) = self.cropfactor {
            format!("{} (crop {:.1}x)", my_canonical_short, cf)
        } else {
            my_canonical_short
        }
    }

    /// The profile at the shot's focal length, aperture and distance, in
    /// the warp's units: radius 1 = the photo's half-diagonal, distortion as
    /// a PTLens fit that maps corners to corners. `camera_crop` is the
    /// body's crop factor (the lens's own when unknown).
    pub fn get_distortion_params(
        &self,
        focal_length: f32,
        aperture: Option<f32>,
        distance: Option<f32>,
        camera_crop: Option<f32>,
    ) -> Option<LensDistortionParams> {
        let cal = self.calibration.as_ref()?;

        let mut distortions: Vec<&Distortion> = cal
            .elements
            .iter()
            .filter_map(|e| {
                if let CalibrationElement::Distortion(d) = e {
                    Some(d)
                } else {
                    None
                }
            })
            .collect();

        let mut tcas: Vec<&Tca> = cal
            .elements
            .iter()
            .filter_map(|e| {
                if let CalibrationElement::Tca(t) = e {
                    Some(t)
                } else {
                    None
                }
            })
            .collect();

        let mut vignettings: Vec<&Vignetting> = cal
            .elements
            .iter()
            .filter_map(|e| {
                if let CalibrationElement::Vignetting(v) = e {
                    Some(v)
                } else {
                    None
                }
            })
            .collect();

        let (k1, k2, k3, model) = if distortions.is_empty() {
            (0.0, 0.0, 0.0, 0)
        } else {
            distortions.sort_by(|a, b| a.focal.partial_cmp(&b.focal).unwrap_or(Ordering::Equal));

            if let Some(exact) = distortions
                .iter()
                .find(|d| (d.focal - focal_length).abs() < 1e-5)
            {
                extract_dist_params(exact)
            } else if focal_length < distortions[0].focal {
                extract_dist_params(distortions[0])
            } else if focal_length > distortions.last().unwrap().focal {
                extract_dist_params(distortions.last().unwrap())
            } else {
                let mut res = (0.0, 0.0, 0.0, 0);
                for pair in distortions.windows(2) {
                    let (d1, d2) = (&pair[0], &pair[1]);

                    if focal_length >= d1.focal && focal_length <= d2.focal {
                        let p1 = extract_dist_params(d1);
                        let p2 = extract_dist_params(d2);

                        let range = d2.focal - d1.focal;
                        if range.abs() < 1e-5 || p1.3 != p2.3 {
                            res = p1;
                        } else {
                            let t = (focal_length - d1.focal) / range;
                            res = (
                                p1.0 + t as f64 * (p2.0 - p1.0),
                                p1.1 + t as f64 * (p2.1 - p1.1),
                                p1.2 + t as f64 * (p2.2 - p1.2),
                                p1.3,
                            );
                        }
                        break;
                    }
                }
                res
            }
        };

        let tca = if tcas.is_empty() {
            TCA_NONE
        } else {
            tcas.sort_by(|a, b| a.focal.partial_cmp(&b.focal).unwrap_or(Ordering::Equal));

            if let Some(exact) = tcas.iter().find(|d| (d.focal - focal_length).abs() < 1e-5) {
                extract_tca_params(exact)
            } else if focal_length < tcas[0].focal {
                extract_tca_params(tcas[0])
            } else if focal_length > tcas.last().unwrap().focal {
                extract_tca_params(tcas.last().unwrap())
            } else {
                let mut res = TCA_NONE;
                for pair in tcas.windows(2) {
                    let (d1, d2) = (&pair[0], &pair[1]);
                    if focal_length >= d1.focal && focal_length <= d2.focal {
                        let p1 = extract_tca_params(d1);
                        let p2 = extract_tca_params(d2);

                        let range = d2.focal - d1.focal;
                        if range.abs() < 1e-5 {
                            res = p1;
                        } else {
                            let t = (focal_length - d1.focal) / range;
                            res = std::array::from_fn(|i| p1[i] + t as f64 * (p2[i] - p1[i]));
                        }
                        break;
                    }
                }
                res
            }
        };

        let (vig_k1, vig_k2, vig_k3) = if vignettings.is_empty() {
            (0.0, 0.0, 0.0)
        } else {
            let target_aperture = aperture.unwrap_or(3.5);
            let target_distance = distance.unwrap_or(1000.0);

            vignettings.sort_by(|a, b| a.focal.partial_cmp(&b.focal).unwrap_or(Ordering::Equal));

            let find_best_vig = |items: &[&Vignetting]| -> (f64, f64, f64) {
                let best_aperture_item = items.iter().min_by(|a, b| {
                    (a.aperture - target_aperture)
                        .abs()
                        .partial_cmp(&(b.aperture - target_aperture).abs())
                        .unwrap_or(Ordering::Equal)
                });
                if let Some(best_ap) = best_aperture_item {
                    let candidates: Vec<&&Vignetting> = items
                        .iter()
                        .filter(|x| (x.aperture - best_ap.aperture).abs() < 0.01)
                        .collect();
                    let best_dist = candidates.into_iter().min_by(|a, b| {
                        let da = a.distance.unwrap_or(1000.0);
                        let db = b.distance.unwrap_or(1000.0);
                        (da - target_distance)
                            .abs()
                            .partial_cmp(&(db - target_distance).abs())
                            .unwrap_or(Ordering::Equal)
                    });
                    extract_vig_params(best_dist.unwrap_or(best_ap))
                } else {
                    (0.0, 0.0, 0.0)
                }
            };

            if focal_length <= vignettings[0].focal + 0.01 {
                let group: Vec<&Vignetting> = vignettings
                    .iter()
                    .filter(|x| (x.focal - vignettings[0].focal).abs() < 0.01)
                    .copied()
                    .collect();
                find_best_vig(&group)
            } else if focal_length >= vignettings.last().unwrap().focal - 0.01 {
                let last_focal = vignettings.last().unwrap().focal;
                let group: Vec<&Vignetting> = vignettings
                    .iter()
                    .filter(|x| (x.focal - last_focal).abs() < 0.01)
                    .copied()
                    .collect();
                find_best_vig(&group)
            } else {
                let mut res = (0.0, 0.0, 0.0);
                let unique_focals: Vec<f32> = {
                    let mut f: Vec<f32> = vignettings.iter().map(|v| v.focal).collect();
                    f.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
                    f.dedup_by(|a, b| (*a - *b).abs() < 0.01);
                    f
                };
                for pair in unique_focals.windows(2) {
                    let (f1, f2) = (pair[0], pair[1]);
                    if focal_length >= f1 && focal_length <= f2 {
                        let group1: Vec<&Vignetting> = vignettings
                            .iter()
                            .filter(|x| (x.focal - f1).abs() < 0.01)
                            .copied()
                            .collect();
                        let group2: Vec<&Vignetting> = vignettings
                            .iter()
                            .filter(|x| (x.focal - f2).abs() < 0.01)
                            .copied()
                            .collect();

                        let p1 = find_best_vig(&group1);
                        let p2 = find_best_vig(&group2);

                        let range = f2 - f1;
                        if range.abs() > 0.01 {
                            let t = (focal_length - f1) / range;
                            res = (
                                p1.0 + t as f64 * (p2.0 - p1.0),
                                p1.1 + t as f64 * (p2.1 - p1.1),
                                p1.2 + t as f64 * (p2.2 - p1.2),
                            );
                        } else {
                            res = p1;
                        }
                        break;
                    }
                }
                res
            }
        };

        // lensfun's database keeps Hugin's units at the lens's calibration
        // crop factor (lensfun mod-coord.cpp / mod-color.cpp): distortion
        // radius 1 = half the shorter side of a frame of the calibration
        // aspect ratio, vignetting radius 1 = half the diagonal. The warp
        // measures radii in the photo's half-diagonal.
        let lens_crop = self
            .cropfactor
            .filter(|c| c.is_finite() && *c > 0.0)
            .map(f64::from)
            .unwrap_or(1.0);
        let camera_crop = camera_crop
            .filter(|c| c.is_finite() && *c > 0.0)
            .map(f64::from)
            .unwrap_or(lens_crop);
        let aspect = self
            .aspect_ratio
            .as_deref()
            .and_then(parse_aspect_ratio)
            .unwrap_or(1.5);
        let vignetting_scale = lens_crop / camera_crop;
        let distortion_scale = vignetting_scale * aspect.hypot(1.0);
        let (k1, k2, k3, model) =
            to_warp_distortion((k1, k2, k3, model), distortion_scale).unwrap_or((0.0, 0.0, 0.0, 0));
        let s2 = vignetting_scale * vignetting_scale;
        let (tca_vr, tca_vr2) = to_warp_tca([tca[0], tca[1], tca[2]], distortion_scale);
        let (tca_vb, tca_vb2) = to_warp_tca([tca[3], tca[4], tca[5]], distortion_scale);

        Some(LensDistortionParams {
            k1,
            k2,
            k3,
            model,
            tca_vr,
            tca_vb,
            vig_k1: vig_k1 * s2,
            vig_k2: vig_k2 * s2 * s2,
            vig_k3: vig_k3 * s2 * s2 * s2,
            zoom: 1.0,
            exact_zoom: false,
            tca_vr2,
            tca_vb2,
            table: Vec::new(),
            table_end: 0.0,
            table_radii: Vec::new(),
            centre_x: 0.0,
            centre_y: 0.0,
            tca_vr1: 0.0,
            tca_vb1: 0.0,
            convention: 0,
        })
    }
}

/// "4:3", "3:2" or a plain ratio such as "1.5" (lensfun's aspect-ratio).
fn parse_aspect_ratio(text: &str) -> Option<f64> {
    let ratio = match text.split_once(':') {
        Some((w, h)) => w.trim().parse::<f64>().ok()? / h.trim().parse::<f64>().ok()?,
        None => text.trim().parse::<f64>().ok()?,
    };
    (ratio.is_finite() && ratio > 0.0).then_some(ratio.max(1.0 / ratio))
}

/// A lensfun distortion (model from `extract_dist_params`, coefficients in
/// Hugin units) as the warp's PTLens model over the photo's half-diagonal,
/// where Hugin radius = `scale` × photo radius. `None` for no distortion.
fn to_warp_distortion(
    (k1, k2, k3, model): (f64, f64, f64, u32),
    scale: f64,
) -> Option<(f64, f64, f64, u32)> {
    if k1 == 0.0 && k2 == 0.0 && k3 == 0.0 {
        return None;
    }
    // rd / ru at Hugin radius x.
    let ratio = |x: f64| match model {
        DIST_POLY3 => 1.0 - k1 + k1 * x * x,
        DIST_POLY5 => 1.0 + k1 * x * x + k2 * x.powi(4),
        _ => k1 * x.powi(3) + k2 * x * x + k3 * x + (1.0 - k1 - k2 - k3),
    };
    let curve: Vec<(f64, f64)> = (1..=64)
        .map(|i| {
            let r = i as f64 / 64.0;
            (r, ratio(scale * r))
        })
        .collect();
    let [a, b, c] = crate::embedded_lens::fit_distortion(&curve)?;
    [a, b, c]
        .iter()
        .all(|v| v.is_finite())
        .then_some((a, b, c, 1))
}

const DIST_POLY3: u32 = 2;
const DIST_POLY5: u32 = 3;

/// The database coefficients and model: PTLens (1) as a, b, c; poly3 (2) as
/// k1; poly5 (3) as k1, k2.
fn extract_dist_params(dist: &Distortion) -> (f64, f64, f64, u32) {
    match dist.model.as_str() {
        "poly3" => (dist.k1.unwrap_or(0.0) as f64, 0.0, 0.0, DIST_POLY3),
        "poly5" => (
            dist.k1.unwrap_or(0.0) as f64,
            dist.k2.unwrap_or(0.0) as f64,
            0.0,
            DIST_POLY5,
        ),
        "ptlens" => {
            let a = dist.a.unwrap_or(0.0) as f64;
            let b = dist.b.unwrap_or(0.0) as f64;
            let c = dist.c.unwrap_or(0.0) as f64;
            (a, b, c, 1)
        }
        _ => (0.0, 0.0, 0.0, 0),
    }
}

/// No lateral CA: red and blue `v`, `c`, `b` as in `extract_tca_params`.
const TCA_NONE: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// The database's lateral CA as red and blue (`v`, `c`, `b`) of lensfun's
/// poly3 model, scale = v + c·r + b·r² at Hugin radius r (mod-subpix.cpp);
/// its linear model (`kr`, `kb`) is the constant scale alone.
fn extract_tca_params(tca: &Tca) -> [f64; 6] {
    let value = |v: Option<f32>, default: f64| v.map_or(default, f64::from);
    match tca.model.as_str() {
        "linear" => [value(tca.kr, 1.0), 0.0, 0.0, value(tca.kb, 1.0), 0.0, 0.0],
        "poly3" => [
            value(tca.vr, 1.0),
            value(tca.cr, 0.0),
            value(tca.br, 0.0),
            value(tca.vb, 1.0),
            value(tca.cb, 0.0),
            value(tca.bb, 0.0),
        ],
        _ => TCA_NONE,
    }
}

/// One channel's poly3 lateral CA (`v`, `c`, `b` in Hugin units, where Hugin
/// radius = `scale` × photo radius) as the warp's scale `v` + `v2`·r² over
/// the photo's half-diagonal: exact without a linear term, else fitted to
/// the displacement on [0, 1] (`embedded_lens::fit_chromatic`).
fn to_warp_tca([v, c, b]: [f64; 3], scale: f64) -> (f64, f64) {
    if c == 0.0 {
        return (v, b * scale * scale);
    }
    let curve: Vec<(f64, f64)> = (0..=64)
        .map(|i| {
            let r = i as f64 / 64.0;
            (r, v - 1.0 + c * scale * r + b * scale * scale * r * r)
        })
        .collect();
    match crate::embedded_lens::fit_chromatic(&curve) {
        Some((a, b2)) if a.is_finite() && b2.is_finite() => (1.0 + a, b2),
        _ => (v, b * scale * scale),
    }
}

fn extract_vig_params(vig: &Vignetting) -> (f64, f64, f64) {
    (
        vig.k1.unwrap_or(0.0) as f64,
        vig.k2.unwrap_or(0.0) as f64,
        vig.k3.unwrap_or(0.0) as f64,
    )
}

/// Parses every Lensfun XML file below `resource_path` into one database.
pub fn load_lensfun_dir(resource_path: &std::path::Path) -> LensDatabase {
    let mut combined_db = LensDatabase {
        cameras: Vec::new(),
        lenses: Vec::new(),
        mounts: Vec::new(),
    };

    if !resource_path.exists() {
        log::error!("Lensfun DB directory not found at: {:?}", resource_path);
        return combined_db;
    }

    for entry in WalkDir::new(resource_path)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "xml"))
    {
        let path = entry.path();
        log::info!("Processing file: {:?}", path);
        match fs::read_to_string(path) {
            Ok(xml_content) => match quick_xml::de::from_str::<LensDatabase>(&xml_content) {
                Ok(mut db) => {
                    combined_db.cameras.append(&mut db.cameras);
                    combined_db.lenses.append(&mut db.lenses);
                    combined_db.mounts.append(&mut db.mounts);
                }
                Err(e) => {
                    log::error!("Failed to parse Lensfun XML file {:?}: {}", path, e);
                }
            },
            Err(e) => log::error!("Failed to read Lensfun XML file {:?}: {}", path, e),
        }
    }
    combined_db
}

pub fn lenses_for_maker<'a>(db: &'a LensDatabase, maker: &str) -> Vec<&'a Lens> {
    db.lenses
        .iter()
        .filter(|l| l.get_maker() == maker)
        .collect()
}

pub fn find_lens_by_camera_mount<'a>(
    db: &'a LensDatabase,
    camera_maker: &str,
    camera_model: &str,
) -> Option<&'a Lens> {
    let clean_maker = camera_maker.trim().trim_matches('"');
    let clean_model = camera_model.trim().trim_matches('"');

    if clean_maker.is_empty() || clean_model.is_empty() {
        return None;
    }

    let mounts = camera_mounts(db, clean_maker, clean_model);

    if mounts.is_empty() {
        return None;
    }

    let mut hits: Vec<&Lens> = Vec::new();
    for lens in &db.lenses {
        if lens
            .mount
            .iter()
            .any(|m| mounts.iter().any(|c| m.trim().eq_ignore_ascii_case(c)))
        {
            hits.push(lens);
            if hits.len() > 1 {
                log::info!(
                    "Mount fallback for {} {}: more than one lens on mount, giving up.",
                    clean_maker,
                    clean_model
                );
                return None;
            }
        }
    }

    let lens = hits.into_iter().next()?;
    log::info!(
        "Mount fallback for {} {}: using fixed lens {} {}",
        clean_maker,
        clean_model,
        lens.get_maker(),
        lens.get_full_model_name()
    );
    Some(lens)
}

/// The Lensfun mounts of the camera (maker and model as in EXIF, or as
/// rawler cleans them). Lensfun names some cameras only with the maker in
/// front ("Canon PowerShot G3 X", English name "PowerShot G3 X (3:2)"),
/// where rawler's model is "PowerShot G3 X": that spelling is tried when the
/// model's own finds none. As a last resort, try joining the model family
/// and number ("GFX 100S" → "GFX100S"), preserving the rest of the name.
pub(crate) fn camera_mounts<'a>(db: &'a LensDatabase, maker: &str, model: &str) -> Vec<&'a str> {
    let mounts = |model: &str| -> Vec<&'a str> {
        db.cameras
            .iter()
            .filter(|c| any_name_matches(&c.maker, maker) && any_name_matches(&c.model, model))
            .map(|c| c.mount.trim())
            .filter(|m| !m.is_empty())
            .collect()
    };
    let model = model.trim();
    let own = mounts(model);
    if !own.is_empty() {
        return own;
    }
    let prefixed = mounts(&format!("{} {model}", maker.trim()));
    if !prefixed.is_empty() {
        return prefixed;
    }
    if let Some((family, number)) = model.split_once(' ') {
        let number = number.trim_start_matches(' ');
        if number.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            return mounts(&format!("{family}{number}"));
        }
    }
    Vec::new()
}

pub fn lens_result(db: &LensDatabase, lens: &Lens) -> (String, String) {
    let lens_maker = lens.get_maker();
    let maker_lenses = lenses_for_maker(db, &lens_maker);
    (lens_maker, lens.get_display_name(&maker_lenses))
}

/// The lens a maker, EXIF lens name and camera name (`lens_detect`; with
/// the photo's whole EXIF map, `lens_detect::LensFacts::from_exif`, it also
/// weighs the lens's focal range and the maker note's lens ID).
pub fn find_best_lens_match(
    db: &LensDatabase,
    maker: &str,
    model: &str,
    camera_model: &str,
) -> Option<(String, String)> {
    crate::lens_detect::detect_lens(
        db,
        &crate::lens_detect::LensFacts::from_names(maker, model, camera_model),
    )
    .lens
}

/// The EXIF lens name without a trailing maker's model code ("17-70mm F/2.8
/// DiIII-A VC RXD B070X" → "… VC RXD"), which lensfun's names often lack or
/// spell for another mount ("B070"): the fuzzy match needs every character
/// of the EXIF name in the Lensfun name. The caller still checks the full
/// name's identifiers before applying a profile.
pub(crate) fn without_model_code(name: &str) -> Option<&str> {
    let (rest, code) = name.trim().rsplit_once(' ')?;
    let is_code = code.len() >= 4
        && code.chars().all(|c| c.is_ascii_alphanumeric())
        && code.chars().any(|c| c.is_ascii_digit())
        && code.chars().any(|c| c.is_ascii_alphabetic())
        && !code.to_ascii_lowercase().contains("mm");
    (is_code && rest.trim().len() >= 4).then(|| rest.trim())
}

pub(crate) fn find_lens_by_fuzzy_model<'a>(
    db: &'a LensDatabase,
    maker: &str,
    model: &str,
    allowed: impl Fn(&Lens) -> bool,
) -> Option<&'a Lens> {
    let clean_maker = maker.trim().trim_matches('"').to_string();
    let clean_model = model.trim().trim_matches('"').to_string();
    let matcher = fuzzy_matcher::skim::SkimMatcherV2::default().ignore_case();

    let lenses_from_maker: Vec<&Lens> = db
        .lenses
        .iter()
        .filter(|lens| lens.get_maker().eq_ignore_ascii_case(&clean_maker))
        .collect();

    if !lenses_from_maker.is_empty() {
        let best_match = lenses_from_maker
            .iter()
            .filter_map(|lens| {
                let english_name = lens.get_full_model_name();
                let canonical_name = lens.get_canonical_model_name();

                let score_english = matcher
                    .fuzzy_match(&english_name, &clean_model)
                    .unwrap_or(0);
                let score_canonical = matcher
                    .fuzzy_match(&canonical_name, &clean_model)
                    .unwrap_or(0);
                let score = score_english.max(score_canonical);

                if score > 0 && allowed(lens) {
                    let best_name = if score_canonical > score_english {
                        &canonical_name
                    } else {
                        &english_name
                    };
                    let length_penalty =
                        (best_name.len() as i64 - clean_model.len() as i64).max(0) / 2;
                    let adjusted_score = score - length_penalty;
                    Some((adjusted_score, *lens))
                } else {
                    None
                }
            })
            .max_by_key(|(score, _)| *score);

        if let Some((_, best_lens)) = best_match {
            return Some(best_lens);
        }
    }

    db.lenses
        .iter()
        .filter_map(|lens| {
            let english_name = lens.get_full_model_name();
            let canonical_name = lens.get_canonical_model_name();

            let score_english = matcher
                .fuzzy_match(&english_name, &clean_model)
                .unwrap_or(0);
            let score_canonical = matcher
                .fuzzy_match(&canonical_name, &clean_model)
                .unwrap_or(0);
            let score = score_english.max(score_canonical);

            (score > 0 && allowed(lens)).then_some((score, lens))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, best_lens)| best_lens)
}

/// The bundled database read from the source tree (tests).
#[cfg(test)]
pub fn embedded_lens_db() -> LensDatabase {
    let mut combined = LensDatabase {
        cameras: Vec::new(),
        lenses: Vec::new(),
        mounts: Vec::new(),
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/lensfun_db");
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if let Ok(xml) = fs::read_to_string(entry.path())
            && let Ok(mut db) = quick_xml::de::from_str::<LensDatabase>(&xml)
        {
            combined.cameras.append(&mut db.cameras);
            combined.lenses.append(&mut db.lenses);
            combined.mounts.append(&mut db.mounts);
        }
    }
    combined
}

/// The lens database loaded at start-up, for code without app state.
static GLOBAL_LENS_DB: std::sync::OnceLock<std::sync::Arc<LensDatabase>> =
    std::sync::OnceLock::new();

pub fn set_global_lens_db(db: std::sync::Arc<LensDatabase>) {
    let _ = GLOBAL_LENS_DB.set(db);
}

/// Set while the start-up thread parses the database (`mark_lens_db_loading`).
static LENS_DB_LOADING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The database is parsed on a background thread at start-up (25-45 ms),
/// so a headless export of a file that needs no lens profile does not wait
/// for it.
pub fn mark_lens_db_loading() {
    LENS_DB_LOADING.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// The lens database; waits for the start-up load if it is still running.
pub fn global_lens_db() -> Option<std::sync::Arc<LensDatabase>> {
    if let Some(db) = GLOBAL_LENS_DB.get() {
        return Some(db.clone());
    }
    if LENS_DB_LOADING.load(std::sync::atomic::Ordering::SeqCst) {
        return Some(GLOBAL_LENS_DB.wait().clone());
    }
    None
}

/// Lowercase letters, digits and dots only, without a leading maker name:
/// "Canon RF 28mm F2.8 STM" and EXIF's "RF28mm F2.8 STM" both become
/// "rf28mmf2.8stm".
pub(crate) fn normalized_lens_name(name: &str, maker: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    let maker = maker.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix(maker.as_str()).unwrap_or(&lower);
    // Third-party lenses on a Canon body: lensfun names them with their own
    // maker ("Sigma 150-600mm f/5-6.3 DG OS HSM | C"), the EXIF without it
    // and with Sigma's line spelled out ("150-600mm F5-6.3 DG OS HSM |
    // Contemporary 015").
    let rest = rest.trim().strip_prefix("sigma ").unwrap_or(rest.trim());
    let rest = match rest.split_once('|') {
        Some((lens, line)) => {
            let line = line.trim();
            let short = ["contemporary", "art", "sports"]
                .iter()
                .find(|full| line.starts_with(*full))
                .map(|full| &full[..1])
                .unwrap_or(line);
            format!("{lens}|{short}")
        }
        None => rest.to_string(),
    };
    rest.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect()
}

/// The lens whose name equals the EXIF lens model after normalization; no
/// fuzzy guesses, for corrections applied without asking.
pub fn find_lens_exact<'a>(db: &'a LensDatabase, maker: &str, exif_lens: &str) -> Option<&'a Lens> {
    let wanted = normalized_lens_name(exif_lens, maker);
    if wanted.len() < 4 {
        return None;
    }
    db.lenses.iter().find(|lens| {
        lens.calibration.is_some()
            && lens
                .model
                .iter()
                .any(|name| normalized_lens_name(&name.value, maker) == wanted)
    })
}

/// The crop factor of the frame a photo was taken with: `frame` where the
/// photo states it (a crop mode's frame is smaller than the sensor), else
/// the body's from lensfun's camera list, by name and then by the model's
/// letters and digits. What lens profiles are scaled by
/// (`Lens::get_distortion_params`).
pub fn body_crop_factor(
    db: &LensDatabase,
    maker: &str,
    model: &str,
    frame: Option<f32>,
) -> Option<f32> {
    frame
        .filter(|crop| (0.5..=8.0).contains(crop))
        .or_else(|| camera_crop_factor(db, maker, model))
        .or_else(|| camera_crop_factor_loose(db, model))
}

/// The body's crop factor from lensfun's camera list.
pub fn camera_crop_factor(db: &LensDatabase, maker: &str, model: &str) -> Option<f32> {
    camera_crop_factor_without(db, maker, model, &[])
}

/// Camera entries added by the 2026-10-18 database update (Lensfun
/// 43f9e001; maker, model as in the database). Diffraction correction of
/// recipes from before it (`diffraction::VERSION` 1) looks crop factors up
/// without them, so those renders stay as the earlier database gave them.
pub const CAMERAS_ADDED_2026_10_18: &[(&str, &str)] = &[
    ("Canon", "Canon EOS R8 Mark II"),
    ("Canon", "Canon PowerShot A710 IS"),
    ("Nikon Corporation", "Nikon Z5_2C"),
    ("OM Digital Solutions", "PEN"),
    ("Panasonic", "DC-L10"),
    ("Panasonic", "DC-TZ300"),
    ("Panasonic", "DC-ZS300"),
];

/// Bodies newly covered by Lensfun 52cf1a7b0e82e07e0ecaa3391ee5106a6dd1ee54
/// (2026-11-11); older diffraction versions exclude them.
pub const CAMERAS_ADDED_2026_11_11: &[(&str, &str)] =
    &[("Sigma", "Sigma FP2"), ("Sony", "DSC-HX200V")];

/// Bodies added by Lensfun f6becae1 (2026-12-07); diffraction versions 1
/// and 2 retain their earlier camera tables.
pub(crate) const CAMERAS_ADDED_2026_12_07: &[(&str, &str)] = &[
    ("Fujifilm", "X-T6"),
    ("Leica Camera AG", "Leica Q3 43 Mono"),
    ("Nikon Corporation", "Nikon Z70"),
];

fn is_excluded(camera: &Camera, excluded: &[(&str, &str)]) -> bool {
    excluded.iter().any(|(maker, model)| {
        camera.maker.iter().any(|name| name.value == *maker)
            && camera.model.iter().any(|name| name.value == *model)
    })
}

/// `camera_crop_factor` as a database without the `excluded` entries would
/// answer.
pub fn camera_crop_factor_without(
    db: &LensDatabase,
    maker: &str,
    model: &str,
    excluded: &[(&str, &str)],
) -> Option<f32> {
    let full = format!("{} {}", maker.trim(), model.trim());
    db.cameras
        .iter()
        .filter(|camera| !is_excluded(camera, excluded))
        .find(|camera| {
            any_name_matches(&camera.model, model.trim()) || any_name_matches(&camera.model, &full)
        })
        .map(|camera| camera.cropfactor)
        .filter(|crop| crop.is_finite() && *crop > 0.0)
}

/// Crop factor by the model's letters and digits only, for callers that
/// may guess (rawler names the Z 7II "Z 7 2", lensfun "Nikon Z 7_2").
pub fn camera_crop_factor_loose(db: &LensDatabase, model: &str) -> Option<f32> {
    camera_crop_factor_loose_without(db, model, &[])
}

/// `camera_crop_factor_loose` without the `excluded` entries.
pub fn camera_crop_factor_loose_without(
    db: &LensDatabase,
    model: &str,
    excluded: &[(&str, &str)],
) -> Option<f32> {
    let key = |s: &str| {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let wanted = key(model);
    if wanted.len() < 3 {
        return None;
    }
    db.cameras
        .iter()
        .filter(|camera| !is_excluded(camera, excluded))
        .find(|camera| {
            camera.model.iter().any(|name| {
                let name = key(&name.value);
                name == wanted || (name.ends_with(&wanted) && name.len() <= wanted.len() + 8)
            })
        })
        .map(|camera| camera.cropfactor)
        .filter(|crop| crop.is_finite() && *crop > 0.0)
}

/// The maker's lens shown as `model` (the name a recipe or preset stores),
/// and its current name. A database update may rename a lens by extending
/// its name ("E 16-50mm f/3.5-5.6 OSS PZ" became "… PZ (Vers. I/II)"):
/// when no lens has the name exactly, the one whose name starts with it is
/// the same lens, if there is exactly one.
pub fn find_lens_by_display_name<'a>(
    db: &'a LensDatabase,
    maker: &str,
    model: &str,
) -> Option<(String, &'a Lens)> {
    let maker_lenses = lenses_for_maker(db, maker);
    let named: Vec<(String, &Lens)> = maker_lenses
        .iter()
        .map(|lens| (lens.get_display_name(&maker_lenses), *lens))
        .collect();
    if let Some((name, lens)) = named.iter().find(|(name, _)| name == model) {
        return Some((name.clone(), lens));
    }
    // A database rename or newly ambiguous short name must retain the
    // identity saved by the earlier database, including its calibration crop.
    if let Some(row) = previous_display_names()
        .iter()
        .find(|r| r[0] == maker && r[1] == model)
    {
        let crop = row[3].parse::<f32>().ok();
        let mut matches = named.iter().filter(|(_, lens)| {
            lens.get_canonical_model_name() == row[2] && lens.cropfactor == crop
        });
        if let (Some((name, lens)), None) = (matches.next(), matches.next()) {
            return Some((name.clone(), *lens));
        }
    }
    // The database's own name of the lens (Lensfun's "Canon PowerShot G3 X
    // & compatibles", shown as "PowerShot G3 X & compatibles"): a recipe
    // written outside the app may name it so, and it named no lens at all
    // before, so the photo exported without the correction asked for.
    let mut by_database_name = named.iter().filter(|(_, lens)| {
        lens.model
            .iter()
            .any(|m| m.lang.is_none() && m.value.trim() == model.trim())
    });
    if let (Some((name, lens)), None) = (by_database_name.next(), by_database_name.next()) {
        return Some((name.clone(), *lens));
    }
    let key = |name: &str| name.trim().to_lowercase();
    let wanted = key(model);
    if wanted.len() < 8 {
        return None;
    }
    let mut renamed = named
        .iter()
        .filter(|(name, _)| key(name).starts_with(&wanted) && key(name) != wanted);
    match (renamed.next(), renamed.next()) {
        (Some((name, lens)), None) => Some((name.clone(), lens)),
        _ => None,
    }
}

// Display identities saved by the previously bundled Lensfun database
// (43f9e001, adopted 2026-10-18), before later database renames.
fn previous_display_names() -> &'static [[String; 4]] {
    static NAMES: std::sync::OnceLock<Vec<[String; 4]>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        serde_json::from_str(include_str!("lensfun_display_names_2026_10_18.json"))
            .expect("bundled lens name index")
    })
}

/// The profile of the maker's lens shown as `model` for a shot, as a fresh
/// lens choice resolves it: under lensfun's conventions
/// (`Lens::profile_params`). Recipes keep the parameters they were resolved
/// with (`lens_recipe`), so earlier resolutions render as before.
pub fn resolve_lens_params(
    db: &LensDatabase,
    maker: &str,
    model: &str,
    focal_length: f32,
    aperture: Option<f32>,
    distance: Option<f32>,
    camera_crop: Option<f32>,
) -> Option<LensDistortionParams> {
    let (_, lens) = find_lens_by_display_name(db, maker, model)?;
    lens.profile_params(focal_length, aperture, distance, camera_crop)
}

#[cfg(test)]
mod tests {
    #[test]
    fn radial_tables_interpolate_shape_preserving_through_their_knots() {
        // RX100 III and RX0 distortion knots (1 + value / 2^14); expected
        // values and slopes from SciPy 1.16's PchipInterpolator.
        let table = |values: [f64; 11], end: f64| {
            let k: Vec<f64> = values.iter().map(|v| 1.0 + v / 16384.0).collect();
            super::RadialTable::new(&k, end).unwrap()
        };
        let rx100m3 = table(
            [
                1265.0, 1218.0, 1083.0, 860.0, 562.0, 209.0, -179.0, -580.0, -972.0, -1353.0,
                -1725.0,
            ],
            0.8,
        );
        let rx0 = table(
            [
                89.0, 77.0, 85.0, 113.0, 109.0, 53.0, -59.0, -205.0, -333.0, -394.0, -383.0,
            ],
            1.0,
        );
        for (table, r, value, slope) in [
            (&rx100m3, 0.03, 1.0766490265563293, -0.03279172457181489),
            (&rx100m3, 0.29, 1.0415776575938227, -0.236594444120884),
            (&rx100m3, 0.5, 0.9829996210696126, -0.30607862790198537),
            (&rx100m3, 0.77, 0.9031646752737432, -0.28296863415326745),
            (&rx0, 0.05, 1.0048980712890625, -0.007629394531249999),
            (&rx0, 0.15, 1.0048489040798612, 0.005425347222222221),
            (&rx0, 0.33, 1.00687294921875, -0.0015722656249999999),
            (&rx0, 0.95, 0.9760360717773438, 0.00503540039062499),
        ] {
            let (got, got_slope) = table.with_slope(r);
            assert!((got - value).abs() < 1e-12, "T({r}) {got} vs {value}");
            assert!(
                (got_slope - slope).abs() < 1e-9,
                "T'({r}) {got_slope} vs {slope}"
            );
        }
        // Through the knots; linear beyond the last.
        assert_eq!(rx100m3.at(0.8), 1.0 - 1725.0 / 16384.0);
        let (end, end_slope) = rx100m3.with_slope(0.8);
        assert!((rx100m3.at(0.9) - (end + 0.1 * end_slope)).abs() < 1e-12);
        assert!(super::RadialTable::new(&[1.0], 1.0).is_none());
        assert!(super::RadialTable::new(&[1.0, 1.1], 0.0).is_none());
    }

    #[test]
    fn knot_tables_run_linearly_in_the_squared_radius_through_their_knots() {
        // X-T5 + XF18mm F2 R (Fujifilm, k = 1 + value / 100 at √(i / 8)),
        // from k = 1 at the centre.
        let values = [
            0.0,
            -0.772567749,
            -1.670425415,
            -2.579528809,
            -3.496658325,
            -4.48286438,
            -5.54776001,
            -6.70904541,
            -8.008453369,
            -9.307861328,
        ];
        let radii: Vec<f64> = (0..10).map(|i| (i as f64 / 8.0).sqrt()).collect();
        let k: Vec<f64> = values.iter().map(|v| 1.0 + v / 100.0).collect();
        let table = super::RadialTable::knots(&radii, &k).unwrap();
        for (i, (&r, &value)) in radii.iter().zip(&k).enumerate() {
            assert!((table.at(r) - value).abs() < 1e-15, "knot {i}");
        }
        // Halfway in r² between knots 4 and 5 lies halfway in value; the
        // slope is 2 r times the segment's change per r².
        let r = (4.5f64 / 8.0).sqrt();
        let (value, slope) = table.with_slope(r);
        assert!((value - (k[4] + k[5]) / 2.0).abs() < 1e-15);
        assert!((slope - 2.0 * r * (k[5] - k[4]) * 8.0).abs() < 1e-12);
        // Along the first segment inside it, the last beyond the last knot.
        assert!((table.at(0.25) - (1.0 + (k[1] - 1.0) * 0.0625 * 8.0)).abs() < 1e-15);
        let beyond = 1.1f64;
        let expected = k[9] + (k[9] - k[8]) * (beyond * beyond - 9.0 / 8.0) * 8.0;
        assert!((table.at(beyond) - expected).abs() < 1e-15);
        assert!(super::RadialTable::knots(&[0.0], &[1.0]).is_none());
        assert!(super::RadialTable::knots(&[0.0, 0.5], &[1.0]).is_none());
        assert!(super::RadialTable::knots(&[0.5, 0.5], &[1.0, 1.0]).is_none());
        assert!(super::RadialTable::knots(&[-0.1, 0.5], &[1.0, 1.0]).is_none());
    }

    #[test]
    fn version_1_lookups_answer_as_the_database_before_the_2026_10_18_update() {
        let db = super::embedded_lens_db();
        for (maker, model) in super::CAMERAS_ADDED_2026_10_18 {
            assert!(
                super::camera_crop_factor(&db, maker, model).is_some(),
                "{model} is in the bundled database"
            );
        }
        // The DC-L10 is new: no crop factor without the added entries,
        // neither by name nor by the loose match.
        assert_eq!(
            super::camera_crop_factor(&db, "Panasonic", "DC-L10"),
            Some(2.21)
        );
        let added = super::CAMERAS_ADDED_2026_10_18;
        assert_eq!(
            super::camera_crop_factor_without(&db, "Panasonic", "DC-L10", added),
            None
        );
        assert_eq!(
            super::camera_crop_factor_loose_without(&db, "DC-L10", added),
            None
        );
        // A body the earlier database knew answers as before.
        assert_eq!(
            super::camera_crop_factor_without(&db, "Panasonic", "DC-LX100M2", added),
            super::camera_crop_factor(&db, "Panasonic", "DC-LX100M2")
        );
        assert!(super::camera_crop_factor(&db, "Panasonic", "DC-LX100M2").is_some());
    }

    /// Diffraction correction reads a body's crop factor from the bundled
    /// database at render time (bodies without FocalPlaneXResolution), so a
    /// database update that adds a body or changes a crop factor changes
    /// saved edits' exports. Before 1.0, additions can extend the current
    /// version's table. Keep the earlier version tables pinned and verify the
    /// previous current table without the additions before updating the hash.
    /// notes: benchmark-results/lens-pinning-2026-10-31/REPORT.md.
    fn camera_table_fingerprint(db: &LensDatabase) -> (usize, u64) {
        let mut rows: Vec<_> = db
            .cameras
            .iter()
            .map(|camera| {
                let names = |ns: &[MultiName]| {
                    ns.iter()
                        .map(|n| n.value.as_str())
                        .collect::<Vec<_>>()
                        .join("|")
                };
                format!(
                    "{}\t{}\t{}",
                    names(&camera.maker),
                    names(&camera.model),
                    camera.cropfactor
                )
            })
            .collect();
        rows.sort();
        // FNV-1a: stable across toolchains.
        let hash = rows
            .join("\n")
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
        (rows.len(), hash)
    }

    #[test]
    fn the_camera_crop_factors_diffraction_reads_are_those_its_versions_know() {
        assert_eq!(
            camera_table_fingerprint(&embedded_lens_db()),
            (1062, 0x48f282dd69e44a04),
            "the bundled database's camera table changed: verify the diffraction tables"
        );
    }

    #[test]
    fn earlier_diffraction_versions_keep_their_camera_table() {
        let mut db = embedded_lens_db();
        for (maker, model) in CAMERAS_ADDED_2026_12_07 {
            assert!(camera_crop_factor(&db, maker, model).is_some());
            assert_eq!(
                camera_crop_factor_without(&db, maker, model, CAMERAS_ADDED_2026_12_07),
                None
            );
            assert_eq!(
                camera_crop_factor_loose_without(&db, model, CAMERAS_ADDED_2026_12_07),
                None
            );
        }
        db.cameras
            .retain(|camera| !is_excluded(camera, CAMERAS_ADDED_2026_12_07));
        assert_eq!(camera_table_fingerprint(&db), (1059, 0x7e1de23d6a6d09ee));

        for (maker, model) in CAMERAS_ADDED_2026_11_11 {
            assert!(camera_crop_factor(&db, maker, model).is_some());
            assert_eq!(
                camera_crop_factor_without(&db, maker, model, CAMERAS_ADDED_2026_11_11),
                None
            );
        }
        db.cameras
            .retain(|camera| !is_excluded(camera, CAMERAS_ADDED_2026_11_11));
        assert_eq!(camera_table_fingerprint(&db), (1057, 0x54ec57bdc4d10421));
    }

    use super::*;

    /// lensfun's Canon RF 28mm F2.8 STM entry (full-frame calibration).
    const RF28: &str = r#"<lensdatabase><lens>
        <maker>Canon</maker><model>Canon RF 28mm F2.8 STM</model><mount>Canon RF</mount>
        <cropfactor>1.0</cropfactor>
        <calibration>
            <distortion model="ptlens" focal="28" a="0.023" b="-0.084" c="0.053"/>
            <vignetting model="pa" focal="28" aperture="2.8" distance="1000" k1="-2.0777" k2="2.2485" k3="-1.0106"/>
        </calibration>
    </lens></lensdatabase>"#;

    fn rf28() -> Lens {
        quick_xml::de::from_str::<LensDatabase>(RF28)
            .unwrap()
            .lenses
            .remove(0)
    }

    fn brightness(p: &LensDistortionParams, r: f64) -> f64 {
        let r2 = r * r;
        1.0 + r2 * (p.vig_k1 + r2 * (p.vig_k2 + r2 * p.vig_k3))
    }

    #[test]
    fn vignetting_radius_follows_the_crop_factor() {
        let lens = rf28();
        // Full frame: radius 1 is lensfun's own unit (half-diagonal).
        let ff = lens
            .get_distortion_params(28.0, Some(2.8), None, Some(1.0))
            .unwrap();
        assert!((brightness(&ff, 1.0) - (1.0 - 2.0777 + 2.2485 - 1.0106)).abs() < 1e-4);
        // APS-C (1.6×): the photo's corner lies at 1 / 1.6 of the lens's.
        let apsc = lens
            .get_distortion_params(28.0, Some(2.8), None, Some(1.6))
            .unwrap();
        let x: f64 = 1.0 / 1.6;
        let expected = 1.0 - 2.0777 * x.powi(2) + 2.2485 * x.powi(4) - 1.0106 * x.powi(6);
        assert!((brightness(&apsc, 1.0) - expected).abs() < 1e-4);
    }

    /// The built-in framing's minimum zoom is the corner-to-corner fit's
    /// centre scale d; a pincushion (d < 1) and lensfun's own conventions
    /// keep theirs.
    #[test]
    fn keeping_the_centre_scale_zooms_to_the_fits_constant_term() {
        let barrel = LensDistortionParams::ptlens(0.2, -0.5, 0.05, [0.0; 3]).keeping_centre_scale();
        assert!((barrel.zoom - 1.25).abs() < 1e-12);
        assert!(!barrel.exact_zoom);
        let pincushion =
            LensDistortionParams::ptlens(0.0, 0.03, 0.0, [0.0; 3]).keeping_centre_scale();
        assert_eq!(pincushion.zoom, 1.0);
        let mut own = LensDistortionParams::ptlens(0.2, -0.5, 0.05, [0.0; 3]);
        own.convention = super::lensfun_profile::CONVENTION;
        assert_eq!(own.keeping_centre_scale().zoom, 1.0);
    }

    fn tca_params(tca: &str) -> LensDistortionParams {
        let xml = format!(
            r#"<lensdatabase><lens>
                <maker>Test</maker><model>Test 35mm</model><mount>Test</mount>
                <cropfactor>1.0</cropfactor><aspect-ratio>3:2</aspect-ratio>
                <calibration>{tca}</calibration>
            </lens></lensdatabase>"#
        );
        quick_xml::de::from_str::<LensDatabase>(&xml)
            .unwrap()
            .lenses
            .remove(0)
            .get_distortion_params(35.0, None, None, Some(1.0))
            .unwrap()
    }

    /// lensfun's lateral CA reaches the warp with its radial terms: poly3's
    /// quadratic term exactly (Hugin radius 1 = half the shorter side of a
    /// 3:2 frame, the warp's 1 = half the diagonal), its linear term as the
    /// closest scale + growth with r², and the linear model's `kr`/`kb`.
    #[test]
    fn lateral_ca_keeps_the_profiles_radial_terms() {
        let hugin = 1.5f64.hypot(1.0);
        let quadratic = tca_params(
            r#"<tca model="poly3" focal="35" vr="1.0003" br="0.0002" vb="0.9998" bb="-0.0001"/>"#,
        );
        assert_eq!(quadratic.tca_vr, f64::from(1.0003f32));
        assert_eq!(quadratic.tca_vb, f64::from(0.9998f32));
        assert!((quadratic.tca_vr2 - f64::from(0.0002f32) * hugin * hugin).abs() < 1e-12);
        assert!((quadratic.tca_vb2 + f64::from(0.0001f32) * hugin * hugin).abs() < 1e-12);

        let linear = tca_params(r#"<tca model="linear" focal="35" kr="1.0004" kb="0.9997"/>"#);
        assert_eq!(linear.tca_vr, f64::from(1.0004f32));
        assert_eq!(linear.tca_vb, f64::from(0.9997f32));
        assert_eq!((linear.tca_vr2, linear.tca_vb2), (0.0, 0.0));

        // A linear radius term: the displacement left over is a small part of
        // the term's own.
        let (c, b) = (f64::from(0.0004f32), f64::from(-0.0001f32));
        let with_c = tca_params(&format!(
            r#"<tca model="poly3" focal="35" vr="1" cr="{c}" br="{b}" vb="1" cb="0" bb="0"/>"#
        ));
        let (mut left, mut term) = (0.0f64, 0.0f64);
        for i in 0..=100 {
            let r = i as f64 / 100.0;
            let x = hugin * r;
            let profile = 1.0 + c * x + b * x * x;
            let warp = with_c.tca_vr + with_c.tca_vr2 * r * r;
            left = left.max(r * (profile - warp).abs());
            term = term.max(r * (profile - 1.0).abs());
        }
        assert!(left < 0.15 * term, "left {left} of {term}");
        assert_eq!((with_c.tca_vb, with_c.tca_vb2), (1.0, 0.0));
    }

    /// The frame's crop factor where the photo states one (a crop mode),
    /// else the body's from the camera list, also by a looser model name.
    #[test]
    fn body_crop_factor_prefers_the_frame_then_the_camera_list() {
        let db = quick_xml::de::from_str::<LensDatabase>(
            r#"<lensdatabase><camera>
                <maker>Canon</maker><model>Canon EOS 7D</model><mount>Canon EF-S</mount>
                <cropfactor>1.611</cropfactor>
            </camera><camera>
                <maker>Nikon Corporation</maker><model>Nikon Z 7_2</model><mount>Nikon Z</mount>
                <cropfactor>1.0</cropfactor>
            </camera></lensdatabase>"#,
        )
        .unwrap();
        assert_eq!(
            body_crop_factor(&db, "Canon", "Canon EOS 7D", None),
            Some(1.611)
        );
        assert_eq!(
            body_crop_factor(&db, "Canon", "Canon EOS 7D", Some(1.5)),
            Some(1.5)
        );
        assert_eq!(
            body_crop_factor(&db, "Canon", "Canon EOS 7D", Some(40.0)),
            Some(1.611)
        );
        assert_eq!(body_crop_factor(&db, "Nikon", "Z 7 2", None), Some(1.0));
        assert_eq!(body_crop_factor(&db, "Sony", "ILCE-7C", None), None);
    }

    /// Prints the lens matched for each line of `$LENS_MATCH_CASES` (make,
    /// camera model and EXIF lens model, tab-separated) in the database at
    /// `$LENSFUN_DIR`: to compare two database versions.
    #[test]
    #[ignore = "tool: needs LENS_MATCH_CASES and LENSFUN_DIR"]
    fn print_lens_matches() {
        let db = load_lensfun_dir(std::path::Path::new(&std::env::var("LENSFUN_DIR").unwrap()));
        let cases = fs::read_to_string(std::env::var("LENS_MATCH_CASES").unwrap()).unwrap();
        for line in cases.lines() {
            let mut fields = line.split('\t');
            let (make, camera, lens) = (
                fields.next().unwrap_or(""),
                fields.next().unwrap_or(""),
                fields.next().unwrap_or(""),
            );
            let found = find_best_lens_match(&db, make, lens, camera);
            println!("MATCH\t{make}\t{camera}\t{lens}\t{found:?}");
        }
    }

    /// EXIF names from public sample RAWs (raw.pixls.us) against the bundled
    /// database: lenses matched before its update keep their entry (the
    /// Sony 16-50 kit zoom under its new name, same calibration), and lenses
    /// the update added are found (16-50 II, the Tamron 17-70 on Fujifilm X),
    /// also when the EXIF name ends in the maker's model code (B070X, F013).
    #[test]
    fn bundled_database_matches_sample_raw_lenses() {
        let db = embedded_lens_db();
        let cases = [
            (
                "FUJIFILM",
                "X-T5",
                "XF18mmF2 R",
                Some(("Fujifilm", "XF 18mm f/2 R")),
            ),
            (
                "NIKON CORPORATION",
                "NIKON Z 8",
                "NIKKOR Z 14-24mm f/2.8 S",
                Some(("Nikon", "Nikkor Z 14-24mm f/2.8 S")),
            ),
            (
                "SONY",
                "ILCE-7M4",
                "FE 50mm F2.5 G",
                Some(("Sony", "FE 50mm f/2.5 G")),
            ),
            (
                "SONY",
                "ILCE-7CR",
                "24-70mm F2.8 DG DN | Art 019",
                Some(("Sigma", "24-70mm F2.8 DG DN | Art 019")),
            ),
            (
                "NIKON CORPORATION",
                "NIKON Z f",
                "TAMRON 35-150mm F/2-2.8 Di III VXD A058Z",
                Some(("Tamron", "35-150mm F/2-2.8 Di III VXD")),
            ),
            (
                "SONY",
                "ILCE-5100",
                "E PZ 16-50mm F3.5-5.6 OSS",
                Some(("Sony", "E 16-50mm f/3.5-5.6 OSS PZ (Vers. I/II)")),
            ),
            (
                "SONY",
                "ILCE-6400A",
                "E PZ 16-50mm F3.5-5.6 OSS II",
                Some(("Sony", "E 16-50mm f/3.5-5.6 OSS PZ (Vers. I/II)")),
            ),
            (
                "FUJIFILM",
                "X-T30 III",
                "17-70mm F/2.8 DiIII-A VC RXD B070X",
                Some(("Tamron", "17-70mm F/2.8 Di III-A VC RXD")),
            ),
            (
                "SIGMA",
                "SIGMA fp L",
                "TAMRON SP 45mm F/1.8 Di VC USD F013",
                Some(("Tamron", "SP 45mm F/1.8 Di VC USD")),
            ),
        ];
        for (make, camera, lens, expected) in cases {
            let found = find_best_lens_match(&db, make, lens, camera);
            let expected = expected.map(|(m, l)| (m.to_string(), l.to_string()));
            assert_eq!(found, expected, "{make} {camera} {lens}");
        }
        // A recipe or preset that names the Sony kit zoom as it was called
        // before the update finds the renamed entry.
        let (name, _) =
            find_lens_by_display_name(&db, "Sony", "E 16-50mm f/3.5-5.6 OSS PZ").unwrap();
        assert_eq!(name, "E 16-50mm f/3.5-5.6 OSS PZ (Vers. I/II)");
        // Several lenses start with it, or none: no guess.
        assert!(find_lens_by_display_name(&db, "Sony", "FE 24-70mm").is_none());
        assert!(find_lens_by_display_name(&db, "Sony", "E 99mm f/1.0 Prototype").is_none());
        // A model code is dropped only when nothing matched with it, and
        // only a letters-and-digits code, never a focal length or aperture.
        assert_eq!(
            without_model_code("17-70mm F/2.8 DiIII-A VC RXD B070X"),
            Some("17-70mm F/2.8 DiIII-A VC RXD")
        );
        assert_eq!(without_model_code("RF 50mm F1.4"), None);
        assert_eq!(without_model_code("XF 18mm F2 R"), None);
        assert_eq!(without_model_code("EF 70-200mm"), None);
    }

    /// Rebuild the compatibility index from the previous bundled database:
    /// LENSFUN_DIR=/path/to/old/db cargo test -p rawtonic-engine print_display_name_index -- --ignored --nocapture
    /// Take the JSON between DISPLAY_NAME_INDEX markers; no files are written.
    #[test]
    #[ignore = "tool: requires LENSFUN_DIR pointing to the previous database"]
    fn print_display_name_index() {
        let db = load_lensfun_dir(std::path::Path::new(&std::env::var("LENSFUN_DIR").unwrap()));
        let mut rows: Vec<_> = db
            .lenses
            .iter()
            .map(|lens| {
                let maker = lens.get_maker();
                let siblings = lenses_for_maker(&db, &maker);
                [
                    maker,
                    lens.get_display_name(&siblings),
                    lens.get_canonical_model_name(),
                    lens.cropfactor.map(|v| v.to_string()).unwrap_or_default(),
                ]
            })
            .collect();
        rows.sort();
        println!(
            "DISPLAY_NAME_INDEX\n{}\nDISPLAY_NAME_INDEX",
            serde_json::to_string_pretty(&rows).unwrap()
        );
    }

    #[test]
    fn every_previous_display_name_keeps_its_lens_identity() {
        let db = embedded_lens_db();
        for row in previous_display_names() {
            let (_, lens) = find_lens_by_display_name(&db, &row[0], &row[1])
                .unwrap_or_else(|| panic!("lost saved choice: {} {}", row[0], row[1]));
            assert_eq!(
                lens.get_canonical_model_name(),
                row[2],
                "{} {}",
                row[0],
                row[1]
            );
            assert_eq!(
                lens.cropfactor,
                row[3].parse::<f32>().ok(),
                "{} {}",
                row[0],
                row[1]
            );
        }
    }

    /// Lensfun names the G3 X only "Canon PowerShot G3 X" (and "PowerShot
    /// G3 X (3:2)" in English), rawler "PowerShot G3 X": its mount, and so
    /// its fixed lens, were not found (LCOMP1). A recipe naming that lens by
    /// its database name rendered without it.
    #[test]
    fn maker_prefixed_cameras_and_database_lens_names_resolve() {
        let db = embedded_lens_db();
        for model in ["PowerShot G3 X", "Canon PowerShot G3 X"] {
            assert_eq!(
                camera_mounts(&db, "Canon", model),
                vec!["canonG3X"],
                "{model}"
            );
        }
        assert_eq!(
            camera_mounts(&db, "Canon", "PowerShot S120"),
            vec!["canonS120"]
        );
        let fixed = find_lens_by_camera_mount(&db, "Canon", "PowerShot G3 X").unwrap();
        let (maker, display) = lens_result(&db, fixed);
        assert_eq!(
            (maker.as_str(), display.as_str()),
            ("Canon", "PowerShot G3 X & compatibles")
        );
        for name in [
            "PowerShot G3 X & compatibles",
            "Canon PowerShot G3 X & compatibles",
        ] {
            let (shown, lens) = find_lens_by_display_name(&db, "Canon", name).unwrap();
            assert_eq!(shown, display, "{name}");
            assert!(std::ptr::eq(lens, fixed), "{name}");
        }
        // A translated name many lenses share names none of them.
        assert!(find_lens_by_display_name(&db, "Canon", "fixed lens").is_none());
        assert!(find_lens_by_display_name(&db, "Canon", "Canon PowerShot G99").is_none());
    }

    #[test]
    fn november_database_additions_resolve() {
        let db = embedded_lens_db();
        assert_eq!(camera_crop_factor(&db, "Sigma", "Sigma FP2"), Some(1.0));
        for (maker, model) in [
            ("Nikon", "Nikkor Z 24-70mm f/2.8 S II"),
            ("Nikon", "Nikkor Z 24mm f/1.8 S"),
            ("Fujifilm", "GF63mmF2.8 R WR"),
            ("Tamron", "70-300mm F/4.5-6.3 Di III RXD"),
            ("OM Digital Solutions", "OM 12-45mm F4.0"),
            ("OM Digital Solutions", "OM 40-150mm F4.0-5.6 R"),
            ("OM Digital Solutions", "OM 75-300mm F4.8-6.7 II"),
            ("OM Digital Solutions", "OM 14-42mm F3.5-5.6 EZ"),
        ] {
            assert!(
                find_lens_exact(&db, maker, model).is_some(),
                "{maker} {model}"
            );
        }
    }

    #[test]
    fn bundled_database_resolves_pergear_35mm() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/lensfun_db");
        let db = load_lensfun_dir(&dir);
        let lens = find_lens_exact(&db, "Pergear", "Pergear 35mm f/1.4").unwrap();
        assert_eq!(lens.get_maker(), "Pergear");
    }

    #[test]
    fn exif_lens_names_match_lensfun_names_exactly() {
        let db = quick_xml::de::from_str::<LensDatabase>(RF28).unwrap();
        assert!(find_lens_exact(&db, "Canon", "RF28mm F2.8 STM").is_some());
        assert!(find_lens_exact(&db, "Canon", "RF28mm F2.8").is_none());
        assert!(find_lens_exact(&db, "Canon", "RF35mm F1.8 MACRO IS STM").is_none());
        // Sigma lines: "| Contemporary 015" in the EXIF is lensfun's "| C".
        assert_eq!(
            normalized_lens_name("150-600mm F5-6.3 DG OS HSM | Contemporary 015", "Canon"),
            normalized_lens_name("Sigma 150-600mm f/5-6.3 DG OS HSM | C", "Canon")
        );
        assert_ne!(
            normalized_lens_name("150-600mm F5-6.3 DG OS HSM | Sports 014", "Canon"),
            normalized_lens_name("Sigma 150-600mm f/5-6.3 DG OS HSM | C", "Canon")
        );
    }

    #[test]
    fn distortion_is_evaluated_in_hugin_units() {
        let lens = rf28();
        let p = lens
            .get_distortion_params(28.0, None, None, Some(1.0))
            .unwrap();
        assert_eq!(p.model, 1);
        // Hugin radius = 1.803 × photo radius for a 3:2 full-frame photo.
        let (a, b, c) = (0.023, -0.084, 0.053);
        let hugin = |x: f64| a * x.powi(3) + b * x * x + c * x + (1.0 - a - b - c);
        let warp = |r: f64| p.k1 * r.powi(3) + p.k2 * r * r + p.k3 * r + (1.0 - p.k1 - p.k2 - p.k3);
        let s = 1.5f64.hypot(1.0);
        for r in [0.25, 0.5, 0.75, 1.0] {
            let expected = hugin(s * r) / hugin(s);
            assert!(
                (warp(r) - expected).abs() < 2e-3,
                "r {r}: {} vs {expected}",
                warp(r)
            );
        }
    }
}
