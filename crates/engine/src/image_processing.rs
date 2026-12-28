use crate::guided_perspective::{GuideLine, count_valid_lines, guided_homography};
use crate::lens_correction::RadialTable;
use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Vec2, Vec3};
use image::{DynamicImage, GenericImageView, Rgb32FImage};
use imageproc::geometric_transformations::Projection;
use nalgebra::{Matrix3 as NaMatrix3, Vector3 as NaVector3};
use rawtonic_recipe::detail;
use rawtonic_recipe::effects;
use rawtonic_recipe::geometry;
use rawtonic_recipe::masks;
use rawtonic_recipe::{StoredRef, tone};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::json;
use std::borrow::Cow;
use std::f32::consts::PI;

use crate::masks::MaskDefinition;
use crate::recipe_versions::{
    AutoCaVersion, DefringeVersion, FringeVersion, RecipeVersions, RenderVersion,
};

pub trait IntoCowImage<'a> {
    fn into_cow(self) -> Cow<'a, DynamicImage>;
}

impl<'a> IntoCowImage<'a> for DynamicImage {
    fn into_cow(self) -> Cow<'a, DynamicImage> {
        Cow::Owned(self)
    }
}

impl<'a> IntoCowImage<'a> for &'a DynamicImage {
    fn into_cow(self) -> Cow<'a, DynamicImage> {
        Cow::Borrowed(self)
    }
}

impl<'a> IntoCowImage<'a> for Cow<'a, DynamicImage> {
    fn into_cow(self) -> Cow<'a, DynamicImage> {
        self
    }
}

impl<'a> IntoCowImage<'a> for &'a std::sync::Arc<DynamicImage> {
    fn into_cow(self) -> Cow<'a, DynamicImage> {
        Cow::Borrowed(self.as_ref())
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ImageMetadata {
    pub version: u32,
    pub rating: u8,
    pub adjustments: Value,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    /// A copy of the EXIF map read from the file that builds before SCW1
    /// stored with every edit (a field absent from it was removed); reduced
    /// to `exif_overrides` by the photo's next write
    /// (`rawtonic_export::exif_processing::overrides_of_copy`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exif: Option<std::collections::HashMap<String, String>>,
    /// The user's own EXIF over the original's
    /// (`rawtonic_export::exif_processing::with_exif_overrides`): a field
    /// with text replaces the file's, an empty one removes it, one absent
    /// is the file's (SCW1).
    #[serde(
        default,
        rename = "exifOverrides",
        skip_serializing_if = "Option::is_none"
    )]
    pub exif_overrides: Option<std::collections::HashMap<String, String>>,
    /// Named snapshots of the development as a sidecar holds them
    /// (`rawtonic_catalog::snapshots::for_sidecar`), kept as they are by
    /// every sidecar edit; for a library photograph the library's are
    /// authoritative.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snapshots: Vec<Value>,
    /// The snapshots' long strings, each once, by SHA-256.
    #[serde(
        default,
        rename = "snapshotStrings",
        skip_serializing_if = "serde_json::Map::is_empty"
    )]
    pub snapshot_strings: serde_json::Map<String, Value>,
    /// Fields owned by another editor or a newer version of this one.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

impl Default for ImageMetadata {
    fn default() -> Self {
        ImageMetadata {
            version: 1,
            rating: 0,
            adjustments: Value::Null,
            tags: None,
            exif: None,
            exif_overrides: None,
            snapshots: Vec::new(),
            snapshot_strings: serde_json::Map::new(),
            extra: serde_json::Map::new(),
        }
    }
}

/// Keep extension keys from the current recipe when replacing an edited
/// recipe. A replacement that starts a new edit must keep its sparse form:
/// adding a key would make the renderer interpret it as a legacy edit.
pub fn keep_adjustment_extensions(previous: &Value, replacement: &mut Value) -> bool {
    if is_new_recipe(replacement) {
        return false;
    }
    let (Some(previous), Some(replacement)) = (previous.as_object(), replacement.as_object_mut())
    else {
        return false;
    };
    let mut changed = false;
    for (key, value) in previous {
        if replacement.get(key) != Some(value) && !owns_adjustment(key) {
            replacement.insert(key.clone(), value.clone());
            changed = true;
        }
    }
    changed
}

fn owns_adjustment(key: &str) -> bool {
    use rawtonic_recipe::ts::SECTIONS;
    SECTIONS.iter().flat_map(|section| section.fields).any(|field| field.name() == key)
        || crate::recipe_versions::PHOTO_VERSION_KEYS.iter().any(|field| field.key == key)
        || crate::recipe_versions::PART_VERSION_KEYS.contains(&key)
        // The recipe registry is still being migrated. These settings also
        // belong to the editor, including fields it removes on reset or undo.
        || matches!(
            key,
            "aiDenoise" | "aiDenoiseQuality" | "aiPatches" | "appliedStyle" | "baseCurve"
                | "cameraProfile" | "colorLabel" | "curveMode" | "curves" | "developDefaults"
                | "developDefaultsSettings" | "faceRetouch" | "frameSize" | "levels"
                | "negative" | "parametricCurve" | "pointCurves" | "redEyes" | "regionCurve"
                | "relightDepth" | "relightDepthAmount" | "relightLights" | "relightOriginalLight"
                | "relightSkinReflections" | "sectionVisibility" | "showClipping" | "spots" | "toneMapper"
        )
}

pub use rawtonic_recipe::geometry::Crop;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct GeometryParams {
    pub distortion: f32,
    pub vertical: f32,
    pub horizontal: f32,
    pub rotate: f32,
    pub aspect: f32,
    pub scale: f32,
    pub x_offset: f32,
    pub y_offset: f32,
    pub lens_distortion_amount: f32,
    pub lens_vignette_amount: f32,
    pub lens_tca_amount: f32,
    pub lens_distortion_enabled: bool,
    pub lens_tca_enabled: bool,
    pub lens_vignette_enabled: bool,
    pub lens_dist_k1: f32,
    pub lens_dist_k2: f32,
    pub lens_dist_k3: f32,
    pub lens_model: u32,
    /// Lens model 2: the distortion factor at uniform knots from the centre
    /// to `lens_table_end` (`lens_correction::RadialTable`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lens_table: Vec<f32>,
    #[serde(default)]
    pub lens_table_end: f32,
    /// Lens model 3: the radii of `lens_table`'s knots
    /// (`lens_correction::RadialTable::knots`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lens_table_radii: Vec<f32>,
    /// The profile is the camera's own measured data (lensCorrectionMode
    /// "camera"): applied exactly. Database profiles keep the inherited
    /// RapidRAW strengths (distortion ×2.5, vignetting ×0.8 at 100 %).
    pub lens_profile_exact: bool,
    /// Minimum zoom of the corrected frame (`zoom` of the lens parameters).
    pub lens_zoom: f32,
    /// `LensDistortionParams::exact_zoom`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lens_zoom_exact: bool,
    /// The lens distortion's centre (`LensDistortionParams::centre_x`,
    /// `centre_y`): offset from the frame's centre relative to its half
    /// diagonal, read only with `lens_zoom_exact` ([`lens_centre`]).
    #[serde(default, skip_serializing_if = "is_no_lens_centre")]
    pub lens_centre: [f32; 2],
    /// A lensfun profile resolved under its own conventions
    /// (`LensDistortionParams::convention` ≥ 1): the distortion runs about
    /// the middle of the pixel grid ([`lens_centre`]), and the lens
    /// correction fills the frame exactly: every border pixel checked, no
    /// margin, as with `lens_zoom_exact`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lens_fill_exact: bool,
    pub tca_vr: f32,
    pub tca_vb: f32,
    /// Growth of tca_vr / tca_vb with the squared relative radius.
    #[serde(default)]
    pub tca_vr2: f32,
    #[serde(default)]
    pub tca_vb2: f32,
    /// Growth of tca_vr / tca_vb with the relative radius itself (lensfun's
    /// poly3 linear term, `LensDistortionParams::tca_vr1`).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub tca_vr1: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub tca_vb1: f32,
    pub vig_k1: f32,
    pub vig_k2: f32,
    pub vig_k3: f32,
    #[serde(default)]
    pub guided_lines: Vec<GuideLine>,
    #[serde(default)]
    pub guided_perspective_enabled: bool,
    /// Upright corrections (guidedPerspective.upright set) zoom to fill the
    /// frame unless `autoCrop` (Constrain crop) is false.
    pub guided_fill: bool,
    /// Lightroom's Remove Chromatic Aberration / Capture One's analysis:
    /// red and blue scaled to green by the photo's own edges
    /// (`lateral_ca::estimate`), instead of the lens profile's TCA.
    #[serde(default)]
    pub auto_ca: bool,
    /// The estimate `auto_ca` uses (`lateral_ca::version_of`).
    #[serde(default)]
    pub auto_ca_version: u64,
    /// `auto_ca` replaces the lens data's own TCA only where it measures
    /// clearly better (`lateral_ca::competes`, `estimate_versus`).
    #[serde(default)]
    pub auto_ca_versus_own: bool,
    /// Resampling keeps negative (wide-gamut) channels where the source has
    /// them (`renderVersion` 2, `bicubic_floor`).
    #[serde(default)]
    pub keep_negative: bool,
    /// The warp's arithmetic in f32 with each pixel placed directly
    /// (`renderVersion` 6, [`F32_WARP_RENDER_VERSION`]): the arithmetic the
    /// GPU warp does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub f32_warp: bool,
    /// The warp runs on the GPU (`renderVersion` 7,
    /// [`GPU_WARP_RENDER_VERSION`], `warp_gpu`) for every use of it alike;
    /// on the CPU with `f32_warp` only where `warp_gpu::runs_for` says no.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gpu_warp: bool,
    /// The source holds sRGB-encoded values (a non-RAW photograph; the
    /// shader decodes them, `initial_linear_at`): lens vignetting, a loss of
    /// linear light, is applied to the decoded values and encoded again. Not
    /// a recipe key: the caller's `is_raw` ([`geometry_params_for`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub srgb_base: bool,
    /// Manual lens vignetting (`manual_vignette`): amount −100…+100, 0 =
    /// none.
    #[serde(default, skip_serializing_if = "is_no_manual_vignette")]
    pub manual_vignette_amount: f32,
    /// Its midpoint, 0…100.
    #[serde(
        default = "default_manual_vignette_midpoint",
        skip_serializing_if = "is_default_manual_vignette_midpoint"
    )]
    pub manual_vignette_midpoint: f32,
}

fn is_zero_f32(value: &f32) -> bool {
    *value == 0.0
}

fn is_no_lens_centre(centre: &[f32; 2]) -> bool {
    *centre == [0.0; 2]
}

/// Where the lens distortion and the framing zoom before it run about: the
/// frame centre (`cx`, `cy`), or with a lens correction and the camera's
/// exact framing the distortion's own centre (`GeometryParams::lens_centre`,
/// Nikon Z's per-shot optical centre; notes: parity-gaps/G71). Without an
/// offset it is (`cx`, `cy`) themselves, so the arithmetic is unchanged.
fn lens_centre(
    params: &GeometryParams,
    has_lens_correction: bool,
    cx: f32,
    cy: f32,
    hd: f64,
) -> (f32, f32) {
    let [ox, oy] = params.lens_centre;
    if has_lens_correction && params.lens_fill_exact {
        // The middle of the pixel grid: pixel centres run 0 … width − 1
        // (`interpolate_pixel`), so the frame's centre is half a pixel
        // before (`cx`, `cy`) = (width / 2, height / 2), which every warp
        // before lensfun's conventions keeps.
        return (cx - 0.5, cy - 0.5);
    }
    if has_lens_correction && params.lens_zoom_exact && (ox != 0.0 || oy != 0.0) {
        (
            (f64::from(cx) + f64::from(ox) * hd) as f32,
            (f64::from(cy) + f64::from(oy) * hd) as f32,
        )
    } else {
        (cx, cy)
    }
}

fn default_manual_vignette_midpoint() -> f32 {
    50.0
}

fn is_no_manual_vignette(amount: &f32) -> bool {
    *amount == 0.0
}

fn is_default_manual_vignette_midpoint(midpoint: &f32) -> bool {
    *midpoint == 50.0
}

impl Default for GeometryParams {
    fn default() -> Self {
        Self {
            distortion: 0.0,
            vertical: 0.0,
            horizontal: 0.0,
            rotate: 0.0,
            aspect: 0.0,
            scale: 100.0,
            x_offset: 0.0,
            y_offset: 0.0,
            lens_distortion_amount: 1.0,
            lens_vignette_amount: 1.0,
            lens_tca_amount: 1.0,
            lens_distortion_enabled: true,
            lens_tca_enabled: true,
            lens_vignette_enabled: true,
            lens_dist_k1: 0.0,
            lens_dist_k2: 0.0,
            lens_dist_k3: 0.0,
            lens_model: 0,
            lens_table: Vec::new(),
            lens_table_end: 0.0,
            lens_table_radii: Vec::new(),
            lens_profile_exact: false,
            lens_zoom: 1.0,
            lens_zoom_exact: false,
            lens_centre: [0.0; 2],
            lens_fill_exact: false,
            tca_vr: 1.0,
            tca_vb: 1.0,
            tca_vr2: 0.0,
            tca_vb2: 0.0,
            tca_vr1: 0.0,
            tca_vb1: 0.0,
            vig_k1: 0.0,
            vig_k2: 0.0,
            vig_k3: 0.0,
            guided_lines: Vec::new(),
            guided_perspective_enabled: false,
            guided_fill: false,
            auto_ca: false,
            auto_ca_version: 0,
            auto_ca_versus_own: false,
            keep_negative: false,
            f32_warp: false,
            gpu_warp: false,
            srgb_base: false,
            manual_vignette_amount: 0.0,
            manual_vignette_midpoint: 50.0,
        }
    }
}

pub fn get_geometry_params_from_json(adjustments: &serde_json::Value) -> GeometryParams {
    let render = RenderVersion::of(adjustments);
    let stored = StoredRef::new(adjustments);
    let geometry = geometry::resolve(stored);
    let lens = rawtonic_recipe::lens::resolve(stored);
    let guided_fill = geometry.guided.fill();
    let profile = &lens.profile;
    let knots = |knots: &[f64]| knots.iter().map(|&v| v as f32).collect::<Vec<f32>>();

    let mut params = GeometryParams {
        distortion: geometry.distortion.get() as f32,
        vertical: geometry.vertical.get() as f32,
        horizontal: geometry.horizontal.get() as f32,
        rotate: geometry.rotate.get() as f32,
        aspect: geometry.aspect.get() as f32,
        scale: geometry.scale.get() as f32,
        x_offset: geometry.x_offset.get() as f32,
        y_offset: geometry.y_offset.get() as f32,

        lens_distortion_amount: lens.distortion_amount.get() as f32 / 100.0,
        lens_vignette_amount: lens.vignette_amount.get() as f32 / 100.0,
        lens_tca_amount: lens.tca_amount.get() as f32 / 100.0,
        lens_distortion_enabled: lens.distortion_enabled,
        lens_tca_enabled: lens.tca_enabled,
        lens_vignette_enabled: lens.vignette_enabled,

        lens_dist_k1: profile.k1 as f32,
        lens_dist_k2: profile.k2 as f32,
        lens_dist_k3: profile.k3 as f32,
        lens_model: profile.model as u32,
        lens_table: knots(&profile.table),
        lens_table_end: profile.table_end as f32,
        lens_table_radii: knots(&profile.table_radii),
        lens_profile_exact: lens.mode.is_camera(),
        lens_zoom: profile.zoom as f32,
        lens_zoom_exact: profile.exact_zoom,
        lens_centre: profile.centre.map(|v| v as f32),
        lens_fill_exact: profile.convention >= u64::from(crate::lens_correction::CONVENTION),
        tca_vr: profile.tca_vr as f32,
        tca_vb: profile.tca_vb as f32,
        tca_vr2: profile.tca_vr2 as f32,
        tca_vb2: profile.tca_vb2 as f32,
        tca_vr1: profile.tca_vr1 as f32,
        tca_vb1: profile.tca_vb1 as f32,
        vig_k1: profile.vig_k1 as f32,
        vig_k2: profile.vig_k2 as f32,
        vig_k3: profile.vig_k3 as f32,
        guided_lines: geometry.guided.lines,
        guided_perspective_enabled: geometry.guided.enabled,
        guided_fill,
        auto_ca: false,
        auto_ca_version: AutoCaVersion::of(adjustments).get(),
        auto_ca_versus_own: false,
        keep_negative: render.keeps_negative(),
        f32_warp: render.f32_warp(),
        gpu_warp: render.gpu_warp(),
        srgb_base: false,
        manual_vignette_amount: lens.manual_vignette_amount.get() as f32,
        manual_vignette_midpoint: lens.manual_vignette_midpoint.get() as f32,
    };
    // A film negative's base already holds the vignetting correction (made
    // on the scan by `negative::apply_for_recipe`).
    if crate::negative::is_converted(adjustments) {
        params.lens_vignette_enabled = false;
        params.manual_vignette_amount = 0.0;
    }
    let own = has_own_tca(&params);
    params.auto_ca = crate::lateral_ca::applies(adjustments, own);
    params.auto_ca_versus_own = !params.auto_ca
        && crate::lateral_ca::competes(
            adjustments,
            own && (params.lens_tca_amount - 1.0).abs() < 1e-4,
        );
    params.auto_ca |= params.auto_ca_versus_own;
    params
}

/// [`get_geometry_params_from_json`] for a source that is a RAW's linear
/// decode (`is_raw`) or a photograph's sRGB-encoded values
/// ([`GeometryParams::srgb_base`]).
pub fn geometry_params_for(adjustments: &serde_json::Value, is_raw: bool) -> GeometryParams {
    GeometryParams {
        srgb_base: !is_raw,
        ..get_geometry_params_from_json(adjustments)
    }
}

/// Whether the warp of `params` shades pixels (lens vignetting).
pub fn shades_lens_vignetting(params: &GeometryParams) -> bool {
    params.lens_vignette_enabled
        && (params.vig_k1.abs() > 1e-6 || params.vig_k2.abs() > 1e-6 || params.vig_k3.abs() > 1e-6)
        && (params.lens_vignette_amount as f64) * lens_strength(params).1 > 0.01
}

/// The sRGB transfer function's decode and its inverse in f32 and f64:
/// the decode as the shader's `srgb_to_linear` (linear below the knee,
/// negative values included), the encode its inverse on every value (not
/// clamped, so values above 1 and negative ones survive the round trip).
macro_rules! srgb_transfer {
    ($decode:ident, $encode:ident, $t:ty) => {
        #[inline(always)]
        fn $decode(value: $t) -> $t {
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }

        #[inline(always)]
        fn $encode(value: $t) -> $t {
            if value <= 0.0031308 {
                value * 12.92
            } else {
                1.055 * value.powf(1.0 / 2.4) - 0.055
            }
        }
    };
}
srgb_transfer!(srgb_decode, srgb_encode, f32);
srgb_transfer!(srgb_decode64, srgb_encode64, f64);

/// Whether the lens correction carries a lateral CA correction of its own
/// (camera data or a profile's TCA), which the automatic default leaves
/// in place.
fn has_own_tca(params: &GeometryParams) -> bool {
    params.lens_tca_enabled
        && ((params.tca_vr - 1.0).abs() > 1e-6
            || (params.tca_vb - 1.0).abs() > 1e-6
            || params.tca_vr2.abs() > 1e-9
            || params.tca_vb2.abs() > 1e-9
            || params.tca_vr1.abs() > 1e-9
            || params.tca_vb1.abs() > 1e-9)
}

/// The lens data's own lateral CA correction at its amount: red and blue
/// scale at the centre (`vr`, `vb`) and their growth to the corners
/// (`vr2`, `vb2`), as the warp applies them.
fn own_tca(params: &GeometryParams) -> (f32, f32, f32, f32) {
    let vr = if (params.tca_vr - 1.0).abs() > 1e-5 {
        params.tca_vr + (1.0 - params.tca_vr) * (1.0 - params.lens_tca_amount)
    } else {
        1.0
    };
    let vb = if (params.tca_vb - 1.0).abs() > 1e-5 {
        params.tca_vb + (1.0 - params.tca_vb) * (1.0 - params.lens_tca_amount)
    } else {
        1.0
    };
    let amount = params.lens_tca_amount;
    (vr, vb, params.tca_vr2 * amount, params.tca_vb2 * amount)
}

/// The growth of the red and blue scales with the relative radius itself
/// (`tca_vr1`, `tca_vb1`) at the lens data's CA amount, as the warp applies
/// them beside [`own_tca`].
fn own_tca_linear(params: &GeometryParams) -> (f32, f32) {
    let amount = params.lens_tca_amount;
    (params.tca_vr1 * amount, params.tca_vb1 * amount)
}

/// `own_tca` as the model the automatic estimate competes with
/// (`lateral_ca::estimate_versus`): a linear radius term (lensfun's poly3)
/// as the closest scale and growth with r² over the frame, since the
/// estimate's model has no such term (the warp itself applies it exactly).
pub fn own_tca_model(params: &GeometryParams) -> crate::lateral_ca::CaModel {
    let (vr, vb, vr2, vb2) = own_tca(params);
    let (vr1, vb1) = own_tca_linear(params);
    let channel = |v: f32, v1: f32, v2: f32| -> (f32, f32) {
        if v1 == 0.0 {
            return (v - 1.0, v2);
        }
        let curve: Vec<(f64, f64)> = (0..=64)
            .map(|i| {
                let r = f64::from(i) / 64.0;
                let scale = f64::from(v) - 1.0 + f64::from(v1) * r + f64::from(v2) * r * r;
                (r, scale)
            })
            .collect();
        crate::embedded_lens::fit_chromatic(&curve)
            .filter(|(a, b)| a.is_finite() && b.is_finite())
            .map_or((v - 1.0, v2), |(a, b)| (a as f32, b as f32))
    };
    crate::lateral_ca::CaModel {
        red: channel(vr, vr1, vr2),
        blue: channel(vb, vb1, vb2),
    }
}

/// Whether lens model `model` is a PTLens polynomial (`r (a r³ + b r² + c r
/// + d)`): model 1 with d = 1 − a − b − c (corner to corner), or
/// `MODEL_PTLENS_UNSCALED` with d = 1 (lensfun's own scale).
fn is_ptlens_model(model: u32) -> bool {
    model == 1 || model == crate::lens_correction::MODEL_PTLENS_UNSCALED
}

/// The constant term d of a PTLens lens model (`is_ptlens_model`).
#[inline(always)]
fn ptlens_d(unit: bool, a: f64, b: f64, c: f64) -> f64 {
    if unit { 1.0 } else { 1.0 - a - b - c }
}

/// `DynamicImage::thumbnail`, also right for float images: the image crate
/// (0.25.10) rounds its box average with `+ n / 2` before an integer-style
/// division, which for f32 pixels adds 0.5 to every value. Integer images
/// keep the crate's thumbnail; float images (as the editor decodes every
/// photograph) are area-averaged by `downscale_f32_image`.
pub fn thumbnail(image: &DynamicImage, nwidth: u32, nheight: u32) -> DynamicImage {
    match image {
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => {
            downscale_f32_image(image, nwidth, nheight)
        }
        _ => image.thumbnail(nwidth, nheight),
    }
}

pub fn downscale_f32_image(image: &DynamicImage, nwidth: u32, nheight: u32) -> DynamicImage {
    downscale_f32(image, nwidth, nheight, true)
}

/// `image` reduced to fit `nwidth` x `nheight` (aspect kept, as
/// [`downscale_f32_image`]) with the export's Lanczos3 filter
/// ([`crate::lanczos`]), in the linear light the photograph is decoded in,
/// negative ringing clamped to zero while colours beyond sRGB keep their
/// negative channels (`lanczos::resize_wide_gamut`, as the export's
/// full-resolution develop keeps them). For the reduced copies the display
/// renders instead of the photograph (fit view, Library loupe, Standard
/// preview, thumbnails): they must show what the export shows at that size,
/// and the export is resized with this filter. The area average of
/// [`downscale_f32_image`] keeps only 0.3–0.7 of the power between 0.2 and
/// 0.5 cycles per pixel that the export resized to the same size keeps,
/// and two such reductions in a row (fit view: to its headroom, then to the
/// view) keep less still (notes: benchmark-results/tpx-thumb-parity-2026-11-12).
/// Never enlarges.
pub fn resample_f32_image(image: &DynamicImage, nwidth: u32, nheight: u32) -> DynamicImage {
    let (width, height) = image.dimensions();
    if nwidth == 0 || nheight == 0 || (nwidth >= width && nheight >= height) {
        return image.clone();
    }
    let ratio = (nwidth as f32 / width as f32).min(nheight as f32 / height as f32);
    let new_w = (width as f32 * ratio).round() as u32;
    let new_h = (height as f32 * ratio).round() as u32;
    if new_w == 0 || new_h == 0 {
        return image.clone();
    }
    let rgb = match image {
        DynamicImage::ImageRgb32F(buffer) => std::borrow::Cow::Borrowed(buffer),
        other => std::borrow::Cow::Owned(other.to_rgb32f()),
    };
    // Negative channels (colours beyond sRGB) kept as the export's
    // full-resolution develop keeps them, ringing cut at 0, NaN as the area
    // average leaves it: 0.
    DynamicImage::ImageRgb32F(crate::lanczos::resize_wide_gamut(&rgb, new_w, new_h))
}

/// A rendered sRGB image (8 or 16 bit) reduced to fit `nwidth` x `nheight`
/// as [`resample_f32_image`] does (Lanczos3 in linear light), returned as
/// 8-bit sRGB: the grid tile reduced from the rendered thumbnail, as the
/// export would be at that size. Float images are taken as they are
/// ([`thumbnail`]: their encoding is not known here). Never enlarges.
pub fn resample_display_image(image: &DynamicImage, nwidth: u32, nheight: u32) -> DynamicImage {
    if matches!(
        image,
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_)
    ) {
        return thumbnail(image, nwidth, nheight);
    }
    let (width, height) = image.dimensions();
    if nwidth == 0 || nheight == 0 || (nwidth >= width && nheight >= height) {
        return image.clone();
    }
    let Some((new_w, new_h)) = reduced_size(image.dimensions(), nwidth, nheight) else {
        return resample_display_image_via_float(image, nwidth, nheight);
    };
    // 8-bit sources (a camera's JPEG: every never-edited RAW's tile) are
    // read through a table of their linear values instead of a float copy
    // of the whole image first: the same values, without 12 bytes per source
    // pixel for every tile made (notes: benchmark-results/adf2-2026-11-22).
    let rgb = match image {
        DynamicImage::ImageRgb8(buffer) => std::borrow::Cow::Borrowed(buffer),
        DynamicImage::ImageRgba8(_) => std::borrow::Cow::Owned(image.to_rgb8()),
        _ => return resample_display_image_via_float(image, nwidth, nheight),
    };
    let mut reduced =
        crate::lanczos::resize_mapped_rgb8_linear(&rgb, srgb8_linear_table(), new_w, new_h);
    // `resize_wide_gamut` of a source without negative values.
    reduced.iter_mut().for_each(|v| *v = v.max(0.0));
    srgb8_of_linear(&reduced)
}

/// The grid's two tiles of `image` ([`resample_display_image`] to fit
/// `large` and `small` pixels square), the small one reduced from the large
/// one (to the size the direct fit gives) when that is at least 2.5 times
/// its size. Most of a reduction's work is its pass over the full source,
/// of a similar size for both tiles, so the small tile from the large one
/// costs a fraction of a second direct reduction (single-thread timings in
/// notes: benchmark-results/adf2-2026-11-22). Measured at the default sizes (480 from 1280): stripes of 0.1–0.45
/// cycles per small-tile pixel keep 1.00–1.01 of the direct reduction's
/// contrast (notes: benchmark-results/adf2-2026-11-22); at a ratio of 2
/// (640 from 1280) about 0.96 at 0.45 cycles, so smaller ratios reduce the
/// source directly.
pub fn resample_display_pair(
    image: &DynamicImage,
    large: u32,
    small: u32,
) -> (DynamicImage, DynamicImage) {
    let large_tile = resample_display_image(image, large, large);
    let cascade = match (&large_tile, reduced_size(image.dimensions(), small, small)) {
        (DynamicImage::ImageRgb8(tile), Some(size))
            if tile.dimensions() != image.dimensions()
                && u64::from(tile.width().max(tile.height())) * 2 >= u64::from(small) * 5 =>
        {
            Some((tile, size))
        }
        _ => None,
    };
    let small_tile = match cascade {
        Some((tile, (w, h))) => {
            let mut reduced =
                crate::lanczos::resize_mapped_rgb8_linear(tile, srgb8_linear_table(), w, h);
            reduced.iter_mut().for_each(|v| *v = v.max(0.0));
            srgb8_of_linear(&reduced)
        }
        None => resample_display_image(image, small, small),
    };
    (large_tile, small_tile)
}

/// The size [`resample_f32_image`] reduces `dimensions` to so it fits
/// `nwidth` x `nheight`; `None` where it leaves the image as it is.
fn reduced_size((width, height): (u32, u32), nwidth: u32, nheight: u32) -> Option<(u32, u32)> {
    if nwidth == 0 || nheight == 0 || (nwidth >= width && nheight >= height) {
        return None;
    }
    let ratio = (nwidth as f32 / width as f32).min(nheight as f32 / height as f32);
    let new_w = (width as f32 * ratio).round() as u32;
    let new_h = (height as f32 * ratio).round() as u32;
    (new_w != 0 && new_h != 0 && (new_w, new_h) != (width, height)).then_some((new_w, new_h))
}

/// sRGB's decoding to linear light of a value in 0..=1.
fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The linear value of each 8-bit sRGB code, as [`resample_display_image`]
/// computes it from the code's float value (`to_rgb32f`).
fn srgb8_linear_table() -> &'static [f32; 256] {
    static TABLE: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let codes = image::RgbImage::from_fn(256, 1, |x, _| image::Rgb([x as u8; 3]));
        let floats = DynamicImage::ImageRgb8(codes).to_rgb32f();
        std::array::from_fn(|code| srgb_to_linear(floats.get_pixel(code as u32, 0)[0]))
    })
}

/// [`resample_display_image`] through a float copy of the whole image (its
/// 16-bit sources).
fn resample_display_image_via_float(
    image: &DynamicImage,
    nwidth: u32,
    nheight: u32,
) -> DynamicImage {
    let mut linear = image.to_rgb32f();
    for v in linear.iter_mut() {
        *v = srgb_to_linear(*v);
    }
    let reduced = resample_f32_image(&DynamicImage::ImageRgb32F(linear), nwidth, nheight);
    let reduced = reduced
        .as_rgb32f()
        .expect("resample_f32_image returns RGB f32");
    srgb8_of_linear(reduced)
}

/// A linear-light float image encoded as 8-bit sRGB (clamped to 0..=1).
fn srgb8_of_linear(reduced: &image::Rgb32FImage) -> DynamicImage {
    let mut out = image::RgbImage::new(reduced.width(), reduced.height());
    // Rows in parallel: a tile's encode was a tenth of its CPU time, on the
    // tile's own thread (notes: benchmark-results/adf3-2026-11-23).
    let row = reduced.width() as usize * 3;
    out.par_chunks_mut(row.max(1))
        .zip(reduced.as_raw().par_chunks(row.max(1)))
        .for_each(|(out, line)| {
            for (o, &v) in out.iter_mut().zip(line) {
                let v = v.clamp(0.0, 1.0);
                let e = if v <= 0.003_130_8 {
                    v * 12.92
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                };
                *o = (e * 255.0).round() as u8;
            }
        });
    DynamicImage::ImageRgb8(out)
}

/// [`downscale_f32_image`] that keeps negative channels (wide-gamut colours
/// outside the working space) instead of clamping them to zero: the scope
/// render's copy must develop like the frames it describes.
pub fn downscale_f32_image_signed(image: &DynamicImage, nwidth: u32, nheight: u32) -> DynamicImage {
    downscale_f32(image, nwidth, nheight, false)
}

/// Two `nwidth` x `nheight` copies of a frame, each pixel standing for one
/// block of it ([`block_extreme_pixels`]), and where each copy pixel was
/// taken from (row-major pixel index into the frame), so that whatever
/// depends on a pixel's position (a layer mask) can be read there.
pub struct BlockExtremes {
    /// Per block the pixel whose brightest channel is highest.
    pub brightest: DynamicImage,
    pub brightest_at: Vec<u32>,
    /// Per block the pixel whose darkest channel is lowest (signed).
    pub darkest: DynamicImage,
    pub darkest_at: Vec<u32>,
}

/// Per block of an `nwidth` x `nheight` grid over `image`, the pixel whose
/// brightest channel is highest and the pixel whose darkest channel is
/// lowest. Real pixels of the frame, not per-channel extremes that mix
/// colours no pixel has: rendered with the frame's recipe (and the frame's
/// masks read at their positions) a one-pixel clipped highlight or shadow
/// the averaging hides still clips (the zoomed drag's clipping marks,
/// src-tauri scope_analytics.rs). One pixel per block and side: when two
/// pixels of a block clip in different channels, the copy keeps one of them.
pub fn block_extreme_pixels(image: &DynamicImage, nwidth: u32, nheight: u32) -> BlockExtremes {
    let (width, height) = image.dimensions();
    let (nw, nh) = (
        nwidth.clamp(1, width.max(1)) as usize,
        nheight.clamp(1, height.max(1)) as usize,
    );
    let rgb;
    let img = if let Some(rgb32) = image.as_rgb32f() {
        rgb32
    } else {
        rgb = image.to_rgb32f();
        &rgb
    };
    let src: &[f32] = img.as_raw();
    let (w, h) = (width as usize, height as usize);
    // Per block: (brightest pixel, its index, darkest pixel, its index).
    type Block = ([f32; 3], u32, [f32; 3], u32);
    let blocks: Vec<Block> = (0..nw * nh)
        .into_par_iter()
        .map(|block| {
            let (x_out, y_out) = (block % nw, block / nw);
            let (x0, x1) = (x_out * w / nw, (x_out + 1) * w / nw);
            let (y0, y1) = (y_out * h / nh, (y_out + 1) * h / nh);
            let first = y0 * w + x0;
            let mut high = (src[first * 3..first * 3 + 3].try_into().unwrap(), first);
            let mut low = high;
            let (mut high_key, mut low_key) = (f32::NEG_INFINITY, f32::INFINITY);
            for y in y0..y1 {
                let line = &src[(y * w + x0) * 3..(y * w + x1) * 3];
                for (dx, &pixel) in line.as_chunks::<3>().0.iter().enumerate() {
                    let top = pixel[0].max(pixel[1]).max(pixel[2]);
                    if top > high_key {
                        (high_key, high) = (top, (pixel, y * w + x0 + dx));
                    }
                    let bottom = pixel[0].min(pixel[1]).min(pixel[2]);
                    if bottom < low_key {
                        (low_key, low) = (bottom, (pixel, y * w + x0 + dx));
                    }
                }
            }
            (high.0, high.1 as u32, low.0, low.1 as u32)
        })
        .collect();
    let copy = |pixel: fn(&Block) -> [f32; 3]| {
        let pixels = blocks.iter().flat_map(pixel).collect();
        DynamicImage::ImageRgb32F(
            Rgb32FImage::from_raw(nw as u32, nh as u32, pixels).expect("buffer size mismatch"),
        )
    };
    BlockExtremes {
        brightest: copy(|b| b.0),
        brightest_at: blocks.iter().map(|b| b.1).collect(),
        darkest: copy(|b| b.2),
        darkest_at: blocks.iter().map(|b| b.3).collect(),
    }
}

fn downscale_f32(image: &DynamicImage, nwidth: u32, nheight: u32, clamp: bool) -> DynamicImage {
    let start = std::time::Instant::now();

    let (width, height) = image.dimensions();
    if nwidth == 0 || nheight == 0 || (nwidth >= width && nheight >= height) {
        return image.clone();
    }

    let ratio = (nwidth as f32 / width as f32).min(nheight as f32 / height as f32);
    let new_w = (width as f32 * ratio).round() as u32;
    let new_h = (height as f32 * ratio).round() as u32;

    if new_w == 0 || new_h == 0 {
        return image.clone();
    }

    let tmp_img;
    let img_ref = if let Some(rgb) = image.as_rgb32f() {
        rgb
    } else {
        tmp_img = image.to_rgb32f();
        &tmp_img
    };
    let src: &[f32] = img_ref.as_raw();

    let x_ratio = width as f32 / new_w as f32;
    let y_ratio = height as f32 / new_h as f32;
    let width_usize = width as usize;

    let mut x_bounds = Vec::with_capacity(new_w as usize);
    let mut x_weights = Vec::new();
    for x_out in 0..new_w as usize {
        let x_start = x_out as f32 * x_ratio;
        let x_end = (x_out + 1) as f32 * x_ratio;
        let x_in_start = x_start.floor() as usize;
        let x_in_end = (x_end.ceil() as usize).min(width as usize);

        let weight_start_idx = x_weights.len();
        let mut w_sum = 0.0;
        let mut tmp_w = Vec::with_capacity(x_in_end.saturating_sub(x_in_start));

        let mut actual_start = x_in_end;
        let mut actual_end = x_in_start;

        for x_in in x_in_start..x_in_end {
            let overlap_start = x_start.max(x_in as f32);
            let overlap_end = x_end.min((x_in + 1) as f32);
            let w = (overlap_end - overlap_start).max(0.0);
            if w > 0.0 {
                actual_start = actual_start.min(x_in);
                actual_end = actual_end.max(x_in + 1);
                tmp_w.push(w);
                w_sum += w;
            }
        }

        if w_sum > 0.0 {
            let inv_w = 1.0 / w_sum;
            for w in tmp_w {
                x_weights.push(w * inv_w);
            }
            x_bounds.push((actual_start, actual_end, weight_start_idx));
        } else {
            x_bounds.push((0, 0, weight_start_idx));
        }
    }

    let mut y_bounds = Vec::with_capacity(new_h as usize);
    let mut y_weights = Vec::new();
    for y_out in 0..new_h as usize {
        let y_start = y_out as f32 * y_ratio;
        let y_end = (y_out + 1) as f32 * y_ratio;
        let y_in_start = y_start.floor() as usize;
        let y_in_end = (y_end.ceil() as usize).min(height as usize);

        let weight_start_idx = y_weights.len();
        let mut w_sum = 0.0;
        let mut tmp_w = Vec::with_capacity(y_in_end.saturating_sub(y_in_start));

        let mut actual_start = y_in_end;
        let mut actual_end = y_in_start;

        for y_in in y_in_start..y_in_end {
            let overlap_start = y_start.max(y_in as f32);
            let overlap_end = y_end.min((y_in + 1) as f32);
            let w = (overlap_end - overlap_start).max(0.0);
            if w > 0.0 {
                actual_start = actual_start.min(y_in);
                actual_end = actual_end.max(y_in + 1);
                tmp_w.push(w);
                w_sum += w;
            }
        }

        if w_sum > 0.0 {
            let inv_w = 1.0 / w_sum;
            for w in tmp_w {
                y_weights.push(w * inv_w);
            }
            y_bounds.push((actual_start, actual_end, weight_start_idx));
        } else {
            y_bounds.push((0, 0, weight_start_idx));
        }
    }

    let mut out_buf = vec![0.0f32; (new_w * new_h * 3) as usize];

    out_buf
        .par_chunks_exact_mut(new_w as usize * 3)
        .enumerate()
        .for_each(|(y_out, row)| {
            let (y_in_start, y_in_end, y_wt_offset) = y_bounds[y_out];
            let y_len = y_in_end - y_in_start;
            let y_wts = &y_weights[y_wt_offset..y_wt_offset + y_len];

            for (x_out, &(x_in_start, x_in_end, x_wt_offset)) in x_bounds.iter().enumerate() {
                let mut r_sum = 0.0;
                let mut g_sum = 0.0;
                let mut b_sum = 0.0;

                let x_len = x_in_end - x_in_start;
                let x_wts = &x_weights[x_wt_offset..x_wt_offset + x_len];

                for (dy, &w_y) in y_wts.iter().enumerate() {
                    let y_in = y_in_start + dy;
                    let row_offset = y_in * width_usize * 3;

                    let src_start = row_offset + x_in_start * 3;
                    let src_end = row_offset + x_in_end * 3;
                    let src_slice = &src[src_start..src_end];

                    for (&w_x, chunk) in x_wts.iter().zip(src_slice.as_chunks::<3>().0) {
                        let w = w_x * w_y;

                        let [mut r, mut g, mut b] = *chunk;
                        if clamp {
                            r = r.max(0.0);
                            g = g.max(0.0);
                            b = b.max(0.0);
                        }

                        r_sum += r * w;
                        g_sum += g * w;
                        b_sum += b * w;
                    }
                }

                let out_idx = x_out * 3;

                row[out_idx] = r_sum;
                row[out_idx + 1] = g_sum;
                row[out_idx + 2] = b_sum;
            }
        });

    let out = Rgb32FImage::from_raw(new_w, new_h, out_buf).expect("buffer size mismatch");
    let result = DynamicImage::ImageRgb32F(out);

    log::info!("downscale_f32_image took {:.2?}", start.elapsed());

    result
}

/// Catmull-Rom weights for the four samples around a fractional position.
#[inline(always)]
fn catmull_rom_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        0.5 * (-t3 + 2.0 * t2 - t),
        0.5 * (3.0 * t3 - 5.0 * t2 + 2.0),
        0.5 * (-3.0 * t3 + 4.0 * t2 + t),
        0.5 * (t3 - t2),
    ]
}

/// Bicubic (Catmull-Rom) sample of one channel of an interleaved RGB float
/// image, or `None` within a pixel of the border. Lens and geometry warps
/// resample every pixel; bilinear sampling kept only 0.64-0.77 of the fine
/// detail there (notes: benchmark-results/noise-reduction-texture.json).
#[inline(always)]
fn bicubic_channel(
    src_raw: &[f32],
    src_width: usize,
    src_height: usize,
    x: f32,
    y: f32,
    channel: usize,
    keep_negative: bool,
) -> Option<f32> {
    if !(x >= 1.0 && y >= 1.0 && x < src_width as f32 - 2.0 && y < src_height as f32 - 2.0) {
        return None;
    }
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let wx = catmull_rom_weights(x - x0 as f32);
    let wy = catmull_rom_weights(y - y0 as f32);
    let stride = src_width * 3;
    let mut value = 0.0f32;
    for (j, wyj) in wy.iter().enumerate() {
        let row = (y0 + j - 1) * stride + (x0 - 1) * 3 + channel;
        // SAFETY: x0 - 1 .. x0 + 2 and y0 - 1 .. y0 + 2 lie inside the image
        // by the bounds check above.
        let line = unsafe {
            *src_raw.get_unchecked(row) * wx[0]
                + *src_raw.get_unchecked(row + 3) * wx[1]
                + *src_raw.get_unchecked(row + 6) * wx[2]
                + *src_raw.get_unchecked(row + 9) * wx[3]
        };
        value += line * wyj;
    }
    if value < 0.0 && keep_negative {
        let first = (y0 - 1) * stride + (x0 - 1) * 3 + channel;
        return Some(value.max(bicubic_floor(src_raw, stride, first)));
    }
    Some(value.max(0.0))
}

/// The lowest value a Catmull-Rom sample may take when negative channels are
/// kept (`GeometryParams::keep_negative`): its taps' lowest where one is
/// negative (a colour beyond sRGB in the source), else 0. The weights'
/// undershoot next to an edge stays cut off either way. `first` is the
/// upper-left tap of one channel of an interleaved RGB image.
#[inline]
fn bicubic_floor(src_raw: &[f32], stride: usize, first: usize) -> f32 {
    let mut floor = 0.0f32;
    for j in 0..4 {
        for i in 0..4 {
            floor = floor.min(src_raw[first + j * stride + i * 3]);
        }
    }
    floor
}

/// `bicubic_channel` for all three channels with the weights computed once;
/// each channel sums in the same order, so the results are identical.
#[inline(always)]
fn bicubic_rgb(
    src_raw: &[f32],
    src_width: usize,
    src_height: usize,
    x: f32,
    y: f32,
    keep_negative: bool,
) -> Option<[f32; 3]> {
    if !(x >= 1.0 && y >= 1.0 && x < src_width as f32 - 2.0 && y < src_height as f32 - 2.0) {
        return None;
    }
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let wx = catmull_rom_weights(x - x0 as f32);
    let wy = catmull_rom_weights(y - y0 as f32);
    let stride = src_width * 3;
    let mut value = [0.0f32; 3];
    for (j, wyj) in wy.iter().enumerate() {
        let row = (y0 + j - 1) * stride + (x0 - 1) * 3;
        // SAFETY: x0 - 1 .. x0 + 2 and y0 - 1 .. y0 + 2 lie inside the image
        // by the bounds check above.
        let taps = unsafe { src_raw.get_unchecked(row..row + 12) };
        for (channel, out) in value.iter_mut().enumerate() {
            let line = taps[channel] * wx[0]
                + taps[channel + 3] * wx[1]
                + taps[channel + 6] * wx[2]
                + taps[channel + 9] * wx[3];
            *out += line * wyj;
        }
    }
    if keep_negative {
        let first = (y0 - 1) * stride + (x0 - 1) * 3;
        for (channel, v) in value.iter_mut().enumerate() {
            if *v < 0.0 {
                *v = v.max(bicubic_floor(src_raw, stride, first + channel));
            }
        }
        return Some(value);
    }
    Some(value.map(|v| v.max(0.0)))
}

#[inline(always)]
fn interpolate_pixel(
    src_raw: &[f32],
    src_width: usize,
    src_height: usize,
    x: f32,
    y: f32,
    keep_negative: bool,
    pixel_out: &mut [f32],
) {
    // The last row and column are samples too (an unmoved pixel there maps
    // onto itself); their missing neighbour is the edge pixel, as in
    // `interpolate_pixel_with_tca`.
    if x.is_nan()
        || y.is_nan()
        || x < 0.0
        || y < 0.0
        || x > (src_width as f32 - 1.0)
        || y > (src_height as f32 - 1.0)
    {
        return;
    }
    if let Some(rgb) = bicubic_rgb(src_raw, src_width, src_height, x, y, keep_negative) {
        pixel_out[..3].copy_from_slice(&rgb);
        return;
    }

    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;

    let wx = x - x0 as f32;
    let wy = y - y0 as f32;
    let one_minus_wx = 1.0 - wx;
    let one_minus_wy = 1.0 - wy;

    let stride = src_width * 3;
    let idx_row0 = y0 * stride;
    let idx_row1 = (y0 + 1).min(src_height - 1) * stride;
    let (c0, c1) = (x0 * 3, (x0 + 1).min(src_width - 1) * 3);

    // SAFETY: x0, x0 + 1 (clamped) < src_width and y0, y0 + 1 (clamped) <
    // src_height by the bounds check above.
    unsafe {
        let p00 = src_raw.get_unchecked(idx_row0 + c0..idx_row0 + c0 + 3);
        let p10 = src_raw.get_unchecked(idx_row0 + c1..idx_row0 + c1 + 3);
        let p01 = src_raw.get_unchecked(idx_row1 + c0..idx_row1 + c0 + 3);
        let p11 = src_raw.get_unchecked(idx_row1 + c1..idx_row1 + c1 + 3);

        let top_r = p00[0] * one_minus_wx + p10[0] * wx;
        let top_g = p00[1] * one_minus_wx + p10[1] * wx;
        let top_b = p00[2] * one_minus_wx + p10[2] * wx;

        let bot_r = p01[0] * one_minus_wx + p11[0] * wx;
        let bot_g = p01[1] * one_minus_wx + p11[1] * wx;
        let bot_b = p01[2] * one_minus_wx + p11[2] * wx;

        pixel_out[0] = top_r * one_minus_wy + bot_r * wy;
        pixel_out[1] = top_g * one_minus_wy + bot_g * wy;
        pixel_out[2] = top_b * one_minus_wy + bot_b * wy;
    }
}

/// Lightroom's manual Transform sliders as a homography on centred pixel
/// coordinates (source to output), measured in Camera Raw (notes:
/// reference/transform.md). In units of the half diagonal: Rotate turns
/// first; Vertical/Horizontal then add the perspective row p = −0.006 ×
/// (Horizontal, Vertical) and stretch along p by k(|p|); then Aspect (area
/// kept, 1 + |A|/500 between the axes), Scale, and the Offsets (0.811 of the
/// width / height per 100).
pub fn manual_transform(params: &GeometryParams, width: f64, height: f64) -> [[f64; 3]; 3] {
    let hd = (width * width + height * height).sqrt() / 2.0;
    let (sin, cos) = (params.rotate as f64).to_radians().sin_cos();
    let rotate = [[cos, -sin, 0.0], [sin, cos, 0.0], [0.0, 0.0, 1.0]];
    let p = [
        -0.006 * params.horizontal as f64,
        -0.006 * params.vertical as f64,
    ];
    let magnitude = p[0].hypot(p[1]);
    let mut perspective = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [p[0], p[1], 1.0]];
    if magnitude > 1e-9 {
        // Fitted on 26 renders (|p| ≤ 0.6), within 0.0012.
        let k = 1.0 + magnitude.powi(2) * (0.0911 + magnitude * (4.3799 - 2.3034 * magnitude));
        let (ux, uy) = (p[0] / magnitude, p[1] / magnitude);
        perspective[0][0] += (k - 1.0) * ux * ux;
        perspective[0][1] += (k - 1.0) * ux * uy;
        perspective[1][0] += (k - 1.0) * uy * ux;
        perspective[1][1] += (k - 1.0) * uy * uy;
    }
    let ratio = (1.0 + (params.aspect as f64).abs() / 500.0).sqrt();
    let (ax, ay) = if params.aspect >= 0.0 {
        (1.0 / ratio, ratio)
    } else {
        (ratio, 1.0 / ratio)
    };
    let scale = params.scale as f64 / 100.0;
    let tx = params.x_offset as f64 / 100.0 * 0.811 * width / hd;
    let ty = -(params.y_offset as f64) / 100.0 * 0.811 * height / hd;
    let affine = [
        [scale * ax, 0.0, tx],
        [0.0, scale * ay, ty],
        [0.0, 0.0, 1.0],
    ];
    let mul = |a: [[f64; 3]; 3], b: [[f64; 3]; 3]| -> [[f64; 3]; 3] {
        std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|i| a[r][i] * b[i][c]).sum()))
    };
    // In half diagonals, then back to pixels: D⁻¹ H D with D = diag(1/hd, 1/hd, 1).
    let h = mul(affine, mul(perspective, rotate));
    [
        [h[0][0], h[0][1], h[0][2] * hd],
        [h[1][0], h[1][1], h[1][2] * hd],
        [h[2][0] / hd, h[2][1] / hd, h[2][2]],
    ]
}

fn build_transform_matrices(
    params: &GeometryParams,
    width: f32,
    height: f32,
) -> (NaMatrix3<f32>, f32, f32, f64) {
    let cx = width / 2.0;
    let cy = height / 2.0;
    let manual = manual_transform(params, width as f64, height as f64);
    let m_manual = NaMatrix3::from_fn(|r, c| manual[r][c] as f32);
    let t_center = NaMatrix3::new(1.0, 0.0, cx, 0.0, 1.0, cy, 0.0, 0.0, 1.0);
    let t_uncenter = NaMatrix3::new(1.0, 0.0, -cx, 0.0, 1.0, -cy, 0.0, 0.0, 1.0);

    let guided_m = if params.guided_perspective_enabled
        && count_valid_lines(&params.guided_lines, width as f64, height as f64) >= 2
    {
        if let Some(res) = guided_homography(
            &params.guided_lines,
            width as f64,
            height as f64,
            params.guided_fill,
        ) {
            let h = res.forward_h;
            NaMatrix3::new(
                h[0][0] as f32,
                h[0][1] as f32,
                h[0][2] as f32,
                h[1][0] as f32,
                h[1][1] as f32,
                h[1][2] as f32,
                h[2][0] as f32,
                h[2][1] as f32,
                h[2][2] as f32,
            )
        } else {
            NaMatrix3::identity()
        }
    } else {
        NaMatrix3::identity()
    };

    let forward = t_center * m_manual * guided_m * t_uncenter;
    let half_diagonal =
        ((width as f64 * width as f64 + height as f64 * height as f64).sqrt()) / 2.0;

    (forward, cx, cy, half_diagonal)
}

struct TcaContext<'a> {
    src_raw: &'a [f32],
    src_width: usize,
    src_height: usize,
    cx: f32,
    cy: f32,
    /// 1 / half-diagonal², and the growth of the red and blue scales with
    /// the squared relative radius (automatic lateral CA, the camera's data).
    inv_hd2: f32,
    vr2: f32,
    vb2: f32,
    /// Growth of the red and blue scales with the relative radius itself
    /// (lensfun's poly3 linear term).
    vr1: f32,
    vb1: f32,
    /// The frame row and column `src_raw` starts at (0: the whole frame; a
    /// region's source holds only the rows and columns it reads). Positions
    /// stay in frame pixels; `src_height` counts the rows from `row0` to the
    /// frame's end, `src_width` the columns held (the row stride).
    row0: f32,
    col0: f32,
    /// `GeometryParams::keep_negative`.
    keep_negative: bool,
}

/// The red and blue scales at (`x`, `y`) with a linear radius term:
/// `v + v1 r + v2 r²`, r relative to the half diagonal (shaders/warp.wgsl
/// `TCA_LINEAR`).
#[inline(always)]
fn tca_linear_scales(tca: &TcaContext, x: f32, y: f32, vr: f32, vb: f32) -> (f32, f32) {
    let (dx, dy) = (x - tca.cx, y - tca.cy);
    let r2 = (dx * dx + dy * dy) * tca.inv_hd2;
    let r = r2.sqrt();
    (
        vr + tca.vr1 * r + tca.vr2 * r2,
        vb + tca.vb1 * r + tca.vb2 * r2,
    )
}

#[inline(always)]
fn interpolate_pixel_with_tca(
    tca: &TcaContext,
    base_x: f32,
    base_y: f32,
    vr: f32,
    vb: f32,
    pixel_out: &mut [f32],
) {
    let src_raw = tca.src_raw;
    let src_width = tca.src_width;
    let src_height = tca.src_height;
    let cx = tca.cx;
    let cy = tca.cy;
    let gx = base_x;
    let gy = base_y;

    let (vr, vb) = if tca.vr1 != 0.0 || tca.vb1 != 0.0 {
        tca_linear_scales(tca, base_x, base_y, vr, vb)
    } else if tca.vr2 != 0.0 || tca.vb2 != 0.0 {
        let r2 = ((base_x - cx) * (base_x - cx) + (base_y - cy) * (base_y - cy)) * tca.inv_hd2;
        (vr + tca.vr2 * r2, vb + tca.vb2 * r2)
    } else {
        (vr, vb)
    };
    let rx = cx + (base_x - cx) * vr;
    let ry = cy + (base_y - cy) * vr;

    let bx = cx + (base_x - cx) * vb;
    let by = cy + (base_y - cy) * vb;

    let sample_channel = |target_x: f32, target_y: f32, channel_idx: usize| -> f32 {
        let target_y = target_y - tca.row0;
        let target_x = target_x - tca.col0;
        if target_x.is_nan() || target_y.is_nan() {
            return 0.0;
        }

        if let Some(value) = bicubic_channel(
            src_raw,
            src_width,
            src_height,
            target_x,
            target_y,
            channel_idx,
            tca.keep_negative,
        ) {
            return value;
        }
        let x_clamped = target_x.clamp(0.0, src_width as f32 - 1.0);
        let y_clamped = target_y.clamp(0.0, src_height as f32 - 1.0);

        let mut x0 = x_clamped.floor() as usize;
        let mut y0 = y_clamped.floor() as usize;

        if x0 >= src_width - 1 {
            x0 = src_width.saturating_sub(2);
        }
        if y0 >= src_height - 1 {
            y0 = src_height.saturating_sub(2);
        }

        let wx = x_clamped - x0 as f32;
        let wy = y_clamped - y0 as f32;
        let one_minus_wx = 1.0 - wx;
        let one_minus_wy = 1.0 - wy;

        let stride = src_width * 3;
        let idx_row0 = y0 * stride;
        let idx_row1 = idx_row0 + stride;

        let idx_p00 = idx_row0 + x0 * 3 + channel_idx;

        unsafe {
            let p00 = *src_raw.get_unchecked(idx_p00);
            let p10 = *src_raw.get_unchecked(idx_p00 + 3);
            let p01 = *src_raw.get_unchecked(idx_row1 + x0 * 3 + channel_idx);
            let p11 = *src_raw.get_unchecked(idx_row1 + x0 * 3 + 3 + channel_idx);

            let top = p00 * one_minus_wx + p10 * wx;
            let bot = p01 * one_minus_wx + p11 * wx;
            top * one_minus_wy + bot * wy
        }
    };

    pixel_out[0] = sample_channel(rx, ry, 0);
    pixel_out[1] = sample_channel(gx, gy, 1);
    pixel_out[2] = sample_channel(bx, by, 2);
}

/// [`interpolate_pixel_with_tca`] of four pixels side by side, `false`
/// (nothing written) unless all twelve samples lie inside the bicubic area:
/// each sample runs the same operations in the same order as there, so the
/// results are identical, but the four pixels' chains of dependent adds
/// overlap. The warp spent most of its time waiting on those chains, one
/// channel after the other (notes: parity-gaps/G43, task BX3).
#[inline(always)]
fn interpolate_4_with_tca(
    tca: &TcaContext,
    points: [(f32, f32); 4],
    vr: f32,
    vb: f32,
    out: &mut [[f32; 3]; 4],
) -> bool {
    let (cx, cy) = (tca.cx, tca.cy);
    // Per channel and pixel, as `interpolate_pixel_with_tca` places them.
    let mut xs = [[0.0f32; 4]; 3];
    let mut ys = [[0.0f32; 4]; 3];
    for (l, &(base_x, base_y)) in points.iter().enumerate() {
        let (vr, vb) = if tca.vr1 != 0.0 || tca.vb1 != 0.0 {
            tca_linear_scales(tca, base_x, base_y, vr, vb)
        } else if tca.vr2 != 0.0 || tca.vb2 != 0.0 {
            let r2 = ((base_x - cx) * (base_x - cx) + (base_y - cy) * (base_y - cy)) * tca.inv_hd2;
            (vr + tca.vr2 * r2, vb + tca.vb2 * r2)
        } else {
            (vr, vb)
        };
        xs[0][l] = cx + (base_x - cx) * vr;
        ys[0][l] = cy + (base_y - cy) * vr;
        xs[1][l] = base_x;
        ys[1][l] = base_y;
        xs[2][l] = cx + (base_x - cx) * vb;
        ys[2][l] = cy + (base_y - cy) * vb;
    }
    let (width, height) = (tca.src_width as f32, tca.src_height as f32);
    for (xs, ys) in xs.iter_mut().zip(ys.iter_mut()) {
        for (x, y) in xs.iter_mut().zip(ys.iter_mut()) {
            (*x, *y) = (*x - tca.col0, *y - tca.row0);
            // `bicubic_channel`'s area (NaN outside it too).
            if !(*x >= 1.0 && *y >= 1.0 && *x < width - 2.0 && *y < height - 2.0) {
                return false;
            }
        }
    }
    let src = tca.src_raw;
    let stride = tca.src_width * 3;
    for channel in 0..3 {
        let mut first = [0usize; 4];
        let mut wx = [[0.0f32; 4]; 4];
        let mut wy = [[0.0f32; 4]; 4];
        for l in 0..4 {
            let (x, y) = (xs[channel][l], ys[channel][l]);
            let x0 = x.floor() as usize;
            let y0 = y.floor() as usize;
            wx[l] = catmull_rom_weights(x - x0 as f32);
            wy[l] = catmull_rom_weights(y - y0 as f32);
            first[l] = (y0 - 1) * stride + (x0 - 1) * 3 + channel;
        }
        // The vertical weights by tap row.
        let wy: [[f32; 4]; 4] = std::array::from_fn(|j| std::array::from_fn(|l| wy[l][j]));
        let mut value = [0.0f32; 4];
        for (j, wy) in wy.iter().enumerate() {
            for l in 0..4 {
                let row = first[l] + j * stride;
                // SAFETY: every sample is inside the bicubic area (checked
                // above), so its 4 x 4 taps lie inside the image.
                let line = unsafe {
                    *src.get_unchecked(row) * wx[l][0]
                        + *src.get_unchecked(row + 3) * wx[l][1]
                        + *src.get_unchecked(row + 6) * wx[l][2]
                        + *src.get_unchecked(row + 9) * wx[l][3]
                };
                value[l] += line * wy[l];
            }
        }
        for l in 0..4 {
            let v = value[l];
            out[l][channel] = if v < 0.0 && tca.keep_negative {
                v.max(bicubic_floor(src, stride, first[l]))
            } else {
                v.max(0.0)
            };
        }
    }
    true
}

/// Lightroom's manual Distortion (Lens Corrections > Manual, −100…100) as
/// Camera Raw maps it, measured on a Z 7II frame (notes:
/// reference/manual-distortion.md): an output point at `r2` (squared radius
/// in half-diagonals) samples the source at `r · manual_distortion_factor`,
/// `1 + c (1 − r²)` with `c` = amount / 200 (barrel side) or amount / 250
/// (pincushion side). The corners stay where they are; the auto crop scale
/// then fills the frame. The inherited `1 + 2.5 a r²` was several times
/// stronger and folded the photo over at −100.
fn manual_distortion_factor(r2: f64, amount: f64) -> f64 {
    1.0 + manual_distortion_c(amount) * (1.0 - r2)
}

fn manual_distortion_c(amount: f64) -> f64 {
    amount / if amount < 0.0 { 200.0 } else { 250.0 }
}

/// The output radius (half-diagonals) whose `manual_distortion_factor`
/// mapping lands on source radius `r_source`.
fn manual_distortion_inverse(r_source: f64, amount: f64) -> f64 {
    let c = manual_distortion_c(amount);
    let mut r = r_source;
    for _ in 0..12 {
        let value = r * (1.0 + c * (1.0 - r * r)) - r_source;
        let slope = 1.0 + c - 3.0 * c * r * r;
        if slope.abs() < 1e-9 {
            break;
        }
        r -= value / slope;
    }
    r
}

/// Distortion and vignetting strength at 100 %: exact for the camera's own
/// data. lensfun profiles are converted to the warp's units since
/// 2026-10-05, so their distortion is exact too; RapidRAW's ×2.5 (made for
/// its unconverted coefficients) had over-corrected them 2.5-fold (EOS R
/// framing 2-3 % off Camera Raw's). Vignetting keeps ×0.8: closer to Camera
/// Raw than ×1.0 on the 19 files with a lensfun default (mean dE 0.891 vs
/// 0.935; notes: benchmark-results/lensfun-strength-2026-10-07.json).
fn lens_strength(params: &GeometryParams) -> (f64, f64) {
    if params.lens_profile_exact {
        (1.0, 1.0)
    } else {
        (1.0, 0.8)
    }
}

/// The geometry warp's lens vignetting correction as a gain by source
/// pixel, for a stage that corrects the source itself (a film negative's
/// scan, `negative::apply_for_recipe`): the same gain the warp's `shade`
/// applies at that source position. None when the warp corrects none.
#[derive(Debug, Clone, Copy)]
pub struct VignetteGain {
    cx: f64,
    cy: f64,
    hd: f64,
    k: [f64; 3],
    /// The profile's strength; 0 when the profile corrects none.
    amount: f64,
    /// Manual lens vignetting (`manual_vignette::shape`: EV at the edge,
    /// power) and the half long side its radius is measured in, as `shade`.
    manual: Option<(f32, f32, f32)>,
}

impl VignetteGain {
    pub fn of(params: &GeometryParams, width: u32, height: u32) -> Option<Self> {
        let k = [
            params.vig_k1 as f64,
            params.vig_k2 as f64,
            params.vig_k3 as f64,
        ];
        let amount = (params.lens_vignette_amount as f64) * lens_strength(params).1;
        let active =
            params.lens_vignette_enabled && k.iter().any(|k| k.abs() > 1e-6) && amount > 0.01;
        // The manual correction acts on the scan too (review NG2B r1): it
        // corrects the lens's falloff, whose light the film's density
        // passed, so the film base picker, Auto and the conversion share
        // one transmission.
        let manual = crate::manual_vignette::shape(
            params.manual_vignette_amount,
            params.manual_vignette_midpoint,
        )
        .map(|(ev, power)| (ev, power, width.max(height).max(1) as f32 / 2.0));
        let (cx, cy) = ((width as f32 / 2.0) as f64, (height as f32 / 2.0) as f64);
        (active || manual.is_some()).then_some(Self {
            cx,
            cy,
            hd: (cx * cx + cy * cy).sqrt(),
            k,
            amount: if active { amount } else { 0.0 },
            manual,
        })
    }

    /// The gain at source pixel (`x`, `y`).
    pub fn at(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (x as f64 - self.cx, y as f64 - self.cy);
        let r2 = (dx * dx + dy * dy) / (self.hd * self.hd);
        let v = 1.0 + self.k[0] * r2 + self.k[1] * r2 * r2 + self.k[2] * r2 * r2 * r2;
        let profile = if v > 1e-6 && self.amount > 0.0 {
            (1.0 + (1.0 / v - 1.0) * self.amount) as f32
        } else {
            1.0
        };
        match self.manual {
            Some((ev, power, half_long_side)) => {
                let rho = ((dx * dx + dy * dy).sqrt() as f32) / half_long_side;
                profile * crate::manual_vignette::gain(ev, power, rho)
            }
            None => profile,
        }
    }
}

/// The tabulated lens distortion of lens model 2 or 3, if `params` carry
/// one.
fn lens_table(params: &GeometryParams) -> Option<RadialTable> {
    let values: Vec<f64> = match params.lens_model {
        2 | 3 => params.lens_table.iter().map(|&v| f64::from(v)).collect(),
        _ => return None,
    };
    if params.lens_model == 3 {
        let radii: Vec<f64> = params
            .lens_table_radii
            .iter()
            .map(|&r| f64::from(r))
            .collect();
        return RadialTable::knots(&radii, &values);
    }
    RadialTable::new(&values, f64::from(params.lens_table_end))
}

/// The smallest framing zoom the exact fill (`lens_fill_exact`) searches
/// from.
const MIN_FILL_ZOOM: f64 = 0.25;

fn compute_lens_auto_crop_scale(params: &GeometryParams, width: f32, height: f32) -> f64 {
    let cx = (width / 2.0) as f64;
    let cy = (height / 2.0) as f64;
    let half_diagonal = (cx * cx + cy * cy).sqrt();
    let max_radius_sq_inv = 1.0 / (cx * cx + cy * cy);

    let lk1 = params.lens_dist_k1 as f64;
    let lk2 = params.lens_dist_k2 as f64;
    let lk3 = params.lens_dist_k3 as f64;
    let lens_dist_amt = (params.lens_distortion_amount as f64) * lens_strength(params).0;

    let k_distortion = params.distortion as f64;

    let table = lens_table(params);
    let has_lens_correction = params.lens_distortion_enabled
        && (lk1.abs() > 1e-6 || lk2.abs() > 1e-6 || lk3.abs() > 1e-6 || table.is_some());
    let is_ptlens = is_ptlens_model(params.lens_model);
    let ptlens_unit = params.lens_model == crate::lens_correction::MODEL_PTLENS_UNSCALED;

    let sample_points: [(f64, f64); 8] = [
        (cx, 0.0),
        (cx, height as f64),
        (0.0, cy),
        (width as f64, cy),
        (0.0, 0.0),
        (width as f64, 0.0),
        (0.0, height as f64),
        (width as f64, height as f64),
    ];

    // The lens profile's scale of a point (offset from the lens centre): its
    // source radius over its own radius.
    let lens_scale = |ru: f64| -> f64 {
        let ru_norm = ru / half_diagonal;
        let ru_norm2 = ru_norm * ru_norm;

        let rd_norm = if let Some(table) = &table {
            ru_norm * table.at(ru_norm)
        } else if is_ptlens {
            let a = lk1;
            let b = lk2;
            let c = lk3;
            let d = ptlens_d(ptlens_unit, a, b, c);
            ru_norm * (a * ru_norm2 * ru_norm + b * ru_norm2 + c * ru_norm + d)
        } else {
            ru_norm
                * (1.0
                    + lk1 * ru_norm2
                    + lk2 * (ru_norm2 * ru_norm2)
                    + lk3 * (ru_norm2 * ru_norm2 * ru_norm2))
        };

        let effective_r_norm = ru_norm + (rd_norm - ru_norm) * lens_dist_amt;
        effective_r_norm / ru_norm
    };

    // How far a point (offset from the centre) maps outwards: source radius
    // over its own radius, through the lens profile and the manual
    // distortion.
    let ratio = |dx: f64, dy: f64| -> f64 {
        let ru = (dx * dx + dy * dy).sqrt();
        if ru < 1e-6 {
            return 1.0;
        }

        let mut mapped_dx = dx;
        let mut mapped_dy = dy;

        if has_lens_correction {
            let scale = lens_scale(ru);

            mapped_dx *= scale;
            mapped_dy *= scale;
        }

        if k_distortion.abs() > 1e-5 {
            let r2_norm = (mapped_dx * mapped_dx + mapped_dy * mapped_dy) * max_radius_sq_inv;
            let f = manual_distortion_factor(r2_norm, k_distortion);
            mapped_dx *= f;
            mapped_dy *= f;
        }

        (mapped_dx * mapped_dx + mapped_dy * mapped_dy).sqrt() / ru
    };

    // The camera's framing itself (`lens_zoom_exact`, scaled like the
    // distortion by the amount), zoomed further only where a border pixel
    // would still sample outside (manual distortion, an amount below 100 %, a
    // fitted curve's bulge), without a margin. Every border pixel is checked
    // at the position the warp samples (0 … width − 1, `interpolate_pixel`);
    // `INSIDE` covers its f32 rounding. A lensfun profile under its own
    // conventions (`lens_fill_exact`) is framed so too: the largest crop
    // the corrected photo fills (no empty corners, the widest such field,
    // which at Lensfun's focal-preserving scale can be a zoom below 1).
    if has_lens_correction && (params.lens_zoom_exact || params.lens_fill_exact) {
        const INSIDE: f64 = 0.01;
        // A lensfun profile at its own scale may frame wider than zoom 1
        // while every border pixel still samples the photo (a corrected
        // barrel): the search starts well below it.
        let zoom = if params.lens_fill_exact && !params.lens_zoom_exact {
            MIN_FILL_ZOOM
        } else {
            (1.0 + (params.lens_zoom as f64 - 1.0) * lens_dist_amt.clamp(0.0, 1.0)).max(1.0)
        };
        let (last_x, last_y) = (width as f64 - 1.0, height as f64 - 1.0);
        let (lcx, lcy) = lens_centre(
            params,
            has_lens_correction,
            cx as f32,
            cy as f32,
            half_diagonal,
        );
        let (lcx, lcy) = (f64::from(lcx), f64::from(lcy));
        let centred = lcx == cx && lcy == cy;
        // Frame point (cx + dx, cy + dy) zoomed by `s` about the lens centre,
        // through the lens about it and the manual distortion about the frame
        // centre (the warp's `source_point` with an off-centre lens).
        let off_centre = |dx: f64, dy: f64, s: f64| {
            let (ux, uy) = ((cx + dx - lcx) / s, (cy + dy - lcy) / s);
            let ru = (ux * ux + uy * uy).sqrt();
            let g = if ru < 1e-6 { 1.0 } else { lens_scale(ru) };
            let (mx, my) = (lcx + ux * g - cx, lcy + uy * g - cy);
            let f = if k_distortion.abs() > 1e-5 {
                manual_distortion_factor((mx * mx + my * my) * max_radius_sq_inv, k_distortion)
            } else {
                1.0
            };
            (cx + mx * f, cy + my * f)
        };
        // A pixel that samples its own position (no distortion at this
        // amount) is inside as it is.
        let inside = |dx: f64, dy: f64, s: f64| {
            if !centred {
                let (x, y) = off_centre(dx, dy, s);
                return ((x - cx - dx).abs() < 1e-9 && (y - cy - dy).abs() < 1e-9)
                    || ((INSIDE..=last_x - INSIDE).contains(&x)
                        && (INSIDE..=last_y - INSIDE).contains(&y));
            }
            let g = ratio(dx / s, dy / s) / s;
            let (x, y) = (cx + dx * g, cy + dy * g);
            (g - 1.0).abs() < 1e-12
                || ((INSIDE..=last_x - INSIDE).contains(&x)
                    && (INSIDE..=last_y - INSIDE).contains(&y))
        };
        // The scan costs a few thousand mappings: kept for the parameters
        // last asked about (a spot-removal stroke maps each of its points
        // through `inverse_transform_point` with the same recipe).
        type Key = Vec<u32>;
        static LAST: std::sync::Mutex<Option<(Key, f64)>> = std::sync::Mutex::new(None);
        let key: Key = [
            width.to_bits(),
            height.to_bits(),
            params.lens_dist_k1.to_bits(),
            params.lens_dist_k2.to_bits(),
            params.lens_dist_k3.to_bits(),
            params.lens_model,
            params.lens_distortion_amount.to_bits(),
            u32::from(params.lens_profile_exact),
            u32::from(params.lens_fill_exact),
            params.distortion.to_bits(),
            params.lens_zoom.to_bits(),
            params.lens_table_end.to_bits(),
            params.lens_centre[0].to_bits(),
            params.lens_centre[1].to_bits(),
        ]
        .into_iter()
        .chain(params.lens_table.iter().map(|v| v.to_bits()))
        .chain(params.lens_table_radii.iter().map(|r| r.to_bits()))
        .collect();
        if let Some((last, scale)) = &*LAST.lock().unwrap_or_else(|e| e.into_inner())
            && *last == key
        {
            return *scale;
        }
        let columns = (0..(width as u32).max(1)).map(f64::from);
        let rows = (0..(height as u32).max(1)).map(f64::from);
        let scale = columns
            .flat_map(|x| [(x, 0.0), (x, last_y)])
            .chain(rows.flat_map(|y| [(0.0, y), (last_x, y)]))
            .fold(zoom, |scale, (px, py)| {
                let (dx, dy) = (px - cx, py - cy);
                if inside(dx, dy, scale) {
                    return scale;
                }
                let (mut lo, mut hi) = (scale, 8.0f64);
                for _ in 0..48 {
                    let mid = 0.5 * (lo + hi);
                    if inside(dx, dy, mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                hi
            });
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, scale));
        return scale;
    }

    let mut max_scale: f64 = 1.0;

    for &(px, py) in &sample_points {
        let (dx, dy) = (px - cx, py - cy);
        let scale = if k_distortion.abs() > 1e-5 {
            // The zoom divides the frame point before the mapping, and the
            // manual distortion pulls inner points out further than outer
            // ones: the smallest zoom `s` whose point `p / s` maps within the
            // frame (`ratio(p / s) <= s`), by bisection.
            if ratio(dx, dy) <= 1.0 {
                1.0
            } else {
                let (mut lo, mut hi) = (1.0f64, 8.0f64);
                for _ in 0..48 {
                    let mid = 0.5 * (lo + hi);
                    if ratio(dx / mid, dy / mid) <= mid {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                hi
            }
        } else {
            ratio(dx, dy)
        };

        if scale > max_scale {
            max_scale = scale;
        }
    }

    let mut max_scale = if max_scale > 1.0 {
        max_scale * 1.002
    } else {
        max_scale
    };
    // The camera's own framing, scaled like the distortion by the amount.
    if has_lens_correction && params.lens_zoom > 1.0 {
        let zoom = 1.0 + (params.lens_zoom as f64 - 1.0) * lens_dist_amt.clamp(0.0, 1.0);
        max_scale = max_scale.max(zoom);
    }
    max_scale
}

/// The per-pixel mapping of [`warp_image_geometry`]: where an output pixel
/// samples the source and how it is shaded (lens vignetting), set up once
/// per frame. The full warp and [`transformed_region`] share it, so a region
/// is the same arithmetic as the whole frame.
struct WarpKernel {
    step_vec_x: NaVector3<f32>,
    step_vec_y: NaVector3<f32>,
    origin_vec: NaVector3<f32>,
    cx: f32,
    cy: f32,
    /// The centre the framing zoom and the lens distortion run about
    /// ([`lens_centre`]; (`cx`, `cy`) without an offset).
    lcx: f32,
    lcy: f32,
    hd: f64,
    max_radius_sq_inv: f64,
    k_distortion: f64,
    lk1: f64,
    lk2: f64,
    lk3: f64,
    lens_dist_amt: f64,
    has_lens_correction: bool,
    is_ptlens: bool,
    /// The PTLens model keeps its own scale (d = 1, `ptlens_d`).
    ptlens_unit: bool,
    /// A lensfun profile under its own conventions with its distortion on
    /// (`GeometryParams::lens_fill_exact`).
    lensfun: bool,
    lens_table: Option<RadialTable>,
    /// `lens_table` in f32, for `f32_warp`.
    lens_table32: Option<crate::lens_correction::RadialTable32>,
    auto_crop_scale: f32,
    vr: f32,
    vb: f32,
    vr2: f32,
    vb2: f32,
    /// Growth of the red and blue scales with the relative radius itself.
    vr1: f32,
    vb1: f32,
    has_tca: bool,
    vk1: f64,
    vk2: f64,
    vk3: f64,
    lens_vig_amt: f64,
    has_vignetting: bool,
    /// Manual lens vignetting: (EV at half the long side, power of the
    /// radius, half-diagonals per half long side) (`manual_vignette`).
    manual_vignette: Option<[f32; 3]>,
    keep_negative: bool,
    /// `GeometryParams::f32_warp`.
    f32_warp: bool,
    /// `GeometryParams::gpu_warp`.
    gpu_warp: bool,
    /// `GeometryParams::srgb_base`.
    srgb_base: bool,
}

impl WarpKernel {
    /// `src_img` is needed only for the automatic lateral CA (`auto_ca`),
    /// which is measured on the whole photograph.
    fn new(
        params: &GeometryParams,
        width: u32,
        height: u32,
        src_img: Option<&Rgb32FImage>,
    ) -> Self {
        let estimate = MeasuredCa::of_params(params, src_img);
        Self::with_estimate(params, width, height, estimate)
    }

    /// The kernel with `auto_ca`'s estimate given (measured on the whole
    /// photograph before).
    fn with_estimate(
        params: &GeometryParams,
        width: u32,
        height: u32,
        estimate: Option<MeasuredCa>,
    ) -> Self {
        let (forward_transform, cx, cy, half_diagonal) =
            build_transform_matrices(params, width as f32, height as f32);
        let inv = forward_transform
            .try_inverse()
            .unwrap_or(NaMatrix3::identity());

        let step_vec_x = NaVector3::new(inv[(0, 0)], inv[(1, 0)], inv[(2, 0)]);
        let step_vec_y = NaVector3::new(inv[(0, 1)], inv[(1, 1)], inv[(2, 1)]);
        let origin_vec = NaVector3::new(inv[(0, 2)], inv[(1, 2)], inv[(2, 2)]);

        let max_radius_sq_inv = 1.0 / ((cx * cx + cy * cy) as f64);
        let hd = half_diagonal;

        let k_distortion = params.distortion as f64;
        let lk1 = params.lens_dist_k1 as f64;
        let lk2 = params.lens_dist_k2 as f64;
        let lk3 = params.lens_dist_k3 as f64;
        let lens_dist_amt = (params.lens_distortion_amount as f64) * lens_strength(params).0;

        let lens_table = lens_table(params);
        let has_lens_correction = params.lens_distortion_enabled
            && (lk1.abs() > 1e-6 || lk2.abs() > 1e-6 || lk3.abs() > 1e-6 || lens_table.is_some());
        let is_ptlens = is_ptlens_model(params.lens_model);
        let ptlens_unit = params.lens_model == crate::lens_correction::MODEL_PTLENS_UNSCALED;

        let auto_crop_scale = if has_lens_correction || k_distortion.abs() > 1e-5 {
            compute_lens_auto_crop_scale(params, width as f32, height as f32) as f32
        } else {
            1.0
        };
        let (lcx, lcy) = lens_centre(params, has_lens_correction, cx, cy, hd);

        let measured = match estimate.filter(|_| params.auto_ca) {
            // Version 3 against the lens data's own TCA: the photo's own
            // measurement only where it leaves clearly fewer fringes.
            Some(MeasuredCa(estimate)) if params.auto_ca_versus_own => estimate,
            // Measured on the photo itself; it covers the whole lateral CA, so
            // it replaces the profile's.
            Some(MeasuredCa(estimate)) => {
                Some(estimate.unwrap_or(crate::lateral_ca::CaModel::NONE))
            }
            None if params.auto_ca && !params.auto_ca_versus_own => {
                Some(crate::lateral_ca::CaModel::NONE)
            }
            None => None,
        };
        let (vr1, vb1) = if measured.is_some() {
            (0.0, 0.0)
        } else {
            own_tca_linear(params)
        };
        let (vr, vb, vr2, vb2, tca_on) = match measured {
            Some(m) => (1.0 + m.red.0, 1.0 + m.blue.0, m.red.1, m.blue.1, true),
            None => {
                let (vr, vb, vr2, vb2) = own_tca(params);
                (vr, vb, vr2, vb2, params.lens_tca_enabled)
            }
        };
        let has_tca = tca_on
            && ((vr - 1.0).abs() > 1e-5
                || (vb - 1.0).abs() > 1e-5
                || vr2.abs() > 1e-6
                || vb2.abs() > 1e-6
                || vr1.abs() > 1e-6
                || vb1.abs() > 1e-6);

        let vk1 = params.vig_k1 as f64;
        let vk2 = params.vig_k2 as f64;
        let vk3 = params.vig_k3 as f64;
        let lens_vig_amt = (params.lens_vignette_amount as f64) * lens_strength(params).1;
        let has_vignetting = shades_lens_vignetting(params);
        let manual_vignette = crate::manual_vignette::shape(
            params.manual_vignette_amount,
            params.manual_vignette_midpoint,
        )
        .map(|(ev, power)| {
            [
                ev,
                power,
                (hd * 2.0) as f32 / width.max(height).max(1) as f32,
            ]
        });

        Self {
            step_vec_x,
            step_vec_y,
            origin_vec,
            cx,
            cy,
            lcx,
            lcy,
            hd,
            max_radius_sq_inv,
            k_distortion,
            lk1,
            lk2,
            lk3,
            lens_dist_amt,
            has_lens_correction,
            is_ptlens,
            ptlens_unit,
            lensfun: params.lens_fill_exact && has_lens_correction,
            lens_table32: lens_table
                .as_ref()
                .filter(|_| params.f32_warp)
                .map(RadialTable::single),
            lens_table,
            auto_crop_scale,
            vr,
            vb,
            vr2,
            vb2,
            vr1,
            vb1,
            has_tca,
            vk1,
            vk2,
            vk3,
            lens_vig_amt,
            has_vignetting,
            manual_vignette,
            keep_negative: params.keep_negative,
            f32_warp: params.f32_warp,
            gpu_warp: params.gpu_warp,
            srgb_base: params.srgb_base,
        }
    }

    /// The projective position of output row `y`'s first pixel.
    #[inline(always)]
    fn row_start(&self, y: u32) -> NaVector3<f32> {
        let y_f = y as f32;
        self.origin_vec + (self.step_vec_y * y_f)
    }

    /// The projective positions of output row `y`'s pixels from `x0` on.
    #[inline(always)]
    fn positions(&self, y: u32, x0: u32) -> RowPositions<'_> {
        let start = self.row_start(y);
        let mut running = start;
        if !self.f32_warp {
            // The same steps as the whole row takes, so a region is
            // bit-identical.
            for _ in 0..x0 {
                running += self.step_vec_x;
            }
        }
        RowPositions {
            kernel: self,
            start,
            x: x0,
            running,
        }
    }

    /// Where the output pixel at projective position `current_vec` samples
    /// the source; None leaves it black.
    #[inline(always)]
    fn source_point(&self, current_vec: &NaVector3<f32>) -> Option<(f32, f32)> {
        if self.f32_warp {
            return self.source_point_f32(current_vec);
        }
        if current_vec.z.abs() <= 1e-6 {
            return None;
        }
        let (cx, cy, hd) = (self.cx, self.cy, self.hd);
        let inv_z = 1.0 / current_vec.z;
        let mut src_x = current_vec.x * inv_z;
        let mut src_y = current_vec.y * inv_z;

        let (lcx, lcy) = (self.lcx, self.lcy);
        if self.auto_crop_scale != 1.0 {
            src_x = lcx + (src_x - lcx) / self.auto_crop_scale;
            src_y = lcy + (src_y - lcy) / self.auto_crop_scale;
        }

        if self.has_lens_correction {
            let dx = (src_x - lcx) as f64;
            let dy = (src_y - lcy) as f64;
            let ru = (dx * dx + dy * dy).sqrt();

            if ru > 1e-6 {
                let ru_norm = ru / hd;
                let ru_norm2 = ru_norm * ru_norm;

                let rd_norm = if let Some(table) = &self.lens_table {
                    ru_norm * table.at(ru_norm)
                } else if self.is_ptlens {
                    let a = self.lk1;
                    let b = self.lk2;
                    let c = self.lk3;
                    let d = ptlens_d(self.ptlens_unit, a, b, c);
                    ru_norm * (a * ru_norm2 * ru_norm + b * ru_norm2 + c * ru_norm + d)
                } else {
                    ru_norm
                        * (1.0
                            + self.lk1 * ru_norm2
                            + self.lk2 * (ru_norm2 * ru_norm2)
                            + self.lk3 * (ru_norm2 * ru_norm2 * ru_norm2))
                };

                let effective_r_norm = ru_norm + (rd_norm - ru_norm) * self.lens_dist_amt;
                let scale = effective_r_norm / ru_norm;

                src_x = lcx + (dx * scale) as f32;
                src_y = lcy + (dy * scale) as f32;
            }
        }

        if self.k_distortion.abs() > 1e-5 {
            let dx = (src_x - cx) as f64;
            let dy = (src_y - cy) as f64;
            let r2_norm = (dx * dx + dy * dy) * self.max_radius_sq_inv;
            let f = manual_distortion_factor(r2_norm, self.k_distortion);

            src_x = cx + (dx * f) as f32;
            src_y = cy + (dy * f) as f32;
        }
        Some((src_x, src_y))
    }

    /// [`WarpKernel::source_point`] with every step in f32: the warp of
    /// `f32_warp`, and the arithmetic of the GPU warp.
    #[inline(always)]
    fn source_point_f32(&self, current_vec: &NaVector3<f32>) -> Option<(f32, f32)> {
        if current_vec.z.abs() <= 1e-6 {
            return None;
        }
        let (cx, cy, hd) = (self.cx, self.cy, self.hd as f32);
        let inv_z = 1.0 / current_vec.z;
        let mut src_x = current_vec.x * inv_z;
        let mut src_y = current_vec.y * inv_z;
        let (lcx, lcy) = (self.lcx, self.lcy);
        if self.auto_crop_scale != 1.0 {
            src_x = lcx + (src_x - lcx) / self.auto_crop_scale;
            src_y = lcy + (src_y - lcy) / self.auto_crop_scale;
        }
        if self.has_lens_correction {
            let (dx, dy) = (src_x - lcx, src_y - lcy);
            let ru = (dx * dx + dy * dy).sqrt();
            if ru > 1e-6 {
                let ru_norm = ru / hd;
                let ru_norm2 = ru_norm * ru_norm;
                let (k1, k2, k3) = (self.lk1 as f32, self.lk2 as f32, self.lk3 as f32);
                let rd_norm = if let Some(table) = &self.lens_table32 {
                    ru_norm * table.at(ru_norm)
                } else if self.is_ptlens {
                    let d = if self.ptlens_unit {
                        1.0
                    } else {
                        1.0 - k1 - k2 - k3
                    };
                    ru_norm * (k1 * ru_norm2 * ru_norm + k2 * ru_norm2 + k3 * ru_norm + d)
                } else {
                    ru_norm
                        * (1.0
                            + k1 * ru_norm2
                            + k2 * (ru_norm2 * ru_norm2)
                            + k3 * (ru_norm2 * ru_norm2 * ru_norm2))
                };
                let effective = ru_norm + (rd_norm - ru_norm) * self.lens_dist_amt as f32;
                let scale = effective / ru_norm;
                src_x = lcx + dx * scale;
                src_y = lcy + dy * scale;
            }
        }
        if self.k_distortion.abs() > 1e-5 {
            let (dx, dy) = (src_x - cx, src_y - cy);
            let r2_norm = (dx * dx + dy * dy) * self.max_radius_sq_inv as f32;
            let c = manual_distortion_c(self.k_distortion) as f32;
            let f = 1.0 + c * (1.0 - r2_norm);
            src_x = cx + dx * f;
            src_y = cy + dy * f;
        }
        Some((src_x, src_y))
    }

    /// The leftmost, rightmost, lowest and highest source position (x0, x1,
    /// y0, y1) the sample at (`src_x`, `src_y`) reads in a `width` ×
    /// `height` frame, None when it reads nothing: `interpolate_pixel` leaves
    /// positions outside the frame black (the last row and column are
    /// inside); with lateral CA each channel reads its own position, clamped
    /// into the frame (`interpolate_pixel_with_tca`).
    #[inline(always)]
    fn sampled_area(&self, src_x: f32, src_y: f32, width: u32, height: u32) -> Option<[f32; 4]> {
        let (last_x, last) = (width as f32 - 1.0, height as f32 - 1.0);
        if !self.has_tca {
            let outside = src_x.is_nan()
                || src_y.is_nan()
                || src_x < 0.0
                || src_y < 0.0
                || src_x > last_x
                || src_y > last;
            return (!outside).then_some([src_x, src_x, src_y, src_y]);
        }
        let (cx, cy) = (self.cx, self.cy);
        let (vr, vb) = if self.vr1 != 0.0 || self.vb1 != 0.0 {
            let inv_hd2 = 1.0 / (cx * cx + cy * cy).max(1.0);
            let r2 = ((src_x - cx) * (src_x - cx) + (src_y - cy) * (src_y - cy)) * inv_hd2;
            let r = r2.sqrt();
            (
                self.vr + self.vr1 * r + self.vr2 * r2,
                self.vb + self.vb1 * r + self.vb2 * r2,
            )
        } else if self.vr2 != 0.0 || self.vb2 != 0.0 {
            let inv_hd2 = 1.0 / (cx * cx + cy * cy).max(1.0);
            let r2 = ((src_x - cx) * (src_x - cx) + (src_y - cy) * (src_y - cy)) * inv_hd2;
            (self.vr + self.vr2 * r2, self.vb + self.vb2 * r2)
        } else {
            (self.vr, self.vb)
        };
        let (rx, ry) = (cx + (src_x - cx) * vr, cy + (src_y - cy) * vr);
        let (bx, by) = (cx + (src_x - cx) * vb, cy + (src_y - cy) * vb);
        let mut area = [f32::MAX, f32::MIN, f32::MAX, f32::MIN];
        for (x, y) in [(rx, ry), (src_x, src_y), (bx, by)] {
            if !x.is_nan() && !y.is_nan() {
                let (x, y) = (x.clamp(0.0, last_x), y.clamp(0.0, last));
                area = [
                    area[0].min(x),
                    area[1].max(x),
                    area[2].min(y),
                    area[3].max(y),
                ];
            }
        }
        (area[0] <= area[1]).then_some(area)
    }

    /// Lens vignetting of the pixel sampled at (`src_x`, `src_y`): a gain on
    /// linear light, so on the decoded values of an sRGB-encoded source
    /// (`srgb_base`).
    #[inline(always)]
    fn shade(&self, src_x: f32, src_y: f32, pixel: &mut [f32]) {
        self.shade_profile(src_x, src_y, pixel);
        // Manual lens vignetting after the profile's, as the GPU warp.
        if let Some([ev, power, per_hd]) = self.manual_vignette {
            let (dx, dy) = (src_x - self.cx, src_y - self.cy);
            let rho = (dx * dx + dy * dy).sqrt() / self.hd as f32 * per_hd;
            let gain = crate::manual_vignette::gain(ev, power, rho);
            for value in &mut pixel[..3] {
                *value = if self.srgb_base {
                    srgb_encode(srgb_decode(*value) * gain)
                } else {
                    *value * gain
                };
            }
        }
    }

    /// The lens profile's vignetting of [`Self::shade`].
    #[inline(always)]
    fn shade_profile(&self, src_x: f32, src_y: f32, pixel: &mut [f32]) {
        if !self.has_vignetting {
            return;
        }
        if self.f32_warp {
            let (dx, dy) = (src_x - self.cx, src_y - self.cy);
            let ru_norm = (dx * dx + dy * dy).sqrt() / self.hd as f32;
            let ru_norm2 = ru_norm * ru_norm;
            let v_factor = 1.0
                + self.vk1 as f32 * ru_norm2
                + self.vk2 as f32 * (ru_norm2 * ru_norm2)
                + self.vk3 as f32 * (ru_norm2 * ru_norm2 * ru_norm2);
            if v_factor > 1e-6 {
                let gain = 1.0 + (1.0 / v_factor - 1.0) * self.lens_vig_amt as f32;
                for value in &mut pixel[..3] {
                    *value = if self.srgb_base {
                        srgb_encode(srgb_decode(*value) * gain)
                    } else {
                        *value * gain
                    };
                }
            }
            return;
        }
        let dx = (src_x - self.cx) as f64;
        let dy = (src_y - self.cy) as f64;
        let ru = (dx * dx + dy * dy).sqrt();
        let ru_norm = ru / self.hd;
        let ru_norm2 = ru_norm * ru_norm;

        let v_factor = 1.0
            + self.vk1 * ru_norm2
            + self.vk2 * (ru_norm2 * ru_norm2)
            + self.vk3 * (ru_norm2 * ru_norm2 * ru_norm2);

        if v_factor > 1e-6 {
            let correction_gain = 1.0 / v_factor;
            let final_gain = 1.0 + (correction_gain - 1.0) * self.lens_vig_amt;

            for value in &mut pixel[..3] {
                *value = if self.srgb_base {
                    srgb_encode64(srgb_decode64(f64::from(*value)) * final_gain) as f32
                } else {
                    *value * final_gain as f32
                };
            }
        }
    }

    /// Fills `row` (RGB) with output pixels `x0..` of output row `y`,
    /// sampling `source` (the rows of the frame it holds).
    #[inline(always)]
    fn warp_row(&self, source: &SourceRows, y: u32, x0: u32, row: &mut [f32]) {
        let (stride, height, row0, col0) = (
            source.cols as usize,
            source.height as usize,
            source.row0 as usize,
            source.col0 as f32,
        );
        let source = source.pixels;
        let mut positions = self.positions(y, x0);
        let tca_ctx = TcaContext {
            src_raw: source,
            src_width: stride,
            src_height: height - row0,
            cx: self.cx,
            cy: self.cy,
            inv_hd2: 1.0 / (self.cx * self.cx + self.cy * self.cy).max(1.0),
            vr2: self.vr2,
            vb2: self.vb2,
            vr1: self.vr1,
            vb1: self.vb1,
            row0: row0 as f32,
            col0,
            keep_negative: self.keep_negative,
        };
        let pixel_at = |point: Option<(f32, f32)>, pixel: &mut [f32; 3]| {
            if let Some((src_x, src_y)) = point {
                if self.has_tca {
                    interpolate_pixel_with_tca(&tca_ctx, src_x, src_y, self.vr, self.vb, pixel);
                } else {
                    interpolate_pixel(
                        source,
                        stride,
                        height - row0,
                        src_x - col0,
                        src_y - row0 as f32,
                        self.keep_negative,
                        pixel,
                    );
                }
                self.shade(src_x, src_y, pixel);
            }
        };
        let (quads, rest) = row.as_chunks_mut::<3>().0.as_chunks_mut::<4>();
        for quad in quads {
            let points: [Option<(f32, f32)>; 4] =
                std::array::from_fn(|_| self.source_point(&positions.step()));
            // With lateral CA, four pixels sampled side by side where every
            // sample is inside the frame (the same arithmetic per pixel).
            if self.has_tca
                && let [Some(a), Some(b), Some(c), Some(d)] = points
                && interpolate_4_with_tca(&tca_ctx, [a, b, c, d], self.vr, self.vb, quad)
            {
                for (pixel, (src_x, src_y)) in quad.iter_mut().zip([a, b, c, d]) {
                    self.shade(src_x, src_y, pixel);
                }
                continue;
            }
            for (pixel, point) in quad.iter_mut().zip(points) {
                pixel_at(point, pixel);
            }
        }
        for pixel in rest {
            pixel_at(self.source_point(&positions.step()), pixel);
        }
    }

    /// [`WarpKernel::warp_row`] one pixel at a time: the reference of its
    /// four-pixel sampling.
    #[cfg(test)]
    fn warp_row_per_pixel(&self, source: &SourceRows, y: u32, row: &mut [f32]) {
        let (stride, height) = (source.cols as usize, source.height as usize);
        let tca_ctx = TcaContext {
            src_raw: source.pixels,
            src_width: stride,
            src_height: height - source.row0 as usize,
            cx: self.cx,
            cy: self.cy,
            inv_hd2: 1.0 / (self.cx * self.cx + self.cy * self.cy).max(1.0),
            vr2: self.vr2,
            vb2: self.vb2,
            vr1: self.vr1,
            vb1: self.vb1,
            row0: source.row0 as f32,
            col0: source.col0 as f32,
            keep_negative: self.keep_negative,
        };
        let mut positions = self.positions(y, 0);
        for pixel in row.as_chunks_mut::<3>().0.iter_mut() {
            if let Some((src_x, src_y)) = self.source_point(&positions.step()) {
                if self.has_tca {
                    interpolate_pixel_with_tca(&tca_ctx, src_x, src_y, self.vr, self.vb, pixel);
                } else {
                    interpolate_pixel(
                        source.pixels,
                        stride,
                        height - source.row0 as usize,
                        src_x - source.col0 as f32,
                        src_y - source.row0 as f32,
                        self.keep_negative,
                        pixel,
                    );
                }
                self.shade(src_x, src_y, pixel);
            }
        }
    }
}

impl WarpKernel {
    /// [`WarpKernel::source_point`] of output pixel (`x`, `y`) with every
    /// step in f64 from the kernel's own (f32) matrix and constants: the
    /// reference both arithmetics approximate (tests of the f32 warp).
    #[cfg(any(test, feature = "test-support"))]
    fn source_point_exact(&self, x: u32, y: u32) -> Option<(f64, f64)> {
        let v = |c: NaVector3<f32>| [f64::from(c.x), f64::from(c.y), f64::from(c.z)];
        let (o, sx, sy) = (v(self.origin_vec), v(self.step_vec_x), v(self.step_vec_y));
        let p: [f64; 3] =
            std::array::from_fn(|i| o[i] + sy[i] * f64::from(y) + sx[i] * f64::from(x));
        if p[2].abs() <= 1e-6 {
            return None;
        }
        let (cx, cy) = (f64::from(self.cx), f64::from(self.cy));
        let (mut src_x, mut src_y) = (p[0] / p[2], p[1] / p[2]);
        let crop = f64::from(self.auto_crop_scale);
        let (lcx, lcy) = (f64::from(self.lcx), f64::from(self.lcy));
        if crop != 1.0 {
            src_x = lcx + (src_x - lcx) / crop;
            src_y = lcy + (src_y - lcy) / crop;
        }
        if self.has_lens_correction {
            let (dx, dy) = (src_x - lcx, src_y - lcy);
            let ru = dx.hypot(dy);
            if ru > 1e-6 {
                let r = ru / self.hd;
                let r2 = r * r;
                let rd = if let Some(table) = &self.lens_table {
                    r * table.at(r)
                } else if self.is_ptlens {
                    let d = ptlens_d(self.ptlens_unit, self.lk1, self.lk2, self.lk3);
                    r * (self.lk1 * r2 * r + self.lk2 * r2 + self.lk3 * r + d)
                } else {
                    r * (1.0 + self.lk1 * r2 + self.lk2 * r2 * r2 + self.lk3 * r2 * r2 * r2)
                };
                let scale = (r + (rd - r) * self.lens_dist_amt) / r;
                src_x = lcx + dx * scale;
                src_y = lcy + dy * scale;
            }
        }
        if self.k_distortion.abs() > 1e-5 {
            let (dx, dy) = (src_x - cx, src_y - cy);
            let f = manual_distortion_factor(
                (dx * dx + dy * dy) * self.max_radius_sq_inv,
                self.k_distortion,
            );
            src_x = cx + dx * f;
            src_y = cy + dy * f;
        }
        Some((src_x, src_y))
    }
}

/// The constants of a `WarpKernel`, as its f32 arithmetic uses them: what
/// the GPU warp (`warp_gpu`) computes from.
pub(crate) struct WarpUniforms {
    pub origin: [f32; 3],
    pub step_x: [f32; 3],
    pub step_y: [f32; 3],
    pub cx: f32,
    pub cy: f32,
    /// `WarpKernel::lcx`, `lcy`.
    pub lcx: f32,
    pub lcy: f32,
    pub hd: f32,
    pub max_radius_sq_inv: f32,
    pub auto_crop_scale: f32,
    pub lens: bool,
    pub ptlens: bool,
    /// `WarpKernel::lensfun`: shaders/warp.wgsl `source_point_lensfun`
    /// (lens model 4 or 0, a framing zoom also below 1).
    pub lensfun: bool,
    pub k: [f32; 3],
    pub lens_dist_amt: f32,
    pub table: Option<crate::lens_correction::RadialTable32>,
    /// `manual_distortion_c`, when the manual distortion applies.
    pub manual_c: Option<f32>,
    /// (vr, vb, vr2, vb2, 1 / half-diagonal²) of the lateral CA.
    pub tca: Option<[f32; 5]>,
    /// Its growth with the relative radius itself (vr1, vb1), zero without.
    pub tca_linear: [f32; 2],
    /// (k1, k2, k3, amount) of the vignetting.
    pub vignetting: Option<[f32; 4]>,
    /// Manual lens vignetting: (EV at half the long side, power of the
    /// radius, half-diagonals per half long side) (`manual_vignette`).
    pub manual_vignetting: Option<[f32; 3]>,
    pub keep_negative: bool,
    /// `GeometryParams::srgb_base`.
    pub srgb_base: bool,
}

impl WarpKernel {
    fn uniforms(&self) -> WarpUniforms {
        let v = |c: NaVector3<f32>| [c.x, c.y, c.z];
        WarpUniforms {
            origin: v(self.origin_vec),
            step_x: v(self.step_vec_x),
            step_y: v(self.step_vec_y),
            cx: self.cx,
            cy: self.cy,
            lcx: self.lcx,
            lcy: self.lcy,
            hd: self.hd as f32,
            max_radius_sq_inv: self.max_radius_sq_inv as f32,
            auto_crop_scale: self.auto_crop_scale,
            lens: self.has_lens_correction,
            ptlens: self.is_ptlens,
            lensfun: self.lensfun,
            k: [self.lk1 as f32, self.lk2 as f32, self.lk3 as f32],
            lens_dist_amt: self.lens_dist_amt as f32,
            table: self.lens_table32.clone(),
            manual_c: (self.k_distortion.abs() > 1e-5)
                .then(|| manual_distortion_c(self.k_distortion) as f32),
            tca: self.has_tca.then(|| {
                [
                    self.vr,
                    self.vb,
                    self.vr2,
                    self.vb2,
                    1.0 / (self.cx * self.cx + self.cy * self.cy).max(1.0),
                ]
            }),
            tca_linear: if self.has_tca {
                [self.vr1, self.vb1]
            } else {
                [0.0; 2]
            },
            vignetting: self.has_vignetting.then_some([
                self.vk1 as f32,
                self.vk2 as f32,
                self.vk3 as f32,
                self.lens_vig_amt as f32,
            ]),
            manual_vignetting: self.manual_vignette,
            keep_negative: self.keep_negative,
            srgb_base: self.srgb_base,
        }
    }

    /// Whether this warp of `source`'s frame runs on the GPU (`gpu_warp`,
    /// `warp_gpu::runs_for`).
    fn on_gpu(&self, source: &SourceRows) -> bool {
        self.gpu_warp && crate::warp_gpu::runs_for(source.width, source.height)
    }

    /// Output pixels `out` warped on the GPU from `source` (RGB rows of
    /// `out.width`); call only where [`WarpKernel::on_gpu`].
    fn warp_on_gpu(
        &self,
        source: &SourceRows,
        out: crate::warp_gpu::OutputRows,
    ) -> Result<Vec<f32>, String> {
        crate::warp_gpu::warp(&self.uniforms(), source, out)
    }
}

/// The uniforms of the GPU warp of `adjustments` on `image` (its whole
/// decode): None unless the recipe warps on the GPU (`gpu_warp`, a warp
/// that moves or shades pixels, `warp_gpu::runs_for`). The automatic
/// lateral CA is measured on `image`, as [`warp_image_geometry`] does.
pub(crate) fn gpu_warp_uniforms(
    image: &Rgb32FImage,
    adjustments: &serde_json::Value,
    is_raw: bool,
) -> Option<WarpUniforms> {
    let params = geometry_params_for(adjustments, is_raw);
    let (width, height) = image.dimensions();
    if !params.gpu_warp
        || is_geometry_identity(&params)
        || !crate::warp_gpu::runs_for(width, height)
    {
        return None;
    }
    let estimate = MeasuredCa::of_params(&params, Some(image));
    Some(WarpKernel::with_estimate(&params, width, height, estimate).uniforms())
}

/// The projective positions of an output row's pixels, in order
/// ([`WarpKernel::positions`]): along the row's running sum, or with
/// `f32_warp` each placed directly (row start + x steps), as a GPU thread
/// places its pixel.
struct RowPositions<'a> {
    kernel: &'a WarpKernel,
    start: NaVector3<f32>,
    x: u32,
    running: NaVector3<f32>,
}

impl RowPositions<'_> {
    /// The next pixel's position.
    #[inline(always)]
    fn step(&mut self) -> NaVector3<f32> {
        let step = self.kernel.step_vec_x;
        let position = if self.kernel.f32_warp {
            self.start + step * self.x as f32
        } else {
            self.running
        };
        self.running += step;
        self.x += 1;
        position
    }
}

/// How far the warp of `params` on a `width × height` frame samples from
/// the exact positions (every step in f64, [`WarpKernel::source_point_exact`]),
/// without `f32_warp` (f64 radial steps along the row's running sum, as
/// recipes before `renderVersion` 6) and with it (all in f32, each pixel
/// placed directly; the GPU warp's arithmetic): per output pixel on a
/// `step` grid (and the last row and column) that all three place inside
/// the frame. Returns (largest error, mean error) without and with
/// `f32_warp` in pixels, the largest distance between the two, and the
/// pixels compared (task BX7).
#[cfg(any(test, feature = "test-support"))]
pub fn warp_f32_displacement(
    params: &GeometryParams,
    width: u32,
    height: u32,
    step: u32,
) -> WarpPrecision {
    let [old, new] = [false, true].map(|f32_warp| {
        WarpKernel::new(
            &GeometryParams {
                f32_warp,
                ..params.clone()
            },
            width,
            height,
            None,
        )
    });
    let (last_x, last_y) = (f64::from(width) - 1.0, f64::from(height) - 1.0);
    let inside = |(x, y): (f64, f64)| x >= 0.0 && y >= 0.0 && x <= last_x && y <= last_y;
    let wide = |(x, y): (f32, f32)| (f64::from(x), f64::from(y));
    let distance = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let rows: Vec<u32> = (0..height)
        .step_by(step as usize)
        .chain([height - 1])
        .collect();
    let errors: Vec<[f64; 3]> = rows
        .par_iter()
        .flat_map_iter(|&y| {
            let (mut along_old, mut along_new) = (old.positions(y, 0), new.positions(y, 0));
            let mut out = Vec::new();
            for x in 0..width {
                let (a, b) = (along_old.step(), along_new.step());
                if (x % step == 0 || x == width - 1)
                    && let (Some(a), Some(b), Some(exact)) = (
                        old.source_point(&a).map(wide),
                        new.source_point(&b).map(wide),
                        old.source_point_exact(x, y),
                    )
                    && inside(a)
                    && inside(b)
                    && inside(exact)
                {
                    out.push([distance(a, exact), distance(b, exact), distance(a, b)]);
                }
            }
            out
        })
        .collect();
    let n = errors.len().max(1) as f64;
    let max = |k: usize| errors.iter().map(|e| e[k]).fold(0.0, f64::max);
    let mean = |k: usize| errors.iter().map(|e| e[k]).sum::<f64>() / n;
    WarpPrecision {
        old: (max(0), mean(0)),
        new: (max(1), mean(1)),
        apart: max(2),
        pixels: errors.len(),
    }
}

/// [`warp_f32_displacement`] of the GPU warp (`gpu_warp`, the registered
/// device): `old` is the CPU's f32 warp, `new` the GPU's positions, both
/// against the exact positions; None without a device that warps the frame.
#[cfg(any(test, feature = "test-support"))]
pub fn warp_gpu_displacement(
    params: &GeometryParams,
    width: u32,
    height: u32,
    step: u32,
) -> Option<WarpPrecision> {
    if !crate::warp_gpu::runs_for(width, height) {
        return None;
    }
    let params = GeometryParams {
        f32_warp: true,
        gpu_warp: true,
        ..params.clone()
    };
    let kernel = WarpKernel::new(&params, width, height, None);
    let rows: Vec<u32> = (0..height)
        .step_by(step as usize)
        .chain([height - 1])
        .collect();
    let (last_x, last_y) = (f64::from(width) - 1.0, f64::from(height) - 1.0);
    let inside = |(x, y): (f64, f64)| x >= 0.0 && y >= 0.0 && x <= last_x && y <= last_y;
    let distance = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let mut errors: Vec<[f64; 3]> = Vec::new();
    for &y in &rows {
        let out = crate::warp_gpu::OutputRows {
            y0: y,
            rows: 1,
            ..crate::warp_gpu::OutputRows::whole(width, height)
        };
        let gpu = crate::warp_gpu::positions(&kernel.uniforms(), (width, height), out).ok()?;
        let mut along = kernel.positions(y, 0);
        for x in 0..width {
            let cpu = kernel.source_point(&along.step());
            if !(x % step == 0 || x == width - 1) {
                continue;
            }
            let g = &gpu[x as usize * 3..x as usize * 3 + 3];
            if let (Some(cpu), Some(exact)) = (cpu, kernel.source_point_exact(x, y))
                && g[2] > 0.0
            {
                let (cpu, gpu) = (
                    (f64::from(cpu.0), f64::from(cpu.1)),
                    (f64::from(g[0]), f64::from(g[1])),
                );
                if inside(cpu) && inside(gpu) && inside(exact) {
                    errors.push([
                        distance(cpu, exact),
                        distance(gpu, exact),
                        distance(cpu, gpu),
                    ]);
                }
            }
        }
    }
    let n = errors.len().max(1) as f64;
    let max = |k: usize| errors.iter().map(|e| e[k]).fold(0.0, f64::max);
    let mean = |k: usize| errors.iter().map(|e| e[k]).sum::<f64>() / n;
    Some(WarpPrecision {
        old: (max(0), mean(0)),
        new: (max(1), mean(1)),
        apart: max(2),
        pixels: errors.len(),
    })
}

/// [`warp_f32_displacement`]'s result: (largest, mean) error in pixels.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, Copy)]
pub struct WarpPrecision {
    pub old: (f64, f64),
    pub new: (f64, f64),
    pub apart: f64,
    pub pixels: usize,
}

/// Which pixels of [`warp_image_geometry`]'s output for a `width` × `height`
/// source sample inside the source (1) and which it leaves black (0), by the
/// warp's own per-pixel arithmetic; None when the geometry is the identity
/// and nothing is warped. Lateral CA clamps its channels into the frame, so
/// only the green sample decides.
pub fn geometry_valid_pixels(params: &GeometryParams, width: u32, height: u32) -> Option<Vec<u8>> {
    if is_geometry_identity(params) {
        return None;
    }
    let kernel = WarpKernel::new(params, width, height, None);
    let (last_x, last_y) = (width as f32 - 1.0, height as f32 - 1.0);
    let mut mask = vec![0u8; width as usize * height as usize];
    mask.par_chunks_mut(width as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let mut positions = kernel.positions(y as u32, 0);
            for valid in row.iter_mut() {
                *valid = kernel
                    .source_point(&positions.step())
                    .is_some_and(|(x, y)| {
                        !(x.is_nan()
                            || y.is_nan()
                            || x < 0.0
                            || y < 0.0
                            || x > last_x
                            || y > last_y)
                    }) as u8;
            }
        });
    Some(mask)
}

/// The lens and geometry warp of `params` on `image`. Fails only where
/// the warp runs on the GPU (`renderVersion` 7, `warp_gpu`) and the GPU
/// fails: the CPU's warp would give other pixels.
pub fn warp_image_geometry(
    image: &DynamicImage,
    params: GeometryParams,
) -> Result<DynamicImage, String> {
    warp_whole_image(image, &params, |src| {
        MeasuredCa::of_params(&params, Some(src))
    })
}

/// `warp_image_geometry` of a reduced copy shown only until the
/// photograph's decode is in (its draft, or a stored preview proxy): the
/// automatic lateral CA is not measured on the copy (`MeasuredCa::interim`).
pub fn warp_image_geometry_interim(
    image: &DynamicImage,
    params: GeometryParams,
) -> Result<DynamicImage, String> {
    warp_whole_image(image, &params, |src| MeasuredCa::interim(&params, src))
}

/// `apply_geometry_warp` with `warp_image_geometry_interim`.
pub fn apply_geometry_warp_interim<'a>(
    image: impl IntoCowImage<'a>,
    adjustments: &serde_json::Value,
    is_raw: bool,
) -> Result<Cow<'a, DynamicImage>, String> {
    let image = image.into_cow();
    let params = geometry_params_for(adjustments, is_raw);
    if !is_geometry_identity(&params) {
        warp_image_geometry_interim(image.as_ref(), params).map(Cow::Owned)
    } else {
        Ok(image)
    }
}

fn warp_whole_image(
    image: &DynamicImage,
    params: &GeometryParams,
    estimate: impl FnOnce(&Rgb32FImage) -> Option<MeasuredCa>,
) -> Result<DynamicImage, String> {
    // RAW sources are float RGB already; converting would copy the whole
    // frame (about 1 GB at 80 MP) before the warp.
    let converted;
    let src_img = match image.as_rgb32f() {
        Some(src) => src,
        None => {
            converted = image.to_rgb32f();
            &converted
        }
    };
    let (width, height) = src_img.dimensions();
    let kernel = WarpKernel::with_estimate(params, width, height, estimate(src_img));
    let source = SourceRows::whole(src_img.as_raw(), width, height);
    let out_buffer = if kernel.on_gpu(&source) {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("transform_warp_gpu");
        kernel.warp_on_gpu(&source, crate::warp_gpu::OutputRows::whole(width, height))?
    } else {
        let mut out_buffer = vec![0.0f32; (width * height * 3) as usize];
        out_buffer
            .par_chunks_exact_mut(width as usize * 3)
            .enumerate()
            .for_each(|(y, row_pixel_data)| {
                kernel.warp_row(&source, y as u32, 0, row_pixel_data);
            });
        out_buffer
    };

    let out_img = Rgb32FImage::from_vec(width, height, out_buffer).unwrap();
    Ok(DynamicImage::ImageRgb32F(out_img))
}

pub fn unwarp_image_geometry(warped_image: &DynamicImage, params: GeometryParams) -> DynamicImage {
    let src_img = warped_image.to_rgb32f();
    let (width, height) = src_img.dimensions();
    let mut out_buffer = vec![0.0f32; (width * height * 3) as usize];

    let (forward_transform, cx, cy, half_diagonal) =
        build_transform_matrices(&params, width as f32, height as f32);
    let max_radius_sq_inv = 1.0 / ((cx * cx + cy * cy) as f64);
    let hd = half_diagonal;

    let k_distortion = params.distortion as f64;
    let lk1 = params.lens_dist_k1 as f64;
    let lk2 = params.lens_dist_k2 as f64;
    let lk3 = params.lens_dist_k3 as f64;
    let lens_dist_amt = (params.lens_distortion_amount as f64) * lens_strength(&params).0;

    let table = lens_table(&params);
    let has_lens_correction = params.lens_distortion_enabled
        && (lk1.abs() > 1e-6 || lk2.abs() > 1e-6 || lk3.abs() > 1e-6 || table.is_some());
    let is_ptlens = is_ptlens_model(params.lens_model);
    let ptlens_unit = params.lens_model == crate::lens_correction::MODEL_PTLENS_UNSCALED;

    let auto_crop_scale = if has_lens_correction || k_distortion.abs() > 1e-5 {
        compute_lens_auto_crop_scale(&params, width as f32, height as f32) as f32
    } else {
        1.0
    };
    let (lcx, lcy) = lens_centre(&params, has_lens_correction, cx, cy, hd);

    let src_raw = src_img.as_raw();
    let width_usize = width as usize;
    let height_usize = height as usize;

    out_buffer
        .par_chunks_exact_mut(width_usize * 3)
        .enumerate()
        .for_each(|(y, row_pixel_data)| {
            let y_f = y as f32;

            for (x, pixel) in row_pixel_data.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let x_f = x as f32;
                let mut current_x = x_f;
                let mut current_y = y_f;

                if k_distortion.abs() > 1e-5 {
                    let dx = (current_x - cx) as f64;
                    let dy = (current_y - cy) as f64;
                    let r_distorted = (dx * dx + dy * dy).sqrt();

                    if r_distorted > 1e-6 {
                        let half_diagonal = max_radius_sq_inv.sqrt().recip();
                        let r_straight =
                            manual_distortion_inverse(r_distorted / half_diagonal, k_distortion)
                                * half_diagonal;

                        let scale = r_straight / r_distorted;
                        current_x = cx + (dx * scale) as f32;
                        current_y = cy + (dy * scale) as f32;
                    }
                }

                if has_lens_correction {
                    let dx = (current_x - lcx) as f64;
                    let dy = (current_y - lcy) as f64;
                    let rd = (dx * dx + dy * dy).sqrt();

                    if rd > 1e-6 {
                        let mut ru = rd;

                        for _ in 0..8 {
                            let ru_norm = ru / hd;
                            let ru_norm2 = ru_norm * ru_norm;

                            let (f_val, f_prime) = if let Some(table) = &table {
                                let (t, slope) = table.with_slope(ru_norm);
                                (ru * t, t + ru_norm * slope)
                            } else if is_ptlens {
                                let a = lk1;
                                let b = lk2;
                                let c = lk3;
                                let d = ptlens_d(ptlens_unit, a, b, c);
                                let poly = a * ru_norm2 * ru_norm + b * ru_norm2 + c * ru_norm + d;

                                let val = ru * poly;
                                let prime = 4.0 * a * ru_norm2 * ru_norm
                                    + 3.0 * b * ru_norm2
                                    + 2.0 * c * ru_norm
                                    + d;
                                (val, prime)
                            } else {
                                let poly = 1.0
                                    + lk1 * ru_norm2
                                    + lk2 * (ru_norm2 * ru_norm2)
                                    + lk3 * (ru_norm2 * ru_norm2 * ru_norm2);
                                let val = ru * poly;
                                let poly_prime = 2.0 * lk1 * ru_norm
                                    + 4.0 * lk2 * ru_norm2 * ru_norm
                                    + 6.0 * lk3 * (ru_norm2 * ru_norm2) * ru_norm;
                                let prime = poly + ru_norm * poly_prime;
                                (val, prime)
                            };

                            let g_val = ru + (f_val - ru) * lens_dist_amt - rd;
                            let g_prime = 1.0 + (f_prime - 1.0) * lens_dist_amt;

                            if g_prime.abs() < 1e-7 {
                                break;
                            }
                            let delta = g_val / g_prime;
                            ru -= delta;
                            if delta.abs() < 1e-4 {
                                break;
                            }
                        }

                        let scale = ru / rd;
                        current_x = lcx + (dx * scale) as f32;
                        current_y = lcy + (dy * scale) as f32;
                    }
                }

                if auto_crop_scale != 1.0 {
                    current_x = lcx + (current_x - lcx) * auto_crop_scale;
                    current_y = lcy + (current_y - lcy) * auto_crop_scale;
                }

                let target_vec = forward_transform * NaVector3::new(current_x, current_y, 1.0);

                if target_vec.z.abs() > 1e-6 {
                    let inv_z = 1.0 / target_vec.z;

                    let src_x = target_vec.x * inv_z;
                    let src_y = target_vec.y * inv_z;

                    interpolate_pixel(
                        src_raw,
                        width_usize,
                        height_usize,
                        src_x,
                        src_y,
                        params.keep_negative,
                        pixel,
                    );
                }
            }
        });

    let out_img = Rgb32FImage::from_vec(width, height, out_buffer).unwrap();
    DynamicImage::ImageRgb32F(out_img)
}

/// Single points through the lens and transform warp of a `width` × `height`
/// image: `to_source` is where `warp_image_geometry` samples the source for
/// an output pixel, `to_output` where `unwarp_image_geometry` finds a source
/// point in the output (the geometry only; vignetting and colour fringes do
/// not move pixels). For bitmaps kept in one warp's frame and shown in
/// another's (AI masks after a later lens or transform change).
pub struct WarpPoints {
    forward: NaMatrix3<f32>,
    inverse: NaMatrix3<f32>,
    cx: f32,
    cy: f32,
    /// [`lens_centre`].
    lcx: f32,
    lcy: f32,
    half_diagonal: f64,
    max_radius_sq_inv: f64,
    k_distortion: f64,
    lens_k: (f64, f64, f64),
    lens_dist_amt: f64,
    has_lens_correction: bool,
    is_ptlens: bool,
    /// `WarpKernel::ptlens_unit`.
    ptlens_unit: bool,
    lens_table: Option<RadialTable>,
    auto_crop_scale: f32,
}

impl WarpPoints {
    pub fn new(params: &GeometryParams, width: u32, height: u32) -> Self {
        let (width, height) = (width as f32, height as f32);
        let (forward, cx, cy, half_diagonal) = build_transform_matrices(params, width, height);
        let inverse = forward.try_inverse().unwrap_or(NaMatrix3::identity());
        let k_distortion = params.distortion as f64;
        let lens_k = (
            params.lens_dist_k1 as f64,
            params.lens_dist_k2 as f64,
            params.lens_dist_k3 as f64,
        );
        let lens_table = lens_table(params);
        let has_lens_correction = params.lens_distortion_enabled
            && (lens_k.0.abs() > 1e-6
                || lens_k.1.abs() > 1e-6
                || lens_k.2.abs() > 1e-6
                || lens_table.is_some());
        let auto_crop_scale = if has_lens_correction || k_distortion.abs() > 1e-5 {
            compute_lens_auto_crop_scale(params, width, height) as f32
        } else {
            1.0
        };
        let (lcx, lcy) = lens_centre(params, has_lens_correction, cx, cy, half_diagonal);
        Self {
            forward,
            inverse,
            cx,
            cy,
            lcx,
            lcy,
            half_diagonal,
            max_radius_sq_inv: 1.0 / ((cx * cx + cy * cy) as f64),
            k_distortion,
            lens_k,
            lens_dist_amt: (params.lens_distortion_amount as f64) * lens_strength(params).0,
            has_lens_correction,
            is_ptlens: is_ptlens_model(params.lens_model),
            ptlens_unit: params.lens_model == crate::lens_correction::MODEL_PTLENS_UNSCALED,
            lens_table,
            auto_crop_scale,
        }
    }

    /// The zoom that frames the corrected image (below 1 only for a lensfun
    /// profile under its own conventions, `lens_fill_exact`): output
    /// points are divided by it about the lens centre before the lens
    /// mapping.
    pub fn framing_zoom(&self) -> f32 {
        self.auto_crop_scale
    }

    /// The source point output pixel (`x`, `y`) samples.
    pub fn to_source(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let (cx, cy) = (self.cx, self.cy);
        let v = self.inverse * NaVector3::new(x, y, 1.0);
        if v.z.abs() <= 1e-6 {
            return None;
        }
        let inv_z = 1.0 / v.z;
        let mut src_x = v.x * inv_z;
        let mut src_y = v.y * inv_z;
        let (lcx, lcy) = (self.lcx, self.lcy);
        if self.auto_crop_scale != 1.0 {
            src_x = lcx + (src_x - lcx) / self.auto_crop_scale;
            src_y = lcy + (src_y - lcy) / self.auto_crop_scale;
        }
        if self.has_lens_correction {
            let dx = (src_x - lcx) as f64;
            let dy = (src_y - lcy) as f64;
            let ru = (dx * dx + dy * dy).sqrt();
            if ru > 1e-6 {
                let ru_norm = ru / self.half_diagonal;
                let ru_norm2 = ru_norm * ru_norm;
                let (a, b, c) = self.lens_k;
                let rd_norm = if let Some(table) = &self.lens_table {
                    ru_norm * table.at(ru_norm)
                } else if self.is_ptlens {
                    let d = ptlens_d(self.ptlens_unit, a, b, c);
                    ru_norm * (a * ru_norm2 * ru_norm + b * ru_norm2 + c * ru_norm + d)
                } else {
                    ru_norm
                        * (1.0
                            + a * ru_norm2
                            + b * (ru_norm2 * ru_norm2)
                            + c * (ru_norm2 * ru_norm2 * ru_norm2))
                };
                let effective_r_norm = ru_norm + (rd_norm - ru_norm) * self.lens_dist_amt;
                let scale = effective_r_norm / ru_norm;
                src_x = lcx + (dx * scale) as f32;
                src_y = lcy + (dy * scale) as f32;
            }
        }
        if self.k_distortion.abs() > 1e-5 {
            let dx = (src_x - cx) as f64;
            let dy = (src_y - cy) as f64;
            let r2_norm = (dx * dx + dy * dy) * self.max_radius_sq_inv;
            let f = manual_distortion_factor(r2_norm, self.k_distortion);
            src_x = cx + (dx * f) as f32;
            src_y = cy + (dy * f) as f32;
        }
        Some((src_x, src_y))
    }

    /// The output point source point (`x`, `y`) lands on.
    pub fn to_output(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let (cx, cy) = (self.cx, self.cy);
        let (mut current_x, mut current_y) = (x, y);
        if self.k_distortion.abs() > 1e-5 {
            let dx = (current_x - cx) as f64;
            let dy = (current_y - cy) as f64;
            let r_distorted = (dx * dx + dy * dy).sqrt();
            if r_distorted > 1e-6 {
                let half_diagonal = self.max_radius_sq_inv.sqrt().recip();
                let r_straight =
                    manual_distortion_inverse(r_distorted / half_diagonal, self.k_distortion)
                        * half_diagonal;
                let scale = r_straight / r_distorted;
                current_x = cx + (dx * scale) as f32;
                current_y = cy + (dy * scale) as f32;
            }
        }
        if self.has_lens_correction {
            let (lcx, lcy) = (self.lcx, self.lcy);
            let dx = (current_x - lcx) as f64;
            let dy = (current_y - lcy) as f64;
            let rd = (dx * dx + dy * dy).sqrt();
            if rd > 1e-6 {
                let hd = self.half_diagonal;
                let (a, b, c) = self.lens_k;
                let mut ru = rd;
                for _ in 0..8 {
                    let ru_norm = ru / hd;
                    let ru_norm2 = ru_norm * ru_norm;
                    let (f_val, f_prime) = if let Some(table) = &self.lens_table {
                        let (t, slope) = table.with_slope(ru_norm);
                        (ru * t, t + ru_norm * slope)
                    } else if self.is_ptlens {
                        let d = ptlens_d(self.ptlens_unit, a, b, c);
                        let poly = a * ru_norm2 * ru_norm + b * ru_norm2 + c * ru_norm + d;
                        let prime = 4.0 * a * ru_norm2 * ru_norm
                            + 3.0 * b * ru_norm2
                            + 2.0 * c * ru_norm
                            + d;
                        (ru * poly, prime)
                    } else {
                        let poly = 1.0
                            + a * ru_norm2
                            + b * (ru_norm2 * ru_norm2)
                            + c * (ru_norm2 * ru_norm2 * ru_norm2);
                        let poly_prime = 2.0 * a * ru_norm
                            + 4.0 * b * ru_norm2 * ru_norm
                            + 6.0 * c * (ru_norm2 * ru_norm2) * ru_norm;
                        (ru * poly, poly + ru_norm * poly_prime)
                    };
                    let g_val = ru + (f_val - ru) * self.lens_dist_amt - rd;
                    let g_prime = 1.0 + (f_prime - 1.0) * self.lens_dist_amt;
                    if g_prime.abs() < 1e-7 {
                        break;
                    }
                    let delta = g_val / g_prime;
                    ru -= delta;
                    if delta.abs() < 1e-4 {
                        break;
                    }
                }
                let scale = ru / rd;
                current_x = lcx + (dx * scale) as f32;
                current_y = lcy + (dy * scale) as f32;
            }
        }
        if self.auto_crop_scale != 1.0 {
            let (lcx, lcy) = (self.lcx, self.lcy);
            current_x = lcx + (current_x - lcx) * self.auto_crop_scale;
            current_y = lcy + (current_y - lcy) * self.auto_crop_scale;
        }
        let v = self.forward * NaVector3::new(current_x, current_y, 1.0);
        (v.z.abs() > 1e-6).then(|| (v.x / v.z, v.y / v.z))
    }
}

pub fn inverse_transform_mask(
    mask: image::GrayImage,
    adjustments: &serde_json::Value,
) -> image::GrayImage {
    let rotation_degrees = adjustments
        .get(geometry::ROTATION.name())
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0) as f32;
    let mask_dyn = image::DynamicImage::ImageLuma8(mask);

    let unrotated_fine = if rotation_degrees.abs() > 1e-5 {
        crate::image_processing::apply_rotation(mask_dyn, -rotation_degrees, false).into_owned()
    } else {
        mask_dyn
    };

    let flip_h = adjustments
        .get(geometry::FLIP_HORIZONTAL.name())
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let flip_v = adjustments
        .get(geometry::FLIP_VERTICAL.name())
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let flipped = apply_flip(unrotated_fine, flip_h, flip_v).into_owned();

    let steps = adjustments
        .get(geometry::ORIENTATION_STEPS.name())
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u8;
    let inverse_steps = (4 - (steps % 4)) % 4;
    let unrotated_coarse = apply_coarse_rotation(flipped, inverse_steps).into_owned();

    let unwarped = apply_unwarp_geometry(unrotated_coarse, adjustments).into_owned();

    unwarped.into_luma8()
}

pub fn inverse_transform_point(
    x: f64,
    y: f64,
    curr_w: f64,
    curr_h: f64,
    adjustments: &serde_json::Value,
) -> (f64, f64) {
    let (x, y, curr_w, curr_h) = inverse_spatial_point(x, y, curr_w, curr_h, adjustments);

    let params = get_geometry_params_from_json(adjustments);
    let width = curr_w as f32;
    let height = curr_h as f32;

    let (forward_transform, cx_f32, cy_f32, hd) = build_transform_matrices(&params, width, height);
    let cx = cx_f32 as f64;
    let cy = cy_f32 as f64;
    let inv = forward_transform
        .try_inverse()
        .unwrap_or(nalgebra::Matrix3::identity());

    let vec = inv * nalgebra::Vector3::new(x as f32, y as f32, 1.0);
    if vec.z.abs() > 1e-6 {
        let inv_z = 1.0 / (vec.z as f64);
        let mut src_x = (vec.x as f64) * inv_z;
        let mut src_y = (vec.y as f64) * inv_z;

        let k_distortion = params.distortion as f64;
        let lk1 = params.lens_dist_k1 as f64;
        let lk2 = params.lens_dist_k2 as f64;
        let lk3 = params.lens_dist_k3 as f64;
        let lens_dist_amt = (params.lens_distortion_amount as f64) * lens_strength(&params).0;

        let table = lens_table(&params);
        let has_lens_correction = params.lens_distortion_enabled
            && (lk1.abs() > 1e-6 || lk2.abs() > 1e-6 || lk3.abs() > 1e-6 || table.is_some());
        let is_ptlens = is_ptlens_model(params.lens_model);
        let ptlens_unit = params.lens_model == crate::lens_correction::MODEL_PTLENS_UNSCALED;

        let auto_crop_scale = if has_lens_correction || k_distortion.abs() > 1e-5 {
            compute_lens_auto_crop_scale(&params, width, height)
        } else {
            1.0
        };

        let (lcx, lcy) = lens_centre(&params, has_lens_correction, cx_f32, cy_f32, hd);
        let (lcx, lcy) = (lcx as f64, lcy as f64);
        if auto_crop_scale != 1.0 {
            src_x = lcx + (src_x - lcx) / auto_crop_scale;
            src_y = lcy + (src_y - lcy) / auto_crop_scale;
        }

        if has_lens_correction {
            let dx = src_x - lcx;
            let dy = src_y - lcy;
            let ru = (dx * dx + dy * dy).sqrt();

            if ru > 1e-6 {
                let ru_norm = ru / hd;
                let ru_norm2 = ru_norm * ru_norm;

                let rd_norm = if let Some(table) = &table {
                    ru_norm * table.at(ru_norm)
                } else if is_ptlens {
                    let a = lk1;
                    let b = lk2;
                    let c = lk3;
                    let d = ptlens_d(ptlens_unit, a, b, c);
                    ru_norm * (a * ru_norm2 * ru_norm + b * ru_norm2 + c * ru_norm + d)
                } else {
                    ru_norm
                        * (1.0
                            + lk1 * ru_norm2
                            + lk2 * (ru_norm2 * ru_norm2)
                            + lk3 * (ru_norm2 * ru_norm2 * ru_norm2))
                };

                let effective_r_norm = ru_norm + (rd_norm - ru_norm) * lens_dist_amt;
                let scale = effective_r_norm / ru_norm;

                src_x = lcx + (dx * scale);
                src_y = lcy + (dy * scale);
            }
        }

        if k_distortion.abs() > 1e-5 {
            let max_radius_sq_inv = 1.0 / (cx * cx + cy * cy);
            let dx = src_x - cx;
            let dy = src_y - cy;
            let r2_norm = (dx * dx + dy * dy) * max_radius_sq_inv;
            let f = manual_distortion_factor(r2_norm, k_distortion);

            src_x = cx + (dx * f);
            src_y = cy + (dy * f);
        }

        return (src_x, src_y);
    }

    (x, y)
}

/// Undo orientation, flips and straightening while keeping the lens and
/// perspective warp. Returns the point and the dimensions before orientation.
pub(crate) fn inverse_spatial_point(
    mut x: f64,
    mut y: f64,
    mut curr_w: f64,
    mut curr_h: f64,
    adjustments: &serde_json::Value,
) -> (f64, f64, f64, f64) {
    let rotation_degrees = adjustments
        .get(geometry::ROTATION.name())
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    if rotation_degrees.abs() > 1e-5 {
        let cx = curr_w / 2.0;
        let cy = curr_h / 2.0;
        let theta_rad = -rotation_degrees * std::f64::consts::PI / 180.0;
        let cos_t = theta_rad.cos();
        let sin_t = theta_rad.sin();

        let dx = x - cx;
        let dy = y - cy;
        x = cx + dx * cos_t - dy * sin_t;
        y = cy + dx * sin_t + dy * cos_t;
    }

    let flip_h = adjustments
        .get(geometry::FLIP_HORIZONTAL.name())
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let flip_v = adjustments
        .get(geometry::FLIP_VERTICAL.name())
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if flip_h {
        x = curr_w - x;
    }
    if flip_v {
        y = curr_h - y;
    }

    let steps = adjustments
        .get(geometry::ORIENTATION_STEPS.name())
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u8;
    let inverse_steps = (4 - (steps % 4)) % 4;
    for _ in 0..inverse_steps {
        let new_x = curr_h - y;
        let new_y = x;
        x = new_x;
        y = new_y;
        std::mem::swap(&mut curr_w, &mut curr_h);
    }

    (x, y, curr_w, curr_h)
}

/// The CPU default raw curve of one channel value.
#[inline]
fn default_raw_curve(value: f32) -> f32 {
    const GAMMA: f32 = 2.38;
    const INV_GAMMA: f32 = 1.0 / GAMMA;
    const CONTRAST: f32 = 1.28;
    ((value.powf(INV_GAMMA) - 0.5) * CONTRAST + 0.5).clamp(0.0, 1.0)
}

pub fn apply_cpu_default_raw_processing(image: &mut DynamicImage) {
    let mut f32_image = image.to_rgb32f();
    f32_image.par_chunks_mut(3).for_each(|pixel_chunk| {
        for channel in pixel_chunk {
            *channel = default_raw_curve(*channel);
        }
    });
    *image = DynamicImage::ImageRgb32F(f32_image);
}

/// `apply_cpu_default_raw_processing` into a new image. A float source is read
/// in place instead of being copied first (two 40 MP copies were ~a third of
/// an Auto Mask source build); the values are the same.
pub fn cpu_default_raw_processed(image: &DynamicImage) -> DynamicImage {
    let (source, channels): (&[f32], usize) = match image {
        DynamicImage::ImageRgb32F(source) => (source.as_raw(), 3),
        DynamicImage::ImageRgba32F(source) => (source.as_raw(), 4),
        _ => {
            let mut copy = image.clone();
            apply_cpu_default_raw_processing(&mut copy);
            return copy;
        }
    };
    let (width, height) = image.dimensions();
    let mut values = vec![0.0_f32; width as usize * height as usize * 3];
    values
        .par_chunks_mut(3)
        .zip(source.par_chunks(channels))
        .for_each(|(out, pixel)| {
            for (out, value) in out.iter_mut().zip(pixel) {
                *out = default_raw_curve(*value);
            }
        });
    DynamicImage::ImageRgb32F(
        Rgb32FImage::from_raw(width, height, values).expect("buffer matches the dimensions"),
    )
}

pub fn apply_srgb_to_linear(mut image: DynamicImage) -> DynamicImage {
    let to_linear = |x: f32| -> f32 {
        let x = x.max(0.0);
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };

    match &mut image {
        DynamicImage::ImageRgb32F(img) => {
            img.as_mut().par_iter_mut().for_each(|c| *c = to_linear(*c));
        }
        DynamicImage::ImageRgba32F(img) => {
            img.par_chunks_mut(4).for_each(|p| {
                p[0] = to_linear(p[0]);
                p[1] = to_linear(p[1]);
                p[2] = to_linear(p[2]);
            });
        }
        _ => {}
    }
    image
}

pub fn apply_linear_to_srgb(mut image: DynamicImage) -> DynamicImage {
    let to_srgb = |x: f32| -> f32 {
        let x = x.max(0.0);
        if x <= 0.0031308 {
            x * 12.92
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    };

    match &mut image {
        DynamicImage::ImageRgb32F(img) => {
            img.as_mut().par_iter_mut().for_each(|c| *c = to_srgb(*c));
        }
        DynamicImage::ImageRgba32F(img) => {
            img.par_chunks_mut(4).for_each(|p| {
                p[0] = to_srgb(p[0]);
                p[1] = to_srgb(p[1]);
                p[2] = to_srgb(p[2]);
            });
        }
        _ => {}
    }
    image
}

pub use rawtonic_rawdecode::orientation::apply_orientation;

/// The recipe's lens and geometry warp on `image` ([`warp_image_geometry`];
/// fails only where it runs on the GPU and the GPU fails), a RAW's decode
/// (`is_raw`) or a photograph's encoded values ([`geometry_params_for`]).
pub fn apply_geometry_warp<'a>(
    image: impl IntoCowImage<'a>,
    adjustments: &serde_json::Value,
    is_raw: bool,
) -> Result<Cow<'a, DynamicImage>, String> {
    let image = image.into_cow();
    let params = geometry_params_for(adjustments, is_raw);
    if !is_geometry_identity(&params) {
        warp_image_geometry(image.as_ref(), params).map(Cow::Owned)
    } else {
        Ok(image)
    }
}

pub fn apply_unwarp_geometry<'a>(
    image: impl IntoCowImage<'a>,
    adjustments: &serde_json::Value,
) -> Cow<'a, DynamicImage> {
    let image = image.into_cow();
    let params = get_geometry_params_from_json(adjustments);
    if !is_geometry_identity(&params) {
        Cow::Owned(unwarp_image_geometry(image.as_ref(), params))
    } else {
        image
    }
}

pub fn apply_coarse_rotation<'a>(
    image: impl IntoCowImage<'a>,
    orientation_steps: u8,
) -> Cow<'a, DynamicImage> {
    let image = image.into_cow();
    match orientation_steps {
        1 => Cow::Owned(image.rotate90()),
        2 => Cow::Owned(image.rotate180()),
        3 => Cow::Owned(image.rotate270()),
        _ => image,
    }
}

/// Straightening by `rotation_degrees` (bicubic, `sample_bicubic_rgba`;
/// `keep_negative` as `GeometryParams::keep_negative`).
pub fn apply_rotation<'a>(
    image: impl IntoCowImage<'a>,
    rotation_degrees: f32,
    keep_negative: bool,
) -> Cow<'a, DynamicImage> {
    let image = image.into_cow();
    if rotation_degrees % 360.0 == 0.0 {
        return image;
    }

    let rgba_image = image.to_rgba32f();
    let (width, height) = (rgba_image.width(), rgba_image.height());
    let source = rgba_image.as_raw();
    let inverse = rotation_inverse(rotation_degrees, width, height);
    let fetch = |x: i64, y: i64| -> [f32; 4] {
        if x < 0 || x >= width as i64 || y < 0 || y >= height as i64 {
            return [0.0; 4];
        }
        let index = (y as usize * width as usize + x as usize) * 4;
        [
            source[index],
            source[index + 1],
            source[index + 2],
            source[index + 3],
        ]
    };
    let mut output = vec![0f32; width as usize * height as usize * 4];
    output
        .par_chunks_mut(width as usize * 4)
        .enumerate()
        .for_each(|(row, destination)| {
            for (column, pixel) in destination.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (px, py) = inverse * (column as f32, row as f32);
                *pixel = sample_bicubic_rgba(&fetch, px, py, keep_negative);
            }
        });
    let rotated = image::ImageBuffer::from_raw(width, height, output)
        .expect("rotation output matches its dimensions");
    Cow::Owned(DynamicImage::ImageRgba32F(rotated))
}

/// Output-to-source mapping of a rotation about the frame centre
/// (imageproc's `rotate_about_center` geometry).
pub(crate) fn rotation_inverse(rotation_degrees: f32, width: u32, height: u32) -> Projection {
    let theta = rotation_degrees * PI / 180.0;
    let (center_x, center_y) = (width as f32 / 2.0, height as f32 / 2.0);
    (Projection::translate(center_x, center_y)
        * Projection::rotate(theta)
        * Projection::translate(-center_x, -center_y))
    .invert()
}

/// Catmull-Rom sample of an RGBA float source at (`x`, `y`); `fetch` returns
/// transparent black outside the frame. Straightening resamples every pixel:
/// bicubic keeps more fine detail than bilinear (as for lens warps). Colour
/// is kept non-negative (with `keep_negative`, down to its taps' lowest, as
/// `bicubic_floor`), alpha within 0..1; values above 1 stay.
#[inline(always)]
fn sample_bicubic_rgba(
    fetch: &impl Fn(i64, i64) -> [f32; 4],
    x: f32,
    y: f32,
    keep_negative: bool,
) -> [f32; 4] {
    let left = x.floor() as i64 - 1;
    let top = y.floor() as i64 - 1;
    let wx = catmull_rom_weights(x - (left + 1) as f32);
    let wy = catmull_rom_weights(y - (top + 1) as f32);
    let mut out = [0.0f32; 4];
    let mut floor = [0.0f32; 3];
    for (j, wyj) in wy.iter().enumerate() {
        let row = top + j as i64;
        let (p0, p1, p2, p3) = (
            fetch(left, row),
            fetch(left + 1, row),
            fetch(left + 2, row),
            fetch(left + 3, row),
        );
        if keep_negative {
            for (channel, low) in floor.iter_mut().enumerate() {
                *low = low
                    .min(p0[channel])
                    .min(p1[channel])
                    .min(p2[channel])
                    .min(p3[channel]);
            }
        }
        for channel in 0..4 {
            let line = p0[channel] * wx[0]
                + p1[channel] * wx[1]
                + p2[channel] * wx[2]
                + p3[channel] * wx[3];
            out[channel] += line * wyj;
        }
    }
    [
        out[0].max(floor[0]),
        out[1].max(floor[1]),
        out[2].max(floor[2]),
        out[3].clamp(0.0, 1.0),
    ]
}

/// The region `apply_crop` keeps of an image of the given size, or `None`
/// when it keeps the whole image.
pub fn crop_rect(crop_value: &Value, img_w: u32, img_h: u32) -> Option<(u32, u32, u32, u32)> {
    if crop_value.is_null() {
        return None;
    }
    let crop = serde_json::from_value::<Crop>(crop_value.clone()).ok()?;
    let x = crop.x.round() as u32;
    let y = crop.y.round() as u32;
    let width = crop.width.round() as u32;
    let height = crop.height.round() as u32;
    if width == 0 || height == 0 || x >= img_w || y >= img_h {
        return None;
    }
    let new_width = (img_w - x).min(width);
    let new_height = (img_h - y).min(height);
    if x == 0 && y == 0 && new_width == img_w && new_height == img_h {
        return None;
    }
    Some((x, y, new_width, new_height))
}

pub fn apply_crop<'a>(image: impl IntoCowImage<'a>, crop_value: &Value) -> Cow<'a, DynamicImage> {
    let image = image.into_cow();
    let (img_w, img_h) = image.dimensions();
    match crop_rect(crop_value, img_w, img_h) {
        Some((x, y, width, height)) => Cow::Owned(image.crop_imm(x, y, width, height)),
        None => image,
    }
}

/// Source pixel coordinates of the frame that `apply_coarse_rotation` and
/// `apply_flip` produce: `source = origin + x * along_x + y * along_y`.
#[derive(Clone, Copy, Debug)]
struct OrientedFrame {
    width: u32,
    height: u32,
    origin: (i64, i64),
    along_x: (i64, i64),
    along_y: (i64, i64),
}

impl OrientedFrame {
    fn new(
        width: u32,
        height: u32,
        orientation_steps: u8,
        horizontal: bool,
        vertical: bool,
    ) -> Self {
        let (w, h) = (width as i64, height as i64);
        // Inverses of `image`'s clockwise rotate90/180/270.
        let mut frame = match orientation_steps {
            1 => Self {
                width: height,
                height: width,
                origin: (0, h - 1),
                along_x: (0, -1),
                along_y: (1, 0),
            },
            2 => Self {
                width,
                height,
                origin: (w - 1, h - 1),
                along_x: (-1, 0),
                along_y: (0, -1),
            },
            3 => Self {
                width: height,
                height: width,
                origin: (w - 1, 0),
                along_x: (0, 1),
                along_y: (-1, 0),
            },
            _ => Self {
                width,
                height,
                origin: (0, 0),
                along_x: (1, 0),
                along_y: (0, 1),
            },
        };
        if horizontal {
            let last = frame.width as i64 - 1;
            frame.origin.0 += frame.along_x.0 * last;
            frame.origin.1 += frame.along_x.1 * last;
            frame.along_x = (-frame.along_x.0, -frame.along_x.1);
        }
        if vertical {
            let last = frame.height as i64 - 1;
            frame.origin.0 += frame.along_y.0 * last;
            frame.origin.1 += frame.along_y.1 * last;
            frame.along_y = (-frame.along_y.0, -frame.along_y.1);
        }
        frame
    }

    /// Source pixel index of an in-bounds frame pixel.
    #[inline(always)]
    /// The source pixel (x, y) shown at oriented-frame (`x`, `y`).
    fn source_xy(&self, x: i64, y: i64) -> (i64, i64) {
        (
            self.origin.0 + x * self.along_x.0 + y * self.along_y.0,
            self.origin.1 + x * self.along_x.1 + y * self.along_y.1,
        )
    }

    fn source_pixel(&self, x: i64, y: i64, source_width: usize) -> usize {
        let source_x = self.origin.0 + x * self.along_x.0 + y * self.along_y.0;
        let source_y = self.origin.1 + x * self.along_x.1 + y * self.along_y.1;
        source_y as usize * source_width + source_x as usize
    }
}

/// `apply_coarse_rotation`, `apply_flip`, `apply_rotation` and `apply_crop`
/// in one pass over the kept pixels, for 32-bit float RGB(A) images.
///
/// The step-by-step chain copies the full frame for every step, and a fine
/// rotation first expands the whole frame to RGBA floats and rotates all of it
/// before cropping: about 3 GB of intermediates at 50 MP. Here every kept
/// pixel is computed directly from the source with the chain's arithmetic
/// (bicubic rotation about the oriented frame's centre with a transparent
/// border, `sample_bicubic_rgba`), so the result is bit-identical. `None` for other
/// formats.
pub fn fused_spatial_transform(
    image: &DynamicImage,
    orientation_steps: u8,
    flip_horizontal: bool,
    flip_vertical: bool,
    rotation_degrees: f32,
    crop_value: &Value,
    keep_negative: bool,
) -> Option<DynamicImage> {
    let (channels, source): (usize, &[f32]) = match image {
        DynamicImage::ImageRgb32F(rgb) => (3, rgb.as_raw()),
        DynamicImage::ImageRgba32F(rgba) => (4, rgba.as_raw()),
        _ => return None,
    };
    let source_width = image.width() as usize;
    let frame = OrientedFrame::new(
        image.width(),
        image.height(),
        orientation_steps,
        flip_horizontal,
        flip_vertical,
    );
    let (frame_w, frame_h) = (frame.width, frame.height);
    let (crop_x, crop_y, out_w, out_h) =
        crop_rect(crop_value, frame_w, frame_h).unwrap_or((0, 0, frame_w, frame_h));
    if out_w == 0 || out_h == 0 {
        return None;
    }

    if rotation_degrees % 360.0 == 0.0 {
        let mut output = vec![0f32; out_w as usize * out_h as usize * channels];
        output
            .par_chunks_mut(out_w as usize * channels)
            .enumerate()
            .for_each(|(row, destination)| {
                let y = (crop_y + row as u32) as i64;
                for (column, pixel) in destination.chunks_exact_mut(channels).enumerate() {
                    let index =
                        frame.source_pixel((crop_x + column as u32) as i64, y, source_width);
                    pixel.copy_from_slice(&source[index * channels..(index + 1) * channels]);
                }
            });
        return Some(if channels == 3 {
            DynamicImage::ImageRgb32F(image::ImageBuffer::from_raw(out_w, out_h, output)?)
        } else {
            DynamicImage::ImageRgba32F(image::ImageBuffer::from_raw(out_w, out_h, output)?)
        });
    }

    // Same mapping and sampler as `apply_rotation`.
    let inverse = rotation_inverse(rotation_degrees, frame_w, frame_h);
    let fetch = |x: i64, y: i64| -> [f32; 4] {
        if x < 0 || x >= frame_w as i64 || y < 0 || y >= frame_h as i64 {
            return [0.0; 4];
        }
        let index = frame.source_pixel(x, y, source_width) * channels;
        let alpha = if channels == 4 {
            source[index + 3]
        } else {
            1.0
        };
        [source[index], source[index + 1], source[index + 2], alpha]
    };
    let mut output = vec![0f32; out_w as usize * out_h as usize * 4];
    output
        .par_chunks_mut(out_w as usize * 4)
        .enumerate()
        .for_each(|(row, destination)| {
            let y = (crop_y + row as u32) as f32;
            for (column, pixel) in destination.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = (crop_x + column as u32) as f32;
                let (px, py) = inverse * (x, y);
                *pixel = sample_bicubic_rgba(&fetch, px, py, keep_negative);
            }
        });
    Some(DynamicImage::ImageRgba32F(image::ImageBuffer::from_raw(
        out_w, out_h, output,
    )?))
}

/// Part of a source frame `width` × `height` (32-bit float RGB): `pixels`
/// holds columns `col0..col0 + cols` of rows `row0..row0 + rows()`.
pub struct SourceRows<'a> {
    pub pixels: &'a [f32],
    pub width: u32,
    pub height: u32,
    pub row0: u32,
    pub col0: u32,
    pub cols: u32,
}

impl<'a> SourceRows<'a> {
    /// The whole frame.
    pub fn whole(pixels: &'a [f32], width: u32, height: u32) -> Self {
        Self {
            pixels,
            width,
            height,
            row0: 0,
            col0: 0,
            cols: width,
        }
    }

    pub fn rows(&self) -> u32 {
        (self.pixels.len() / (self.cols as usize * 3).max(1)) as u32
    }

    /// Columns `cols` and rows `rows` (frame pixels, end exclusive) of the
    /// pixels held, which must hold them; borrowed where they are whole
    /// rows of the pixels held.
    fn window(&self, cols: (u32, u32), rows: (u32, u32)) -> HeldWindow<'a> {
        let stride = self.cols as usize * 3;
        let first = (rows.0 - self.row0) as usize * stride;
        let last = (rows.1 - self.row0) as usize * stride;
        let pixels = if cols == (self.col0, self.col0 + self.cols) {
            Cow::Borrowed(&self.pixels[first..last])
        } else {
            let (c0, c1) = (
                (cols.0 - self.col0) as usize * 3,
                (cols.1 - self.col0) as usize * 3,
            );
            Cow::Owned(
                self.pixels[first..last]
                    .chunks_exact(stride)
                    .flat_map(|row| &row[c0..c1])
                    .copied()
                    .collect(),
            )
        };
        HeldWindow {
            pixels,
            width: self.width,
            height: self.height,
            row0: rows.0,
            col0: cols.0,
            cols: cols.1 - cols.0,
        }
    }
}

/// [`SourceRows::window`]: some of the pixels a `SourceRows` holds.
struct HeldWindow<'a> {
    pixels: Cow<'a, [f32]>,
    width: u32,
    height: u32,
    row0: u32,
    col0: u32,
    cols: u32,
}

impl HeldWindow<'_> {
    fn rows(&self) -> SourceRows<'_> {
        SourceRows {
            pixels: &self.pixels,
            width: self.width,
            height: self.height,
            row0: self.row0,
            col0: self.col0,
            cols: self.cols,
        }
    }
}

/// The automatic lateral CA estimate of a photograph (`lateral_ca::
/// estimate_for` of its whole decode at the recipe's version, against the
/// lens data's own correction where the version weighs it), for warps that
/// cannot measure it themselves: regions warped from some of its rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeasuredCa(pub Option<crate::lateral_ca::CaModel>);

impl MeasuredCa {
    /// The estimate `params` use for `image` (None: no automatic lateral
    /// CA, or no image to measure).
    fn of_params(params: &GeometryParams, image: Option<&Rgb32FImage>) -> Option<Self> {
        if !params.auto_ca {
            return None;
        }
        let own = params.auto_ca_versus_own.then(|| own_tca_model(params));
        image.map(|image| {
            MeasuredCa(crate::lateral_ca::estimate_for(
                image,
                params.auto_ca_version,
                own,
            ))
        })
    }

    /// The estimate the warp of `adjustments` uses for `image`, its whole
    /// decode; None when they warp without one.
    pub fn of(image: &Rgb32FImage, adjustments: &Value) -> Option<Self> {
        Self::of_params(&get_geometry_params_from_json(adjustments), Some(image))
    }

    /// The estimate for `reduced`, a copy shown only until the photograph's
    /// decode is in (`warp_image_geometry_interim`): the whole decode's
    /// estimate when `lateral_ca::share_estimate` gave it one, else the
    /// result of an estimate that found nothing (the lens data's own lateral
    /// CA correction, or none). From version 2 a reduced copy measures a
    /// different, larger CA than the photograph, and the measurement took
    /// longer than the rest of such a frame (0.4 s of a 2080 px draft on a
    /// Ryzen 5 3600X). Version 1 measures each image itself, as before.
    fn interim(params: &GeometryParams, reduced: &Rgb32FImage) -> Option<Self> {
        if !params.auto_ca || !AutoCaVersion::from_raw(params.auto_ca_version).refined() {
            return Self::of_params(params, Some(reduced));
        }
        let own = params.auto_ca_versus_own.then(|| own_tca_model(params));
        Some(MeasuredCa(
            crate::lateral_ca::shared(reduced, params.auto_ca_version, own).flatten(),
        ))
    }
}

/// What a region warped from some of a photograph's rows needs that only
/// the whole photograph tells (its whole decode, at full resolution): the
/// automatic lateral CA estimate and the edge-fringe plan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegionMeasures {
    pub ca: Option<MeasuredCa>,
    /// `edge_fringe::full_resolution_plan` of the warped photograph.
    pub fringe: Option<crate::edge_fringe::Plan>,
}

impl RegionMeasures {
    /// The measures of `image`, a whole decode, for `adjustments`. Fails
    /// only where the warp runs on the GPU and the GPU fails. `is_raw` as
    /// [`apply_geometry_warp`].
    pub fn of(image: &Rgb32FImage, adjustments: &Value, is_raw: bool) -> Result<Self, String> {
        let params = geometry_params_for(adjustments, is_raw);
        let ca = MeasuredCa::of_params(&params, Some(image));
        let (width, height) = image.dimensions();
        let raw = image.as_raw();
        let row_len = width as usize * 3;
        let fringe = if is_geometry_identity(&params) {
            crate::edge_fringe::full_resolution_plan(
                adjustments,
                width as usize,
                height as usize,
                |y| raw[y * row_len..(y + 1) * row_len].to_vec(),
            )
        } else {
            let kernel = WarpKernel::with_estimate(&params, width, height, ca);
            let source = SourceRows::whole(raw, width, height);
            // The plan reads every fourth row, if any: warped at once on the
            // GPU.
            let fourth_rows = (kernel.on_gpu(&source)
                && crate::edge_fringe::full_resolution_plan_reads_rows(
                    adjustments,
                    width as usize,
                ))
            .then(|| {
                let out = crate::warp_gpu::OutputRows {
                    step: 4,
                    rows: height.div_ceil(4),
                    ..crate::warp_gpu::OutputRows::whole(width, height)
                };
                kernel.warp_on_gpu(&source, out)
            })
            .transpose()?;
            crate::edge_fringe::full_resolution_plan(
                adjustments,
                width as usize,
                height as usize,
                |y| match &fourth_rows {
                    Some(rows) => {
                        debug_assert_eq!(y % 4, 0, "the plan reads every fourth row");
                        rows[y / 4 * row_len..(y / 4 + 1) * row_len].to_vec()
                    }
                    None => {
                        let mut row = vec![0.0f32; row_len];
                        kernel.warp_row(&source, y as u32, 0, &mut row);
                        row
                    }
                },
            )
        };
        Ok(Self { ca, fringe })
    }

    /// What the measures of `adjustments` depend on besides the photograph:
    /// None when a region needs none.
    pub fn inputs_key(adjustments: &Value) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let params = get_geometry_params_from_json(adjustments);
        let fringe = FringeVersion::of(adjustments);
        if !params.auto_ca && !fringe.enabled() {
            return None;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        fringe.get().hash(&mut hasher);
        if params.auto_ca {
            params.auto_ca_version.hash(&mut hasher);
            if params.auto_ca_versus_own {
                let own = own_tca_model(&params);
                for v in [own.red.0, own.red.1, own.blue.0, own.blue.1] {
                    v.to_bits().hash(&mut hasher);
                }
            }
        }
        // The fringe plan is measured on the warped photograph: callers
        // key it with the geometry too.
        Some(hasher.finish())
    }
}

/// How a region of the transformed frame is made (see
/// [`plan_transformed_region`]).
#[derive(Clone, Debug, PartialEq)]
pub struct RegionPlan {
    /// The transformed frame's size (warped, turned, flipped, straightened,
    /// cropped).
    pub frame: (u32, u32),
    /// The pixels asked for (x, y, w, h in the transformed frame), inside it.
    pub rect: [u32; 4],
    /// The source rows and columns they read (start, end exclusive).
    pub rows: (u32, u32),
    pub cols: (u32, u32),
    /// The warped frame's pixels they read (x, y, w, h).
    warped: [u32; 4],
    spatial: SpatialSteps,
    warp: bool,
    /// The automatic lateral CA estimate the warp uses.
    estimate: Option<MeasuredCa>,
    /// The edge-fringe plan, when the recipe suppresses fringes.
    fringe: Option<crate::edge_fringe::Plan>,
}

#[derive(Clone, Debug, PartialEq)]
struct SpatialSteps {
    orientation_steps: u8,
    flip_horizontal: bool,
    flip_vertical: bool,
    rotation_degrees: f32,
    crop: Value,
    /// `fused_spatial_transform` (turned, flipped or straightened);
    /// otherwise a plain crop.
    fused: bool,
    /// `GeometryParams::keep_negative`.
    keep_negative: bool,
}

impl SpatialSteps {
    fn of(adjustments: &Value) -> Self {
        let geometry = geometry::resolve(StoredRef::new(adjustments));
        let orientation_steps = geometry.orientation_steps.get() as u8;
        let rotation_degrees = geometry.rotation.get() as f32;
        let flip_horizontal = geometry.flip_horizontal;
        let flip_vertical = geometry.flip_vertical;
        let crop_data = geometry.crop;
        let crop = serde_json::to_value(crop_data).unwrap_or(Value::Null);
        let reorients = matches!(orientation_steps, 1..=3) || flip_horizontal || flip_vertical;
        Self {
            orientation_steps,
            flip_horizontal,
            flip_vertical,
            rotation_degrees,
            crop,
            fused: reorients || rotation_degrees % 360.0 != 0.0,
            keep_negative: RenderVersion::of(adjustments).keeps_negative(),
        }
    }

    fn oriented(&self, width: u32, height: u32) -> OrientedFrame {
        if self.fused {
            OrientedFrame::new(
                width,
                height,
                self.orientation_steps,
                self.flip_horizontal,
                self.flip_vertical,
            )
        } else {
            OrientedFrame::new(width, height, 0, false, false)
        }
    }

    fn straightens(&self) -> bool {
        self.fused && self.rotation_degrees % 360.0 != 0.0
    }
}

/// Plans pixels `rect` (x, y, w, h) of what [`apply_geometry_warp`] and then
/// `adjustment_utils::apply_spatial_transformations` make of a `width` ×
/// `height` source with `adjustments`, so that [`transformed_region`] can
/// make them from the source rows they read instead of the whole frame (a
/// zoomed multi view cell). None when that is not possible: lens blur,
/// automatic lateral CA (measured on the whole photograph), or nothing of
/// `rect` inside the frame.
pub fn plan_transformed_region(
    width: u32,
    height: u32,
    adjustments: &Value,
    rect: [u32; 4],
) -> Option<RegionPlan> {
    plan_transformed_region_with(width, height, adjustments, rect, None)
}

/// [`plan_transformed_region`] with what the whole photograph tells
/// (`RegionMeasures::of` its whole decode): a warp with automatic lateral CA
/// or a recipe that suppresses edge fringes has a plan only with them.
pub fn plan_transformed_region_with(
    width: u32,
    height: u32,
    adjustments: &Value,
    rect: [u32; 4],
    measures: Option<RegionMeasures>,
) -> Option<RegionPlan> {
    if width == 0
        || height == 0
        || adjustments[effects::LENS_BLUR_ENABLED.name()]
            .as_bool()
            .unwrap_or(false)
        || crate::negative::is_active(adjustments)
    {
        return None;
    }
    let params = get_geometry_params_from_json(adjustments);
    let warp = !is_geometry_identity(&params);
    let estimate = measures.and_then(|m| m.ca).filter(|_| params.auto_ca);
    if warp && params.auto_ca && estimate.is_none() {
        return None;
    }
    let fringe = if FringeVersion::of(adjustments).enabled() {
        Some(measures?.fringe?)
    } else {
        None
    };
    let spatial = SpatialSteps::of(adjustments);
    let frame = spatial.oriented(width, height);
    let (frame_w, frame_h) = (frame.width, frame.height);
    let (crop_x, crop_y, out_w, out_h) =
        crop_rect(&spatial.crop, frame_w, frame_h).unwrap_or((0, 0, frame_w, frame_h));
    if out_w == 0 || out_h == 0 {
        return None;
    }
    let x0 = rect[0].min(out_w - 1);
    let y0 = rect[1].min(out_h - 1);
    let x1 = rect[0].saturating_add(rect[2]).clamp(x0 + 1, out_w);
    let y1 = rect[1].saturating_add(rect[3]).clamp(y0 + 1, out_h);
    let rect = [x0, y0, x1 - x0, y1 - y0];

    // The oriented frame's pixels the output reads (inclusive bounds).
    let (fx0, fy0, fx1, fy1) = if spatial.straightens() {
        let inverse = rotation_inverse(spatial.rotation_degrees, frame_w, frame_h);
        let corners = [
            ((crop_x + x0) as f32, (crop_y + y0) as f32),
            ((crop_x + x1 - 1) as f32, (crop_y + y0) as f32),
            ((crop_x + x0) as f32, (crop_y + y1 - 1) as f32),
            ((crop_x + x1 - 1) as f32, (crop_y + y1 - 1) as f32),
        ];
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for corner in corners {
            let (px, py) = inverse * corner;
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
        if !(min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite()) {
            return None;
        }
        // Bicubic taps reach one pixel before and two after; one more for
        // the rounding of interior points (an affine map's extremes are its
        // corners).
        let clamp_x = |v: f32| (v as i64).clamp(0, frame_w as i64 - 1) as u32;
        let clamp_y = |v: f32| (v as i64).clamp(0, frame_h as i64 - 1) as u32;
        (
            clamp_x(min_x.floor() - 2.0),
            clamp_y(min_y.floor() - 2.0),
            clamp_x(max_x.floor() + 3.0),
            clamp_y(max_y.floor() + 3.0),
        )
    } else {
        (crop_x + x0, crop_y + y0, crop_x + x1 - 1, crop_y + y1 - 1)
    };
    // Turned and flipped back to the warped frame (an axis-aligned map: its
    // extremes are the corners).
    let (mut wx0, mut wy0, mut wx1, mut wy1) = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    for (x, y) in [(fx0, fy0), (fx1, fy0), (fx0, fy1), (fx1, fy1)] {
        let (sx, sy) = frame.source_xy(x as i64, y as i64);
        wx0 = wx0.min(sx);
        wy0 = wy0.min(sy);
        wx1 = wx1.max(sx);
        wy1 = wy1.max(sy);
    }
    // Fringe suppression reads around each pixel: the warped pixels it
    // reads too (clamped to the frame, where the whole frame clamps alike).
    let margin = fringe.map_or(0, crate::edge_fringe::reach) as i64;
    let (wx0, wy0) = ((wx0 - margin).max(0), (wy0 - margin).max(0));
    let (wx1, wy1) = (
        (wx1 + margin).min(width as i64 - 1),
        (wy1 + margin).min(height as i64 - 1),
    );
    let warped = [
        wx0 as u32,
        wy0 as u32,
        (wx1 - wx0 + 1) as u32,
        (wy1 - wy0 + 1) as u32,
    ];

    let (cols, rows) = if warp {
        let kernel = WarpKernel::with_estimate(&params, width, height, estimate);
        let none = [f32::MAX, f32::MIN, f32::MAX, f32::MIN];
        let area = (warped[1]..warped[1] + warped[3])
            .into_par_iter()
            .map(|y| {
                let mut positions = kernel.positions(y, 0);
                let mut area = none;
                for x in 0..warped[0] + warped[2] {
                    let current_vec = positions.step();
                    if x >= warped[0]
                        && let Some((sx, sy)) = kernel.source_point(&current_vec)
                        && let Some(a) = kernel.sampled_area(sx, sy, width, height)
                    {
                        area = [
                            area[0].min(a[0]),
                            area[1].max(a[1]),
                            area[2].min(a[2]),
                            area[3].max(a[3]),
                        ];
                    }
                }
                area
            })
            .reduce(
                || none,
                |a, b| {
                    [
                        a[0].min(b[0]),
                        a[1].max(b[1]),
                        a[2].min(b[2]),
                        a[3].max(b[3]),
                    ]
                },
            );
        if area[0] > area[1] {
            // Nothing is sampled (all outside): any pixel will do.
            ((0, 1), (0, 1))
        } else {
            // Bicubic taps one pixel before and two after (bilinear and the
            // border cases one after); a region source starting more than
            // two pixels inside keeps the whole frame's border decisions.
            let span = |lo: f32, hi: f32, size: u32| {
                let start = (lo.floor() as i64 - 2).clamp(0, size as i64 - 1) as u32;
                let end = (hi.floor() as i64 + 4).clamp(start as i64 + 1, size as i64) as u32;
                (start, end)
            };
            (
                span(area[0], area[1], width),
                span(area[2], area[3], height),
            )
        }
    } else {
        (
            (warped[0], warped[0] + warped[2]),
            (warped[1], warped[1] + warped[3]),
        )
    };
    Some(RegionPlan {
        frame: (out_w, out_h),
        rect,
        rows,
        cols,
        warped,
        spatial,
        warp,
        estimate,
        fringe,
    })
}

/// The pixels `plan` asks for, from `source` (which must hold `plan.rows`):
/// bit-identical to the same pixels of the whole frame warped and
/// transformed (`apply_geometry_warp`, `apply_spatial_transformations`).
/// None when `source` does not hold the rows or does not fit the plan.
/// `is_raw` as [`apply_geometry_warp`].
pub fn transformed_region(
    source: &SourceRows,
    adjustments: &Value,
    plan: &RegionPlan,
    is_raw: bool,
) -> Option<DynamicImage> {
    let (width, height) = (source.width, source.height);
    let source_rows = source.rows();
    if source.row0 > plan.rows.0
        || source.row0 + source_rows < plan.rows.1
        || source.col0 > plan.cols.0
        || source.col0 + source.cols < plan.cols.1
        || source.col0 + source.cols > width
        || source.pixels.len() != source_rows as usize * source.cols as usize * 3
    {
        return None;
    }
    let [wx, wy, ww, wh] = plan.warped;
    let row_len = ww as usize * 3;
    // The warped frame's pixels `warped`.
    let mut warped = vec![0.0f32; row_len * wh as usize];
    if plan.warp {
        let params = geometry_params_for(adjustments, is_raw);
        let kernel = WarpKernel::with_estimate(&params, width, height, plan.estimate);
        if kernel.on_gpu(source) {
            let out = crate::warp_gpu::OutputRows {
                x0: wx,
                y0: wy,
                width: ww,
                rows: wh,
                step: 1,
            };
            // Only the planned rows and columns go up (the source may hold
            // the whole frame). A failure (a plan too tight among them)
            // makes the caller render the whole frame, as any region it
            // cannot make.
            let held = source.window(plan.cols, plan.rows);
            warped = kernel
                .warp_on_gpu(&held.rows(), out)
                .inspect_err(|e| log::warn!("Region warp: {e}"))
                .ok()?;
        } else {
            warped
                .par_chunks_exact_mut(row_len)
                .enumerate()
                .for_each(|(r, row)| {
                    kernel.warp_row(source, wy + r as u32, wx, row);
                });
        }
    } else {
        let stride = source.cols as usize * 3;
        warped
            .par_chunks_exact_mut(row_len)
            .enumerate()
            .for_each(|(r, row)| {
                let start = (wy + r as u32 - source.row0) as usize * stride
                    + (wx - source.col0) as usize * 3;
                row.copy_from_slice(&source.pixels[start..start + row_len]);
            });
    }

    if let Some(fringe) = plan.fringe
        && let Err(e) = crate::edge_fringe::apply(&mut warped, ww as usize, wh as usize, 3, fringe)
    {
        // The caller renders the whole frame instead, which reports it.
        log::error!("Region edge-fringe pass failed: {e}");
        return None;
    }

    let spatial = &plan.spatial;
    let frame = spatial.oriented(width, height);
    let (crop_x, crop_y, _, _) = crop_rect(&spatial.crop, frame.width, frame.height).unwrap_or((
        0,
        0,
        frame.width,
        frame.height,
    ));
    let [x0, y0, w, h] = plan.rect;
    let missed = std::sync::atomic::AtomicBool::new(false);
    // The warped pixel at oriented-frame (x, y); a miss (outside `warped`)
    // makes the region fail rather than differ.
    let warped_at = |x: i64, y: i64| -> Option<&[f32]> {
        let (sx, sy) = frame.source_xy(x, y);
        let (lx, ly) = (sx - wx as i64, sy - wy as i64);
        if lx < 0 || ly < 0 || lx >= ww as i64 || ly >= wh as i64 {
            missed.store(true, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        let i = (ly as usize * ww as usize + lx as usize) * 3;
        Some(&warped[i..i + 3])
    };
    let image = if spatial.straightens() {
        let (frame_w, frame_h) = (frame.width, frame.height);
        let inverse = rotation_inverse(spatial.rotation_degrees, frame_w, frame_h);
        let fetch = |x: i64, y: i64| -> [f32; 4] {
            if x < 0 || x >= frame_w as i64 || y < 0 || y >= frame_h as i64 {
                return [0.0; 4];
            }
            match warped_at(x, y) {
                Some(p) => [p[0], p[1], p[2], 1.0],
                None => [0.0; 4],
            }
        };
        let mut output = vec![0f32; w as usize * h as usize * 4];
        output
            .par_chunks_mut(w as usize * 4)
            .enumerate()
            .for_each(|(row, destination)| {
                let y = (crop_y + y0 + row as u32) as f32;
                for (column, pixel) in destination.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let x = (crop_x + x0 + column as u32) as f32;
                    let (px, py) = inverse * (x, y);
                    *pixel = sample_bicubic_rgba(&fetch, px, py, spatial.keep_negative);
                }
            });
        DynamicImage::ImageRgba32F(image::ImageBuffer::from_raw(w, h, output)?)
    } else {
        let mut output = vec![0f32; w as usize * h as usize * 3];
        output
            .par_chunks_mut(w as usize * 3)
            .enumerate()
            .for_each(|(row, destination)| {
                let y = (crop_y + y0 + row as u32) as i64;
                for (column, pixel) in destination.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                    let x = (crop_x + x0 + column as u32) as i64;
                    if let Some(p) = warped_at(x, y) {
                        pixel.copy_from_slice(p);
                    }
                }
            });
        DynamicImage::ImageRgb32F(image::ImageBuffer::from_raw(w, h, output)?)
    };
    (!missed.load(std::sync::atomic::Ordering::Relaxed)).then_some(image)
}

pub fn apply_flip<'a>(
    image: impl IntoCowImage<'a>,
    horizontal: bool,
    vertical: bool,
) -> Cow<'a, DynamicImage> {
    let image = image.into_cow();
    if !horizontal && !vertical {
        return image;
    }

    let mut img = image.into_owned();
    if horizontal {
        img = img.fliph();
    }
    if vertical {
        img = img.flipv();
    }
    Cow::Owned(img)
}

pub fn is_geometry_identity(params: &GeometryParams) -> bool {
    if params.guided_perspective_enabled && params.guided_lines.len() >= 2 {
        return false;
    }

    let dist_identity = !params.lens_distortion_enabled
        || ((params.lens_distortion_amount - 1.0).abs() < 1e-4
            && params.lens_dist_k1.abs() < 1e-6
            && params.lens_dist_k2.abs() < 1e-6
            && params.lens_dist_k3.abs() < 1e-6
            && lens_table(params).is_none());

    let tca_identity = !params.auto_ca
        && (!params.lens_tca_enabled
            || ((params.lens_tca_amount - 1.0).abs() < 1e-4
                && (params.tca_vr - 1.0).abs() < 1e-6
                && (params.tca_vb - 1.0).abs() < 1e-6
                && params.tca_vr2.abs() < 1e-9
                && params.tca_vb2.abs() < 1e-9
                && params.tca_vr1.abs() < 1e-9
                && params.tca_vb1.abs() < 1e-9));

    let vig_identity = !params.lens_vignette_enabled
        || ((params.lens_vignette_amount - 1.0).abs() < 1e-4
            && params.vig_k1.abs() < 1e-6
            && params.vig_k2.abs() < 1e-6
            && params.vig_k3.abs() < 1e-6);

    params.distortion == 0.0
        && params.vertical == 0.0
        && params.horizontal == 0.0
        && params.rotate == 0.0
        && params.aspect == 0.0
        && params.scale == 100.0
        && params.x_offset == 0.0
        && params.y_offset == 0.0
        && dist_identity
        && tca_identity
        && vig_identity
        && crate::manual_vignette::shape(
            params.manual_vignette_amount,
            params.manual_vignette_midpoint,
        )
        .is_none()
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct AutoAdjustmentResults {
    pub exposure: f64,
    pub brightness: f64,
    pub contrast: f64,
    pub highlights: f64,
    pub shadows: f64,
    pub vibrancy: f64,
    pub vignette_amount: f64,
    pub temperature: f64,
    pub tint: f64,
    pub dehaze: f64,
    pub clarity: f64,
    pub centre: f64,
    pub blacks: f64,
    pub whites: f64,
    /// Levels black point on 0..255 (Standard auto only).
    #[serde(default)]
    pub black_point: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    _pad1: f32,
    _pad2: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct HslColor {
    pub hue: f32,
    pub saturation: f32,
    pub luminance: f32,
    /// In `hsl[0]` of the photo's adjustments: the colour mixer's response
    /// (`hsl_version`) − 1, which the photo's layers render with too; 0
    /// elsewhere.
    pub response: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct ColorGradeSettings {
    pub hue: f32,
    pub saturation: f32,
    pub luminance: f32,
    _pad: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct ColorCalibrationSettings {
    pub shadows_tint: f32,
    pub red_hue: f32,
    pub red_saturation: f32,
    pub green_hue: f32,
    pub green_saturation: f32,
    pub blue_hue: f32,
    pub blue_saturation: f32,
    _pad1: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct GpuMat3 {
    col0: [f32; 4],
    col1: [f32; 4],
    col2: [f32; 4],
}

impl Default for GpuMat3 {
    fn default() -> Self {
        Self {
            col0: [1.0, 0.0, 0.0, 0.0],
            col1: [0.0, 1.0, 0.0, 0.0],
            col2: [0.0, 0.0, 1.0, 0.0],
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct GlobalAdjustments {
    pub exposure: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub saturation: f32,
    pub temperature: f32,
    pub tint: f32,
    pub vibrance: f32,
    pub hue: f32,
    /// The share of colour noise version 7's speck swap applied
    /// (`color_noise::Tuning::speck_strength`), set by the renderer with
    /// `color_noise`.
    pub color_noise_speck: f32,
    /// 1 when the recipe's luminance noise reduction also takes out
    /// isolated luminance specks (`lumaNoiseVersion` 2), else 0.
    pub luma_speck: f32,
    /// 1 when the point curves act in the wide working space
    /// (`point_curve::WIDE_CURVE_VERSION`), else 0 (display values).
    curve_space: u32,

    pub sharpness: f32,
    pub luma_noise_reduction: f32,
    pub color_noise_reduction: f32,
    pub clarity: f32,
    pub dehaze: f32,
    pub structure: f32,
    pub centré: f32,
    pub vignette_amount: f32,
    pub vignette_midpoint: f32,
    pub vignette_roundness: f32,
    pub vignette_feather: f32,
    pub grain_amount: f32,
    pub grain_size: f32,
    pub grain_roughness: f32,

    pub chromatic_aberration_red_cyan: f32,
    pub chromatic_aberration_blue_yellow: f32,
    /// The clipping warnings the shader marks red (highlights) and blue
    /// (shadows); see `show_clipping_value`. Also carries the colour
    /// editor's range view (`2 + index`), which `color_range_view_index`
    /// tells apart from the side flags, and the sharpening view
    /// (`SHARPEN_VIEW_MASK`, `SHARPEN_VIEW_GREY`) and the clipping view
    /// (`CLIPPING_VIEW_HIGHLIGHTS`, `CLIPPING_VIEW_SHADOWS`; `view_value`).
    pub show_clipping: u32,
    pub is_raw_image: u32,
    /// Grain structure (recipe key `grainStructure`, see
    /// `rawtonic_recipe::effects::GrainStructure`); 0 = Even, the original grain.
    pub grain_structure: u32,

    pub has_lut: u32,
    pub lut_intensity: f32,
    pub tonemapper_mode: u32,
    /// 0 a display-referred LUT (after the tone and colour stages), 1 a
    /// scene-referred (built-in) look reading the scene colour after colour
    /// grading and vignetting, 2 such a look before them: on a
    /// black-and-white photo of `lutVersion` 3 reading the grey, on a
    /// colour photo of `lutVersion` 4 the scene colour
    /// (`lut_scene_uniform`, shader `SCENE_LOOK_FIRST`).
    pub lut_is_scene_referred: u32,
    /// 90th and 10th percentile of the decode's linear luminance
    /// (image_key.rs), before exposure and baseline; 0 = unknown. Shadows
    /// and (tone version 3) lowered Highlights adapt to them.
    pub image_key: f32,
    pub image_key_low: f32,
    /// The recipe's `toneVersion` (1 when missing): 2 lets Shadows above +50
    /// reach further into the quarter-tones, 3 lets lowered Highlights adapt
    /// to the image key (docs/RECIPE_SCHEMA.md).
    pub tone_version: f32,

    /// EV applied before the Standard tone mapper (DNG BaselineExposure).
    pub baseline_exposure: f32,
    /// Luminance noise of the full-resolution image (std of fine detail in
    /// square-root encoding, see noise_level.rs); 0 = unknown.
    pub noise_level: f32,
    /// Capture One-style curve choice: 0 standard, 1 high contrast,
    /// 2 extra shadow, 3 linear response (recipe key `baseCurve`).
    pub base_curve: f32,
    pub agx_pipe_to_rendering_matrix: GpuMat3,
    pub agx_rendering_to_pipe_matrix: GpuMat3,

    /// Squared range of the multi-scale colour noise reduction's aware
    /// expansion of the rebuilt level 1 (`Tuning::finest_aware2`), set by
    /// the renderer with `color_noise`; 0 = plain expansion.
    pub color_noise_aware2: f32,
    /// `Tuning::aware_far` for that expansion.
    pub color_noise_aware_far: f32,
    /// The guide of that expansion (`Tuning::finest_guide_code`): 0 the
    /// pixel's own chroma, 1 its 3 × 3 mean, 2 its 3 × 3 median, 3 the median
    /// where the pixel is farther than `color_noise_guide_k2`'s root times the
    /// noise from it; + 4 when the detail kept only by the finest edge guard
    /// is the guide's. Set by the renderer with `color_noise`.
    pub color_noise_guide: f32,
    pub color_noise_guide_k2: f32,
    pub color_grading_shadows: ColorGradeSettings,
    pub color_grading_midtones: ColorGradeSettings,
    pub color_grading_highlights: ColorGradeSettings,
    pub color_grading_global: ColorGradeSettings,
    pub color_grading_blending: f32,
    pub color_grading_balance: f32,
    /// 1 when `grading_lut` holds Lightroom-style colour grading
    /// (color_grading.rs); the legacy fields above are then zero.
    pub grading_active: u32,
    /// The B&W mix response (`bw_version`) when the photo is converted to
    /// black and white (`bw_mix`), 0 in colour.
    pub bw_enabled: u32,

    pub color_calibration: ColorCalibrationSettings,

    pub hsl: [HslColor; 8],
    pub luma_curve: [Point; 16],
    pub red_curve: [Point; 16],
    pub green_curve: [Point; 16],
    pub blue_curve: [Point; 16],
    pub luma_curve_count: u32,
    pub red_curve_count: u32,
    pub green_curve_count: u32,
    pub blue_curve_count: u32,
    /// Preview pixels per original pixel (0 = full resolution); pixel-sized
    /// detail operations (capture sharpening) use it.
    pub detail_scale: f32,
    /// Lightroom's sharpening Radius, Detail and Masking as offsets from
    /// its defaults (1.0, 25, 0), so zeroed adjustments sharpen as before.
    pub sharpen_radius_offset: f32,
    pub sharpen_detail_offset: f32,
    pub sharpen_masking: f32,

    pub glow_amount: f32,
    pub halation_amount: f32,
    pub flare_amount: f32,
    pub sharpness_threshold: f32,
    /// Per-image base tone curve for the Camera Raw look: display EV every
    /// 0.25 scene EV from −12 EV (49 values, row-major), element 63 = 1 when
    /// set. Unset: the default tone curve (baseline_exposure.rs).
    pub profile_curve: [[f32; 4]; 16],
    /// Colour grading as Oklab (dL, da, db) shifts by display Oklab L at
    /// i / (GRADING_LUT_SIZE - 1) (color_grading.rs).
    pub grading_lut: [[f32; 4]; GRADING_LUT_SIZE],
    /// Black & white mix for Lightroom's eight channels (red, orange,
    /// yellow, green, aqua, blue, purple, magenta), slider / 100.
    pub bw_mix: [[f32; 4]; 2],
    /// Capture One's Levels on display values for RGB, R, G, B: (input
    /// black, input white, 1 / gamma, output black) in 0–1, and output white
    /// in `levels_white`; `levels_active` x = 1 when any channel is not
    /// identity.
    pub levels: [[f32; 4]; 4],
    pub levels_white: [f32; 4],
    pub levels_active: [u32; 4],
    /// Lightroom's Defringe: purple amount (0–1), hue range low/high in
    /// Oklab degrees, then green amount and range.
    pub defringe: [[f32; 4]; 2],
    /// Colour editor ranges, four vec4 each (see `color_ranges`):
    /// (hue°, chroma, lightness, lightness half-width), (hue half-width,
    /// chroma low, chroma high, softness), (hue shift°, saturation,
    /// lightness shift, 0), (hue, saturation, lightness uniformity, 0).
    pub color_ranges: [[f32; 4]; 32],
    /// x: number of ranges.
    pub color_range_count: [u32; 4],
    /// Lightroom's region tone curve as 256 output values (region_curve.rs);
    /// `region_curve_active` x = 1 when it is not identity, y = 1 when the
    /// point curves are read from `PreparedAdjustments::curve_table` (a
    /// channel has more points than the uniforms hold, point_curve.rs).
    /// (Two halves of 32 vec4: serde and Default stop at 32 elements.)
    pub region_curve: [[[f32; 4]; 32]; 2],
    pub region_curve_active: [u32; 4],
    /// Lightroom's Calibration (calibration.rs) for the Standard and Camera
    /// Raw looks: linear ProPhoto matrix, and shadows tint (amount −1…1,
    /// strength, sigma, power); `calibration_active` x = 1 when set. Classic
    /// and AgX edits keep `color_calibration`.
    pub calibration_matrix: GpuMat3,
    pub calibration_tint: [f32; 4],
    pub calibration_active: [u32; 4],
    /// Lightroom's post-crop vignette style (x: 0 highlight priority, 1
    /// colour priority, 2 paint overlay) and Highlights (y: slider × 10).
    pub vignette_style: [u32; 4],
    /// x: share of the calibration matrix's luminance change undone.
    pub calibration_luma: [f32; 4],
    /// x: Capture One's Sharpness Falloff (0–1): extra sharpening towards
    /// the corners, up to twice the amount there. y, z: diffraction
    /// correction radius (original pixels) and amount (diffraction.rs).
    /// w: the recipe's sharpening response (`sharpenVersion`, 1 to 8).
    pub sharpen_falloff: [f32; 4],
    /// Camera profile (camera_profile.rs). Before the base look: x = key of
    /// the recipe's `cameraProfile`. After it: x = 1 when applied, y = key
    /// of its GPU tables, z = entry offset of the LookTable.
    pub camera_profile: [u32; 4],
    /// Decoded linear sRGB → the profile's linear sRGB.
    pub camera_profile_matrix: GpuMat3,
    /// HueSatMap and LookTable: hue, saturation, value divisions and
    /// sRGB-encoded value (zero when absent).
    pub camera_profile_hue_sat: [u32; 4],
    pub camera_profile_look: [u32; 4],
    /// Moiré (Capture One): x amount 0–1, y sampling step in original
    /// pixels (from Pattern).
    pub moire: [f32; 4],
    /// White balance in Kelvin (camera_profile.rs): x = 1 when set, y
    /// temperature, z tint; cleared once applied.
    pub white_balance: [f32; 4],
    /// Lightroom's noise reduction refinements, 0–1: luminance Detail,
    /// luminance Contrast, colour Detail, colour Smoothness.
    pub noise_detail: [f32; 4],
    /// Output colour space (output_color_space.rs): x = shader code of the
    /// export's or the display's space (0 = sRGB), ending with
    /// `output_matrix` and the space's transfer curve. Soft proofing of the
    /// display: y = code of the proofed space + 1 (0 = off), z = 1 marks
    /// colours outside it. w = 1: the render stops where Levels act and
    /// stores their input clipped to the sRGB cube ([`LEVELS_INPUT_PROBE`];
    /// the Levels histogram's probe only).
    pub output_space: [u32; 4],
    /// Linear sRGB → the output space's linear RGB.
    pub output_matrix: GpuMat3,
    /// Linear sRGB → the proofed space's linear RGB, and back.
    pub proof_matrix: GpuMat3,
    pub proof_inverse: GpuMat3,
    /// Four projected lights, five aligned vec4s each (relight.rs).
    pub relight: [[f32; 4]; 20],
    /// Registered depth (xy) and imported-pattern atlas (zw) keys.
    pub relight_depth: [u32; 4],
    /// Normal strength, original light, refined lighting flag, face reflection amount.
    pub relight_surface: [f32; 4],
    pub relight_camera: [f32; 4],
    pub relight_geometry: [f32; 4],
    /// Colour noise reduction on the chroma pyramid (color_noise.rs): x =
    /// the recipe's `colorNoiseVersion` − 1 for versions 2 and up (the
    /// shader only tests x > 0.5; the renderer picks the version's
    /// `Tuning` by it), 0 otherwise; the renderer sets y to the
    /// finest level's threshold, z to the gain's steepness and w to the
    /// finest level's squared chroma-edge guard threshold once the pyramid
    /// of its source is measured (x is cleared if it has none).
    pub color_noise: [f32; 4],
    /// The level-1 window of the renderer's chroma texture (origin xy) and
    /// level 1's size (zw); set by the renderer.
    pub color_noise_window: [u32; 4],
    /// The luminance noise by brightness relative to its median
    /// (`ChromaPyramid::luma_profile`, 8 bins of square-root luminance); set
    /// by the renderer with the colour noise pyramid, all 0 without it.
    pub luma_noise_profile: [[f32; 4]; 2],
    /// A version-five Relight subject: the photo's own lighting on its
    /// people, flags and the subject's depth (`relight::source_uniforms`).
    pub relight_source: [[f32; 4]; 4],
    /// The Luminance curve (`curves.luminance`, point_curve.rs
    /// `luminance_points`): the colour's luminance through it and the colour
    /// scaled by the ratio, after the other curves; count 0 when it changes
    /// nothing.
    pub luminance_curve: [Point; 16],
    pub luminance_curve_count: u32,
    /// The recipe's grain (`grain_version`): 1 the float-hash grain, 2 the
    /// portable grain.
    pub grain_version: u32,
    /// The recipe's Clarity (`clarity_version`): 1 the band against a plain
    /// blur, 2 against an edge-aware base (fewer halos at narrow edges).
    pub clarity_version: u32,
    /// The recipe's white balance responses: bits 0–7 Temperature
    /// (`temperatureVersion`: 1 luminance kept, 2 brightness and magenta
    /// coupled like the references' white balance), bits 8–15 Tint
    /// (`tintVersion`: 1 version 1's travel, 2 Camera Raw's).
    pub temperature_version: u32,
    /// Median of the decode's linear luminance (image_key.rs), like
    /// `image_key`; 0 = unknown. Lowered Highlights (tone version 3) adapts
    /// to it.
    pub image_key_median: f32,
    /// Colours outside the output space (`renderVersion` 4,
    /// `GAMUT_MAPPING_RENDER_VERSION`): 1 = clipped to it and turned back to
    /// their own hue (shader.wgsl `restore_hue`), 0 = clipped per channel,
    /// 2 (`renderVersion` 12, `GAMUT_KNEE_RENDER_VERSION`) = as 1 after
    /// easing saturated colours near the edge towards it (`ease_into_gamut`);
    /// non-RAW photos take 1 again from `renderVersion` 21
    /// (`SOURCE_GAMUT_RENDER_VERSION`).
    pub gamut_mapping: u32,
    /// Film grain colour (`grainColor` / 100, grain version 3): 0 one
    /// neutral layer like black-and-white film, 1 independent dye layers.
    pub grain_color: f32,
    /// renderVersion 9 (`baseline_exposure::CAPTURE_GAIN_RENDER_VERSION`):
    /// 1 = `BaseLook::apply` adds the capture gain to `baseline_exposure`.
    /// Read on the CPU only (the shader names it `_capture_gain`).
    pub capture_gain: u32,
    /// renderVersion 10 (`baseline_exposure::SCENE_BLACK_RENDER_VERSION`):
    /// 1 = `BaseLook::apply` flags the scene-referred black point and soft
    /// toe for the shader. Read on the CPU only, like `capture_gain`.
    pub scene_black: u32,
    /// The recipe's Vibrance (`vibrance_version`): 1 the HSV-weighted mix,
    /// 2 weighted by Oklab hue and chroma (shader `apply_vibrance_v2`), 3 as 2
    /// with raising limited to the working gamut (`vibrance2_gamut_scale`).
    pub vibrance_version: u32,
    /// Keeps the struct as long as the shader's (rounded up to 16 bytes):
    /// the mask adjustments follow it in `AllAdjustments`
    /// (`global_adjustments_match_the_shader_layout`).
    /// The recipe's Structure (`structure_version`): 3 measures the fine band
    /// against an edge-aware base (shader `apply_structure_v3`), older ones
    /// against the plain small blur.
    pub structure_version: u32,
    /// The recipe's Dehaze (`dehaze_version`): 3 veils towards the photo's
    /// airlight (shader `apply_dehaze_lower_v3`) and fades raised Dehaze's
    /// darkening relative to it, 2 lowers as a veil (`apply_dehaze_lower_v2`),
    /// 1 with the first response.
    pub dehaze_version: u32,
    /// The decode's airlight (airlight.rs: dark channel's 99.9th percentile,
    /// linear, before exposure and baseline); 0 = unknown. Dehaze version 3
    /// adapts to it.
    pub airlight: f32,
    /// 1 when `bw_toning_lut` holds the B&W Toning (`blackAndWhiteToning`,
    /// bw_toning.rs) of a black-and-white photo, else 0.
    pub bw_toning_active: u32,
    /// The peak of a PQ/HLG source relative to diffuse white
    /// (`hdr_source::HEADROOM`) when its highlights roll off into SDR white
    /// (renderVersion 20, `hdr_rolloff`); 0 = no roll-off.
    pub hdr_headroom: f32,
    /// 1 when the recipe's render version rolls PQ/HLG highlights off
    /// (`hdr_source::ROLLOFF_RENDER_VERSION`) and the photo is not a RAW;
    /// `apply_base_look` then sets `hdr_headroom` for an HDR source. Read
    /// on the CPU only (the shader names it `_hdr_rolloff`).
    pub hdr_rolloff: u32,
    /// The noise level the luminance noise reduction (with its speck step
    /// and edge-preserving pass) is set by where above 0, in `noise_level`'s
    /// units: from `lumaNoiseVersion` 3 on the flattest blocks' level
    /// (`noise_level::measure_blocks`), set by `apply_base_look`; 0 (older
    /// versions, or the block level unknown) = `noise_level`
    /// ([`GlobalAdjustments::luma_nr_level`]). Sharpening and the colour
    /// noise reduction keep `noise_level`.
    pub luma_nr_noise: f32,
    /// 1 when the recipe's luminance noise version takes `luma_nr_noise`
    /// from the blocks (`LumaNoiseVersion::block_level`). Read on the CPU
    /// only (the shader names it `_luma_noise_blocks`).
    pub luma_noise_blocks: u32,
    /// 1 when the manual chromatic aberration sliders sample red and blue
    /// at their sub-pixel position (`manualCaVersion` 2,
    /// `ManualCaVersion::subpixel`); 0 rounds it to a whole pixel.
    pub ca_subpixel: u32,
    /// 1 when `BaseLook::apply` gave a phone DNG Camera Raw's phone defaults
    /// on `toneVersion` 29 or later: they stay out of `whites` / `blacks`
    /// (the user's sliders, which the shader then passes to
    /// `whites_blacks_v29`) and the shader adds them to the earlier
    /// versions' Whites and Blacks, so an edit with both sliders at 0
    /// renders as before.
    pub phone_defaults: u32,
    /// B&W Toning as Oklab (dL, da, db) shifts by the grey's Oklab L at
    /// i / (BW_TONING_LUT_SIZE − 1), added after the curves.
    pub bw_toning_lut: [[f32; 4]; crate::bw_toning::BW_TONING_LUT_SIZE],
}

impl GlobalAdjustments {
    /// The noise level the luminance noise reduction is set by
    /// (`luma_nr_noise` where set, else `noise_level`; shader
    /// `luma_nr_measured` without its default for an unknown level).
    pub fn luma_nr_level(&self) -> f32 {
        if self.luma_nr_noise > 0.0 {
            self.luma_nr_noise
        } else {
            self.noise_level
        }
    }

    /// Sets the photo's measured noise: the sample level (`noise_level`)
    /// and, for recipes whose luminance noise version takes it
    /// (`luma_noise_blocks`), the block level (`luma_nr_noise`; 0 where
    /// unknown or not taken).
    pub fn set_noise_levels(&mut self, samples: f32, blocks: Option<f32>) {
        self.noise_level = samples;
        self.luma_nr_noise = match blocks {
            Some(level) if self.luma_noise_blocks != 0 => level,
            _ => 0.0,
        };
    }
}

// The shader's struct is a multiple of 16 bytes; a different length here
// would shift every later uniform.
const _: () = assert!(std::mem::size_of::<GlobalAdjustments>().is_multiple_of(16));

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct MaskAdjustments {
    pub exposure: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub saturation: f32,
    pub temperature: f32,
    pub tint: f32,
    pub vibrance: f32,

    pub sharpness: f32,
    pub luma_noise_reduction: f32,
    pub color_noise_reduction: f32,
    pub clarity: f32,
    pub dehaze: f32,
    pub structure: f32,

    pub glow_amount: f32,
    pub halation_amount: f32,
    pub flare_amount: f32,
    pub sharpness_threshold: f32,

    pub hue: f32,
    /// Lightroom's local Defringe, −1…1: above 0 colour along edges loses
    /// chroma whatever its hue, below 0 the photo's Defringe is held back.
    pub defringe: f32,
    _pad_cg2: f32,
    pub color_grading_shadows: ColorGradeSettings,
    pub color_grading_midtones: ColorGradeSettings,
    pub color_grading_highlights: ColorGradeSettings,
    pub color_grading_global: ColorGradeSettings,
    pub color_grading_blending: f32,
    pub color_grading_balance: f32,
    pub grading_active: u32,
    /// Number of colour editor ranges in `color_ranges` (at most eight).
    pub color_range_count: u32,

    pub hsl: [HslColor; 8],
    pub luma_curve: [Point; 16],
    pub red_curve: [Point; 16],
    pub green_curve: [Point; 16],
    pub blue_curve: [Point; 16],
    pub luma_curve_count: u32,
    pub red_curve_count: u32,
    pub green_curve_count: u32,
    pub blue_curve_count: u32,
    /// The layer's `GlobalAdjustments::curve_space`.
    curve_space: u32,
    _pad_end5: f32,
    _pad_end6: f32,
    _pad_end7: f32,
    pub grading_lut: [[f32; 4]; GRADING_LUT_SIZE],
    /// Colour editor ranges of the layer, packed like the photo's.
    pub color_ranges: [[f32; 4]; 4 * COLOR_RANGES_LIMIT],
    /// Moiré of the layer, like the photo's (`moire_settings`).
    pub moire: [f32; 4],
    /// The layer's Luminance curve, like the photo's.
    pub luminance_curve: [Point; 16],
    pub luminance_curve_count: u32,
    _pad_luminance: [u32; 3],
}

pub const MAX_MASKS: usize = 32;

/// `GlobalAdjustments::output_space[3]` of the Levels histogram's probe: the
/// shader stores the colour Levels receive, `clamp(base_srgb, 0, 1)`, and
/// stops (no curves, output mapping or dither). Display and export renders
/// leave it 0.
pub const LEVELS_INPUT_PROBE: u32 = 1;
/// `output_space[3]` of the colour mixer's input probe (the targeted
/// adjustment's sample): the shader stores the Oklab hue direction and chroma
/// of the colour `apply_hsl_panel` receives, alpha 0, and stops. Only display
/// variants compile it (shader `MIXER_PROBES`); others store Levels' input.
pub const MIXER_INPUT_PROBE: u32 = 2;
/// As [`MIXER_INPUT_PROBE`], for the colour the B&W mix receives.
pub const BW_INPUT_PROBE: u32 = 3;
/// `output_space[3]` of the colour editor's input probe (the target colour
/// solve's sample, [`color_range_input_probe`]): the shader stores the colour
/// entering the photo's ranges (`slot` 0) or mask layer `slot - 1`'s, and
/// that layer's mask influence, and stops. Display variants only (shader
/// `MIXER_PROBES`); others store Levels' input.
pub const COLOR_RANGE_INPUT_PROBE: u32 = 4;

/// The colour editor probe's `output_space[3]`: `slot` 0 the photo's ranges,
/// `1 + i` the `i`-th mask layer that produces a bitmap; `low` the render
/// with the low bytes and the influence (shader `color_range_probe_pixel`).
pub fn color_range_input_probe(slot: u32, low: bool) -> u32 {
    COLOR_RANGE_INPUT_PROBE | (u32::from(low) << 4) | (slot << 8)
}
/// `output_space[3]` of the Levels pickers' probe ([`levels_precise_probe`]).
pub const LEVELS_PRECISE_PROBE: u32 = 5;
/// `output_space[3]` of tone version 29's anchor probe: the RAW look's
/// tone-mapped luminance before Whites and Blacks as exact f32 bits, the low
/// and high 16 bits in red and green of a 16-bit render (shader
/// `whites_blacks_probe_pixel`; `rawtonic_gpu::tone_proxy`).
pub const WHITES_BLACKS_PROBE: u32 = 6;
/// `output_space[3]` of tone version 30's guard probe
/// (`rawtonic_gpu::tone_proxy`, engine `highlights_shadows_guard`): with
/// `output_space[2]` 0 the edit's display colour before the correction
/// (clipped to the sRGB cube) and the default L* / 100 as alpha; with 1 the
/// correction before its limits, `(q + 128) / 256`, in red and the default
/// L* at the edit's Exposure / 100 in green (shader `hlsh_v30_probe_pixel`).
pub const HLSH_GUARD_PROBE: u32 = 7;

/// The Levels pickers' probe's `output_space[3]`: as [`LEVELS_INPUT_PROBE`],
/// Levels' input clipped to the sRGB cube, as 16-bit codes (rounded half up)
/// split over two 8-bit renders on the display path: `low` false the high
/// bytes with alpha 0, true the low bytes (shader
/// `levels_precise_probe_pixel`). Display variants only (shader
/// `MIXER_PROBES`); others store Levels' input in 8 bits.
pub fn levels_precise_probe(low: bool) -> u32 {
    LEVELS_PRECISE_PROBE | (u32::from(low) << 4)
}
pub use crate::color_grading::GRADING_LUT_SIZE;

#[derive(Debug, Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct AllAdjustments {
    pub global: GlobalAdjustments,
    pub mask_adjustments: [MaskAdjustments; MAX_MASKS],
    pub mask_count: u32,
    pub tile_offset_x: u32,
    pub tile_offset_y: u32,
    pub mask_atlas_cols: u32,
    /// Tile-local origin and dimensions of the pixels that will be retained.
    pub render_region: [u32; 4],
    /// x != 0: the bound detail texture holds the detail stage (noise
    /// reduction and sharpening at the global amounts) for this tile.
    pub detail_cache: [u32; 4],
    /// Origin (x, y) of the photo window the input texture holds and the
    /// photo's size (width, height); the renderer sets it for every tile.
    pub source_window: [u32; 4],
    /// Raised Whites and lowered Blacks of `toneVersion` 29
    /// (`whites_blacks`): x = 1 when `whites_blacks_table` holds this
    /// render's shift tables, y and z the anchors `H` and `T` they were
    /// built from (L*), w Whites' push to white's ramp at `H` plus its
    /// reach (`whites_blacks::top_cap`). Set by the renderer from the photo's
    /// rendering with Whites and Blacks at 0 (`rawtonic_gpu::tone_proxy`).
    pub whites_blacks: [f32; 4],
    /// Lowered Highlights and raised Shadows of `toneVersion` 30
    /// (`highlights_shadows`): x = 1 when y holds the photo's guard step
    /// (`highlights_shadows_guard::guard_step`, measured by the renderer on
    /// a proxy of the whole photo, `rawtonic_gpu::tone_proxy`); z and w
    /// unused.
    pub highlights_shadows: [f32; 4],
    pub whites_blacks_table: crate::whites_blacks::Table,
}

impl AllAdjustments {
    /// Whether the shader's `whites_blacks_v29` acts on this render: a RAW
    /// in the Camera Raw look at `toneVersion` 29 or later with raised
    /// Whites or lowered Blacks on the photo or a layer.
    pub fn whites_blacks_v29(&self) -> bool {
        let g = &self.global;
        if g.is_raw_image == 0
            || g.tonemapper_mode != crate::baseline_exposure::CAMERA_RAW_MODE
            || !crate::recipe_versions::ToneVersion::from_uniform(g.tone_version)
                .adaptive_whites_blacks()
        {
            return false;
        }
        let count = (self.mask_count as usize).min(MAX_MASKS);
        g.whites > 0.0
            || g.blacks < 0.0
            || self.mask_adjustments[..count]
                .iter()
                .any(|m| m.whites > 0.0 || m.blacks < 0.0)
    }

    /// Whether the recipe lowers Highlights or raises Shadows under the
    /// Camera Raw look of a RAW with tone version 30's correction, on the
    /// photo or a layer (shader `HLSH_V30`, `highlights_shadows`).
    pub fn highlights_shadows_v30(&self) -> bool {
        let g = &self.global;
        if g.is_raw_image == 0
            || g.tonemapper_mode != crate::baseline_exposure::CAMERA_RAW_MODE
            || !crate::recipe_versions::ToneVersion::from_uniform(g.tone_version)
                .highlights_shadows()
        {
            return false;
        }
        let count = (self.mask_count as usize).min(MAX_MASKS);
        g.highlights < 0.0
            || g.shadows > 0.0
            || self.mask_adjustments[..count]
                .iter()
                .any(|m| m.highlights < 0.0 || m.shadows > 0.0)
    }

    /// Whether this render is one of the tone proxy's probes.
    fn is_tone_probe(&self) -> bool {
        matches!(
            self.global.output_space[3],
            WHITES_BLACKS_PROBE | HLSH_GUARD_PROBE
        )
    }

    /// Whether the renderer still has to measure tone version 29's
    /// Whites/Blacks anchors for this render.
    pub fn needs_whites_blacks_anchors(&self) -> bool {
        self.whites_blacks[0] < 0.5 && !self.is_tone_probe() && self.whites_blacks_v29()
    }

    /// Whether the renderer still has to measure tone version 30's guard
    /// step for this render.
    pub fn needs_highlights_shadows_guard(&self) -> bool {
        self.lacks_highlights_shadows_step() && self.highlights_shadows_guard_can_act()
    }

    /// Whether tone version 30's correction acts on this render without a
    /// guard step and without a need to measure one
    /// ([`Self::needs_highlights_shadows_guard`]): it renders at its full
    /// strength.
    pub fn skips_highlights_shadows_guard(&self) -> bool {
        self.lacks_highlights_shadows_step() && !self.highlights_shadows_guard_can_act()
    }

    fn lacks_highlights_shadows_step(&self) -> bool {
        self.highlights_shadows[0] < 0.5 && !self.is_tone_probe() && self.highlights_shadows_v30()
    }

    /// Whether the guard can hold the correction back: some pixel gets
    /// lowered Highlights together with a raised Exposure or another white
    /// balance than the photo's own, from the photo's sliders and its
    /// layers' together. An empirical rule, not a proof: of the edits
    /// searched, only such ones got a guard step below 1 (notes:
    /// benchmark-results/toneroot1-2026-12-22). Every other edit renders the
    /// whole correction without a measurement. The layers count in full,
    /// whatever their opacity and mask.
    fn highlights_shadows_guard_can_act(&self) -> bool {
        let g = &self.global;
        let layers = &self.mask_adjustments[..(self.mask_count as usize).min(MAX_MASKS)];
        let highlights = g.highlights + layers.iter().map(|l| l.highlights.min(0.0)).sum::<f32>();
        let exposure = g.exposure + layers.iter().map(|l| l.exposure.max(0.0)).sum::<f32>();
        // A Kelvin balance or a camera profile, before or after
        // `camera_profile::apply`, or the relative sliders.
        let balanced = g.white_balance[0] > 0.5
            || g.camera_profile != [0; 4]
            || (g.temperature, g.tint) != (0.0, 0.0)
            || layers.iter().any(|l| (l.temperature, l.tint) != (0.0, 0.0));
        highlights < 0.0 && (exposure > 0.0 || balanced)
    }

    /// Whether the renderer still has to measure the photo's tone proxy
    /// ([`ToneProxyMeasures`]) for this render: tone version 29's Whites or
    /// Blacks or tone version 30's Highlights or Shadows act and their
    /// measures are not set yet.
    pub fn needs_tone_proxy(&self) -> bool {
        self.needs_whites_blacks_anchors() || self.needs_highlights_shadows_guard()
    }

    /// Sets the photo's tone proxy measures: tone version 29's Whites/Blacks
    /// tables from the anchors and tone version 30's guard step, where
    /// measured.
    pub fn set_tone_proxy(&mut self, measures: ToneProxyMeasures) {
        if let Some((h, t)) = measures.anchors {
            self.set_whites_blacks_anchors(h, t);
        } else if self.needs_whites_blacks_anchors() {
            self.set_whites_blacks_anchors(100.0, 0.0);
        }
        if let Some(step) = measures.guard_step {
            self.highlights_shadows = [1.0, step, 0.0, 0.0];
        }
    }

    /// Builds this render's Whites/Blacks shift tables from the anchors
    /// `h` and `t` of the photo's rendering with Whites and Blacks at 0, at
    /// the recipe's Exposure and Shadows sliders. The anchors are rounded to
    /// 1/64 L* ([`crate::whites_blacks::quantize_anchor`]): the preview,
    /// windowed exports and whole exports downsample the photo on different
    /// paths (CPU or GPU, f32 sums in another order), and the rounding gives
    /// them the same tables.
    pub fn set_whites_blacks_anchors(&mut self, h: f64, t: f64) {
        let (h, t) = (
            crate::whites_blacks::quantize_anchor(h),
            crate::whites_blacks::quantize_anchor(t),
        );
        let g = &self.global;
        let tone = crate::recipe_versions::ToneVersion::from_uniform(g.tone_version);
        // The Camera Raw look's Exposure is the slider (one unit one stop);
        // Shadows the slider value its amount came from.
        let exposure = f64::from(g.exposure);
        let shadows = tone.shadows_value(f64::from(g.shadows) * f64::from(SCALES.shadows));
        self.whites_blacks_table = crate::whites_blacks::tables(h, t, exposure, shadows);
        self.whites_blacks = [
            1.0,
            h as f32,
            t as f32,
            crate::whites_blacks::top_cap(h as f32),
        ];
    }
}

/// What the renderer measures on downsampled copies of the whole photo
/// (`rawtonic_gpu::tone_proxy`) for the tone sliders that adapt to it:
/// tone version 29's Whites/Blacks anchors `(H, T)` (L*) and tone version
/// 30's guard step (`highlights_shadows_guard::guard_step`). `None` where
/// the recipe does not use them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ToneProxyMeasures {
    pub anchors: Option<(f64, f64)>,
    pub guard_step: Option<f32>,
}

/// CPU-owned render inputs. Uniforms remain POD; the geometry allocation stays
/// alive until the last queued render using this preparation has completed.
#[derive(Debug, Clone, Default)]
pub struct PreparedAdjustments {
    /// On the heap: the block is about 250 KB, and every by-value move of
    /// a render request would otherwise copy it onto the render thread's
    /// stack (gap G74; `rawtonic_runtime::RENDER_FRAME_BUDGET`).
    pub uniforms: Box<AllAdjustments>,
    pub relight_surface: Option<std::sync::Arc<crate::relight::DepthSurface>>,
    /// Imported Relight patterns (atlas key in `global.relight_depth[2..]`).
    pub relight_patterns: Option<std::sync::Arc<image::GrayImage>>,
    /// The blurs read their whole radius at tile edges (`renderVersion` 2);
    /// before, the large blur stopped at the tiles' 128-pixel overlap.
    pub whole_blur_radius: bool,
    /// Exports render with the main shader specialized for the recipe's
    /// features (`SPECIALIZED_EXPORT_RENDER_VERSION`); before, recipes with
    /// sharpening, highlights or noise reduction used the general shader.
    pub specialized_export: bool,
    /// Exports compute the detail stage in a pass of their own
    /// (`DETAIL_PASS_EXPORT_RENDER_VERSION`); before, inside the main pass.
    pub detail_pass_export: bool,
    /// The global point curves sampled (point_curve.rs) when a channel has
    /// more than 16 points; `global.region_curve_active[1]` is 1 then.
    pub curve_table: Option<std::sync::Arc<Vec<[f32; 4]>>>,
    /// The LUT is read through the stage its file names that the earlier
    /// reader ignored (`lutVersion` 2, `lut::Lut::stage`).
    pub lut_file_stage: bool,
    /// The colour noise measurement of the whole photograph the render's
    /// source is a region of (`gpu_processing::measure_color_noise`): the
    /// multi-scale colour noise reduction takes its thresholds from it
    /// instead of measuring the region, so that a region renders as the
    /// same pixels of the whole photograph do. `None`: measured on the
    /// source (whole-photo renders, exports).
    pub color_noise_measurement: Option<Box<crate::color_noise::NoiseMeasurement>>,
    /// Where the render's source lies in the photograph it is a region of
    /// (the multi-view cells and the second window zoomed in): the render
    /// then runs as a window of a render of the whole photograph, so that
    /// every term that follows the photo's size (the short side's `scale`:
    /// luminance noise reduction, sharpening, Clarity, blurs, Vignette,
    /// grain, Glow …) and its position in it takes the whole photograph's.
    /// `None`: the source is the whole photograph (exports, the Develop view).
    pub photo_placement: Option<PhotoPlacement>,
    /// Light flare's samples of the whole photograph a placed region
    /// (`photo_placement`) is cut from, gathered once from the whole base
    /// (`gpu_processing::whole_flare_samples`): its map then reads lights
    /// beyond the region as the whole photograph's does. `None`: a placed
    /// region gathers them from its own pixels, without light outside it.
    pub flare_samples: Option<std::sync::Arc<FlareSamples>>,
    /// The larger region of the photograph a settled display frame of a
    /// placed region belongs to: what is on screen is rendered first, the
    /// pan margin around it afterwards in pieces, all from one source.
    pub region_frame: Option<RegionFrame>,
    /// What a drag's display frame may approximate (G76/GRN3); never set
    /// for an export or a settled frame.
    pub drag_effects: DragEffects,
    /// Each layer's opacity (0 … 1, by `uniforms.mask_adjustments` index):
    /// the most of its sliders any pixel gets. Tone version 30's guard probe,
    /// which has no masks, takes a layer's lowered Highlights and raised
    /// Shadows times it (gpu `tone_proxy::build_guard_adjustments`). `None`:
    /// not known, every layer at full strength.
    pub layer_opacity: Option<std::sync::Arc<[f32; MAX_MASKS]>>,
}

/// The region (`x`, `y`, `width`, `height` in the photograph) a settled
/// display frame is a part of (`PreparedAdjustments::region_frame`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionFrame {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// A piece of the pan margin, not the part on screen.
    pub margin: bool,
}

/// A render source's place in the photograph it is a region of
/// (`PreparedAdjustments::photo_placement`): the photograph's size and the
/// source's top left in it, in the source's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PhotoPlacement {
    pub photo_width: u32,
    pub photo_height: u32,
    pub x: u32,
    pub y: u32,
}

/// Light flare's photo samples of a whole photograph
/// (`PreparedAdjustments::flare_samples`): its size, and the half-float
/// RGBA texels (as bits) the flare's threshold pass reads, row by row.
#[derive(Clone, PartialEq, Eq)]
pub struct FlareSamples {
    pub photo_width: u32,
    pub photo_height: u32,
    pub side: u32,
    pub texels: Vec<u16>,
}

impl std::fmt::Debug for FlareSamples {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "FlareSamples({}x{} photo, {} px side)",
            self.photo_width, self.photo_height, self.side
        )
    }
}

/// Effects a drag's display frame computes once per block of 2 x 2 or
/// 4 x 4 pixels (G76/GRN3, GRN4, GRN6): the settled frame and every export
/// compute them per pixel, and nothing here changes them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DragEffects {
    /// Glow's and halation's terms (the blurred photo through exposure and
    /// the tone stage), applied to each pixel's own colour.
    pub half_terms: bool,
    /// Film grain (`grainVersion` 3 on): the grain field of each block,
    /// applied to each pixel's own colour; blocks of 4 x 4 pixels in a
    /// frame whose short side is below 1080 (G76/GRN6, the GPU's
    /// `grain_block_shift`). Not in a drag of a grain control, which shows
    /// the grain being set as it settles.
    pub half_grain: bool,
}

impl std::ops::Deref for PreparedAdjustments {
    type Target = AllAdjustments;
    fn deref(&self) -> &Self::Target {
        &self.uniforms
    }
}
impl std::ops::DerefMut for PreparedAdjustments {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.uniforms
    }
}
impl From<AllAdjustments> for PreparedAdjustments {
    fn from(uniforms: AllAdjustments) -> Self {
        let relight_surface = crate::relight::depth(uniforms.global.relight_depth);
        let [.., low, high] = uniforms.global.relight_depth;
        let relight_patterns = crate::relight::pattern_atlas([low, high]);
        Self {
            uniforms: Box::new(uniforms),
            relight_surface,
            relight_patterns,
            whole_blur_radius: false,
            specialized_export: false,
            detail_pass_export: false,
            curve_table: None,
            lut_file_stage: false,
            color_noise_measurement: None,
            photo_placement: None,
            flare_samples: None,
            region_frame: None,
            drag_effects: DragEffects::default(),
            layer_opacity: None,
        }
    }
}

struct AdjustmentScales {
    exposure: f32,
    brightness: f32,
    contrast: f32,
    highlights: f32,
    shadows: f32,
    whites: f32,
    blacks: f32,
    saturation: f32,
    temperature: f32,
    tint: f32,
    vibrance: f32,

    sharpness: f32,
    sharpness_threshold: f32,
    luma_noise_reduction: f32,
    color_noise_reduction: f32,
    clarity: f32,
    dehaze: f32,
    structure: f32,
    centré: f32,

    vignette_amount: f32,
    vignette_midpoint: f32,
    vignette_roundness: f32,
    vignette_feather: f32,
    grain_amount: f32,
    grain_size: f32,
    grain_roughness: f32,

    chromatic_aberration: f32,

    hsl_hue_multiplier: f32,
    hsl_saturation: f32,
    hsl_luminance: f32,

    color_grading_saturation: f32,
    color_grading_luminance: f32,
    color_grading_blending: f32,
    color_grading_balance: f32,

    color_calibration_hue: f32,
    color_calibration_saturation: f32,

    glow: f32,
    halation: f32,
    flares: f32,
}

const SCALES: AdjustmentScales = AdjustmentScales {
    exposure: 0.8,
    brightness: 0.8,
    contrast: 100.0,
    highlights: 120.0,
    shadows: 120.0,
    whites: 30.0,
    blacks: 40.0,
    saturation: 100.0,
    temperature: 25.0,
    tint: 100.0,
    vibrance: 100.0,

    sharpness: 50.0,
    sharpness_threshold: 100.0,
    luma_noise_reduction: 100.0,
    color_noise_reduction: 100.0,
    clarity: 125.0,
    dehaze: 750.0,
    structure: 125.0,
    centré: 250.0,

    vignette_amount: 100.0,
    vignette_midpoint: 100.0,
    vignette_roundness: 100.0,
    vignette_feather: 100.0,
    grain_amount: 200.0,
    grain_size: 50.0,
    grain_roughness: 100.0,

    chromatic_aberration: 10000.0,

    hsl_hue_multiplier: 0.3,
    hsl_saturation: 100.0,
    hsl_luminance: 100.0,

    color_grading_saturation: 500.0,
    color_grading_luminance: 500.0,
    color_grading_blending: 100.0,
    color_grading_balance: 200.0,

    color_calibration_hue: 400.0,
    color_calibration_saturation: 120.0,

    glow: 100.0,
    halation: 100.0,
    flares: 100.0,
};

fn resolved_hsl(hsl: rawtonic_recipe::color::Hsl) -> [HslColor; 8] {
    hsl.channels.map(|channel| HslColor {
        hue: channel.hue as f32 * SCALES.hsl_hue_multiplier,
        saturation: channel.saturation as f32 / SCALES.hsl_saturation,
        luminance: channel.luminance as f32 / SCALES.hsl_luminance,
        response: 0.0,
    })
}

/// The photo's mixer channels with its response in `hsl[0].response`.
fn resolved_photo_hsl(
    hsl: rawtonic_recipe::color::Hsl,
    version: crate::recipe_versions::HslVersion,
) -> [HslColor; 8] {
    let mut channels = resolved_hsl(hsl);
    channels[0].response = version.uniform();
    channels
}

fn resolved_color_grade_settings(wheel: rawtonic_recipe::color::HslChannel) -> ColorGradeSettings {
    ColorGradeSettings {
        hue: wheel.hue as f32,
        saturation: wheel.saturation as f32 / SCALES.color_grading_saturation,
        luminance: wheel.luminance as f32 / SCALES.color_grading_luminance,
        _pad: 0.0,
    }
}

fn convert_points_to_aligned(frontend_points: Vec<serde_json::Value>) -> [Point; 16] {
    let mut aligned_points = [Point::default(); 16];
    for (i, point) in frontend_points.iter().enumerate().take(16) {
        if let (Some(x), Some(y)) = (
            point[masks::X.name()].as_f64(),
            point[masks::Y.name()].as_f64(),
        ) {
            aligned_points[i] = Point {
                x: x as f32,
                y: y as f32,
                _pad1: 0.0,
                _pad2: 0.0,
            };
        }
    }
    aligned_points
}

const WP_D65: Vec2 = Vec2::new(0.3127, 0.3290);
const PRIMARIES_SRGB: [Vec2; 3] = [
    Vec2::new(0.64, 0.33),
    Vec2::new(0.30, 0.60),
    Vec2::new(0.15, 0.06),
];
const PRIMARIES_REC2020: [Vec2; 3] = [
    Vec2::new(0.708, 0.292),
    Vec2::new(0.170, 0.797),
    Vec2::new(0.131, 0.046),
];

fn xy_to_xyz(xy: Vec2) -> Vec3 {
    if xy.y < 1e-6 {
        Vec3::ZERO
    } else {
        Vec3::new(xy.x / xy.y, 1.0, (1.0 - xy.x - xy.y) / xy.y)
    }
}

fn primaries_to_xyz_matrix(primaries: &[Vec2; 3], white_point: Vec2) -> Mat3 {
    let r_xyz = xy_to_xyz(primaries[0]);
    let g_xyz = xy_to_xyz(primaries[1]);
    let b_xyz = xy_to_xyz(primaries[2]);
    let primaries_matrix = Mat3::from_cols(r_xyz, g_xyz, b_xyz);
    let white_point_xyz = xy_to_xyz(white_point);
    let s = primaries_matrix.inverse() * white_point_xyz;
    Mat3::from_cols(r_xyz * s.x, g_xyz * s.y, b_xyz * s.z)
}

fn rotate_and_scale_primary(primary: Vec2, white_point: Vec2, scale: f32, rotation: f32) -> Vec2 {
    let p_rel = primary - white_point;
    let p_scaled = p_rel * scale;
    let (sin_r, cos_r) = rotation.sin_cos();
    let p_rotated = Vec2::new(
        p_scaled.x * cos_r - p_scaled.y * sin_r,
        p_scaled.x * sin_r + p_scaled.y * cos_r,
    );
    white_point + p_rotated
}

/// A row-major 3×3 matrix for the shader (columns).
pub fn gpu_mat3_from_rows(m: [[f32; 3]; 3]) -> GpuMat3 {
    GpuMat3 {
        col0: [m[0][0], m[1][0], m[2][0], 0.0],
        col1: [m[0][1], m[1][1], m[2][1], 0.0],
        col2: [m[0][2], m[1][2], m[2][2], 0.0],
    }
}

fn mat3_to_gpu_mat3(m: Mat3) -> GpuMat3 {
    GpuMat3 {
        col0: [m.x_axis.x, m.x_axis.y, m.x_axis.z, 0.0],
        col1: [m.y_axis.x, m.y_axis.y, m.y_axis.z, 0.0],
        col2: [m.z_axis.x, m.z_axis.y, m.z_axis.z, 0.0],
    }
}

fn calculate_agx_matrices_glam() -> (Mat3, Mat3) {
    let pipe_work_profile_to_xyz = primaries_to_xyz_matrix(&PRIMARIES_SRGB, WP_D65);
    let base_profile_to_xyz = primaries_to_xyz_matrix(&PRIMARIES_REC2020, WP_D65);
    let xyz_to_base_profile = base_profile_to_xyz.inverse();
    let pipe_to_base = xyz_to_base_profile * pipe_work_profile_to_xyz;

    let inset = [0.294_624_5, 0.25861925, 0.14641371];
    let rotation = [0.03540329, -0.02108586, -0.06305724];
    let outset = [0.290_776_4, 0.263_155_4, 0.045_810_72];
    let unrotation = [0.03540329, -0.02108586, -0.06305724];
    let master_outset_ratio = 1.0;
    let master_unrotation_ratio = 0.0;

    let mut inset_and_rotated_primaries = [Vec2::ZERO; 3];
    for i in 0..3 {
        inset_and_rotated_primaries[i] =
            rotate_and_scale_primary(PRIMARIES_REC2020[i], WP_D65, 1.0 - inset[i], rotation[i]);
    }
    let rendering_to_xyz = primaries_to_xyz_matrix(&inset_and_rotated_primaries, WP_D65);
    let base_to_rendering = xyz_to_base_profile * rendering_to_xyz;

    let mut outset_and_unrotated_primaries = [Vec2::ZERO; 3];
    for i in 0..3 {
        outset_and_unrotated_primaries[i] = rotate_and_scale_primary(
            PRIMARIES_REC2020[i],
            WP_D65,
            1.0 - master_outset_ratio * outset[i],
            master_unrotation_ratio * unrotation[i],
        );
    }
    let outset_to_xyz = primaries_to_xyz_matrix(&outset_and_unrotated_primaries, WP_D65);
    let temp_matrix = xyz_to_base_profile * outset_to_xyz;
    let rendering_to_base = temp_matrix.inverse();

    let pipe_to_rendering = base_to_rendering * pipe_to_base;
    let rendering_to_pipe = pipe_to_base.inverse() * rendering_to_base;

    (pipe_to_rendering, rendering_to_pipe)
}

fn calculate_agx_matrices() -> (GpuMat3, GpuMat3) {
    let (pipe_to_rendering, rendering_to_pipe) = calculate_agx_matrices_glam();
    (
        mat3_to_gpu_mat3(pipe_to_rendering),
        mat3_to_gpu_mat3(rendering_to_pipe),
    )
}

/// Shader tone mapper: 0 basic (inherited), 1 AgX, 2 Standard (Capture One's
/// base look, notes: reference/tone-controls.md).
pub fn tonemapper_mode_of(name: &str) -> u32 {
    match name {
        "agx" => 1,
        "standard" => 2,
        _ => 0,
    }
}

pub fn apply_cpu_agx_tonemap(image: &mut DynamicImage) {
    const AGX_EPSILON: f32 = 1.0e-6;
    const AGX_MIN_EV: f32 = -15.2;
    const AGX_MAX_EV: f32 = 5.0;
    const AGX_RANGE_EV: f32 = AGX_MAX_EV - AGX_MIN_EV;
    const AGX_GAMMA: f32 = 2.4;
    const AGX_SLOPE: f32 = 2.3843;
    const AGX_TOE_POWER: f32 = 1.5;
    const AGX_SHOULDER_POWER: f32 = 1.5;
    const AGX_TOE_TRANSITION_X: f32 = 0.6060606;
    const AGX_TOE_TRANSITION_Y: f32 = 0.43446;
    const AGX_SHOULDER_TRANSITION_X: f32 = 0.6060606;
    const AGX_SHOULDER_TRANSITION_Y: f32 = 0.43446;
    const AGX_INTERCEPT: f32 = -1.0112;
    const AGX_TOE_SCALE: f32 = -1.0359;
    const AGX_SHOULDER_SCALE: f32 = 1.3475;

    fn agx_sigmoid(x: f32, power: f32) -> f32 {
        x / (1.0 + x.powf(power)).powf(1.0 / power)
    }

    fn agx_scaled_sigmoid(x: f32, scale: f32, slope: f32, power: f32, tx: f32, ty: f32) -> f32 {
        scale * agx_sigmoid(slope * (x - tx) / scale, power) + ty
    }

    fn agx_curve_channel(x: f32) -> f32 {
        let result = if x < AGX_TOE_TRANSITION_X {
            agx_scaled_sigmoid(
                x,
                AGX_TOE_SCALE,
                AGX_SLOPE,
                AGX_TOE_POWER,
                AGX_TOE_TRANSITION_X,
                AGX_TOE_TRANSITION_Y,
            )
        } else if x <= AGX_SHOULDER_TRANSITION_X {
            AGX_SLOPE * x + AGX_INTERCEPT
        } else {
            agx_scaled_sigmoid(
                x,
                AGX_SHOULDER_SCALE,
                AGX_SLOPE,
                AGX_SHOULDER_POWER,
                AGX_SHOULDER_TRANSITION_X,
                AGX_SHOULDER_TRANSITION_Y,
            )
        };
        result.clamp(0.0, 1.0)
    }

    const LUT_SIZE: usize = 4096;
    let mut curve_lut = [0.0f32; LUT_SIZE];
    for (i, slot) in curve_lut.iter_mut().enumerate() {
        let x = i as f32 / (LUT_SIZE - 1) as f32;
        *slot = agx_curve_channel(x).max(0.0).powf(AGX_GAMMA);
    }

    let (pipe_to_rendering, rendering_to_pipe) = calculate_agx_matrices_glam();

    let mut f32_image = image.to_rgb32f();

    f32_image.par_chunks_mut(3).for_each(|pixel_chunk| {
        let r = pixel_chunk[0];
        let g = pixel_chunk[1];
        let b = pixel_chunk[2];

        let min_c = r.min(g).min(b);
        let (r, g, b) = if min_c < 0.0 {
            (r - min_c, g - min_c, b - min_c)
        } else {
            (r, g, b)
        };

        let in_rendering = pipe_to_rendering * Vec3::new(r, g, b);

        let x = Vec3::new(
            (in_rendering.x / 0.18).max(AGX_EPSILON),
            (in_rendering.y / 0.18).max(AGX_EPSILON),
            (in_rendering.z / 0.18).max(AGX_EPSILON),
        );
        let log_encoded = Vec3::new(
            (x.x.log2() - AGX_MIN_EV) / AGX_RANGE_EV,
            (x.y.log2() - AGX_MIN_EV) / AGX_RANGE_EV,
            (x.z.log2() - AGX_MIN_EV) / AGX_RANGE_EV,
        );
        let mapped = Vec3::new(
            log_encoded.x.clamp(0.0, 1.0),
            log_encoded.y.clamp(0.0, 1.0),
            log_encoded.z.clamp(0.0, 1.0),
        );

        let lut_lookup = |v: f32| -> f32 {
            let idx = (v * (LUT_SIZE - 1) as f32) as usize;
            curve_lut[idx.min(LUT_SIZE - 1)]
        };
        let curved = Vec3::new(
            lut_lookup(mapped.x),
            lut_lookup(mapped.y),
            lut_lookup(mapped.z),
        );

        let final_color = rendering_to_pipe * curved;

        pixel_chunk[0] = final_color.x.clamp(0.0, 1.0);
        pixel_chunk[1] = final_color.y.clamp(0.0, 1.0);
        pixel_chunk[2] = final_color.z.clamp(0.0, 1.0);
    });

    *image = DynamicImage::ImageRgb32F(f32_image);
}

pub fn is_image_edited(
    adj: &serde_json::Value,
    is_raw: bool,
    tonemapper_override: Option<u32>,
) -> bool {
    if adj.is_null() || adj.as_object().is_none() {
        return false;
    }

    if let Some(patches) = adj.get("aiPatches").and_then(|v| v.as_array())
        && !patches.is_empty()
    {
        return true;
    }
    if crate::red_eye::is_active(adj)
        || crate::spot_removal::has_spots(adj)
        || crate::face_retouch::is_active(adj)
    {
        return true;
    }
    if let Some(masks) = adj.get(masks::MASKS.name()).and_then(|v| v.as_array())
        && !masks.is_empty()
    {
        return true;
    }

    if let Some(crop_val) = adj.get(geometry::CROP.name())
        && !crop_val.is_null()
        && let Ok(crop) = serde_json::from_value::<Crop>(crop_val.clone())
        && (crop.x.abs() > 0.1 || crop.y.abs() > 0.1)
    {
        return true;
    }

    if adj
        .get(geometry::ORIENTATION_STEPS.name())
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        != 0
    {
        return true;
    }
    if adj
        .get(geometry::ROTATION.name())
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
        .abs()
        > 0.001
    {
        return true;
    }
    if adj
        .get(geometry::FLIP_HORIZONTAL.name())
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    if adj
        .get(geometry::FLIP_VERTICAL.name())
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return true;
    }

    // The defaults the recipe is compared to carry its own versions: a recipe
    // stamped with the current versions (a Develop Reset saves one: the
    // initial settings of a new edit) is as unedited as the `{}` a Library
    // Reset saves, not edited for rendering with other versions than a
    // recipe without them (`{}` reads as version 1). A RAW recipe that names
    // its luminance noise reduction is compared to the amount new edits had:
    // today's, with which it renders as the photograph without an edit (also
    // where it was set by hand before); under the noise responses from before
    // version 3 always `RAW_DEFAULT_LUMA_NOISE_REDUCTION`.
    let mut defaults = serde_json::Value::Object(
        adj.as_object()
            .into_iter()
            .flatten()
            .filter(|(key, _)| key.ends_with("Version"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    let luma_noise = detail::LUMA_NOISE_REDUCTION.name();
    if is_raw && adj.get(luma_noise).is_some_and(|v| !v.is_null()) {
        let start =
            if luma_noise_version(adj) < crate::recipe_versions::BLOCK_LEVEL_LUMA_NOISE_VERSION {
                detail::RAW_DEFAULT_LUMA_NOISE_REDUCTION
            } else {
                detail::NEW_RAW_EDIT_LUMA_NOISE_REDUCTION as f64
            };
        defaults[luma_noise] = serde_json::json!(start);
    }

    let mut geo = get_geometry_params_from_json(adj);
    // The automatic lateral CA those versions switch on is a default, not an edit.
    if geo.auto_ca != get_geometry_params_from_json(&defaults).auto_ca {
        return true;
    }
    geo.auto_ca = false;
    if !is_geometry_identity(&geo) {
        return true;
    }

    let current_adj = get_all_adjustments_from_json(adj, is_raw, tonemapper_override);
    let default_adj = get_all_adjustments_from_json(&defaults, is_raw, tonemapper_override);

    bytemuck::bytes_of(&*current_adj.uniforms) != bytemuck::bytes_of(&*default_adj.uniforms)
}

/// Lightroom-style per-tool on/off switches in `sectionVisibility`, finer
/// than the inherited sections (which stay as master switches). A recipe
/// without the key keeps the tool on.
fn tool_switch(key: &str) -> Option<&'static str> {
    use rawtonic_recipe::{Section, color};
    if let Some(section) = rawtonic_recipe::detail::tool_switch(key) {
        return Some(section.name());
    }
    for (keys, section) in [
        (
            &[color::TEMPERATURE.name(), color::TINT.name()][..],
            Section::WHITE_BALANCE.name(),
        ),
        (
            &[color::VIBRANCE.name(), color::SATURATION.name()][..],
            Section::PRESENCE.name(),
        ),
        (&[color::HSL.name()][..], Section::COLOR_MIXER.name()),
        (
            &[color::COLOR_GRADING.name()][..],
            Section::COLOR_GRADING.name(),
        ),
        (&["levels"][..], "levels"),
        (
            &[color::COLOR_CALIBRATION.name()][..],
            Section::CALIBRATION.name(),
        ),
        (
            &[color::COLOR_RANGES.name()][..],
            Section::COLOR_EDITOR.name(),
        ),
    ] {
        if keys.contains(&key) {
            return Some(section);
        }
    }
    None
}

/// `GlobalAdjustments::lut_is_scene_referred`: 2 where a shown
/// scene-referred look comes before colour grading and vignetting: on a
/// black-and-white photo in a recipe of `lutVersion` 3 or later (the look
/// reads the grey, `LutVersion::bw_reads_grey`), on a colour photo of
/// `lutVersion` 4 or later (`LutVersion::colour_look_first`); else 1 for a
/// scene-referred look and 0 otherwise, as before.
pub fn lut_scene_uniform(
    has_lut: bool,
    scene_referred: bool,
    black_and_white: bool,
    version: crate::recipe_versions::LutVersion,
) -> u32 {
    let first = if black_and_white {
        version.bw_reads_grey()
    } else {
        version.colour_look_first()
    };
    if has_lut && scene_referred && first {
        2
    } else {
        u32::from(scene_referred)
    }
}

#[cfg(test)]
fn get_global_adjustments_from_json(
    js_adjustments: &Value,
    is_raw: bool,
    tonemapper_override: Option<u32>,
) -> GlobalAdjustments {
    let resolved = rawtonic_recipe::normalize(StoredRef::new(js_adjustments), is_raw);
    let versions = RecipeVersions::of(js_adjustments, is_raw);
    get_global_adjustments_resolved(
        js_adjustments,
        is_raw,
        tonemapper_override,
        &resolved,
        &versions,
    )
}

fn get_global_adjustments_resolved(
    js_adjustments: &serde_json::Value,
    is_raw: bool,
    tonemapper_override: Option<u32>,
    resolved: &rawtonic_recipe::ResolvedRecipe<'_>,
    versions: &RecipeVersions,
) -> GlobalAdjustments {
    // Tone, colour, detail and effects resolve from the same recipe as these uniforms.
    let tone = &resolved.tone;
    let color = &resolved.color;
    let detail = &resolved.detail;
    let effects = &resolved.effects;
    let visibility = js_adjustments.get("sectionVisibility");
    let is_visible = |section: &str| -> bool {
        visibility
            .and_then(|v| v.get(section))
            .and_then(|s| s.as_bool())
            .unwrap_or(true)
    };

    let tool_on = |key: &str| tool_switch(key).is_none_or(&is_visible);

    let default_curve = serde_json::json!([{"x": 0.0, "y": 0.0}, {"x": 255.0, "y": 255.0}]);
    let curves_obj = js_adjustments
        .get(masks::CURVES.name())
        .cloned()
        .unwrap_or_default();
    let luminance_points = if is_visible(masks::CURVES.name()) {
        crate::point_curve::luminance_points(&curves_obj)
    } else {
        Vec::new()
    };

    let luma_points: Vec<serde_json::Value> = if is_visible(masks::CURVES.name()) {
        curves_obj
            .get(masks::CURVE_CHANNELS[0].name())
            .unwrap_or(&default_curve)
            .as_array()
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let red_points: Vec<serde_json::Value> = if is_visible(masks::CURVES.name()) {
        curves_obj
            .get(masks::CURVE_CHANNELS[1].name())
            .unwrap_or(&default_curve)
            .as_array()
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let green_points: Vec<serde_json::Value> = if is_visible(masks::CURVES.name()) {
        curves_obj
            .get(masks::CURVE_CHANNELS[2].name())
            .unwrap_or(&default_curve)
            .as_array()
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let blue_points: Vec<serde_json::Value> = if is_visible(masks::CURVES.name()) {
        curves_obj
            .get(masks::CURVE_CHANNELS[3].name())
            .unwrap_or(&default_curve)
            .as_array()
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    // The Classic and AgX looks' inherited grading and calibration follow
    // their tool switches from `renderVersion` 2 (the other looks always did).
    let switches = versions.render.look_tool_switches();
    let classic_grading = is_visible("color") && (!switches || color.grading_visible);
    let classic_calibration = is_visible("color") && (!switches || color.calibration_visible);
    let color_cal_settings = if classic_calibration {
        ColorCalibrationSettings {
            shadows_tint: color.calibration.shadows_tint as f32 / SCALES.color_calibration_hue,
            red_hue: color.calibration.hue[0] as f32 / SCALES.color_calibration_hue,
            red_saturation: color.calibration.saturation[0] as f32
                / SCALES.color_calibration_saturation,
            green_hue: color.calibration.hue[1] as f32 / SCALES.color_calibration_hue,
            green_saturation: color.calibration.saturation[1] as f32
                / SCALES.color_calibration_saturation,
            blue_hue: color.calibration.hue[2] as f32 / SCALES.color_calibration_hue,
            blue_saturation: color.calibration.saturation[2] as f32
                / SCALES.color_calibration_saturation,
            _pad1: 0.0,
        }
    } else {
        ColorCalibrationSettings::default()
    };

    // Recipes without a tone mapper (new and unedited photographs) use the
    // Standard base look; saved edits name theirs ("basic" or "agx").
    let tone_mapper = js_adjustments["toneMapper"].as_str().unwrap_or("standard");
    let (pipe_to_rendering, rendering_to_pipe) = calculate_agx_matrices();

    let mut global = GlobalAdjustments {
        exposure: tone.exposure.get() as f32 / SCALES.exposure,
        brightness: tone.brightness.get() as f32 / SCALES.brightness,
        contrast: tone.contrast.get() as f32 / SCALES.contrast,
        highlights: tone.highlights.get() as f32 / SCALES.highlights,
        shadows: versions.tone.shadows_amount(tone.shadows.get()) as f32 / SCALES.shadows,
        whites: versions.tone.whites_amount(tone.whites.get()) as f32 / SCALES.whites,
        blacks: tone.blacks.get() as f32 / SCALES.blacks,

        saturation: color.saturation.get() as f32 / SCALES.saturation,
        temperature: color.temperature.get() as f32 / SCALES.temperature,
        tint: color.tint.get() as f32 / SCALES.tint,
        vibrance: color.vibrance.get() as f32 / SCALES.vibrance,
        hue: color.hue.get() as f32,
        color_noise_speck: 0.0,
        luma_speck: if versions.luma_noise.removes_specks() {
            1.0
        } else {
            0.0
        },
        curve_space: if is_visible(masks::CURVES.name()) {
            crate::point_curve::curve_space(&curves_obj)
        } else {
            0
        },

        sharpness: detail.sharpness.get() as f32 / SCALES.sharpness,
        luma_noise_reduction: detail.luma_noise_reduction.get() as f32
            / SCALES.luma_noise_reduction,
        color_noise_reduction: detail.color_noise_reduction.get() as f32
            / SCALES.color_noise_reduction,

        clarity: detail.clarity.get() as f32 / SCALES.clarity,
        dehaze: detail.dehaze.get() as f32 / SCALES.dehaze,
        structure: versions.structure.amount(detail.structure.get()) as f32 / SCALES.structure,
        centré: tone.centre.get() as f32 / SCALES.centré,
        vignette_amount: effects.vignette_amount.get() as f32 / SCALES.vignette_amount,
        vignette_midpoint: effects.vignette_midpoint.get() as f32 / SCALES.vignette_midpoint,
        vignette_roundness: effects.vignette_roundness.get() as f32 / SCALES.vignette_roundness,
        vignette_feather: effects.vignette_feather.get() as f32 / SCALES.vignette_feather,
        grain_amount: effects.grain_amount.get() as f32 / SCALES.grain_amount,
        grain_size: effects.grain_size.get() as f32 / SCALES.grain_size,
        grain_roughness: effects.grain_roughness.get() as f32 / SCALES.grain_roughness,

        chromatic_aberration_red_cyan: detail.chromatic_aberration_red_cyan.get() as f32
            / SCALES.chromatic_aberration,
        chromatic_aberration_blue_yellow: detail.chromatic_aberration_blue_yellow.get() as f32
            / SCALES.chromatic_aberration,
        show_clipping: view_value(js_adjustments),
        is_raw_image: if is_raw { 1 } else { 0 },
        grain_structure: effects.grain_structure.uniform(),

        has_lut: u32::from(effects.visible && effects.lut_path.is_some()),
        lut_intensity: (effects.lut_intensity.get() as f32 / 100.0).min(2.0),

        tonemapper_mode: tonemapper_override.unwrap_or_else(|| tonemapper_mode_of(tone_mapper)),
        lut_is_scene_referred: lut_scene_uniform(
            effects.visible && effects.lut_path.is_some(),
            effects.lut_is_scene_referred,
            color.black_and_white,
            versions.lut,
        ),
        image_key: 0.0,
        image_key_low: 0.0,
        tone_version: versions.tone.uniform(),

        baseline_exposure: 0.0,
        noise_level: 0.0,
        base_curve: base_curve_index(js_adjustments["baseCurve"].as_str()) as f32,
        agx_pipe_to_rendering_matrix: pipe_to_rendering,
        agx_rendering_to_pipe_matrix: rendering_to_pipe,

        color_noise_aware2: 0.0,
        color_noise_aware_far: 0.0,
        color_noise_guide: 0.0,
        color_noise_guide_k2: 0.0,
        color_grading_shadows: if classic_grading {
            resolved_color_grade_settings(color.grading.wheels[0])
        } else {
            ColorGradeSettings::default()
        },
        color_grading_midtones: if classic_grading {
            resolved_color_grade_settings(color.grading.wheels[1])
        } else {
            ColorGradeSettings::default()
        },
        color_grading_highlights: if classic_grading {
            resolved_color_grade_settings(color.grading.wheels[2])
        } else {
            ColorGradeSettings::default()
        },
        color_grading_global: if classic_grading {
            resolved_color_grade_settings(color.grading.wheels[3])
        } else {
            ColorGradeSettings::default()
        },
        color_grading_blending: if classic_grading {
            color.grading.blending as f32 / SCALES.color_grading_blending
        } else {
            0.5
        },
        color_grading_balance: if classic_grading {
            color.grading.balance as f32 / SCALES.color_grading_balance
        } else {
            0.0
        },
        grading_active: 0,
        bw_enabled: if color.black_and_white {
            versions.bw.get() as u32
        } else {
            0
        },

        color_calibration: color_cal_settings,

        hsl: resolved_photo_hsl(color.hsl, versions.hsl),
        luma_curve: convert_points_to_aligned(luma_points.clone()),
        red_curve: convert_points_to_aligned(red_points.clone()),
        green_curve: convert_points_to_aligned(green_points.clone()),
        blue_curve: convert_points_to_aligned(blue_points.clone()),
        luma_curve_count: luma_points.len().min(16) as u32,
        red_curve_count: red_points.len().min(16) as u32,
        green_curve_count: green_points.len().min(16) as u32,
        blue_curve_count: blue_points.len().min(16) as u32,
        detail_scale: 0.0,
        sharpen_radius_offset: (detail.sharpen_radius.get() as f32).clamp(0.5, 3.0) - 1.0,
        sharpen_detail_offset: (detail.sharpen_detail.get() as f32).clamp(0.0, 100.0) - 25.0,
        sharpen_masking: (detail.sharpen_masking.get() as f32).clamp(0.0, 100.0),

        glow_amount: effects.glow_amount.get() as f32 / SCALES.glow,
        halation_amount: effects.halation_amount.get() as f32 / SCALES.halation,
        flare_amount: effects.flare_amount.get() as f32 / SCALES.flares,
        sharpness_threshold: detail.sharpness_threshold.get() as f32 / SCALES.sharpness_threshold,
        // `profile_curve[15][1]`: 1 = the base colour table
        // (`base_colour`), 2 = with the path to white (`path_to_white`);
        // `BaseLook::apply` keeps it for the neutral RAW look only.
        profile_curve: {
            let mut slots = [[0.0; 4]; 16];
            if versions.render.path_to_white() {
                slots[15][1] = crate::path_to_white::FLAG;
            } else if versions.render.base_colour() {
                slots[15][1] = 1.0;
            }
            slots
        },
        grading_lut: [[0.0; 4]; GRADING_LUT_SIZE],
        bw_mix: std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                (color.gray_mixer.channels[i * 4 + j] / 100.0).clamp(-1.0, 1.0) as f32
            })
        }),
        levels: [[0.0, 1.0, 1.0, 0.0]; 4],
        levels_white: [1.0; 4],
        levels_active: [0; 4],
        defringe: if detail.visible {
            defringe_settings(detail, versions.defringe)
        } else {
            [[0.0, 0.0, 0.0, versions.defringe.get() as f32], [0.0; 4]]
        },
        color_ranges: [[0.0; 4]; 32],
        color_range_count: [0; 4],
        region_curve: [[[0.0; 4]; 32]; 2],
        region_curve_active: [0; 4],
        calibration_matrix: GpuMat3::default(),
        calibration_tint: [0.0; 4],
        calibration_active: [0; 4],
        vignette_style: [
            effects.vignette_style.uniform(),
            (effects.vignette_highlights.get().clamp(0.0, 100.0) * 10.0) as u32,
            0,
            0,
        ],
        calibration_luma: [0.0; 4],
        sharpen_falloff: [
            (detail.sharpness_falloff.get() / 100.0).clamp(0.0, 1.0) as f32,
            0.0,
            // Diffraction correction requested (its version); diffraction.rs
            // fills y/z.
            crate::diffraction::requested_flag(detail.diffraction_correction, versions.diffraction),
            versions.sharpen.get() as f32,
        ],
        camera_profile: [
            crate::camera_profile::register(js_adjustments["cameraProfile"].as_str().unwrap_or("")),
            0,
            0,
            0,
        ],
        camera_profile_matrix: GpuMat3::default(),
        camera_profile_hue_sat: [0; 4],
        camera_profile_look: [0; 4],
        moire: if detail.visible {
            resolved_moire_settings(detail.moire_amount.get(), detail.moire_pattern.get())
        } else {
            [0.0; 4]
        },
        white_balance: if color.white_balance_visible {
            kelvin_white_balance(color.white_balance, versions.render.kelvin_solve())
        } else {
            [0.0; 4]
        },
        noise_detail: noise_detail(detail),
        output_space: soft_proof(js_adjustments),
        output_matrix: GpuMat3::default(),
        proof_matrix: proof_matrices(js_adjustments).0,
        proof_inverse: proof_matrices(js_adjustments).1,
        relight: crate::relight::gpu_lights(js_adjustments),
        relight_depth: [0; 4],
        relight_camera: crate::relight::Camera::uniforms(js_adjustments).0,
        relight_geometry: crate::relight::Camera::uniforms(js_adjustments).1,
        color_noise: [versions.color_noise.uniform(), 0.0, 0.0, 0.0],
        color_noise_window: [0; 4],
        luma_noise_profile: [[0.0; 4]; 2],
        relight_source: crate::relight::source_uniforms(js_adjustments),
        luminance_curve: convert_points_to_aligned(luminance_points.clone()),
        luminance_curve_count: luminance_points.len().min(16) as u32,
        grain_version: versions.grain.uniform(),
        clarity_version: versions.clarity.uniform(),
        temperature_version: versions.temperature.uniform() | (versions.tint.uniform() << 8),
        image_key_median: 0.0,
        gamut_mapping: versions.render.gamut_mapping_uniform(is_raw),
        grain_color: (effects.grain_color.get() / 100.0).clamp(0.0, 1.0) as f32,
        capture_gain: u32::from(versions.render.capture_gain()),
        scene_black: u32::from(versions.render.scene_black()),
        vibrance_version: versions.vibrance.uniform(),
        structure_version: versions.structure.uniform(),
        dehaze_version: versions.dehaze.uniform_beside(versions.clarity),
        airlight: 0.0,
        bw_toning_active: 0,
        hdr_headroom: 0.0,
        hdr_rolloff: u32::from(!is_raw && versions.render.hdr_rolloff()),
        luma_nr_noise: 0.0,
        luma_noise_blocks: u32::from(versions.luma_noise.block_level()),
        ca_subpixel: u32::from(versions.manual_ca.subpixel()),
        phone_defaults: 0,
        bw_toning_lut: [[0.0; 4]; crate::bw_toning::BW_TONING_LUT_SIZE],
        relight_surface: [
            (js_adjustments["relightDepthAmount"]
                .as_f64()
                .unwrap_or(60.0)
                .clamp(0.0, 100.0)
                / 100.0) as f32,
            (js_adjustments["relightOriginalLight"]
                .as_f64()
                .unwrap_or(100.0)
                .clamp(0.0, 100.0)
                / 100.0) as f32,
            if js_adjustments["relightDepth"]["version"]
                .as_u64()
                .unwrap_or(0)
                >= 2
            {
                1.
            } else {
                0.
            },
            (js_adjustments["relightSkinReflections"]
                .as_f64()
                .unwrap_or_else(|| {
                    if js_adjustments["relightDepth"]["version"]
                        .as_u64()
                        .unwrap_or(0)
                        >= 3
                    {
                        25.
                    } else {
                        0.
                    }
                })
                .clamp(0., 100.)
                / 100.) as f32,
        ],
    };
    if modern_grading(global.tonemapper_mode) && is_visible("color") {
        // The Standard and Camera Raw looks use Camera Raw's calibration.
        global.color_calibration = ColorCalibrationSettings::default();
        let calibration = crate::calibration::Calibration::from_recipe(color.calibration);
        if color.calibration_visible && !calibration.is_neutral() {
            global.calibration_matrix = mat3_to_gpu_mat3(calibration.matrix());
            let [strength, sigma, power] = crate::calibration::SHADOW_TINT;
            global.calibration_tint = [calibration.shadows_tint / 100.0, strength, sigma, power];
            global.calibration_active[0] = 1;
            global.calibration_luma[0] = calibration.luminance_keep();
        }
    }
    if is_visible(masks::CURVES.name()) {
        let region = crate::region_curve::RegionCurve::from_json(&js_adjustments["regionCurve"]);
        if !region.is_neutral() {
            let lut = region.lut();
            for (i, entry) in lut.iter().enumerate() {
                global.region_curve[i / 32][i % 32] = *entry;
            }
            global.region_curve_active[0] = 1;
        }
    }
    global.apply_color_ranges(&color.color_ranges);
    if is_visible(masks::CURVES.name()) && tool_on("levels") {
        global.apply_levels(&js_adjustments["levels"]);
    }
    // B&W Toning tones only the black-and-white conversion's grey.
    if color.black_and_white && crate::bw_toning::is_active(&color.bw_toning) {
        global.bw_toning_lut = crate::bw_toning::lut(&color.bw_toning);
        global.bw_toning_active = 1;
    }
    if modern_grading(global.tonemapper_mode) && is_visible("color") {
        let grading = if color.grading_visible {
            crate::color_grading::Grading::from_recipe(color.grading)
        } else {
            crate::color_grading::Grading::default()
        };
        global.apply_grading(grading, versions.color_grading);
    }
    // The RAW look's lowered Blacks follow the version's travel.
    if blacks_set_the_black_point(&global) {
        global.blacks = versions.tone.blacks_amount(tone.blacks.get()) as f32 / SCALES.blacks;
    }
    global
}

/// Colour grading after Lightroom (color_grading.rs) for the Standard and
/// Camera Raw looks; Classic and AgX edits keep the inherited operator.
fn modern_grading(tonemapper_mode: u32) -> bool {
    tonemapper_mode >= tonemapper_mode_of("standard")
}

macro_rules! impl_apply_grading {
    ($t:ty) => {
        impl $t {
            fn apply_grading(
                &mut self,
                grading: crate::color_grading::Grading,
                version: crate::recipe_versions::ColorGradingVersion,
            ) {
                self.color_grading_shadows = ColorGradeSettings::default();
                self.color_grading_midtones = ColorGradeSettings::default();
                self.color_grading_highlights = ColorGradeSettings::default();
                self.color_grading_global = ColorGradeSettings::default();
                if grading.is_neutral() {
                    self.grading_active = 0;
                    return;
                }
                self.grading_lut = crate::color_grading::lut(&grading, version);
                // The shader's path (`apply_grading`): 1 the table's shift;
                // from `colorGradingVersion` 3 on limited per channel (2),
                // with the Luminance sliders' curve per channel (3); from 4
                // on the tint also per channel (4, with the curve 5).
                let curve = self.grading_lut.iter().any(|entry| entry[3] != 0.0);
                self.grading_active = if !version.per_channel() {
                    1
                } else if version.tint_per_channel() {
                    if curve { 5 } else { 4 }
                } else if curve {
                    3
                } else {
                    2
                };
            }
        }
    };
}
impl_apply_grading!(GlobalAdjustments);
impl_apply_grading!(MaskAdjustments);

impl GlobalAdjustments {
    /// `levels`: {rgb, red, green, blue} each {inBlack, inWhite, gamma,
    /// outBlack, outWhite} with levels in 0–255 and gamma 0.1–10 (Capture
    /// One's Levels; Photoshop's semantics).
    fn apply_levels(&mut self, levels: &serde_json::Value) {
        let mut active = false;
        for (i, channel) in ["rgb", "red", "green", "blue"].iter().enumerate() {
            let c = &levels[channel];
            let get = |key: &str, default: f64| c[key].as_f64().unwrap_or(default);
            let in_black = get("inBlack", 0.0).clamp(0.0, 254.0);
            let in_white = get("inWhite", 255.0).clamp(in_black + 1.0, 255.0);
            let gamma = get("gamma", 1.0).clamp(0.1, 10.0);
            let out_black = get("outBlack", 0.0).clamp(0.0, 255.0);
            let out_white = get("outWhite", 255.0).clamp(0.0, 255.0);
            if in_black != 0.0
                || in_white != 255.0
                || gamma != 1.0
                || out_black != 0.0
                || out_white != 255.0
            {
                active = true;
            }
            self.levels[i] = [
                (in_black / 255.0) as f32,
                (in_white / 255.0) as f32,
                (1.0 / gamma) as f32,
                (out_black / 255.0) as f32,
            ];
            self.levels_white[i] = (out_white / 255.0) as f32;
        }
        self.levels_active[0] = u32::from(active);
    }
}

/// The clipping warnings' values of `show_clipping` besides 0 (none) and the
/// colour editor's range view (`2 + index`): `SHOW_CLIPPING_HIGHLIGHTS` marks
/// clipped highlights only, `SHOW_CLIPPING_SHADOWS` clipped shadows only, and
/// 1 both (`src/utils/clippingWarnings.ts` writes them). The two sides stay
/// far above any range index, so `color_range_view_index` never reads them as
/// one.
pub const SHOW_CLIPPING_HIGHLIGHTS: u32 = 0x4000_0001;
pub const SHOW_CLIPPING_SHADOWS: u32 = 0x4000_0002;
/// The most colour ranges the shader holds (shader.wgsl `color_ranges`).
pub const COLOR_RANGES_LIMIT: usize = rawtonic_recipe::color::MAX_COLOR_RANGES;

/// `showClipping` from the payload as `show_clipping`: missing or false is
/// off, true the both-sides value 1, a number as it is (the side flags).
pub fn show_clipping_value(value: &serde_json::Value) -> u32 {
    if let Some(flags) = value.as_u64() {
        return flags as u32;
    }
    u32::from(value.as_bool().unwrap_or(false))
}

/// The sharpening view's values of `show_clipping` (shader.wgsl
/// `SHARPEN_VIEW_MASK` / `SHARPEN_VIEW_GREY`): the Masking mask (white =
/// sharpened) or the photo in grey, shown while a Sharpening slider is
/// dragged with Option (`src/utils/sharpenView.ts`). Above any range index
/// and apart from the clipping side flags.
pub const SHARPEN_VIEW_MASK: u32 = 0x4000_0004;
pub const SHARPEN_VIEW_GREY: u32 = 0x4000_0008;

/// The clipping view's values of `show_clipping` (shader.wgsl
/// `CLIPPING_VIEW_HIGHLIGHTS` / `CLIPPING_VIEW_SHADOWS`), Lightroom's
/// threshold view while Option drags a tone slider
/// (`src/utils/clippingView.ts`): black with the channels that clip at
/// white in their colour (white where all three do), or white with the
/// channels that clip at black taken out (black where all three do). Above
/// any range index and apart from the other views' values.
pub const CLIPPING_VIEW_HIGHLIGHTS: u32 = 0x4000_0010;
pub const CLIPPING_VIEW_SHADOWS: u32 = 0x4000_0020;

/// The view the display shows (`show_clipping`): the payload's
/// `sharpenView` (`"mask"` or `"grey"`) or `clippingView` (`"highlights"`
/// or `"shadows"`), both view only and never in a recipe, before the
/// clipping warnings (`showClipping`), which either view hides.
pub fn view_value(js_adjustments: &serde_json::Value) -> u32 {
    match js_adjustments["sharpenView"].as_str() {
        Some("mask") => SHARPEN_VIEW_MASK,
        Some("grey") => SHARPEN_VIEW_GREY,
        _ => match js_adjustments["clippingView"].as_str() {
            Some("highlights") => CLIPPING_VIEW_HIGHLIGHTS,
            Some("shadows") => CLIPPING_VIEW_SHADOWS,
            _ => show_clipping_value(&js_adjustments["showClipping"]),
        },
    }
}

/// Whether `show_clipping` asks for the sharpening view.
pub fn is_sharpen_view(show_clipping: u32) -> bool {
    matches!(show_clipping, SHARPEN_VIEW_MASK | SHARPEN_VIEW_GREY)
}

/// Whether `show_clipping` asks for the clipping view.
pub fn is_clipping_view(show_clipping: u32) -> bool {
    matches!(
        show_clipping,
        CLIPPING_VIEW_HIGHLIGHTS | CLIPPING_VIEW_SHADOWS
    )
}

/// Whether `show_clipping` asks for a view drawn by the display variant
/// compiled with shader.wgsl's `SHARPEN_VIEW` and `CLIPPING_VIEW` (the sharpening and
/// the clipping view): only display frames showing one use it; exports and
/// other frames keep pipelines without them.
pub fn uses_view_variant(show_clipping: u32) -> bool {
    is_sharpen_view(show_clipping) || is_clipping_view(show_clipping)
}

/// The index of the colour range whose selection view `show_clipping` shows,
/// or `None` for no view and for the clipping side flags (shader.wgsl picks
/// its range view the same way).
pub fn color_range_view_index(show_clipping: u32) -> Option<u32> {
    let index = show_clipping.checked_sub(2)?;
    (usize::try_from(index).ok()? < COLOR_RANGES_LIMIT).then_some(index)
}

impl GlobalAdjustments {
    /// The colour editor's ranges (`colorRanges`, at most eight) and, when
    /// `colorRangeShow` names one of them and no clipping warning is on,
    /// its selection view (`show_clipping` = 2 + index; exports reset it).
    fn apply_color_ranges(&mut self, ranges: &rawtonic_recipe::color::ColorRanges) {
        for (i, range) in ranges.ranges.iter().take(ranges.count).enumerate() {
            let packed = pack_color_range(range);
            self.color_ranges[i * 4..i * 4 + 4].copy_from_slice(&packed);
            if self.show_clipping == 0 && ranges.shown == Some(i) {
                self.show_clipping = 2 + i as u32;
            }
        }
        self.color_range_count[0] = ranges.count as u32;
    }
}

/// The colour editor's ranges (`colorRanges`) as the shader reads them, four
/// vec4 each: (hue°, chroma, lightness, lightness half-width), (hue
/// half-width, chroma low, chroma high, softness), (hue shift°, saturation,
/// lightness shift, 0), (hue, saturation, lightness uniformity, 0).
fn pack_color_range(range: &rawtonic_recipe::color::ColorRange) -> [[f32; 4]; 4] {
    let chroma = range.chroma.max(0.0);
    let chroma_range = range.chroma_range.clamp(0.0, 100.0) / 100.0;
    let lightness_range = range.lightness_range.clamp(0.0, 100.0) / 100.0;
    [
        [
            range.hue.rem_euclid(360.0) as f32,
            chroma as f32,
            range.lightness.clamp(0.0, 1.0) as f32,
            (0.02 + lightness_range) as f32,
        ],
        [
            range.hue_range.clamp(5.0, 90.0) as f32,
            (chroma * (1.0 - chroma_range)) as f32,
            (chroma * (1.0 + 2.0 * chroma_range) + 0.01) as f32,
            (0.1 + 0.9 * range.smoothness.clamp(0.0, 100.0) / 100.0) as f32,
        ],
        [
            (range.hue_shift.clamp(-100.0, 100.0) * 0.5) as f32,
            (range.saturation.clamp(-100.0, 100.0) / 100.0) as f32,
            (range.lightness_shift.clamp(-100.0, 100.0) / 100.0 * 0.2) as f32,
            0.0,
        ],
        [
            (range.hue_uniformity.clamp(0.0, 100.0) / 100.0) as f32,
            (range.saturation_uniformity.clamp(0.0, 100.0) / 100.0) as f32,
            (range.lightness_uniformity.clamp(0.0, 100.0) / 100.0) as f32,
            0.0,
        ],
    ]
}

/// The recipe's white balance as temperature and tint when it sets one
/// (custom, Auto or a preset); `None` keeps the camera's (As Shot).
pub fn recipe_white_balance(adjustments: &serde_json::Value) -> Option<(f64, f64)> {
    let color = rawtonic_recipe::color::resolve(StoredRef::new(adjustments));
    let [on, temperature, tint, _] = kelvin_white_balance(
        color.white_balance,
        crate::camera_profile::KelvinSolve::default(),
    );
    (on > 0.0).then_some((temperature as f64, tint as f64))
}

/// `GlobalAdjustments::white_balance`: on, temperature, tint and how the
/// balance is solved (`camera_profile::kelvin_solve_flag`), read by
/// `camera_profile::apply` and cleared there.
fn kelvin_white_balance(
    preset: Option<rawtonic_recipe::color::WhiteBalanceSetting>,
    solve: crate::camera_profile::KelvinSolve,
) -> [f32; 4] {
    preset.map_or([0.0; 4], |wb| {
        [
            1.0,
            wb.temperature.get() as f32,
            wb.tint.get() as f32,
            crate::camera_profile::kelvin_solve_flag(solve),
        ]
    })
}

/// The display's soft proofing (view state, never in recipes): `softProof`
/// names an output colour space, `softProofWarning` marks colours outside it.
fn soft_proof_space(
    adjustments: &serde_json::Value,
) -> Option<crate::output_color_space::OutputColorSpace> {
    serde_json::from_value(adjustments.get("softProof")?.clone()).ok()
}

fn soft_proof(adjustments: &serde_json::Value) -> [u32; 4] {
    let Some(space) = soft_proof_space(adjustments) else {
        return [0; 4];
    };
    let warn = adjustments["softProofWarning"].as_bool().unwrap_or(false);
    [0, space.shader_code() + 1, u32::from(warn), 0]
}

fn proof_matrices(adjustments: &serde_json::Value) -> (GpuMat3, GpuMat3) {
    match soft_proof_space(adjustments) {
        Some(space) => {
            let inverse = crate::output_color_space::invert(&space.from_linear_srgb());
            (
                gpu_mat3_from_rows(space.from_linear_srgb_f32()),
                gpu_mat3_from_rows(std::array::from_fn(|r| {
                    std::array::from_fn(|c| inverse[r][c] as f32)
                })),
            )
        }
        None => (GpuMat3::default(), GpuMat3::default()),
    }
}

fn noise_detail(detail: &rawtonic_recipe::detail::Detail) -> [f32; 4] {
    [
        detail.luma_noise_detail.get(),
        detail.luma_noise_contrast.get(),
        detail.color_noise_detail.get(),
        detail.color_noise_smoothness.get(),
    ]
    .map(|v| (v / 100.0).clamp(0.0, 1.0) as f32)
}

/// Moiré `moireAmount` (0–100) and `moirePattern` (0–100, the size of the
/// pattern it looks for) as the shader's amount and sampling step (1–8
/// original pixels).
fn resolved_moire_settings(amount: f64, pattern: f64) -> [f32; 4] {
    let amount = (amount / 100.0).clamp(0.0, 1.0) as f32;
    if amount <= 0.0 {
        return [0.0; 4];
    }
    let step = 1.0 + 7.0 * (pattern / 100.0).clamp(0.0, 1.0) as f32;
    [amount, step, 0.0, 0.0]
}

/// Lightroom's Defringe sliders (`defringePurpleAmount` 0–20,
/// `defringePurpleHueLo/Hi` 0–100, same for green) as the shader's amounts
/// (0–1) and Oklab hue ranges, as measured in Camera Raw
/// (notes: reference/defringe.md): purple hue 0–100 spans Oklab 225° to 415°
/// (blue-violet over magenta to orange-red), green 0–100 spans 60° to 250°
/// (yellow over green to blue), 1.9° per step.
fn defringe_settings(
    detail: &rawtonic_recipe::detail::Detail,
    version: DefringeVersion,
) -> [[f32; 4]; 2] {
    let purple = (detail.defringe_purple_amount.get() / 20.0).clamp(0.0, 1.0) as f32;
    let green = (detail.defringe_green_amount.get() / 20.0).clamp(0.0, 1.0) as f32;
    let range = |lo: f64, hi: f64, start: f64, span: f64| {
        let (lo, hi) = (lo.clamp(0.0, 100.0), hi.clamp(0.0, 100.0));
        let a = start + span * lo.min(hi) / 100.0;
        let b = start + span * lo.max(hi) / 100.0;
        (a.min(b) as f32, a.max(b) as f32)
    };
    let (p_lo, p_hi) = range(
        detail.defringe_purple_hue_lo.get(),
        detail.defringe_purple_hue_hi.get(),
        225.0,
        190.0,
    );
    let (g_lo, g_hi) = range(
        detail.defringe_green_hue_lo.get(),
        detail.defringe_green_hue_hi.get(),
        60.0,
        190.0,
    );
    let version = version.get() as f32;
    [[purple, p_lo, p_hi, version], [green, g_lo, g_hi, 0.0]]
}

/// The recipe key naming the sharpening response a recipe was made with.
pub const SHARPEN_VERSION_KEY: &str = "sharpenVersion";
/// The newest response: 9 (2026-11-29) is 8 with the dark half of the halo
/// cut by up to half beside highlights the photo's tone curve renders at or
/// near white, whose light half does not show (Amount 100 beside clipped
/// white: 4.3 → 1.9 L*; notes: benchmark-results/arts1-2026-11-29); it
/// renders as 8 where 8 renders as 7.
/// 8 (2026-11-07) is 7 with a noise gate on RAW
/// photos at every Masking value: what stands no more than the photo's
/// measured noise level out of the sharpening kernel's neighbourhood is not
/// sharpened, so even areas keep less sharpened noise without Masking (notes:
/// reference/detail.md "Sharpening response 8"); on non-RAW photos, and on
/// RAWs without a measured noise level, it renders as 7.
/// 7 (2026-11-03) is 6 with Masking reading the
/// neighbourhood as it shows on RAW photos: the photo's measured noise is
/// taken out of the spread and the rest weighted by the slope of its tone
/// curve, so bright flat noise (skies, walls) no longer passes as texture
/// and mid-tone texture on low-contrast photos keeps more sharpening
/// (notes: reference/detail.md "Sharpening response 7"); without Masking,
/// and on non-RAW photos, it renders as 6.
/// 6 (2026-10-24) is 5, and for JPEGs and other
/// non-RAW sources above Amount 40 the sharpening change grows by
/// (amount / 40)^0.15 (on JPEGs response 5 gave 9–31 % less fine detail
/// than Camera Raw from Amount 80 to 150, with less halo; 6 narrows that
/// to −1…−19 %, still short of Camera Raw on low-contrast hold-outs at
/// 120–150 and at Detail 100); RAW photos render as 5 (notes:
/// reference/detail.md "Sharpening response 6").
/// 5 (2026-10-24) is 4 with Masking's ramp after
/// Camera Raw's: wider, with less sharpening on flat noise, more on
/// moderate texture and a longer tail on strong texture (Masking's texture
/// error against Camera Raw 0.055 → 0.046 on the tuning frames, 0.12 →
/// 0.10 on the hold-outs, flat-noise excess unchanged); without Masking it
/// renders as 4 (notes: reference/detail.md "Sharpening response 5").
/// 4 (2026-10-23) is 3 with Radius and Masking after
/// Camera Raw's: below Radius 1 the Threshold gate and part of the gain
/// follow the narrower kernel (Radius 0.5 kept 15–57 % too little fine
/// detail), and Masking reads a 3 px neighbourhood that tells texture from
/// noise (Masking 50 removed all sharpening from low-contrast photos); from
/// Radius 1 up without Masking it renders as 3 (notes: reference/detail.md
/// "Sharpening response 4").
/// 3 (2026-10-21) is 2 weighted by lightness, as
/// Camera Raw's is: little sharpening in the shadows, more in the
/// highlights, so shadow noise and dark rims around bright detail in
/// shadows are no longer sharpened up to five times as strongly as in
/// Camera Raw (notes: reference/detail.md "Sharpening response 3"); it
/// differs from 1 and 2 at every amount. 2 (2026-10-19) keeps the halo
/// ceiling nearly constant over the amount, grows the small-signal gain as
/// Camera Raw's does and bounds the Detail tilt, so high amounts follow
/// Camera Raw's band gains with halos that grow far less than version 1's;
/// at Amount 40 with Radius, Detail and Masking at their defaults it renders
/// as 1. Photo-wide: layers' sharpening amounts follow it. Recipes without
/// the key keep version 1.
pub const SHARPEN_VERSION: u64 = 9;

/// The recipe's sharpening response, 1 when missing, never newer than this
/// renderer knows.
pub fn sharpen_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::SharpenVersion::of(adjustments).get()
}

/// The recipe key naming the luminance noise reduction a recipe was made with.
pub const LUMA_NOISE_VERSION_KEY: &str = "lumaNoiseVersion";
/// The newest: 2 (2026-10-19) also takes isolated luminance specks out of
/// noisy photos (single pixels darker or brighter than all their
/// neighbours, left by demosaicing and the noise reduction and lifted by
/// the sharpening): such a pixel is kept within its eight neighbours' range
/// plus half its noise, and the sharpening leaves it alone, unless it stands
/// far out of the noise (a point light); it fades in between measured noise
/// levels 0.002 and 0.004 and is skipped at or below 0.002, where photos
/// render exactly as 1 (most base-ISO photos; notes:
/// reference/luma-noise-reference.md "Isolated luminance specks").
/// 3 (2026-11-29) sets the filter by the noise of the flattest 32 px blocks
/// of every pixel (`noise_level::measure_blocks`, `luma_nr_noise`) instead
/// of the 25th percentile of single-pixel samples, which read one position
/// of the colour filter (0.65–1.25× the flattest blocks' noise, by camera)
/// and took fine texture for noise in busy frames (up to 1.8×; notes:
/// benchmark-results/nest1-2026-11-29). Sharpening keeps the sample level.
/// Photo-wide: layers' luminance amounts follow it. Recipes without the key
/// keep version 1.
pub const LUMA_NOISE_VERSION: u64 = 3;

/// The recipe's luminance noise reduction, 1 when missing, never newer than
/// this renderer knows.
pub fn luma_noise_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::LumaNoiseVersion::of(adjustments).get()
}

/// The recipe key naming the render pipeline's fixes a recipe was made
/// with (2026-10-20), for corrections that change the pixels of saved edits
/// without a tool of their own.
pub const RENDER_VERSION_KEY: &str = "renderVersion";
/// The newest: 2 keeps a geometry warp's or straightening's negative (wide
/// gamut) channels where the source has them, gives the large blur of
/// Clarity, Dehaze and Glow its whole radius at tile edges on photos with a
/// short side above 3456 pixels (no seams), and turns the Classic and AgX
/// looks' Color Grading and Calibration off with their tool switches. 3
/// (2026-10-23) takes a RAW photosite for dead only when it is also darker
/// than its adjacent samples of the other colours, so thin dark lines keep
/// their colour (`image_loader::DecodeVariant`, hot_pixels.rs). 4
/// (2026-10-25) turns colours outside the output space back to their own
/// hue after clipping them (`GAMUT_MAPPING_RENDER_VERSION`). 5 (2026-10-26)
/// exports with the shader variant specialized for the recipe's features
/// (`SPECIALIZED_EXPORT_RENDER_VERSION`). 6 (2026-10-26) computes the lens
/// and geometry warp in f32 (`F32_WARP_RENDER_VERSION`). 7 (2026-10-27)
/// computes that warp on the GPU (`GPU_WARP_RENDER_VERSION`). 8 (2026-10-31)
/// keeps the shadows' means through the black clip and the demosaic and
/// reads a black level the decoder got wrong from the masked border
/// (`image_loader::BLACK_RENDER_VERSION`, black_bias.rs). 9 (2026-10-31)
/// rebuilds clipped colours inside larger partly clipped areas from colour
/// ratios measured away from the clip (`image_loader::HIGHLIGHT_RENDER_VERSION`,
/// highlight_reconstruction.rs), and gives RAWs at extended low ISOs Camera
/// Raw's default exposure (`baseline_exposure::CAPTURE_GAIN_RENDER_VERSION`).
/// 10 (2026-11-01) keeps the neutral look's black point at a scene level
/// that Exposure and the baseline move only a quarter as fast, under a soft
/// toe (`baseline_exposure::SCENE_BLACK_RENDER_VERSION`): Exposure and
/// extended low ISOs keep Camera Raw's deepest shadows. 11 (2026-11-01)
/// takes the masked sensor border's black levels when the decoder's spread
/// over the 2 × 2 positions exceeds the border's by more than 3 levels
/// (`image_loader::BORDER_BLACK_RENDER_VERSION`). 12 (2026-11-09) eases
/// saturated colours near the output space's edge towards it before the
/// clip, so fewer of them end at a channel's maximum
/// (`GAMUT_KNEE_RENDER_VERSION`). 13 (2026-11-15) exports compute noise
/// reduction and sharpening in a pass of their own
/// (`DETAIL_PASS_EXPORT_RENDER_VERSION`). 14 (2026-11-20) moves each camera
/// plane of a DNG's embedded lens warp by its own coefficients, as the DNG
/// specification defines them, instead of each output channel
/// (`image_loader::CAMERA_PLANE_WARP_RENDER_VERSION`): a lateral chromatic
/// aberration correction in the file (a DJI Osmo Action) moves the camera
/// colours as the specification defines; other files develop as 13. 15
/// (2026-11-22) finds hot and dead photosites by RapidRAW v1.7.1's
/// isolation test (`image_loader::ISOLATED_DEFECT_RENDER_VERSION`), so the
/// cores of sharp stars and thin lines keep their samples. 16 (2026-11-23)
/// also repairs dead photosites in busy texture the isolation test leaves
/// (`image_loader::TEXTURE_DEAD_RENDER_VERSION`). 17 (2026-11-23) also
/// repairs dead photosites at black in dark texture where their neighbours
/// stand clear of the photo's noise, and gives a dead photosite its
/// neighbours' colour ratio
/// (`image_loader::BLACK_DEAD_RENDER_VERSION`). 18 (2026-11-24) repairs
/// dead photosites at black beside samples down to 0.5 of their own
/// colour's median, and gives a dead green photosite its neighbours' ratio
/// to the other colours (`image_loader::CROSS_DEAD_RENDER_VERSION`). 19
/// (2026-11-24) gives a dead photosite the median of three repairs (colour
/// ratio, ratio of the neighbours nearest in the other colours, colour
/// difference along the smoothest direction;
/// `image_loader::MEDIAN_DEAD_RENDER_VERSION`).
/// 20 (2026-11-25) rolls the highlights of PQ and HLG sources (HDR HEIF
/// and AVIF) off into SDR white from 0.75 of diffuse white to the source's
/// peak instead of clipping everything above diffuse white
/// (`hdr_source::ROLLOFF_RENDER_VERSION`); other photos develop as 19.
/// 21 (2026-11-27) clips the colours of non-RAW photos (JPEG, PNG, TIFF,
/// HEIF, …) at the output space's edge keeping their hue, without the
/// knee of 12, so a rendered photo at its default edit keeps its own
/// pixels (`SOURCE_GAMUT_RENDER_VERSION`); RAWs develop as 20.
/// 22 (2026-11-28) gives the neutral RAW look Rawtonic's base colour table
/// (`base_colour::BASE_COLOUR_RENDER_VERSION`); other photos, RAWs with a
/// camera profile or their file's own look develop as 21.
/// 23 (2026-11-29) solves a white balance set in Kelvin with the limits of
/// `WhiteLimits::DngSdk` (`camera_profile::LIMITED_WHITE_RENDER_VERSION`):
/// very warm settings with a magenta Tint (2000 K above about +10) follow
/// the sliders smoothly instead of turning green, black or blown, or
/// dropping the balance; other settings and photos develop as 22.
/// 24 (2026-11-29) solves a Kelvin balance with the colour matrices of the
/// camera profile that renders the photo, as the DNG SDK does
/// (`camera_profile::PROFILE_WHITE_RENDER_VERSION`): a profile whose matrix
/// differs from the camera's keeps greys neutral at very warm magenta
/// settings instead of dropping the profile or turning them yellow; photos
/// without a camera profile, or without a Kelvin balance, develop as 23.
/// 25 (2026-11-29) lets the neutral RAW look's bright saturated warm
/// colours bend towards yellow on their way to white
/// (`path_to_white::PATH_TO_WHITE_RENDER_VERSION`); other photos develop
/// as 24.
/// 26 (2026-11-29) restores RAW shadows' means over 13 × 13 blocks instead
/// of 3 × 3 (`image_loader::WIDE_BLACK_RENDER_VERSION`): lifted high-ISO
/// blacks show smaller coloured patches and less blue-magenta cast (on two
/// Sony α7C frames at ISO 204 800 the 8-24 px chroma fell to about a
/// quarter; some cast and patching remain). New edits of any RAW can change
/// in deep shadows whose signal is below 8 times their noise over the 13 ×
/// 13 window (ISO 50-100 frames: up to 1478 of 65535 codes in single
/// pixels, 64 px means within 0.07 ΔE76); saved recipes of 25 and earlier
/// keep their decode.
/// Recipes without the key keep version 1.
pub const RENDER_VERSION: u64 = 26;

/// The render version from which the geometry warp places each pixel
/// directly and computes the lens model, the manual distortion and the
/// vignetting in f32 (`GeometryParams::f32_warp`): the arithmetic a GPU
/// warp does, so the display's and the exports' warps can compute the same
/// positions on either processor. Positions move by at most 0.0022 px
/// from the f64 steps before (351 photos with camera or lensfun data,
/// mean 0.00007 px; notes: benchmark-results/bx7-export-latency-2026-10-26).
pub const F32_WARP_RENDER_VERSION: u64 = 6;

/// The render version from which the geometry warp runs on the GPU
/// (`GeometryParams::gpu_warp`, `warp_gpu`): version 6's f32 arithmetic in
/// one shader that the display and the exports both warp with, so they
/// compute the same warped pixels. Metal compiles it with fast math, so it
/// rounds differently from the CPU's f32 warp (notes: parity-gaps/G43,
/// task GW).
pub const GPU_WARP_RENDER_VERSION: u64 = 7;

/// The render version from which colours outside the output space keep
/// their hue (`GlobalAdjustments::gamut_mapping`; notes:
/// parity-gaps/G01-base-profiles.md).
pub const GAMUT_MAPPING_RENDER_VERSION: u64 = 4;

/// The render version from which saturated colours from 0.95 of the way to
/// the output space's edge on are eased towards it at their own CAM16 hue
/// before the clip: inside the space at their own lightness, beyond it at
/// the lightness and chroma the clip gives them
/// (`GlobalAdjustments::gamut_mapping` 2, shader `ease_into_gamut`; notes:
/// parity-gaps/G01-base-profiles.md, tasks ATF10 and ATF10F).
pub const GAMUT_KNEE_RENDER_VERSION: u64 = 12;

/// The render version from which non-RAW photos leave the knee of
/// `GAMUT_KNEE_RENDER_VERSION` out (`GlobalAdjustments::gamut_mapping` 1:
/// clipped at the output space's edge at their own hue): a JPEG, PNG or
/// TIFF is already rendered, its saturated colours lie on or near its
/// space's edge by design, and the knee eased them inwards at the default
/// edit (sRGB red 255,0,0 exported as 253,17,8). Product decision
/// (task NRI1): a rendered file at its default edit keeps its own pixels.
/// RAWs keep the knee (notes: benchmark-results/nri1-2026-11-27/REPORT.md).
pub const SOURCE_GAMUT_RENDER_VERSION: u64 = 21;

/// The render version from which exports compute the detail stage (noise
/// reduction, sharpening) in a pass of their own before the main pass, as
/// display frames cache it, and the main pass without that code
/// (`PreparedAdjustments::detail_pass_export`, gpu_processing.rs
/// `export_detail_pass`): faster, and the compiler rounds a few values
/// differently (16-bit on Metal: at most 1 of 65,535 on up to 0.16 % of a
/// photo's pixels in the preservation corpus, up to 5 on generated noise
/// with a tone layer; notes: benchmark-results/ext4-gpu-export-2026-11-15).
pub const DETAIL_PASS_EXPORT_RENDER_VERSION: u64 = 13;

/// The render version from which exports render with the main shader
/// specialized for the recipe's features, as display frames do, also with
/// sharpening, highlights or noise reduction
/// (`PreparedAdjustments::specialized_export`). Before, those recipes
/// exported with the general shader: the same develop, but without the
/// specialization's dead-code removal the compiler rounds a few values
/// differently (16-bit: at most 104 of 65535 on 2.3 % of samples) and
/// renders it 2.3 × slower (notes: parity-gaps/G43-export-recipes.md).
pub const SPECIALIZED_EXPORT_RENDER_VERSION: u64 = 5;

/// The recipe's render pipeline version, 1 when missing, never newer than
/// this renderer knows.
pub fn render_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::RenderVersion::of(adjustments).get()
}

/// The colour label a library writes into each recipe it reads
/// (`rawtonic_catalog::apply_editor_metadata`, `""` without a label): the
/// photograph's metadata, not a develop setting.
pub const LIBRARY_LABEL_KEY: &str = "colorLabel";

/// Whether a recipe is new: none, or empty (Library Reset saves `{}`, or
/// only the photograph's frame, `source_frame::reset_recipe`; the editor's
/// load adds only `lensProfileFor`, a library read only its colour label,
/// `LIBRARY_LABEL_KEY`; Reset to neutral the record of no defaults,
/// `develop_defaults::KEY`). It renders as a new edit.
pub fn is_new_recipe(adjustments: &serde_json::Value) -> bool {
    adjustments.is_null()
        || adjustments.as_object().is_some_and(|map| {
            map.keys().all(|key| {
                key == crate::lens_recipe::LENS_PROFILE_FOR
                    || key == crate::source_frame::KEY
                    || key == LIBRARY_LABEL_KEY
                    || key == crate::develop_defaults::KEY
            })
        })
}

/// Sets the current render version, sharpening response and frame version
/// (`source_frame`) on a new recipe
/// (`is_new_recipe`), as the editor does for new edits (RAW or not): before
/// a never-edited photo renders, and before a batch edit (paste, preset,
/// Auto) fills one. Saved recipes, partial ones included, keep the versions
/// they were made with.
/// The render version a recipe develops with: a new recipe's is the
/// current one (`apply_render_default`), a saved one keeps its own.
pub fn effective_render_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::RenderVersion::effective(adjustments).get()
}

pub fn apply_render_default(adjustments: &mut serde_json::Value) {
    if !is_new_recipe(adjustments) {
        return;
    }
    if adjustments.is_null() {
        *adjustments = serde_json::json!({});
    }
    if let Some(map) = adjustments.as_object_mut() {
        map.insert(
            RENDER_VERSION_KEY.to_string(),
            serde_json::json!(RENDER_VERSION),
        );
        map.insert(
            SHARPEN_VERSION_KEY.to_string(),
            serde_json::json!(SHARPEN_VERSION),
        );
        // Once stamped the recipe is no longer new: it names the colour
        // noise filter a new edit takes (a saved RAW recipe without it keeps
        // `color_noise::KEYLESS_EDIT_VERSION`).
        map.insert(
            crate::color_noise::VERSION_KEY.to_string(),
            serde_json::json!(crate::color_noise::VERSION),
        );
        // A Reset's frame stays (`source_frame::reset_recipe`).
        map.entry(crate::source_frame::KEY)
            .or_insert(serde_json::json!(crate::source_frame::VERSION));
    }
}

/// Every version a new recipe (`is_new_recipe`) of a RAW (`is_raw`) or
/// other photo starts with, as the editor's new edit (`initialAdjustmentsFor`):
/// every photo-wide version key a new edit writes at its current version
/// (`recipe_versions::PHOTO_VERSION_KEYS`; a Reset's frame stays,
/// `apply_render_default`), the camera's lens versions included: they decide
/// which reading of its data a recipe without a lens mode gets
/// (`embedded_lens::never_edited_versions`), and a RAW's luminance noise
/// reduction (`detail::NEW_RAW_EDIT_LUMA_NOISE_REDUCTION`): a saved recipe
/// without it keeps `RAW_DEFAULT_LUMA_NOISE_REDUCTION`. A batch edit of a never-opened
/// photo starts from it, so its first save is the edit opening it first
/// would make and a later version leaves it as it is; a saved recipe keeps
/// its own versions.
pub fn start_new_edit(adjustments: &mut serde_json::Value, is_raw: bool) {
    if !is_new_recipe(adjustments) {
        return;
    }
    apply_render_default(adjustments);
    if let Some(map) = adjustments.as_object_mut() {
        for entry in crate::recipe_versions::new_edit_versions(is_raw) {
            map.entry(entry.key)
                .or_insert(serde_json::json!(entry.current));
        }
        if is_raw {
            map.insert(
                detail::LUMA_NOISE_REDUCTION.name().to_string(),
                serde_json::json!(detail::NEW_RAW_EDIT_LUMA_NOISE_REDUCTION),
            );
        }
    }
}

/// The tool responses the editor's new edit of a RAW (`is_raw`) or other
/// photo starts with (`initialAdjustmentsFor`, `newEditResponses`), beside
/// the render, sharpening and frame versions (`apply_render_default`) and
/// the RAW passes (`edge_fringe`, `lateral_ca`, `embedded_lens`). Without
/// the keys a recipe keeps each tool's first response, e.g. the luminance
/// noise reduction without speck removal at the RAW default amount 15.
pub fn new_edit_responses(is_raw: bool) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::json;
    let mut map = serde_json::Map::new();
    map.insert(TONE_VERSION_KEY.into(), json!(TONE_VERSION));
    map.insert(CLARITY_VERSION_KEY.into(), json!(CLARITY_VERSION));
    map.insert(TEMPERATURE_VERSION_KEY.into(), json!(TEMPERATURE_VERSION));
    map.insert(TINT_VERSION_KEY.into(), json!(TINT_VERSION));
    map.insert(VIBRANCE_VERSION_KEY.into(), json!(VIBRANCE_VERSION));
    map.insert(STRUCTURE_VERSION_KEY.into(), json!(STRUCTURE_VERSION));
    map.insert(DEHAZE_VERSION_KEY.into(), json!(DEHAZE_VERSION));
    map.insert(
        crate::color_noise::VERSION_KEY.into(),
        json!(crate::color_noise::VERSION),
    );
    map.insert(LUMA_NOISE_VERSION_KEY.into(), json!(LUMA_NOISE_VERSION));
    map.insert(DEFRINGE_VERSION_KEY.into(), json!(DEFRINGE_VERSION));
    map.insert(MANUAL_CA_VERSION_KEY.into(), json!(MANUAL_CA_VERSION));
    map.insert(BW_VERSION_KEY.into(), json!(BW_VERSION));
    map.insert(HSL_VERSION_KEY.into(), json!(HSL_VERSION));
    map.insert(
        COLOR_GRADING_VERSION_KEY.into(),
        json!(COLOR_GRADING_VERSION),
    );
    map.insert(GRAIN_VERSION_KEY.into(), json!(GRAIN_VERSION));
    map.insert(
        crate::lut::LUT_VERSION_KEY.into(),
        json!(crate::lut::LUT_VERSION),
    );
    if is_raw {
        map.insert(
            crate::recipe_versions::AI_DENOISE_VERSION_KEY.into(),
            json!(crate::image_loader::AI_DENOISE_VERSION),
        );
    }
    map
}

/// The recipe key naming the Defringe fringe detector a recipe was made with.
pub const DEFRINGE_VERSION_KEY: &str = "defringeVersion";
/// The newest detector: 2 (2026-10-17) takes only colour that the edge
/// across it does not explain (beyond the linear-light mix of its two sides
/// at the pixel's luminance, next to a much brighter side, not a patch of
/// one colour) and moves it to that mix (along its own hue, and across it
/// where the mix lies outside the selected ranges), for the photo's and the
/// layers' Defringe alike (notes: reference/defringe.md "Fringe detector"); 1
/// desaturates every colour in range near an edge. Recipes without the key
/// keep version 1.
pub const DEFRINGE_VERSION: u64 = 2;

/// The recipe key naming how the manual chromatic aberration sliders
/// (`chromaticAberrationRedCyan`, `chromaticAberrationBlueYellow`) sample.
pub const MANUAL_CA_VERSION_KEY: &str = "manualCaVersion";
/// The newest sampling: 2 (2026-12-07) reads red and blue bilinearly at
/// their shifted position; 1 rounds that position to a whole pixel, which
/// left the inner frame uncorrected and the outer one shifted by a whole
/// pixel at small settings (notes: benchmark-results/g20ca1-2026-12-07).
/// Recipes without the key keep version 1.
pub const MANUAL_CA_VERSION: u64 = 2;

/// The recipe's Defringe detector, 1 when missing, never newer than this
/// renderer knows.
pub fn defringe_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::DefringeVersion::of(adjustments).get()
}

/// The recipe key naming the colour mixer response a recipe was made with.
pub const HSL_VERSION_KEY: &str = "hslVersion";
/// The newest colour mixer response: 2 (2026-11-09) gives each channel's
/// Hue, Saturation and Luminance its own hue window (centre, reach on
/// either side, falloff), gain per direction and slider curve, fitted to
/// Camera Raw's per-hue response on 8 of the slider atlas's 16 HSL
/// photographs (the other 8 held out): Hue moves select by the colour's
/// destination hue as well, Saturation and Luminance move strongly
/// saturated colours more than pale ones (notes:
/// benchmark-results/atf8-hsl-shapes-2026-11-09). 3 (2026-11-15) is 2 with
/// Blues Hue, Saturation and Luminance and Purples Saturation refitted on
/// 30 photographs (30 more held out): flat-topped windows with an edge of
/// their own on either side, a falloff and side effect per slider direction,
/// a lightness side effect of Hue moves, 2 % of the chroma kept at
/// Saturation −100, and a shorter Hue solve that runs instead of version 1,
/// not after it (notes: benchmark-results/hsl4-blue-purple-2026-11-15).
/// Every slider at 0 renders as version 1. Recipes without the key keep
/// version 1.
pub const HSL_VERSION: u64 = 3;

/// The recipe's colour mixer response, 1 when missing, never newer than
/// this renderer knows.
pub fn hsl_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::HslVersion::of(adjustments).get()
}

/// The recipe key naming the colour grading response a recipe was made with.
pub const COLOR_GRADING_VERSION_KEY: &str = "colorGradingVersion";
/// The newest colour grading response. 2 (2026-11-15) gives the Shadows and
/// Highlights wheels their own hue directions and ranges, Balance its own
/// travel per wheel and a Highlights luminance that keeps white (notes:
/// benchmark-results/cg1-colour-grading-2026-11-15). 3 (2026-11-15) limits
/// the graded colour per channel to the sRGB cube instead of leaving a tint
/// that leaves the gamut to the output mapping, applies the Luminance
/// sliders as a tone curve per channel, follows what Camera Raw changes in
/// Shadows and Highlights tints above saturation 50, gives the Midtones and
/// Global wheels their own hue tables and refits Balance and Blending;
/// fitted to Camera Raw on 24 photographs of the slider atlas and checked
/// on the 24 others (notes: benchmark-results/cg2-colour-grading-2026-11-15).
/// The photo's layers render with the photo's response. Recipes without
/// the key keep version 1.
pub const COLOR_GRADING_VERSION: u64 = 4;

/// The recipe's colour grading response, 1 when missing, never newer than
/// this renderer knows.
pub fn color_grading_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::ColorGradingVersion::of(adjustments).get()
}

/// The recipe key naming the B&W mix response a recipe was made with.
pub const BW_VERSION_KEY: &str = "bwVersion";
/// The newest B&W mix response: 2 (2026-11-03) lowers more strongly the
/// further a slider is pulled, as Lightroom's and Capture One's mixes do
/// (−100 darkens about 2.3 times as much as −50, against 1.8 times in
/// version 1), with channel windows and gains fitted to Camera Raw on 15
/// photographs (gains × 1.1 to match Lightroom's own B&W on Rawtonic's
/// colour); the conversion with all sliders at 0 is version 1's (notes:
/// benchmark-results/bw2-black-white-2026-11-03). Recipes that converted
/// to black and white without the key keep version 1.
pub const BW_VERSION: u64 = 2;

/// The recipe's B&W mix response, 1 when missing, never newer than this
/// renderer knows.
pub fn bw_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::BwVersion::of(adjustments).get()
}

#[cfg(test)]
fn get_mask_adjustments_from_json(
    adj: &Value,
    tonemapper_mode: u32,
    render: RenderVersion,
) -> MaskAdjustments {
    get_mask_adjustments(
        &rawtonic_recipe::masks::resolve_local(StoredRef::new(adj)),
        tonemapper_mode,
        render,
        crate::recipe_versions::ColorGradingVersion::FIRST,
    )
}

/// `grading_version`: the photo's colour grading response, which its
/// layers' grading renders with too.
fn get_mask_adjustments(
    local: &rawtonic_recipe::masks::LocalAdjustments<'_>,
    tonemapper_mode: u32,
    render: RenderVersion,
    grading_version: crate::recipe_versions::ColorGradingVersion,
) -> MaskAdjustments {
    if local.is_null {
        return MaskAdjustments::default();
    }
    let classic_grading =
        local.color_visible && (!render.look_tool_switches() || local.grading_visible);
    let curves_obj = local.curves;
    let luminance_points = if !curves_obj.is_null() {
        crate::point_curve::luminance_points(curves_obj)
    } else {
        Vec::new()
    };
    let luma_points: Vec<serde_json::Value> = if !curves_obj.is_null() {
        curves_obj[masks::CURVE_CHANNELS[0].name()]
            .as_array()
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let red_points: Vec<serde_json::Value> = if !curves_obj.is_null() {
        curves_obj[masks::CURVE_CHANNELS[1].name()]
            .as_array()
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let green_points: Vec<serde_json::Value> = if !curves_obj.is_null() {
        curves_obj[masks::CURVE_CHANNELS[2].name()]
            .as_array()
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let blue_points: Vec<serde_json::Value> = if !curves_obj.is_null() {
        curves_obj[masks::CURVE_CHANNELS[3].name()]
            .as_array()
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let grading = &local.grading;

    let mut mask = MaskAdjustments {
        exposure: local.exposure.get() as f32 / SCALES.exposure,
        brightness: local.brightness.get() as f32 / SCALES.brightness,
        contrast: local.contrast.get() as f32 / SCALES.contrast,
        highlights: local.highlights.get() as f32 / SCALES.highlights,
        shadows: local.shadows.get() as f32 / SCALES.shadows,
        whites: local.whites.get() as f32 / SCALES.whites,
        blacks: local.blacks.get() as f32 / SCALES.blacks,

        saturation: local.saturation.get() as f32 / SCALES.saturation,
        temperature: local.temperature.get() as f32 / SCALES.temperature,
        tint: local.tint.get() as f32 / SCALES.tint,
        vibrance: local.vibrance.get() as f32 / SCALES.vibrance,

        sharpness: local.sharpness.get() as f32 / SCALES.sharpness,
        luma_noise_reduction: local.luma_noise_reduction.get() as f32 / SCALES.luma_noise_reduction,
        color_noise_reduction: local.color_noise_reduction.get() as f32
            / SCALES.color_noise_reduction,

        clarity: local.clarity.get() as f32 / SCALES.clarity,
        dehaze: local.dehaze.get() as f32 / SCALES.dehaze,
        structure: local.structure.get() as f32 / SCALES.structure,

        glow_amount: local.glow_amount.get() as f32 / SCALES.glow,
        halation_amount: local.halation_amount.get() as f32 / SCALES.halation,
        flare_amount: local.flare_amount.get() as f32 / SCALES.flares,
        sharpness_threshold: local.sharpness_threshold.get() as f32 / SCALES.sharpness_threshold,

        hue: local.hue.get() as f32,
        defringe: (local.defringe.get() as f32 / 100.0).clamp(-1.0, 1.0),
        _pad_cg2: 0.0,
        color_grading_shadows: if classic_grading {
            resolved_color_grade_settings(grading.wheels[0])
        } else {
            ColorGradeSettings::default()
        },
        color_grading_midtones: if classic_grading {
            resolved_color_grade_settings(grading.wheels[1])
        } else {
            ColorGradeSettings::default()
        },
        color_grading_highlights: if classic_grading {
            resolved_color_grade_settings(grading.wheels[2])
        } else {
            ColorGradeSettings::default()
        },
        color_grading_global: if classic_grading {
            resolved_color_grade_settings(grading.wheels[3])
        } else {
            ColorGradeSettings::default()
        },
        color_grading_blending: if classic_grading {
            grading.blending as f32 / SCALES.color_grading_blending
        } else {
            0.5
        },
        color_grading_balance: if classic_grading {
            grading.balance as f32 / SCALES.color_grading_balance
        } else {
            0.0
        },
        grading_active: 0,
        color_range_count: 0,

        hsl: resolved_hsl(local.hsl),
        luma_curve: convert_points_to_aligned(luma_points.clone()),
        red_curve: convert_points_to_aligned(red_points.clone()),
        green_curve: convert_points_to_aligned(green_points.clone()),
        blue_curve: convert_points_to_aligned(blue_points.clone()),
        luma_curve_count: luma_points.len().min(16) as u32,
        red_curve_count: red_points.len().min(16) as u32,
        green_curve_count: green_points.len().min(16) as u32,
        blue_curve_count: blue_points.len().min(16) as u32,
        curve_space: if !curves_obj.is_null() {
            crate::point_curve::curve_space(curves_obj)
        } else {
            0
        },
        _pad_end5: 0.0,
        _pad_end6: 0.0,
        _pad_end7: 0.0,
        grading_lut: [[0.0; 4]; GRADING_LUT_SIZE],
        color_ranges: [[0.0; 4]; 4 * COLOR_RANGES_LIMIT],
        moire: resolved_moire_settings(local.moire_amount.get(), local.moire_pattern.get()),
        luminance_curve: convert_points_to_aligned(luminance_points.clone()),
        luminance_curve_count: luminance_points.len().min(16) as u32,
        _pad_luminance: [0; 3],
    };
    mask.color_range_count = local.color_ranges.len() as u32;
    for (i, range) in local.color_ranges.iter().enumerate() {
        mask.color_ranges[i * 4..i * 4 + 4].copy_from_slice(&pack_color_range(range));
    }
    if modern_grading(tonemapper_mode) && local.color_visible {
        mask.apply_grading(
            if local.grading_visible {
                crate::color_grading::Grading::from_recipe(local.grading)
            } else {
                crate::color_grading::Grading::default()
            },
            grading_version,
        );
    }
    mask
}

/// The photo's point curves as a table when one has more than 16 points
/// (point_curve.rs) and the curves' `version` is 2 or more (curves saved
/// before render their first 16 points); hidden curves count as none, as
/// for the uniforms.
fn global_curve_table(js_adjustments: &serde_json::Value) -> Option<std::sync::Arc<Vec<[f32; 4]>>> {
    if js_adjustments[masks::CURVES.name()]["version"]
        .as_u64()
        .unwrap_or(1)
        < crate::point_curve::LONG_CURVE_VERSION
    {
        return None;
    }
    let visible = js_adjustments
        .get("sectionVisibility")
        .and_then(|v| v.get(masks::CURVES.name()))
        .and_then(|s| s.as_bool())
        .unwrap_or(true);
    if !visible {
        return None;
    }
    let curves = &js_adjustments[masks::CURVES.name()];
    let channel = |key: &str| match curves.get(key) {
        Some(points) => {
            crate::point_curve::curve_points(points.as_array().map_or(&[], Vec::as_slice))
        }
        None => vec![(0.0, 0.0), (255.0, 255.0)],
    };
    crate::point_curve::curve_table(&[
        channel(masks::CURVE_CHANNELS[0].name()),
        channel(masks::CURVE_CHANNELS[1].name()),
        channel(masks::CURVE_CHANNELS[2].name()),
        channel(masks::CURVE_CHANNELS[3].name()),
    ])
}

pub fn get_all_adjustments_from_json(
    js_adjustments: &serde_json::Value,
    is_raw: bool,
    tonemapper_override: Option<u32>,
) -> PreparedAdjustments {
    let stored = StoredRef::new(js_adjustments);
    let versions = RecipeVersions::of(js_adjustments, is_raw);
    let global = get_global_adjustments_resolved(
        js_adjustments,
        is_raw,
        tonemapper_override,
        &rawtonic_recipe::normalize(stored, is_raw),
        &versions,
    );
    get_all_adjustments_with_locals(
        js_adjustments,
        global,
        &versions,
        masks::resolve(stored)
            .layers
            .iter()
            .filter(|mask| mask.produces_bitmap())
            .take(MAX_MASKS)
            .map(|mask| (mask.adjustments(), mask.opacity)),
    )
}

/// The layers of an adjustments JSON (`masks`), none if any is malformed.
/// Read through the resolved containers alone (not their local adjustments
/// or the photo's sections). Only the owned rasterization input copies
/// stroke arrays/payloads; resolving itself borrows them.
pub fn mask_definitions_from_json(js_adjustments: &serde_json::Value) -> Vec<MaskDefinition> {
    masks::resolve(StoredRef::new(js_adjustments))
        .layers
        .iter()
        .map(|m| MaskDefinition {
            id: m.id.to_owned(),
            name: m.name.to_owned(),
            visible: m.visible,
            invert: m.invert,
            opacity: m.opacity,
            adjustments: m.stored_adjustments().clone(),
            mask_version: m.mask_version,
            refine_edge: m.refine_edge,
            sub_masks: m
                .sub_masks
                .iter()
                .map(|s| crate::masks::SubMask {
                    id: s.id.to_owned(),
                    mask_type: s.mask_type.to_owned(),
                    visible: s.visible,
                    invert: s.invert,
                    opacity: s.opacity,
                    mode: s.mode,
                    parameters: s.parameters.clone(),
                })
                .collect(),
        })
        .collect()
}

/// [`get_all_adjustments_from_json`] with the layers already read by
/// [`mask_definitions_from_json`] (a preview reads them once for the masks
/// and the adjustments) and the recipe's `versions`, read once by the caller
/// (`rawtonic_export::normalize`, or `RecipeVersions::of` for the editor's
/// own recipes). Neither the mask stack nor the versions are read again.
pub fn get_all_adjustments_with_masks(
    js_adjustments: &serde_json::Value,
    is_raw: bool,
    tonemapper_override: Option<u32>,
    mask_definitions: &[MaskDefinition],
    versions: &RecipeVersions,
) -> PreparedAdjustments {
    debug_assert_eq!(
        *versions,
        RecipeVersions::of(js_adjustments, is_raw),
        "the versions passed are this recipe's"
    );
    let global = get_global_adjustments_resolved(
        js_adjustments,
        is_raw,
        tonemapper_override,
        &rawtonic_recipe::normalize(StoredRef::new(js_adjustments), is_raw),
        versions,
    );
    get_all_adjustments_with_locals(
        js_adjustments,
        global,
        versions,
        mask_definitions
            .iter()
            .filter(|mask| mask.produces_bitmap())
            .take(MAX_MASKS)
            .map(|mask| {
                (
                    rawtonic_recipe::masks::resolve_local(StoredRef::new(&mask.adjustments)),
                    mask.opacity,
                )
            }),
    )
}

fn get_all_adjustments_with_locals<'a>(
    js_adjustments: &Value,
    mut global: GlobalAdjustments,
    versions: &RecipeVersions,
    // Each layer's local adjustments and its opacity (0 … 100).
    local_adjustments: impl Iterator<Item = (rawtonic_recipe::masks::LocalAdjustments<'a>, f32)>,
) -> PreparedAdjustments {
    let (depth_key, relight_surface) = crate::relight::prepare_depth(js_adjustments);
    let ([pattern_low, pattern_high], relight_patterns) =
        crate::relight::prepare_patterns(js_adjustments);
    global.relight_depth = [depth_key[0], depth_key[1], pattern_low, pattern_high];

    // The inherited Exposure slider applies 1/0.8 EV per unit. With the
    // Standard base look one unit is one stop, as in Capture One and
    // Lightroom (notes: reference/tone-controls.md); Classic and AgX edits keep
    // the inherited scale.
    let exposure_scale = if global.tonemapper_mode == tonemapper_mode_of("standard") {
        SCALES.exposure
    } else {
        1.0
    };
    global.exposure *= exposure_scale;
    let curve_table = global_curve_table(js_adjustments);
    if curve_table.is_some() {
        global.region_curve_active[1] = 1;
    }
    let mut mask_adjustments = [MaskAdjustments::default(); MAX_MASKS];
    let mut mask_count = 0;
    let mut layer_opacity = [1.0f32; MAX_MASKS];

    for (i, (local, opacity)) in local_adjustments.enumerate() {
        layer_opacity[i] = if opacity.is_finite() {
            (opacity / 100.0).clamp(0.0, 1.0)
        } else {
            1.0
        };
        mask_adjustments[i] = get_mask_adjustments(
            &local,
            global.tonemapper_mode,
            versions.render,
            versions.color_grading,
        );
        // A layer's Structure follows the photo's Structure travel.
        mask_adjustments[i].structure =
            versions.structure.amount(local.structure.get()) as f32 / SCALES.structure;
        // A layer's Whites and Shadows follow the photo's travel.
        mask_adjustments[i].whites =
            versions.tone.whites_amount(local.whites.get()) as f32 / SCALES.whites;
        mask_adjustments[i].shadows =
            versions.tone.shadows_amount(local.shadows.get()) as f32 / SCALES.shadows;
        // A layer's Blacks follow the photo's Blacks travel.
        if blacks_set_the_black_point(&global) {
            mask_adjustments[i].blacks =
                versions.tone.blacks_amount(local.blacks.get()) as f32 / SCALES.blacks;
        }
        mask_adjustments[i].exposure *= exposure_scale;
        mask_count += 1;
    }

    PreparedAdjustments {
        relight_surface,
        relight_patterns,
        whole_blur_radius: versions.render.whole_blur_radius(),
        specialized_export: versions.render.specialized_export(),
        detail_pass_export: versions.render.detail_pass_export(),
        curve_table,
        lut_file_stage: versions.lut.file_stage(),
        color_noise_measurement: None,
        photo_placement: None,
        flare_samples: None,
        region_frame: None,
        drag_effects: DragEffects::default(),
        layer_opacity: Some(std::sync::Arc::new(layer_opacity)),
        uniforms: Box::new(AllAdjustments {
            global,
            mask_adjustments,
            mask_count,
            tile_offset_x: 0,
            tile_offset_y: 0,
            mask_atlas_cols: 1,
            render_region: [0; 4],
            detail_cache: [0; 4],
            source_window: [0; 4],
            whites_blacks: [0.0; 4],
            highlights_shadows: [0.0; 4],
            whites_blacks_table: Default::default(),
        }),
    }
}

/// A heap copy of `uniforms`, made without a copy on the stack: the block is
/// about 250 KB, too large for render frames (gap G74).
pub fn boxed_uniforms(uniforms: &AllAdjustments) -> Box<AllAdjustments> {
    let mut boxed: Box<AllAdjustments> = bytemuck::allocation::zeroed_box();
    *boxed = *uniforms;
    boxed
}

#[inline(always)]
fn rgb_to_yc_only(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let cb = -0.168736 * r - 0.331264 * g + 0.5 * b;
    let cr = 0.5 * r - 0.418688 * g - 0.081312 * b;
    (y, cb, cr)
}

#[inline(always)]
fn yc_to_rgb(y: f32, cb: f32, cr: f32) -> (f32, f32, f32) {
    let r = y + 1.402 * cr;
    let g = y - 0.344136 * cb - 0.714136 * cr;
    let b = y + 1.772 * cb;
    (r, g, b)
}

/// Rows of luma/chroma context the filters read around an output row: chroma
/// noise reduction samples rows -5..=+3 and the detail pass a 5-row box blur.
const ENHANCE_ROWS_ABOVE: usize = 5;
const ENHANCE_ROWS_BELOW: usize = 3;
/// Output rows per band. Bands bound the YCbCr and blur scratch to a few MB
/// instead of 16 bytes per pixel of the whole image (about 800 MB at 50 MP).
const ENHANCE_BAND_ROWS: usize = 256;

/// Chroma noise reduction and gentle detail enhancement after demosaicing.
/// Every output row reads YCbCr of the original pixels in a small row window,
/// so the image is processed in bands: each band's window is converted before
/// its rows are overwritten, keeping the rows above from the previous window.
/// The arithmetic and summation order per pixel are those of the full-frame
/// version, so results are bit-identical.
pub fn remove_raw_artifacts_and_enhance(
    image: &mut DynamicImage,
    color_nr_inv_sigma: f32,
    sharpening_amount: f32,
) {
    // Consume owned RGB input so RAW cleanup does not keep a full duplicate.
    let mut buffer = std::mem::take(image).into_rgb32f();
    let w = buffer.width() as usize;
    let h = buffer.height() as usize;
    if w == 0 || h == 0 || (color_nr_inv_sigma <= 0.0 && sharpening_amount <= 0.0) {
        *image = DynamicImage::ImageRgb32F(buffer);
        return;
    }

    let row_len = w * 3;
    let window_capacity = ENHANCE_ROWS_ABOVE + ENHANCE_BAND_ROWS + ENHANCE_ROWS_BELOW;
    let mut window = vec![0.0f32; window_capacity.min(h) * row_len];
    let mut blur = vec![0.0f32; (ENHANCE_BAND_ROWS + 4).min(h) * w];
    // Global rows [window_start, window_end) currently held in `window`.
    let (mut window_start, mut window_end) = (0usize, 0usize);

    let raw = buffer.as_mut();
    let mut band_start = 0;
    while band_start < h {
        let band_end = (band_start + ENHANCE_BAND_ROWS).min(h);
        let new_start = band_start.saturating_sub(ENHANCE_ROWS_ABOVE);
        let new_end = (band_end + ENHANCE_ROWS_BELOW).min(h);

        // Rows above this band were already overwritten; reuse their original
        // YCbCr from the previous window, then convert the rest from pixels
        // that no earlier band has written.
        let kept_end = window_end.min(new_end);
        if new_start < kept_end {
            window.copy_within(
                (new_start - window_start) * row_len..(kept_end - window_start) * row_len,
                0,
            );
        }
        let converted_from = kept_end.max(new_start);
        window[(converted_from - new_start) * row_len..(new_end - new_start) * row_len]
            .par_chunks_mut(3)
            .zip(raw[converted_from * row_len..new_end * row_len].par_chunks(3))
            .for_each(|(dest, pixel)| {
                let (y, cb, cr) = rgb_to_yc_only(pixel[0], pixel[1], pixel[2]);
                dest[0] = y;
                dest[1] = cb;
                dest[2] = cr;
            });
        window_start = new_start;
        window_end = new_end;
        let ycbcr = &window[..(new_end - new_start) * row_len];
        // Index of global row `row`, column `x`, channel 0 within the window.
        let at = |row: usize, x: usize| ((row - window_start) * w + x) * 3;

        let band = &mut raw[band_start * row_len..band_end * row_len];
        if color_nr_inv_sigma > 0.0 {
            enhance_chroma_rows(band, band_start, ycbcr, at, w, h, color_nr_inv_sigma);
        }
        if sharpening_amount > 0.0 {
            // The detail pass blurs luma horizontally over rows y-2..=y+2.
            let blur_start = band_start.saturating_sub(2);
            let blur_end = (band_end + 2).min(h);
            blur[..(blur_end - blur_start) * w]
                .par_chunks_mut(w)
                .enumerate()
                .for_each(|(offset, row)| {
                    let y = blur_start + offset;
                    for (x, value) in row.iter_mut().enumerate() {
                        let mut sum = 0.0;
                        let mut count = 0;
                        for kx in -2i32..=2 {
                            let sx = (x as i32 + kx).clamp(0, (w as i32) - 1) as usize;
                            sum += ycbcr[at(y, sx)];
                            count += 1;
                        }
                        *value = sum / count as f32;
                    }
                });
            let blur_at = |row: usize, x: usize| (row - blur_start) * w + x;
            enhance_detail_rows(
                band,
                band_start,
                ycbcr,
                at,
                &blur,
                blur_at,
                w,
                h,
                sharpening_amount,
            );
        }
        band_start = band_end;
    }

    *image = DynamicImage::ImageRgb32F(buffer);
}

#[allow(clippy::too_many_arguments)]
fn enhance_chroma_rows(
    band: &mut [f32],
    band_start: usize,
    ycbcr: &[f32],
    at: impl Fn(usize, usize) -> usize + Sync,
    w: usize,
    h: usize,
    base_inv_sigma: f32,
) {
    const OFFSETS: [isize; 3] = [-5, -1, 3];
    const OFFSET_SQUARES: [f32; 3] = [25.0, 1.0, 9.0];
    const LANES: usize = 4;
    band.par_chunks_mut(w * 3)
        .enumerate()
        .for_each(|(offset, row)| {
            let y = band_start + offset;
            let h_isize = h as isize;
            let w_isize = w as isize;
            let y_isize = y as isize;
            // All nine taps inside the image: rows y-5..=y+3, columns x-5..=x+3.
            let interior_row = y >= 5 && y + 3 < h;

            let mut x = 0;
            while x < w {
                if interior_row && x >= 5 && x + LANES + 3 <= w {
                    // Four neighbouring pixels at once; every lane runs the
                    // scalar operations below in the same order, so the
                    // output is identical, but the divisions vectorise.
                    let center_idx = at(y, x);
                    let rows: [usize; 3] = OFFSETS.map(|ky| at((y_isize + ky) as usize, x));
                    let cy: [f32; LANES] = std::array::from_fn(|l| ycbcr[center_idx + 3 * l]);
                    let mut cb_sum = [0.0f32; LANES];
                    let mut cr_sum = [0.0f32; LANES];
                    let mut w_sum = [0.0f32; LANES];
                    for (ki, &row_idx) in rows.iter().enumerate() {
                        let ky_sq_div_50 = OFFSET_SQUARES[ki] * 0.02;
                        for (kj, &kx) in OFFSETS.iter().enumerate() {
                            let spatial_penalty = OFFSET_SQUARES[kj] * 0.02 + ky_sq_div_50;
                            let base = (row_idx as isize + 3 * kx) as usize;
                            for l in 0..LANES {
                                let neighbor_idx = base + 3 * l;
                                let y_diff = (cy[l] - ycbcr[neighbor_idx]).abs();
                                let val = y_diff * base_inv_sigma;
                                let weight = 1.0 / (1.0 + val * val + spatial_penalty);
                                cb_sum[l] += ycbcr[neighbor_idx + 1] * weight;
                                cr_sum[l] += ycbcr[neighbor_idx + 2] * weight;
                                w_sum[l] += weight;
                            }
                        }
                    }
                    for l in 0..LANES {
                        let idx = center_idx + 3 * l;
                        let rgb = chroma_result(
                            cy[l],
                            ycbcr[idx + 1],
                            ycbcr[idx + 2],
                            cb_sum[l],
                            cr_sum[l],
                            w_sum[l],
                        );
                        row[(x + l) * 3..(x + l) * 3 + 3].copy_from_slice(&rgb);
                    }
                    x += LANES;
                    continue;
                }

                let center_idx = at(y, x);

                let cy = ycbcr[center_idx];
                let ccb = ycbcr[center_idx + 1];
                let ccr = ycbcr[center_idx + 2];

                let mut cb_sum = 0.0;
                let mut cr_sum = 0.0;
                let mut w_sum = 0.0;

                for (ki, &ky) in OFFSETS.iter().enumerate() {
                    let sy = y_isize + ky;
                    if sy < 0 || sy >= h_isize {
                        continue;
                    }
                    let ky_sq_div_50 = OFFSET_SQUARES[ki] * 0.02;

                    for (kj, &kx) in OFFSETS.iter().enumerate() {
                        let sx = (x as isize) + kx;
                        if sx < 0 || sx >= w_isize {
                            continue;
                        }

                        let neighbor_idx = at(sy as usize, sx as usize);

                        let neighbor_y = ycbcr[neighbor_idx];
                        let y_diff = (cy - neighbor_y).abs();

                        let val = y_diff * base_inv_sigma;
                        let spatial_penalty = OFFSET_SQUARES[kj] * 0.02 + ky_sq_div_50;

                        let weight = 1.0 / (1.0 + val * val + spatial_penalty);

                        cb_sum += ycbcr[neighbor_idx + 1] * weight;
                        cr_sum += ycbcr[neighbor_idx + 2] * weight;
                        w_sum += weight;
                    }
                }

                let rgb = chroma_result(cy, ccb, ccr, cb_sum, cr_sum, w_sum);
                row[x * 3..x * 3 + 3].copy_from_slice(&rgb);
                x += 1;
            }
        });
}

/// Filtered chroma (never more saturated than the original) back to RGB.
#[inline(always)]
fn chroma_result(cy: f32, ccb: f32, ccr: f32, cb_sum: f32, cr_sum: f32, w_sum: f32) -> [f32; 3] {
    let (out_cb, out_cr) = if w_sum > 1e-4 {
        let inv_w_sum = 1.0 / w_sum;
        let filtered_cb = cb_sum * inv_w_sum;
        let filtered_cr = cr_sum * inv_w_sum;

        let orig_mag_sq = ccb * ccb + ccr * ccr;
        let filt_mag_sq = filtered_cb * filtered_cb + filtered_cr * filtered_cr;

        if filt_mag_sq > orig_mag_sq && orig_mag_sq > 1e-12 {
            let scale = (orig_mag_sq / filt_mag_sq).sqrt();
            (filtered_cb * scale, filtered_cr * scale)
        } else {
            (filtered_cb, filtered_cr)
        }
    } else {
        (ccb, ccr)
    };

    let (r, g, b) = yc_to_rgb(cy, out_cb, out_cr);
    // Colours beyond sRGB keep the ProPhoto gamut.
    rawtonic_rawdecode::gamut::floor_to_prophoto([r, g, b])
}

#[allow(clippy::too_many_arguments)]
fn enhance_detail_rows(
    band: &mut [f32],
    band_start: usize,
    ycbcr: &[f32],
    at: impl Fn(usize, usize) -> usize + Sync,
    blur: &[f32],
    blur_at: impl Fn(usize, usize) -> usize + Sync,
    w: usize,
    h: usize,
    amount: f32,
) {
    let radius = 2i32;
    band.par_chunks_mut(w * 3)
        .enumerate()
        .for_each(|(offset, rgb_row)| {
            let y = band_start + offset;
            for x in 0..w {
                let mut blur_sum = 0.0;
                let mut count = 0;
                for ky in -radius..=radius {
                    let sy = (y as i32 + ky).clamp(0, (h as i32) - 1) as usize;
                    blur_sum += blur[blur_at(sy, x)];
                    count += 1;
                }
                let blurred_val = blur_sum / count as f32;

                let original_luma = ycbcr[at(y, x)];

                let detail = original_luma - blurred_val;

                let edge_strength = detail.abs();
                let adaptive_amount = if edge_strength > 0.1 {
                    amount * 0.3
                } else {
                    amount
                };
                let boost = detail * adaptive_amount;

                let r_idx = x * 3;
                let g_idx = r_idx + 1;
                let b_idx = r_idx + 2;

                let r = rgb_row[r_idx];
                let g = rgb_row[g_idx];
                let b = rgb_row[b_idx];

                let new_r = r + boost;
                let new_g = g + boost;
                let new_b = b + boost;

                let max_val = new_r.max(new_g).max(new_b);
                let min_val = new_r.min(new_g).min(new_b);

                let scale = if max_val > 1.0 || min_val < 0.0 {
                    if max_val > 1.0 && min_val < 0.0 {
                        0.0
                    } else if max_val > 1.0 {
                        (1.0 - r.max(g).max(b)) / boost.max(0.001)
                    } else {
                        r.min(g).min(b) / (-boost).max(0.001)
                    }
                } else {
                    1.0
                };

                let safe_boost = boost * scale.clamp(0.0, 1.0);

                // Negative channels are colours beyond sRGB.
                rgb_row[r_idx] = r + safe_boost;
                rgb_row[g_idx] = g + safe_boost;
                rgb_row[b_idx] = b + safe_boost;
            }
        });
}

/// The former full-frame implementation, kept as the exact test reference.
#[cfg(test)]
fn reference_remove_raw_artifacts_and_enhance(
    image: &mut DynamicImage,
    color_nr_inv_sigma: f32,
    sharpening_amount: f32,
) {
    // Consume owned RGB input so RAW cleanup does not keep a full duplicate.
    let mut buffer = std::mem::take(image).into_rgb32f();
    let w = buffer.width() as usize;
    let h = buffer.height() as usize;

    let mut ycbcr_buffer = vec![0.0f32; w * h * 3];

    let src = buffer.as_raw();

    ycbcr_buffer
        .par_chunks_mut(3)
        .zip(src.par_chunks(3))
        .for_each(|(dest, pixel)| {
            let (y, cb, cr) = rgb_to_yc_only(pixel[0], pixel[1], pixel[2]);
            dest[0] = y;
            dest[1] = cb;
            dest[2] = cr;
        });

    if color_nr_inv_sigma > 0.0 {
        let base_inv_sigma = color_nr_inv_sigma;
        const OFFSETS: [isize; 3] = [-5, -1, 3];
        const OFFSET_SQUARES: [f32; 3] = [25.0, 1.0, 9.0];

        buffer
            .par_chunks_mut(w * 3)
            .enumerate()
            .for_each(|(y, row)| {
                let row_offset = y * w;
                let h_isize = h as isize;
                let w_isize = w as isize;
                let y_isize = y as isize;

                for x in 0..w {
                    let center_idx = (row_offset + x) * 3;

                    let cy = ycbcr_buffer[center_idx];
                    let ccb = ycbcr_buffer[center_idx + 1];
                    let ccr = ycbcr_buffer[center_idx + 2];

                    let mut cb_sum = 0.0;
                    let mut cr_sum = 0.0;
                    let mut w_sum = 0.0;

                    for (ki, &ky) in OFFSETS.iter().enumerate() {
                        let sy = y_isize + ky;
                        if sy < 0 || sy >= h_isize {
                            continue;
                        }

                        let neighbor_row_idx = (sy as usize) * w;
                        let ky_sq_div_50 = OFFSET_SQUARES[ki] * 0.02;

                        for (kj, &kx) in OFFSETS.iter().enumerate() {
                            let sx = (x as isize) + kx;
                            if sx < 0 || sx >= w_isize {
                                continue;
                            }

                            let neighbor_idx = (neighbor_row_idx + sx as usize) * 3;

                            let neighbor_y = ycbcr_buffer[neighbor_idx];
                            let y_diff = (cy - neighbor_y).abs();

                            let val = y_diff * base_inv_sigma;
                            let spatial_penalty = OFFSET_SQUARES[kj] * 0.02 + ky_sq_div_50;

                            let weight = 1.0 / (1.0 + val * val + spatial_penalty);

                            cb_sum += ycbcr_buffer[neighbor_idx + 1] * weight;
                            cr_sum += ycbcr_buffer[neighbor_idx + 2] * weight;
                            w_sum += weight;
                        }
                    }

                    let (out_cb, out_cr) = if w_sum > 1e-4 {
                        let inv_w_sum = 1.0 / w_sum;
                        let filtered_cb = cb_sum * inv_w_sum;
                        let filtered_cr = cr_sum * inv_w_sum;

                        let orig_mag_sq = ccb * ccb + ccr * ccr;
                        let filt_mag_sq = filtered_cb * filtered_cb + filtered_cr * filtered_cr;

                        if filt_mag_sq > orig_mag_sq && orig_mag_sq > 1e-12 {
                            let scale = (orig_mag_sq / filt_mag_sq).sqrt();
                            (filtered_cb * scale, filtered_cr * scale)
                        } else {
                            (filtered_cb, filtered_cr)
                        }
                    } else {
                        (ccb, ccr)
                    };

                    let (r, g, b) = yc_to_rgb(cy, out_cb, out_cr);

                    let o = x * 3;
                    let [r, g, b] = rawtonic_rawdecode::gamut::floor_to_prophoto([r, g, b]);
                    row[o] = r;
                    row[o + 1] = g;
                    row[o + 2] = b;
                }
            });
    }

    if sharpening_amount > 0.0 {
        reference_gentle_detail_enhance(&mut buffer, &ycbcr_buffer, sharpening_amount);
    }

    *image = DynamicImage::ImageRgb32F(buffer);
}

#[cfg(test)]
fn reference_gentle_detail_enhance(
    buffer: &mut image::ImageBuffer<image::Rgb<f32>, Vec<f32>>,
    ycbcr_source: &[f32],
    amount: f32,
) {
    let w = buffer.width() as usize;
    let h = buffer.height() as usize;

    let mut temp_blur = vec![0.0; w * h];
    let radius = 2i32;

    temp_blur
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            let row_offset = y * w;
            for (x, row_val) in row.iter_mut().enumerate() {
                let mut sum = 0.0;
                let mut count = 0;
                for kx in -radius..=radius {
                    let sx = (x as i32 + kx).clamp(0, (w as i32) - 1) as usize;
                    sum += ycbcr_source[(row_offset + sx) * 3];
                    count += 1;
                }
                *row_val = sum / count as f32;
            }
        });

    let output = buffer.as_mut();

    output
        .par_chunks_mut(w * 3)
        .enumerate()
        .for_each(|(y, rgb_row)| {
            for x in 0..w {
                let mut blur_sum = 0.0;
                let mut count = 0;
                for ky in -radius..=radius {
                    let sy = (y as i32 + ky).clamp(0, (h as i32) - 1) as usize;
                    blur_sum += temp_blur[sy * w + x];
                    count += 1;
                }
                let blurred_val = blur_sum / count as f32;

                let original_luma = ycbcr_source[(y * w + x) * 3];

                let detail = original_luma - blurred_val;

                let edge_strength = detail.abs();
                let adaptive_amount = if edge_strength > 0.1 {
                    amount * 0.3
                } else {
                    amount
                };
                let boost = detail * adaptive_amount;

                let r_idx = x * 3;
                let g_idx = r_idx + 1;
                let b_idx = r_idx + 2;

                let r = rgb_row[r_idx];
                let g = rgb_row[g_idx];
                let b = rgb_row[b_idx];

                let new_r = r + boost;
                let new_g = g + boost;
                let new_b = b + boost;

                let max_val = new_r.max(new_g).max(new_b);
                let min_val = new_r.min(new_g).min(new_b);

                let scale = if max_val > 1.0 || min_val < 0.0 {
                    if max_val > 1.0 && min_val < 0.0 {
                        0.0
                    } else if max_val > 1.0 {
                        (1.0 - r.max(g).max(b)) / boost.max(0.001)
                    } else {
                        r.min(g).min(b) / (-boost).max(0.001)
                    }
                } else {
                    1.0
                };

                let safe_boost = boost * scale.clamp(0.0, 1.0);

                rgb_row[r_idx] = r + safe_boost;
                rgb_row[g_idx] = g + safe_boost;
                rgb_row[b_idx] = b + safe_boost;
            }
        });
}

pub fn perform_auto_analysis(image: &DynamicImage) -> AutoAdjustmentResults {
    const ANALYSIS_MAX_DIM: u32 = 1024;

    const LUMA_R: f32 = 0.2126;
    const LUMA_G: f32 = 0.7152;
    const LUMA_B: f32 = 0.0722;

    const EXPOSURE_MIDPOINT: f64 = 128.0;
    const EXPOSURE_SCALE: f64 = 0.125;
    const WHITE_POINT_HARD_LIMIT: usize = 245;
    const HIGHLIGHT_LUMA_THRESHOLD: usize = 240;
    const CLIPPED_LUMA_THRESHOLD: usize = 250;
    const HIGHLIGHT_PERCENT_THRESHOLD: f64 = 0.02;
    const CLIPPED_PERCENT_THRESHOLD: f64 = 0.005;
    const EXPOSURE_CEILING: f64 = 250.0;

    const TARGET_RANGE: f64 = 220.0;
    const CONTRAST_SCALE: f64 = 10.0;
    const HIGHLIGHT_CONTRAST_REDUCE: f64 = 0.5;

    const SHADOW_LUMA_MAX: usize = 32;
    const SHADOW_PERCENT_THRESHOLD: f64 = 0.05;
    const SHADOW_BOOST_SCALE: f64 = 40.0;
    const SHADOW_MAX: f64 = 50.0;
    const HIGHLIGHT_BOOST_SCALE: f64 = 120.0;
    const HIGHLIGHT_MAX: f64 = 70.0;

    const VIBRANCY_SAT_THRESHOLD: f32 = 0.2;
    const VIBRANCY_SCALE: f64 = 120.0;

    const DEHAZE_RANGE_THRESHOLD: f64 = 120.0;
    const DEHAZE_SAT_THRESHOLD: f32 = 0.15;
    const DEHAZE_SCALE: f64 = 35.0;
    const CLARITY_RANGE_THRESHOLD: f64 = 180.0;
    const CLARITY_SCALE: f64 = 50.0;

    const VIGNETTE_CENTER_LOW: f32 = 0.25;
    const VIGNETTE_CENTER_HIGH: f32 = 0.75;

    const VIGNETTE_SCALE: f64 = 100.0;
    const VIGNETTE_CENTRE_DIFF_THRESHOLD: f32 = 0.05;
    const CENTRE_SCALE: f64 = 100.0;
    const CENTRE_MAX: f64 = 60.0;

    const MID_GRAY: f64 = 128.0;
    const BLACKS_SCALE: f64 = 0.5;
    const WHITES_SCALE: f64 = 0.2;
    const EXPOSURE_OUTPUT_SCALE: f64 = 20.0;
    const BRIGHTNESS_SCALE: f64 = 0.007;

    let analysis_preview = downscale_f32_image(image, ANALYSIS_MAX_DIM, ANALYSIS_MAX_DIM);
    let rgb_image = analysis_preview.to_rgb8();
    let total_pixels = (rgb_image.width() * rgb_image.height()) as f64;

    let (width, height) = rgb_image.dimensions();
    let cx0 = (width as f32 * VIGNETTE_CENTER_LOW) as u32;
    let cx1 = (width as f32 * VIGNETTE_CENTER_HIGH) as u32;
    let cy0 = (height as f32 * VIGNETTE_CENTER_LOW) as u32;
    let cy1 = (height as f32 * VIGNETTE_CENTER_HIGH) as u32;

    let mut luma_hist = vec![0u32; 256];
    let mut mean_saturation = 0.0f32;
    let mut center_sum = 0.0f32;
    let mut edge_sum = 0.0f32;
    let mut center_n = 0u32;
    let mut edge_n = 0u32;

    for (x, y, pixel) in rgb_image.enumerate_pixels() {
        let r = pixel[0] as f32;
        let g = pixel[1] as f32;
        let b = pixel[2] as f32;

        let luma_f = LUMA_R * r + LUMA_G * g + LUMA_B * b;
        luma_hist[(luma_f.round() as usize).min(255)] += 1;

        let r_n = r / 255.0;
        let g_n = g / 255.0;
        let b_n = b / 255.0;
        let max_c = r_n.max(g_n).max(b_n);
        let min_c = r_n.min(g_n).min(b_n);
        if max_c > 0.0 {
            let s = (max_c - min_c) / max_c;
            mean_saturation += s;
        }

        let luma_norm = luma_f / 255.0;
        if x >= cx0 && x < cx1 && y >= cy0 && y < cy1 {
            center_sum += luma_norm;
            center_n += 1;
        } else {
            edge_sum += luma_norm;
            edge_n += 1;
        }
    }

    mean_saturation /= total_pixels as f32;

    let percentile = |hist: &Vec<u32>, p: f64| -> usize {
        let target = (total_pixels * p) as u32;
        let mut cumulative = 0u32;
        for (i, &v) in hist.iter().enumerate() {
            cumulative += v;
            if cumulative >= target {
                return i;
            }
        }
        255
    };

    let p1 = percentile(&luma_hist, 0.01);
    let p50 = percentile(&luma_hist, 0.50);
    let p99 = percentile(&luma_hist, 0.99);

    let black_point = p1;
    let white_point = p99;
    let range = (white_point as f64 - black_point as f64).max(1.0);

    let highlight_percent =
        luma_hist[HIGHLIGHT_LUMA_THRESHOLD..256].iter().sum::<u32>() as f64 / total_pixels;
    let clipped_percent =
        luma_hist[CLIPPED_LUMA_THRESHOLD..256].iter().sum::<u32>() as f64 / total_pixels;

    let mut exposure = (EXPOSURE_MIDPOINT - p50 as f64) * EXPOSURE_SCALE;

    if white_point > WHITE_POINT_HARD_LIMIT
        || highlight_percent > HIGHLIGHT_PERCENT_THRESHOLD
        || clipped_percent > CLIPPED_PERCENT_THRESHOLD
    {
        exposure = exposure.min(0.0);
    }

    if white_point as f64 + exposure > EXPOSURE_CEILING {
        exposure = EXPOSURE_CEILING - white_point as f64;
    }

    let mut contrast = 0.0f64;
    if range < TARGET_RANGE {
        contrast = ((TARGET_RANGE / range) - 1.0) * CONTRAST_SCALE;
    }
    if highlight_percent > HIGHLIGHT_PERCENT_THRESHOLD {
        contrast *= HIGHLIGHT_CONTRAST_REDUCE;
    }

    let shadow_percent = luma_hist[0..SHADOW_LUMA_MAX].iter().sum::<u32>() as f64 / total_pixels;

    let mut shadows = 0.0f64;
    if shadow_percent > SHADOW_PERCENT_THRESHOLD {
        shadows = (shadow_percent * SHADOW_BOOST_SCALE).min(SHADOW_MAX);
    }

    let mut highlights = 0.0f64;
    if highlight_percent > HIGHLIGHT_PERCENT_THRESHOLD {
        highlights = -(highlight_percent * HIGHLIGHT_BOOST_SCALE).min(HIGHLIGHT_MAX);
    }

    let mut vibrancy = 0.0f64;
    if mean_saturation < VIBRANCY_SAT_THRESHOLD {
        vibrancy = (VIBRANCY_SAT_THRESHOLD - mean_saturation) as f64 * VIBRANCY_SCALE;
    }

    let mut dehaze = 0.0f64;
    if range < DEHAZE_RANGE_THRESHOLD && mean_saturation < DEHAZE_SAT_THRESHOLD {
        dehaze = (1.0 - range / DEHAZE_RANGE_THRESHOLD) * DEHAZE_SCALE;
    }

    let mut clarity = 0.0f64;
    if range < CLARITY_RANGE_THRESHOLD {
        clarity = (1.0 - range / CLARITY_RANGE_THRESHOLD) * CLARITY_SCALE;
    }

    let mut vignette_amount = 0.0f64;
    let mut centre = 0.0f64;

    if center_n > 0 && edge_n > 0 {
        let c_avg = center_sum / center_n as f32;
        let e_avg = edge_sum / edge_n as f32;

        if e_avg < c_avg {
            let diff = c_avg - e_avg;
            vignette_amount = -(diff as f64 * VIGNETTE_SCALE);

            if diff > VIGNETTE_CENTRE_DIFF_THRESHOLD {
                centre = (diff as f64 * CENTRE_SCALE).min(CENTRE_MAX);
            }
        }
    }

    let mut adjusted_luma_hist = vec![0u32; 256];
    for pixel in rgb_image.pixels() {
        let r = pixel[0] as f64;
        let g = pixel[1] as f64;
        let b = pixel[2] as f64;
        let mut luma = LUMA_R as f64 * r + LUMA_G as f64 * g + LUMA_B as f64 * b;
        luma += exposure;
        luma = (luma - MID_GRAY) * (1.0 + contrast / 100.0) + MID_GRAY;
        adjusted_luma_hist[luma.clamp(0.0, 255.0).round() as usize] += 1;
    }

    let adj_p1 = percentile(&adjusted_luma_hist, 0.01);
    let adj_p50 = percentile(&adjusted_luma_hist, 0.50);
    let adj_p99 = percentile(&adjusted_luma_hist, 0.99);
    let blacks: f64 = -(adj_p1 as f64 * BLACKS_SCALE);
    let whites: f64 = (adj_p99 as f64 - 255.0) * WHITES_SCALE;
    let brightness: f64 = (MID_GRAY - adj_p50 as f64) * BRIGHTNESS_SCALE;

    AutoAdjustmentResults {
        exposure: (exposure / EXPOSURE_OUTPUT_SCALE).clamp(-5.0, 5.0),
        brightness: brightness.clamp(-5.0, 5.0),
        contrast: contrast.clamp(-100.0, 100.0),
        highlights: highlights.clamp(-100.0, 100.0),
        shadows: shadows.clamp(-100.0, 100.0),
        vibrancy: vibrancy.clamp(-100.0, 100.0),
        vignette_amount: vignette_amount.clamp(-100.0, 100.0),
        temperature: 0.0,
        tint: 0.0,
        dehaze: dehaze.clamp(-100.0, 100.0),
        clarity: clarity.clamp(-100.0, 100.0),
        centre: centre.clamp(-100.0, 100.0),
        whites: whites.clamp(-100.0, 100.0),
        blacks: blacks.clamp(-100.0, 100.0),
        black_point: 0.0,
    }
}

pub fn auto_results_to_json(results: &AutoAdjustmentResults) -> serde_json::Value {
    json!({
        tone::EXPOSURE.name(): results.exposure,
        tone::BRIGHTNESS.name(): results.brightness,
        tone::CONTRAST.name(): results.contrast,
        tone::HIGHLIGHTS.name(): results.highlights,
        tone::SHADOWS.name(): results.shadows,
        rawtonic_recipe::color::VIBRANCE.name(): results.vibrancy,
        effects::VIGNETTE_AMOUNT.name(): results.vignette_amount,
        rawtonic_recipe::detail::CLARITY.name(): results.clarity,
        tone::CENTRE.name(): results.centre,

        rawtonic_recipe::detail::DEHAZE.name(): results.dehaze,
        "sectionVisibility": {
            "basic": true,
            "color": true,
            "effects": true
        },
        tone::WHITES.name(): results.whites,
        tone::BLACKS.name(): results.blacks
    })
}

/// The recipe key naming the grain a recipe was made with.
pub const GRAIN_VERSION_KEY: &str = effects::GRAIN_VERSION.name();
/// The newest grain: 2 (2026-10-23) is version 1's gradient noise, structures,
/// strength and tone masks with an integer hash on an exactly computed
/// lattice, so the grain pattern is the same on every GPU (version 1's float
/// hash turned one-ulp differences between GPUs into a different pattern on
/// about 90 % of the pixels); statistically the same grain (notes:
/// reference/grain.md "Portable grain"). 3 (2026-10-26) is film grain:
/// Boolean-model grains per dye layer in the negative's density, printed
/// through a logistic print response (film_grain.rs, shader
/// `apply_film_grain`); structures do not apply to it, `grainColor` sets the
/// dye layers' independence. 4 (2026-11-23) is the same film grain with
/// each density level's fluctuation made symmetric (as many dark as bright
/// grains, no lone bright specks) and the shadows' grain raised towards the
/// midtones' (`film_grain::symmetric_grain_tile`, shader
/// `film_shadow_weight`). Recipes without the key keep version 1.
pub const GRAIN_VERSION: u64 = 4;

/// The recipe's grain version, 1 when missing, never newer than this
/// renderer knows.
pub fn grain_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::GrainVersion::of(adjustments).get()
}

/// The recipe key naming the Structure travel it was made with.
pub const STRUCTURE_VERSION_KEY: &str = "structureVersion";
/// The newest Structure travel: 2 (2026-11-08) maps the slider so its
/// strength per unit follows Camera Raw's Texture (task ATF7: at equal fine
/// detail gain, version 1's ±50 already went beyond Camera Raw's ±100; its
/// +50 / +100 / −50 / −100 reached what version 1 does at about +18 / +29 /
/// −25 / −41, median of 24 calibration photos, 17.7 / 28.0 / −24.4 / −39.6
/// on the 24 held-out ones; notes: benchmark-results/atf7-slider-travel-2026-11-08).
/// The filter itself is unchanged. 3 (2026-11-09) measures the fine band in
/// log luminance against an edge-aware base: the small blur at the pixel and
/// on a ring of eight points around it, each weighted by how close its
/// level is to the pixel's own (Gaussian over `STRUCTURE3_RANGE` EV in the
/// shader), so a strong edge no longer pulls the base of its other side
/// (dark rims beside bright edges when raising, a lifted dark side when
/// lowering; task ATF9, notes: benchmark-results/atf9-clarity-texture-halo-2026-11-09).
/// 4 (2026-12-11) uses a fixed-in-pixels two-scale edge-aware band-pass
/// (fine 7 × 7 σ 1.23 px + medium σ 17 px level fields, evaluated at the
/// post-detail luminance with floor 2^−11): a fixed pixel scale across image
/// sizes and closer to Camera Raw's Texture frequency response, not equal to
/// it (4 px probe, +100: detail gain 1.48× vs Camera Raw 1.71×; −100: 0.59×
/// vs 0.39×); halos at strong edges are weaker, not gone (probe at +100: a
/// 5 EV edge keeps a +0.02 EV halo, a 2 EV edge about 0.09 EV), and small
/// dark spots do not clip to black (task TEX1, notes:
/// benchmark-results/tex1-2026-12-11). Its amounts follow version 2's travel
/// directly (`structure_amount_v4`). Recipes without the key keep version 1.
pub const STRUCTURE_VERSION: u64 = 4;
/// The Structure version from which the slider follows Camera Raw's travel.
pub const STRUCTURE_TRAVEL_VERSION: u64 = 2;
/// The Structure version whose fine band is measured against an edge-aware
/// base (shader `apply_structure_v3`).
pub const STRUCTURE_EDGE_AWARE_VERSION: u64 = 3;
/// The Structure version whose band is a fixed-in-pixels two-scale level-field
/// high-pass (shader `apply_structure_v4`).
pub const STRUCTURE_MULTI_SCALE_VERSION: u64 = 4;
/// Structure version 3's amount per unit of version 2's, raising and
/// lowering: the edge-aware base takes less out of strong edges, so the
/// same fine-detail gain as Camera Raw's Texture needs more amount (median
/// over 24 calibration frames of the factor that reaches Camera Raw's f01
/// gain at ±50 / ±100: 1.35 / 1.36 raising, 1.42 / 1.40 lowering).
pub const STRUCTURE3_RAISE: f64 = 1.35;
pub const STRUCTURE3_LOWER: f64 = 1.41;

/// Structure version 1: the slider value is the amount.
pub fn structure_amount_v1(value: f64) -> f64 {
    value
}

/// Structure version 2: per side a quadratic through 0 and the measured
/// points (+50 → 18.6, +100 → 29.5; −50 → −25.25, −100 → −41), rising
/// over the whole range (slope 0.14 / 0.22 at the ends).
pub fn structure_amount_v2(value: f64) -> f64 {
    let v = value.clamp(-100.0, 100.0);
    let (a, b) = if v >= 0.0 {
        (0.45, -0.00155)
    } else {
        (0.6, -0.0019)
    };
    v.signum() * (a * v.abs() + b * v * v)
}

/// Structure version 3: version 2's travel scaled for the edge-aware base
/// (`STRUCTURE3_RAISE`, `STRUCTURE3_LOWER`).
pub fn structure_amount_v3(value: f64) -> f64 {
    let amount = structure_amount_v2(value);
    amount
        * if amount >= 0.0 {
            STRUCTURE3_RAISE
        } else {
            STRUCTURE3_LOWER
        }
}

/// The recipe key naming the Dehaze response it was made with.
pub const DEHAZE_VERSION_KEY: &str = "dehazeVersion";
/// The newest Dehaze: 2 (2026-11-10) lowers as Camera Raw's negative Dehaze
/// does, a veil: the tones rise towards white with the blacks (version 1
/// spared them), local contrast keeps falling to −100 (about half; version
/// 1 lost no more below −50) and chroma fades. On the slider atlas version
/// 1's −100 lost as much local contrast as Camera Raw's −48 with twice its
/// lift (task ATF1). Fitted on 24 of the atlas's 48 frames; the other 24
/// were looked at during model selection (one objective was tightened after
/// their first check), so they are not an independent validation, and on
/// them −100 still misses the atlas's amber bound in one tone band (median
/// 2.5 L*; notes: benchmark-results/atf1-dehaze-negative-2026-11-10,
/// parity-gaps/G06-presence.md). Raising Dehaze is the same in both.
/// 3 (2026-11-12) adapts to the photo's airlight (`airlight.rs`, measured
/// once on the decode): lowering veils towards a level from it (below white
/// on frames without near-white areas, darkening tones above it) instead of
/// lifting towards white, and raising fades its darkening relative to it
/// (task DHZ3, notes: benchmark-results/dhz3-dehaze-airlight-2026-11-12).
/// 4 (2026-11-29) measures the local band and the regional haze against the
/// surroundings' clipped offsets from the pixel's level (the level fields of
/// Clarity version 5) instead of a plain blur, which reached across strong
/// edges: a dark halo beside clipped white, rims on narrow bars (task DHH1,
/// notes: benchmark-results/dhh1-2026-11-29).
/// 5 (2026-11-30) gives raised Dehaze's colour boost to colours of little
/// chroma at 0.6 of its strength (saturated ones keep all of it): the full
/// boost turned warm-lit near-neutral walls mustard or olive (task DHCAST1,
/// notes: benchmark-results/dhcast1-2026-11-30); and refits raised Dehaze's
/// darkening to Camera Raw's tone bands: version 4 darkened the light half
/// 3.5–8 L* more at +50 / +100, which squeezed the steps between tones
/// (same-value medium-scale travel on 24 held-out atlas frames +0.04 /
/// +0.07; task DHZ3, notes: benchmark-results/dhz3-2026-11-30). Lowering is
/// version 4's; colours whose brightest channel is near white keep version
/// 4's darkening and colour boost (with Clarity +50 the photo gate's
/// clipping stays within budget).
/// 6 (2026-12-06) adds Clarity and Dehaze's interaction: where both are
/// raised (Clarity version 5, a RAW under the Camera Raw look), a per-pixel
/// tone curve by the pixel's L* darkens L* 10–60 as Camera
/// Raw's combination does, which is more than its two parts (shader
/// `apply_clarity_dehaze_v6`; tasks CLDH2/CLDH3, notes:
/// benchmark-results/cldh3-2026-12-06). Measured only at Clarity +50 with
/// Dehaze +50; other amounts follow an assumed scaling. Either alone renders
/// as version 5.
/// Recipes without the key keep version 1.
pub const DEHAZE_VERSION: u64 = 6;

/// The recipe key naming the Clarity response it was made with.
pub const CLARITY_VERSION_KEY: &str = "clarityVersion";
/// The newest Clarity: 2 (2026-10-24) measures a pixel's medium-scale band in
/// log luminance against a base taken from the large blur at the pixel and at
/// sixteen points around it (plus the small blur), each weighted by how close
/// its level is to the pixel's own, so a narrow bright edge pulls the base of
/// its darker surroundings up less: per unit of texture gain the dark halo
/// 1–6 px beside slats, frames and branches is 19–68 % of version 1's on six
/// held-out photos (about half on a synthetic stripe); farther out it shrinks
/// less (notes: parity-gaps/G06-presence.md "Clarity halos"). 3 (2026-11-09)
/// spaces the rings twice as far, narrows the level range to 0.12 EV and adds
/// a ring of eight small-blur samples (shader `clarity3_base`): beside a
/// strong edge every nearby large-blur sample leans to the other side, so
/// version 2 still left a light halo on the bright side of dark edges
/// (slider atlas: +0.9 L* over Camera Raw at +100); the small blur a few
/// pixels away on the pixel's own side does not lean (task ATF9, notes:
/// benchmark-results/atf9-clarity-texture-halo-2026-11-09).
/// 4 (2026-11-27) takes the base's large-scale mean log luminance from a
/// grid of F × F-pixel blocks (4 × 4 on 24–60 MP photos, smaller on
/// previews) interpolated bilinearly instead of the full-resolution large
/// blur (gpu crate `clarity_base`): version 3's response, measured as
/// −37 % JPEG / −21 % TIFF 16 export wall time of a 37-RAW CLI batch with
/// Clarity +15 on an M5 Pro (task CLR4, notes:
/// benchmark-results/clr4-2026-11-27).
/// 5 (2026-11-29) measures the band against the pixel's level plus its
/// surroundings' offsets from that level, each offset softly clipped
/// (±0.5 EV) and faded out across steps of more than about 1.2 EV before it
/// is blurred (level fields on version 4's grid, gpu crate `clarity_base`;
/// σ three times the large blur's, the scale Camera Raw's Clarity acts at),
/// amounts × 0.95: version 3/4 measured a structure narrower than its rings
/// (a lit post against a dark room) against the dark, so it brightened by
/// up to 24 L* at +50, wholly or in noisy bands along its edges (VAUD1 F1;
/// task CLRIM1, notes: benchmark-results/clrim1-2026-11-29).
/// Recipes without the key keep version 1.
pub const CLARITY_VERSION: u64 = 5;

/// The recipe's Clarity version, 1 when missing, never newer than this
/// renderer knows.
pub fn clarity_version(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::ClarityVersion::of(adjustments).get()
}

/// The recipe key naming the Temperature slider's response.
pub const TEMPERATURE_VERSION_KEY: &str = "temperatureVersion";
/// The newest Temperature: 2 (2026-11-08) couples brightness and the
/// green–magenta axis to the slider as Capture One's and Camera Raw's white
/// balance do (they apply it to the camera's channels before the tone curve):
/// warming brightens (+0.34 EV at +100) and adds magenta, cooling darkens
/// (−0.12 EV at −100), and +100 reaches the references' warmest setting
/// (about −150 mired from as shot) instead of a third beyond it; −100 is
/// unchanged (about +300 mired). Fitted on half of the slider atlas' 48
/// frames (notes: benchmark-results/atl-slider-atlas-2026-11-08,
/// parity-gaps/G01-base-profiles.md). Recipes without the key keep version 1
/// (luminance kept). Tint has its own key (`TINT_VERSION_KEY`), so a
/// Temperature-only preset or paste never changes how the Tint renders.
pub const TEMPERATURE_VERSION: u64 = 2;

/// The recipe key naming which Tint response it was made with.
pub const TINT_VERSION_KEY: &str = "tintVersion";
/// The newest Tint: 2 (2026-11-08) gets Camera Raw's travel: ±100 reaches
/// its ±150 (×1.55 towards green, ×1.9 towards magenta; version 1 reached
/// −94 / +77; notes: benchmark-results/atf7-slider-travel-2026-11-08) and
/// brightens towards magenta as both references do (+0.23 EV at +100).
/// Recipes without the key keep version 1.
pub const TINT_VERSION: u64 = 2;

/// The recipe key naming the Vibrance response it was made with.
pub const VIBRANCE_VERSION_KEY: &str = "vibranceVersion";
/// The newest Vibrance: 2 (2026-11-08) scales Oklab chroma at constant hue
/// and luminance (Rec. 709 Y), weighted by hue and chroma as Camera Raw's
/// Vibrance is: raising favours blues, purples and cyans over reds, oranges
/// and skin and spares saturated colours; lowering cuts saturated colours
/// less than muted ones. Fitted on half of the slider atlas's 48 frames,
/// held out on the other half (notes: parity-gaps/G06-presence.md
/// "Vibrance"); 3 (2026-11-29) stops raising softly at the working gamut
/// (ProPhoto) instead of running past it, where dark saturated blues turned
/// near-white at one mixing level and their noise grew ×16 (ARTG1-VIB; notes:
/// benchmark-results/vib1-2026-11-29). Recipes without the key keep version 1.
pub const VIBRANCE_VERSION: u64 = 3;

/// The recipe key naming which tone-slider response it was made with.
pub const TONE_VERSION_KEY: &str = "toneVersion";
/// The newest tone-slider response: 2 (2026-10-16) lets Shadows above +50
/// lift the quarter-tones further, at +100 as far as Camera Raw's and close
/// to Capture One's, and refits lowering Highlights (moderate values like
/// both editors, the same display levels on every camera, −100 at least
/// Camera Raw's reach; notes: reference/highlight-recovery-gfx.md, G05);
/// 3 (2026-10-25) lets lowered Highlights adapt to the image key, reaching
/// further in dark frames (night scenes, lamps, candles; notes: G05);
/// 4 (2026-11-01) lets it lower less on frames of bright key (snow,
/// overcast or bright skies, white rooms), where Camera Raw's lowers broad
/// bright areas 0.2–0.7 times as far (notes: G05,
/// benchmark-results/hl-highlights-2026-11-01);
/// 5 (2026-11-02) keeps the detail of lowered bright areas (cloud and wall
/// structure) as Camera Raw and Capture One do, through a wider local base
/// (notes: G05, benchmark-results/hlc-c1-highlights-2026-11-02);
/// 6 (2026-11-03) keeps the local contrast of shadows lifted by raised
/// Shadows through a wider base for its level (notes: G05,
/// benchmark-results/hls-shadow-detail-2026-11-03);
/// 7 (2026-11-03) lowers Highlights on night frames between Capture One's
/// and Camera Raw's reach instead of beyond both: version 3's dark-frame
/// shift is capped by the frame's 90th percentile and median (notes: G05,
/// benchmark-results/hln-night-highlights-2026-11-03);
/// 8 (2026-11-03) lets raised Whites set the white point: it keeps 15 % of
/// the midtone lift of the tables measured on a Lightroom ramp and stretches
/// the display luminance's top so that it reaches white, where version 7
/// lifted L* 40–70 by up to 19 and squeezed the brightest tones into the
/// roll-off (notes: G02, benchmark-results/wh-whites-2026-11-03);
/// 9 (2026-11-03) lowers Blacks with a black point on the display L*
/// (a shift with slope 1 in the darks, faded out by L* 30, under a soft toe)
/// instead of Lightroom's scene gain, which darkened up to L* 40 and lost
/// the darks' texture (notes: G02, benchmark-results/blk-blacks-2026-11-03);
/// 10 (2026-11-03) lowers Whites at an edge-aware local base level and
/// passes the pixel's offset from it through, so bright areas keep their
/// texture as in Capture One (notes: G02,
/// benchmark-results/whb-whites-ring-2026-11-03);
/// 11 (2026-11-07) gives the RAW look's white a tail: above ramped 1.4 the
/// highlight roll-off approaches white as a power of the level instead of
/// reaching it at ≈ 2.03 and clipping, and bright near-neutral colours
/// converge on white above that level, so the RAW's top EVs keep their
/// gradation (a negative scan pushed +2.5 EV rendered them as flat tones);
/// levels below 1.4 render as with 10 (notes: G02,
/// benchmark-results/r23b-white-rolloff-2026-11-07);
/// 12 (2026-11-08) lets lowered Whites reach only the bright tones, as
/// Capture One's White does: version 10's gain is weighted by the base
/// level's display lightness (0 below L* 40, rising to white), where 10
/// darkened L* 60 by about 5 at −100 (notes: G02,
/// benchmark-results/g02w-whites-minus-2026-11-08);
/// 13 (2026-11-08) lets raised Shadows lift the midtones less and drops
/// version 6's texture boost: at the same lifted shadow level as Capture
/// One's Shadow, 12 lifted L* 40–60 by 4 L* more and raised the shadows'
/// texture 20–30 % more, which read as flat and over-sharpened (notes: G02,
/// benchmark-results/shd2-shadows-shape-2026-11-08);
/// 14 (2026-11-08) makes lowered Highlights' local base edge-aware in log
/// luminance too: with only version 5's wide linear range, a dark surround
/// pulled the base of the bright side's pixels down and the detail lift
/// left a light rim at strong edges, 1.0 L* above Camera Raw's at −100
/// (notes: G02, benchmark-results/atf6-highlights-halo-2026-11-08);
/// 15 (2026-11-08) lowers the Camera Raw look's Contrast pivot: at the same
/// global contrast, 14 left L* 30–40 2.9 / 3.5 darker than Camera Raw /
/// Capture One at +100 and lifted L* 40–50 1.6 / 2.1 more than either at
/// −100 (notes: G02, benchmark-results/atf5-contrast-2026-11-08);
/// 16 (2026-11-08) lets lowered Blacks reach into the midtones as Capture
/// One's Black does: version 9's black point changed only L* < 30, so at
/// the same darkening of the darkest tenth L* 20–30 stayed 5–9 L* lighter
/// than both reference editors and the steep fade raised the shadows' fine
/// detail 1.2–1.3 × (theirs 0.8–0.9 ×) (notes: G02,
/// benchmark-results/atf2-blacks-reach-2026-11-08).
/// 17 (2026-11-08) moves raised Whites at the reference editors' pace: in
/// version 16 Whites +50 brightened the brightest tenth as much as Capture
/// One's White +23 (Camera Raw's +26), so the first half of the slider did
/// little; the slider now maps +50 to version 16's +74 and +100 to +100
/// (`whites_amount_v17`; notes: benchmark-results/atf7-slider-travel-2026-11-08).
/// 18 (2026-11-11) moves lowered Blacks at Capture One's pace on the RAW
/// look: version 16's −100 darkened L* 10–30 only 9 / 7 L* where Capture
/// One's Black −100 darkens them 14 / 15 (Camera Raw 15 / 23, crushing a
/// quarter of the photo), and its second half did little (L* 20–30 −5.7 at
/// −50, −7.1 at −100). The slider keeps version 16 up to −50, reaches
/// version 16's −100 at −72 and a twice as deep black point at −100
/// (`blacks_amount_v18`; notes: benchmark-results/blt-blacks-travel-2026-11-11).
/// 19 (2026-11-16) leaves no light rim beside strong edges at raised
/// Shadows: its wide level no longer falls below the tonal blur's mean log
/// luminance, so the bright side of an edge is not lifted as shadows (0.94
/// L* rim at +100 against Camera Raw's 0.36–0.43; notes:
/// benchmark-results/shrim-shadows-rim-2026-11-16).
/// 20 (2026-11-18) does not lift light tones among thin dark detail at
/// raised Shadows: a pixel above its level loses 0.4 EV of the level's lift
/// for each EV it lies above about L* 57, is not taken beyond about L* 87
/// by that lift and never gets less than its own luminance's, so the gaps
/// between dark strokes stay as they are (+9.8 L* between 5 px strokes at
/// +100, where Camera Raw and Capture One lift them < 0.1 L*) and a
/// brighter pixel in the same surroundings is never rendered darker
/// (notes: benchmark-results/shg1-2026-11-18, shg2-2026-11-20).
/// 21 (2026-11-22) moves raised Shadows at Camera Raw's pace: version 20's
/// +50 lifted the darkest quarter 4.0 L* where Camera Raw's Shadows +50
/// lifts it 5.7 (median, slider atlas), while +100 already matched (14.4
/// against 14.3); the slider now maps +25 / +50 / +75 to version 20's
/// +35.4 / +61 / +83 and keeps +100 (`shadows_amount_v21`; notes:
/// benchmark-results/shg4-2026-11-22).
/// 22 (2026-11-22) leaves less of a light rim beside strong edges at
/// lowered Whites: a pixel's offset above its edge-aware base counts at
/// most about 0.25 EV (a smooth cap), so the bright side of an edge
/// darkens nearly as a broad bright area does instead of keeping the
/// dark side's level (slider atlas, Whites −100 at equal effect: light rim
/// above Camera Raw's 0.72 → 0.45 L* on all 48 frames, 0.69 → 0.39 on the
/// held-out half; bright detail still between Camera Raw's and Capture
/// One's; notes:
/// benchmark-results/whl2-2026-11-22).
/// 23 (2026-11-24) adds a per-pixel anchor term to raised Shadows' and
/// lowered Highlights' gain: besides the lift or pull its smooth level
/// gives, a pixel's own luminance takes back part of the lift below about
/// L* 25 (Shadows) or of the pull above about L* 50 (Highlights), and the
/// level's share is a tenth stronger, so the reach stays as it was while
/// deep shadows and bright texture (clouds) keep more of their local
/// contrast (measured on the slider atlas's detail bands at 2000 px; full
/// resolution not measured with this shader; slider atlas, 24 held-out
/// frames at equal
/// effect: shadow detail at Shadows +100 0.13 below the better editor →
/// 0.07, within the floor of Camera Raw's; bright detail at Highlights −100
/// 0.10 below Capture One's → 0.04; no halo, noise or tone band outside the
/// floors; raising Shadows renders no pixel darker than Shadows 0 does,
/// and the Highlights anchor brightens no flat tone (version 14's restored
/// texture peaks are lifted as before);
/// notes: benchmark-results/hsb1-2026-11-24).
/// 24 (2026-11-29) keeps lowered Highlights from drawing a rim inside lit
/// shapes on a dark ground: where several of the local base's samples lie
/// more than 1.5–2.5 EV from the pixel (a strong edge), the pull is taken
/// over a small base instead of the ring, so a stroke's fall-off towards
/// its edge is no longer read as detail and amplified (Exposure +2,
/// Highlights −100 on lit lettering: the band inside the letters 11 → 5 L*
/// deep, Capture One's 5; synthetic lit strokes: rim 5.1 → 0.1 L*; slider
/// atlas Highlights −50 / −100 green in every family; notes:
/// benchmark-results/hlh1-2026-11-28).
/// 25 (2026-11-29) keeps raised Blacks and lowered Whites from drawing a
/// line beside strong edges: where samples around the pixel lie more than
/// 1.25–2.5 EV from it, their level is read from the pixel's own side, so
/// the far side of the edge no longer pulls it (artefact gate: Blacks +100
/// beside clipped white 5.6 → 0.1 L*, Whites −100 inside a white bar 2.6 →
/// 0.9 L*; slider atlas Blacks +100 tone and halo amber → green; notes:
/// benchmark-results/shbw1-2026-11-29).
/// 26 (2026-12-07) lifts raised Shadows less after lowered Exposure:
/// Shadows' share of the tone gain is raised to the power
/// clamp(2^(1.3 · Exposure), 0.25, 1) for Exposure below 0, as Camera Raw's
/// lift at one display level falls with negative Exposure (90 photo-gate
/// photos at Exposure −1, held-out half: Shadows +100 median dE00 8.0 → 3.1;
/// notes: benchmark-results/shrc-2026-12-06).
/// 27 (2026-12-10) reads raised Shadows' level with the pixel's surroundings
/// in view (their histogram, blur sigma 30 px per 1080 px of the short
/// side): the fine level moved by the surroundings' offsets from it (up to
/// about half an EV, none across steps of more than about 2 EV), and inside
/// a dark area not above the same reading at the pixel's own level, where
/// Camera Raw lifts the area up to its edge too (beside light 4 to 5.5 EV
/// above the pixel and below the clip; user decision 2026-12-10: Camera
/// Raw's rendering counts). There the dark band beside the edge of a dark
/// figure against a light ground falls to a quarter (2.4 → 0.6 L* at +100 on
/// the reported photo), and tones near each other keep more of their
/// contrast (notes: benchmark-results/shc1-2026-12-10).
/// 28 (2026-12-10) brings raised Shadows closer to Camera Raw in the deepest
/// tones and across the shadows: adds a deep-shadow toe lift above +50 (taken
/// as the union with Blacks' toe so Blacks + does not double-count it),
/// softens the mid-shadow reach and midtone cut above +50, adapts to the
/// frame's median luminance alongside p90 and range (also below the black
/// point), and drops version 27's step and near-clip bounds on the dark-area
/// level so dark subjects lift cleanly up to their edge even beside light
/// near the clip (notes: benchmark-results/shc2-2026-12-10).
/// 29 (2026-12-19) gives the RAW look's raised Whites and lowered Blacks
/// one image-adaptive per-channel model after the tone map, Whites before
/// Blacks, that lifts a channel the other sliders already brightened less
/// (`whites_blacks`; notes: benchmark-results/whites1cn3-2026-12-19).
/// 30 (2026-12-19) corrects the RAW look's lowered Highlights and raised
/// Shadows towards Camera Raw: Highlights pull less where raised Exposure
/// brightened the photo, and a luminance gain by the pixel's tone before
/// the tone stage takes back Shadows' excess lift in the dark midtones,
/// lets Highlights reach into the midtones and makes the two combine
/// sub-additively (`highlights_shadows`; notes:
/// benchmark-results/hlsh1-2026-12-19).
/// New edits record it; recipes without the key keep version 1, the
/// response they were made with.
pub const TONE_VERSION: u64 = 30;

/// Whites up to tone version 16: the slider value is the amount.
pub fn whites_amount_v1(value: f64) -> f64 {
    value
}

/// Whites from tone version 17: lowered Whites as before; raised Whites
/// through a monotone cubic (Hermite) through (0, 0), (50, 74), (100, 100)
/// with slopes 1.96, 0.77, 0.26, so the slider has no kink and no dead end.
/// +50 → 74 is the median over 24 calibration photos of the version-16
/// Whites that brightens the brightest tenth as Capture One's White +50
/// does (Camera Raw's Whites +50: 74.9); at +100 version 16 already sits at
/// both references' +100.
pub fn whites_amount_v17(value: f64) -> f64 {
    if value <= 0.0 {
        return value;
    }
    let v = value.min(100.0);
    let (x0, y0, m0, y1, m1) = if v <= 50.0 {
        (0.0, 0.0, 1.96, 74.0, 0.77)
    } else {
        (50.0, 74.0, 0.77, 100.0, 0.26)
    };
    let h = 50.0;
    let t = (v - x0) / h;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0
        + (t3 - 2.0 * t2 + t) * h * m0
        + (-2.0 * t3 + 3.0 * t2) * y1
        + (t3 - t2) * h * m1
}

/// The version-17 Whites slider value that renders `amount` (the inverse of
/// [`whites_amount_v17`], a monotone bijection of 0..=100; lowered Whites
/// unchanged), to 1e-9 of a slider step.
pub fn whites_value_v17(amount: f64) -> f64 {
    if amount <= 0.0 {
        return amount;
    }
    let target = amount.min(100.0);
    let (mut lo, mut hi) = (0.0, 100.0);
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        if whites_amount_v17(mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    // A slider value copied back onto its own response comes back exactly.
    let value = 0.5 * (lo + hi);
    let rounded = (value * 1e6).round() / 1e6;
    if (whites_amount_v17(rounded) - target).abs() <= 1e-9 {
        rounded
    } else {
        value
    }
}

/// Shadows from tone version 21: lowered Shadows as before; raised Shadows
/// through a monotone cubic (Hermite) through (0, 0), (25, 35.4),
/// (50, 61), (75, 83), (100, 100) with the slopes of a monotone fit (1.61,
/// 1.19, 0.95, 0.77, 0.58), so the slider has no kink and keeps version
/// 20's +100. The knots are the version-20 Shadows whose lift of the
/// darkest quarter (median over 24 of the slider atlas's 48 frames, the
/// even rows of its sources) equals Camera Raw's Shadows +25 / +50 / +75;
/// on the other 24 frames they land at 1.08 / 1.00 / 1.04 times Camera
/// Raw's lift (notes: benchmark-results/shg4-2026-11-22).
pub fn shadows_amount_v21(value: f64) -> f64 {
    const KNOTS: [(f64, f64, f64); 5] = [
        (0.0, 0.0, 1.61),
        (25.0, 35.4, 1.19),
        (50.0, 61.0, 0.95),
        (75.0, 83.0, 0.77),
        (100.0, 100.0, 0.58),
    ];
    if value <= 0.0 {
        return value;
    }
    let v = value.min(100.0);
    let i = ((v / 25.0) as usize).min(3);
    let ((x0, y0, m0), (x1, y1, m1)) = (KNOTS[i], KNOTS[i + 1]);
    let h = x1 - x0;
    let t = (v - x0) / h;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0
        + (t3 - 2.0 * t2 + t) * h * m0
        + (-2.0 * t3 + 3.0 * t2) * y1
        + (t3 - t2) * h * m1
}

/// The version-21 Shadows slider value that renders `amount` (the inverse of
/// [`shadows_amount_v21`], a monotone bijection of 0..=100; lowered Shadows
/// unchanged), to 1e-9 of a slider step.
pub fn shadows_value_v21(amount: f64) -> f64 {
    if amount <= 0.0 {
        return amount;
    }
    let target = amount.min(100.0);
    let (mut lo, mut hi) = (0.0, 100.0);
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        if shadows_amount_v21(mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    // A slider value copied back onto its own response comes back exactly.
    let value = 0.5 * (lo + hi);
    let rounded = (value * 1e6).round() / 1e6;
    if (shadows_amount_v21(rounded) - target).abs() <= 1e-9 {
        rounded
    } else {
        value
    }
}

/// Version 16's Blacks ease (`BLACKS_V16_EASE` in shader.wgsl): its slider
/// share of −100's change in L* is 1 − (1 − a)^ease at a = −Blacks / 100.
const BLACKS_V16_EASE: f64 = 2.32;

/// Blacks up to tone version 17 and above 0: the slider value is the amount.
/// From tone version 18 lowered Blacks on the RAW look take the amount
/// (version 16's slider value, beyond −100 the deeper black point of
/// `blacks_v18_black_point` in shader.wgsl, −200 at its end) along three
/// joined pieces of a = −value / 100: up to a = ½ version 16 itself (its −50
/// darkens the darkest tenth as Capture One's −50 does); then version 16's
/// share of −100's change continued along its tangent at ½ until it is
/// whole (a ≈ 0.716, Blacks −72 = version 16's −100); then linear to the
/// deeper black point at −100. The pieces join with the same pace of the
/// darkest tenth's change (median over the slider atlas's 48 frames:
/// −2.59 L* at −50, −3.25 at version 16's −100, −4.13 at −100 against
/// Capture One's −2.75 / −4.00), and version 16's slider values map onto
/// version 18's exactly (`blacks_value_v18`)
/// (notes: benchmark-results/blt-blacks-travel-2026-11-11).
pub fn blacks_amount_v18(value: f64) -> f64 {
    if value >= 0.0 {
        return value;
    }
    let a = (-value / 100.0).min(1.0);
    let half = 1.0 - 0.5_f64.powf(BLACKS_V16_EASE);
    let pace = BLACKS_V16_EASE * 0.5_f64.powf(BLACKS_V16_EASE - 1.0);
    let whole = 0.5 + (1.0 - half) / pace;
    let amount = if a <= 0.5 {
        a
    } else if a <= whole {
        let share = (half + pace * (a - 0.5)).min(1.0);
        1.0 - (1.0 - share).powf(1.0 / BLACKS_V16_EASE)
    } else {
        1.0 + (a - whole) / (1.0 - whole)
    };
    -100.0 * amount
}

/// The version-18 Blacks slider value that renders `amount` (the inverse of
/// [`blacks_amount_v18`], a monotone bijection of −200..=0; raised Blacks
/// unchanged; amounts beyond −200 end at −100), to 1e-9 of a slider step.
pub fn blacks_value_v18(amount: f64) -> f64 {
    if amount >= 0.0 {
        return amount;
    }
    let target = amount.max(-200.0);
    let (mut lo, mut hi) = (-100.0, 0.0);
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        if blacks_amount_v18(mid) > target {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    // A slider value copied back onto its own response comes back exactly.
    let value = 0.5 * (lo + hi);
    let rounded = (value * 1e6).round() / 1e6;
    if (blacks_amount_v18(rounded) - target).abs() <= 1e-9 {
        rounded
    } else {
        value
    }
}

/// Whether Blacks on a photo prepared as `global` (before its base look)
/// sets the RAW look's black point, the response whose travel version 18
/// changes: a RAW file with the Standard tone mapper (which its base look
/// turns into the Camera Raw look; `blacks_v9_active` in shader.wgsl).
fn blacks_set_the_black_point(global: &GlobalAdjustments) -> bool {
    global.is_raw_image == 1 && global.tonemapper_mode == tonemapper_mode_of("standard")
}

/// Translate stored sliders before editing or rendering. Leave never-edited
/// recipes alone: their emptiness triggers camera and Develop defaults.
/// The marker belongs to the in-memory edit, never the stored revision.
pub fn translate_tone(recipe: &mut serde_json::Value, is_raw: bool) {
    if is_new_recipe(recipe)
        || recipe
            .get(TONE_VERSION_KEY)
            .and_then(serde_json::Value::as_u64)
            == Some(TONE_VERSION)
    {
        return;
    }
    translate_style_history(recipe, is_raw);
    let black_point = blacks_set_black_point_of(recipe, is_raw);
    if let Some(map) = recipe.as_object_mut() {
        translate_sliders(map, black_point, false);
        if let Some(defaults) = map
            .get_mut("developDefaultsSettings")
            .and_then(serde_json::Value::as_object_mut)
            && defaults.contains_key(TONE_VERSION_KEY)
        {
            let standard = defaults
                .get("toneMapper")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("standard")
                == "standard";
            translate_sliders(defaults, is_raw && standard, false);
        }
    }
}

// A style is undone by matching its exact "to" values and restoring
// "from". Translate both sides and the full-strength value, including
// the look before the style, so reverting never restores an obsolete key.
fn translate_style_history(recipe: &mut serde_json::Value, is_raw: bool) {
    let Some(changes) = recipe
        .pointer("/appliedStyle/changes")
        .and_then(serde_json::Value::as_array)
    else {
        return;
    };
    let mut translated = changes.clone();
    for side in ["from", "to", "full"] {
        let mut values = serde_json::json!({"toneVersion":recipe[TONE_VERSION_KEY],"toneMapper":recipe["toneMapper"]});
        for change in changes {
            if let Some([key]) = change["path"].as_array().map(Vec::as_slice)
                && let Some(key @ ("toneVersion" | "toneMapper" | "whites" | "blacks" | "shadows")) =
                    key.as_str()
                && let Some(value) = change.get(side).or_else(|| change.get("to"))
            {
                values[key] = value.clone();
            }
        }
        let black_point = blacks_set_black_point_of(&values, is_raw);
        translate_sliders(values.as_object_mut().unwrap(), black_point, false);
        for change in &mut translated {
            if let Some([key]) = change["path"].as_array().map(Vec::as_slice)
                && let Some(key @ ("whites" | "blacks" | "shadows")) = key.as_str()
                && change[side].is_number()
            {
                change[side] = values[key].clone();
            }
        }
    }
    translated.retain(|change| change["path"] != serde_json::json!([TONE_VERSION_KEY]));
    recipe["appliedStyle"]["changes"] = serde_json::Value::Array(translated);
}

fn translate_sliders(
    map: &mut serde_json::Map<String, serde_json::Value>,
    black_point: bool,
    portable: bool,
) {
    let version = map
        .get(TONE_VERSION_KEY)
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1);
    if version < 17 {
        express_slider(map, "whites", whites_value_v17);
    }
    if version < 18 && black_point {
        express_slider(map, "blacks", blacks_value_v18);
    }
    if version < 21 {
        express_slider(map, "shadows", shadows_value_v21);
    }
    if !portable || map.contains_key(TONE_VERSION_KEY) {
        map.insert(TONE_VERSION_KEY.into(), serde_json::json!(TONE_VERSION));
    }
}

/// Keyless portable Whites and Shadows are amounts. Keyed ones are
/// sliders. Portable Blacks are always amounts, handled after the paste
/// has chosen the look (express_pasted_blacks).
pub fn express_pasted_whites(pasted: &mut serde_json::Value, _destination: &serde_json::Value) {
    if let Some(map) = pasted.as_object_mut() {
        translate_sliders(map, false, true);
    }
}

/// A recipe whose own and layers' Shadows are amounts (version 20's slider
/// value, as carried settings and Capture One's translated Shadow hold them)
/// with them re-expressed as the slider values of its own tone version.
pub fn express_shadows_amounts(recipe: &mut serde_json::Value) {
    let tone = crate::recipe_versions::ToneVersion::of(recipe);
    if let Some(map) = recipe.as_object_mut() {
        express_slider(map, "shadows", |amount| tone.shadows_value(amount));
    }
}

/// Settings whose own and layers' Shadows are slider values of tone version
/// `tone` (another editor's preset, whose Shadows move at that version's
/// pace) with them as the amounts carried settings hold (version 20's slider
/// value). Applied to an edit of version 20 or later they render as that
/// slider value does at `tone`; older edits keep the amount and render it
/// with their own Shadows response.
pub fn shadows_as_amounts(settings: &mut serde_json::Value, tone: u64) {
    let tone =
        crate::recipe_versions::ToneVersion::of(&serde_json::json!({ TONE_VERSION_KEY: tone }));
    if let Some(map) = settings.as_object_mut() {
        express_slider(map, "shadows", |value| tone.shadows_amount(value));
    }
}

/// As [`shadows_as_amounts`] for Whites: settings whose own and layers'
/// Whites are slider values of tone version `tone` with them as the amounts
/// carried settings hold (version 16's slider value), so applied to an edit
/// of version 17 or later they render as that slider value does at `tone`.
pub fn whites_as_amounts(settings: &mut serde_json::Value, tone: u64) {
    let tone =
        crate::recipe_versions::ToneVersion::of(&serde_json::json!({ TONE_VERSION_KEY: tone }));
    if let Some(map) = settings.as_object_mut() {
        express_slider(map, "whites", |value| tone.whites_amount(value));
    }
}

/// `map`'s own and its layers' `slider` passed through `express`.
fn express_slider(
    map: &mut serde_json::Map<String, serde_json::Value>,
    slider: &str,
    express: impl Fn(f64) -> f64,
) {
    let apply = |value: &mut serde_json::Value| {
        if let Some(amount) = value.as_f64() {
            let expressed = express(amount);
            if expressed != amount {
                *value = serde_json::json!(expressed);
            }
        }
    };
    if let Some(value) = map.get_mut(slider) {
        apply(value);
    }
    if let Some(layers) = map.get_mut("masks").and_then(|m| m.as_array_mut()) {
        for layer in layers {
            if let Some(value) = layer.pointer_mut(&format!("/adjustments/{slider}")) {
                apply(value);
            }
        }
    }
}

/// Whether Blacks on a photograph with `recipe` (`is_raw`: a RAW file) sets
/// the RAW look's black point, the response whose travel tone version 18
/// changes: a RAW with the Standard tone mapper, which its base look turns
/// into the Camera Raw look (as [`blacks_set_the_black_point`] decides for
/// the renderer). Elsewhere (JPEG/TIFF, AgX, Classic) the Blacks slider value
/// is the amount at every version.
pub fn blacks_set_black_point_of(recipe: &serde_json::Value, is_raw: bool) -> bool {
    is_raw && recipe["toneMapper"].as_str().unwrap_or("standard") == "standard"
}

/// Carried settings' Blacks, the photo's and its layers', as the photograph
/// `destination` (`destination_is_raw`: a RAW file) renders them once they
/// are applied. Carried Blacks are always amounts, with or without a
/// `toneVersion` (the editor's `withPortableWhites`: version 16's slider
/// value, down to −200, where the source's Blacks set the RAW look's black
/// point; the slider value elsewhere; at versions before 18 the two are the
/// same, so earlier presets hold amounts already). They take the slider
/// value of the tone version the photograph then has (`pasted`'s own if it
/// names one, else the destination's) where its Blacks set the black point
/// (in the look it then has), else the amount itself, at most −100.
pub fn express_pasted_blacks(
    pasted: &mut serde_json::Value,
    destination: &serde_json::Value,
    destination_is_raw: bool,
) {
    let look = serde_json::json!({
        "toneMapper": pasted.get("toneMapper").or_else(|| destination.get("toneMapper"))
    });
    let black_point = blacks_set_black_point_of(&look, destination_is_raw);
    let Some(map) = pasted.as_object_mut() else {
        return;
    };
    express_slider(map, "blacks", |amount| {
        if black_point {
            blacks_value_v18(amount)
        } else {
            amount.max(-100.0)
        }
    });
}

/// The recipe's tone-slider version: `toneVersion`, 1 when missing, never
/// newer than this renderer knows.
pub fn tone_version_of(adjustments: &serde_json::Value) -> u64 {
    crate::recipe_versions::ToneVersion::of(adjustments).get()
}

/// Recipe `baseCurve` names as the shader's curve index. Unknown names use
/// the standard curve.
pub fn base_curve_index(name: Option<&str>) -> u32 {
    match name {
        Some("highContrast") => 1,
        Some("extraShadow") => 2,
        Some("linear") => 3,
        _ => 0,
    }
}

/// Auto adjust for one image: Capture One-like for RAWs rendered with the
/// Standard base look (new photographs), the inherited heuristics otherwise
/// (Classic and AgX edits, non-RAW files).
/// `render_version`: the recipe's (its baseline is part of what Auto predicts).
pub fn auto_adjustments_json(
    image: &DynamicImage,
    path: &str,
    is_raw: bool,
    tone_mapper: Option<&str>,
    base_curve: Option<&str>,
    render_version: u64,
) -> serde_json::Value {
    if is_raw && tone_mapper.is_none_or(|name| name == "standard") {
        let look = crate::baseline_exposure::base_look(path);
        crate::auto_adjust::standard_auto_to_json(&crate::auto_adjust::standard_auto_adjustments(
            image,
            look.baseline_for(render_version),
            crate::auto_adjust::DisplayCurve::for_look(&look, render_version),
            base_curve_index(base_curve),
        ))
    } else {
        auto_results_to_json(&perform_auto_analysis(image))
    }
}

#[cfg(test)]
mod warp_quad_tests {
    use super::*;

    /// Rows warped four pixels at a time are the per-pixel rows, bit for
    /// bit: lateral CA (constant and growing with the radius), distortion,
    /// vignetting, rotation into the border, negative channels kept or
    /// not, odd widths, and a region's source rows.
    #[test]
    fn four_pixel_rows_are_the_per_pixel_rows() {
        let (w, h) = (203u32, 141u32);
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let source: Vec<f32> = (0..w as usize * h as usize * 3)
            .map(|i| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let noise = (state >> 40) as f32 / (1u64 << 24) as f32;
                // Some negative (wide-gamut) channels and smooth areas.
                if i % 13 == 0 {
                    noise - 0.3
                } else if i % 3 == 0 {
                    (i % 97) as f32 / 97.0
                } else {
                    noise
                }
            })
            .collect();
        let base = GeometryParams {
            lens_dist_k1: -0.04,
            lens_dist_k2: 0.01,
            lens_distortion_amount: 1.0,
            tca_vr: 1.0015,
            tca_vb: 0.9988,
            vig_k1: -0.3,
            vig_k2: 0.05,
            lens_vignette_amount: 1.0,
            ..GeometryParams::default()
        };
        let cases = [
            base.clone(),
            GeometryParams {
                tca_vr2: 0.002,
                tca_vb2: -0.0015,
                keep_negative: true,
                ..base.clone()
            },
            GeometryParams {
                rotate: 7.0,
                keep_negative: true,
                ..base.clone()
            },
            GeometryParams {
                tca_vr: 1.03,
                tca_vb: 0.97,
                scale: 120.0,
                ..base.clone()
            },
            // Lensfun's poly3 lateral CA with its linear radius term.
            GeometryParams {
                tca_vr: 1.002,
                tca_vb: 0.999,
                tca_vr1: 0.0015,
                tca_vb1: -0.001,
                tca_vr2: 0.0005,
                keep_negative: true,
                ..base.clone()
            },
        ];
        // Each also with the f32 warp (`F32_WARP_RENDER_VERSION`).
        let cases = cases.iter().flat_map(|params| {
            [
                params.clone(),
                GeometryParams {
                    f32_warp: true,
                    ..params.clone()
                },
            ]
        });
        for (case, params) in cases.enumerate() {
            let kernel = WarpKernel::new(&params, w, h, None);
            assert!(kernel.has_tca, "case {case}");
            let whole = SourceRows::whole(&source, w, h);
            // A region's source: rows 30.. and columns 20.. of the frame.
            let (row0, col0, cols) = (30u32, 20u32, 150u32);
            let region_pixels: Vec<f32> = (row0..h)
                .flat_map(|y| {
                    let start = (y * w + col0) as usize * 3;
                    source[start..start + cols as usize * 3].to_vec()
                })
                .collect();
            let region = SourceRows {
                pixels: &region_pixels,
                width: w,
                height: h,
                row0,
                col0,
                cols,
            };
            for (source, rows, width) in [(&whole, 0..h, w), (&region, 60..h, 133)] {
                for y in rows {
                    let mut quad = vec![0.0f32; width as usize * 3];
                    let mut single = vec![0.0f32; width as usize * 3];
                    kernel.warp_row(source, y, 0, &mut quad);
                    kernel.warp_row_per_pixel(source, y, &mut single);
                    let bits = |row: &[f32]| row.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
                    assert_eq!(bits(&quad), bits(&single), "case {case} row {y}");
                }
            }
        }
    }

    /// The f32 warp (`renderVersion` 6) samples within a few thousandths of
    /// a pixel of the exact positions on frames of a 45 MP camera's size,
    /// for every lens model (polynomial, PTLens, uniform table, knot
    /// table), manual distortion and a perspective transform, where the f64
    /// warp along the row's running sum drifts by more than a pixel; its
    /// vignetting gain is within float rounding.
    #[test]
    fn the_f32_warp_samples_where_the_f64_warp_does() {
        let (w, h) = (8256u32, 5504u32);
        let table: Vec<f32> = (0..9)
            .map(|i| 1.0 - 0.004 * (i * i) as f32 / 64.0)
            .collect();
        let radii: Vec<f32> = (0..9).map(|i| (i as f32 / 8.0).sqrt()).collect();
        let base = GeometryParams {
            lens_distortion_amount: 1.0,
            lens_profile_exact: true,
            ..GeometryParams::default()
        };
        let cases = [
            GeometryParams {
                lens_dist_k1: -0.08,
                lens_dist_k2: 0.02,
                lens_dist_k3: -0.004,
                ..base.clone()
            },
            GeometryParams {
                lens_model: 1,
                lens_dist_k1: 0.012,
                lens_dist_k2: -0.03,
                lens_dist_k3: 0.01,
                ..base.clone()
            },
            GeometryParams {
                lens_model: 2,
                lens_table: table.clone(),
                lens_table_end: 1.0,
                ..base.clone()
            },
            GeometryParams {
                lens_model: 3,
                lens_table: table,
                lens_table_radii: radii,
                ..base.clone()
            },
            GeometryParams {
                distortion: -40.0,
                vertical: 20.0,
                rotate: 2.5,
                ..base.clone()
            },
            // A lensfun PTLens profile at its own scale, framed exactly.
            GeometryParams {
                lens_model: crate::lens_correction::MODEL_PTLENS_UNSCALED,
                lens_dist_k1: 0.012,
                lens_dist_k2: -0.03,
                lens_dist_k3: 0.01,
                lens_fill_exact: true,
                ..base.clone()
            },
        ];
        for (case, params) in cases.iter().enumerate() {
            let p = warp_f32_displacement(params, w, h, 13);
            eprintln!("case {case}: {p:?}");
            assert!(p.pixels > 200_000, "case {case}: {p:?}");
            // Within a few thousandths of a pixel of the exact positions.
            assert!(p.new.0 < 0.005 && p.new.1 < 0.0005, "case {case}: {p:?}");
        }
        // With a perspective the running sum drifts: 1.31 px, the f32 warp
        // 0.0024 px.
        let perspective = warp_f32_displacement(&cases[4], w, h, 13);
        assert!(perspective.old.0 > 0.5, "{perspective:?}");
        assert!(
            perspective.new.0 * 100.0 < perspective.old.0,
            "{perspective:?}"
        );
        let vignetting = GeometryParams {
            vig_k1: -0.4,
            vig_k2: 0.1,
            vig_k3: -0.02,
            lens_vignette_amount: 1.0,
            ..base
        };
        let [double, single] = [false, true].map(|f32_warp| {
            WarpKernel::new(
                &GeometryParams {
                    f32_warp,
                    ..vignetting.clone()
                },
                w,
                h,
                None,
            )
        });
        for (x, y) in [
            (0.0, 0.0),
            (1000.5, 4000.25),
            (4128.0, 2752.0),
            (8255.0, 5503.0),
        ] {
            let (mut a, mut b) = ([1.0f32; 3], [1.0f32; 3]);
            double.shade(x, y, &mut a);
            single.shade(x, y, &mut b);
            assert!(
                (a[0] - b[0]).abs() <= 4.0 * f32::EPSILON * a[0],
                "{a:?} {b:?}"
            );
        }
    }
}

#[cfg(test)]
mod raw_enhance_tests {
    use super::*;

    fn image(width: u32, height: u32, seed: u32) -> DynamicImage {
        let mut state = seed;
        DynamicImage::ImageRgb32F(image::ImageBuffer::from_fn(width, height, |_, _| {
            let mut next = || {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                // Values span shadows, highlights above 1.0 and exact zeros.
                match state % 11 {
                    0 => 0.0,
                    1 => 1.0 + (state % 1000) as f32 / 400.0,
                    _ => (state % 10_000) as f32 / 10_000.0,
                }
            };
            image::Rgb([next(), next(), next()])
        }))
    }

    #[test]
    fn banded_enhancement_matches_the_full_frame_version_bit_for_bit() {
        let mut checked = 0;
        for (width, height) in [
            (1, 1),
            (3, 7),
            (17, 255),
            (9, 256),
            (13, 257),
            (5, 520),
            (40, 600),
        ] {
            for (nr, sharpening) in [(0.0, 0.0), (8.0, 0.0), (0.0, 0.35), (8.0, 0.35), (2.5, 1.2)] {
                let source = image(width, height, width * 7919 + height);
                let mut banded = source.clone();
                remove_raw_artifacts_and_enhance(&mut banded, nr, sharpening);
                let mut reference = source;
                reference_remove_raw_artifacts_and_enhance(&mut reference, nr, sharpening);
                let (banded, reference) = (banded.into_rgb32f(), reference.into_rgb32f());
                assert!(
                    banded
                        .as_raw()
                        .iter()
                        .zip(reference.as_raw())
                        .all(|(a, b)| a.to_bits() == b.to_bits()),
                    "{width}x{height} nr={nr} sharpening={sharpening}"
                );
                checked += 1;
            }
        }
        println!("{checked} banded enhancement cases match bit for bit");
    }
}

#[cfg(test)]
mod spatial_transform_tests {
    use super::*;
    use image::ImageBuffer;

    fn chain(
        image: &DynamicImage,
        steps: u8,
        h: bool,
        v: bool,
        degrees: f32,
        crop: &Value,
    ) -> DynamicImage {
        let coarse = apply_coarse_rotation(image, steps);
        let flipped = apply_flip(coarse, h, v);
        let rotated = apply_rotation(flipped, degrees, false);
        apply_crop(rotated, crop).into_owned()
    }

    fn bits(image: &DynamicImage) -> Vec<u32> {
        match image {
            DynamicImage::ImageRgb32F(rgb) => rgb.as_raw().iter().map(|v| v.to_bits()).collect(),
            DynamicImage::ImageRgba32F(rgba) => rgba.as_raw().iter().map(|v| v.to_bits()).collect(),
            other => panic!("unexpected {:?}", other.color()),
        }
    }

    #[test]
    fn fused_spatial_transform_matches_the_step_by_step_chain_bit_for_bit() {
        let value =
            |x: u32, y: u32, c: u32| ((x * 37 + y * 101 + c * 13) % 211) as f32 / 53.0 - 1.25;
        let crops = [
            Value::Null,
            json!({"x": 0.0, "y": 0.0, "width": 10_000.0, "height": 10_000.0}),
            json!({"x": 1.0, "y": 2.0, "width": 7.0, "height": 5.0}),
            json!({"x": 2.5, "y": 0.49, "width": 3.5, "height": 100.0}),
            json!({"x": 0.0, "y": 1.0, "width": 1.0, "height": 1.0}),
            json!({"x": 50.0, "y": 0.0, "width": 4.0, "height": 4.0}),
            json!({"x": -3.0, "y": 1.0, "width": 0.4, "height": 2.0}),
            json!({"x": "bad"}),
        ];
        let angles = [0.0, 90.0, -3.5, 0.7, 45.0, 179.9, 360.0, -720.0, 12_345.6];
        let mut checked = 0;
        for (width, height) in [(1, 1), (2, 3), (17, 11), (40, 64)] {
            let images = [
                DynamicImage::ImageRgb32F(ImageBuffer::from_fn(width, height, |x, y| {
                    image::Rgb([value(x, y, 0), value(x, y, 1), value(x, y, 2)])
                })),
                DynamicImage::ImageRgba32F(ImageBuffer::from_fn(width, height, |x, y| {
                    image::Rgba([
                        value(x, y, 0),
                        value(x, y, 1),
                        value(x, y, 2),
                        value(x, y, 3),
                    ])
                })),
            ];
            for image in &images {
                for steps in 0..5 {
                    for (h, v) in [(false, false), (true, false), (false, true), (true, true)] {
                        for degrees in angles {
                            for crop in &crops {
                                let expected = chain(image, steps, h, v, degrees, crop);
                                let fused = fused_spatial_transform(
                                    image, steps, h, v, degrees, crop, false,
                                )
                                .expect("float images are supported");
                                let case = format!(
                                    "{width}x{height} {:?} steps {steps} flips {h}/{v} {degrees}° crop {crop}",
                                    image.color()
                                );
                                assert_eq!(fused.color(), expected.color(), "{case}");
                                assert_eq!(fused.dimensions(), expected.dimensions(), "{case}");
                                assert_eq!(bits(&fused), bits(&expected), "{case}");
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
        println!("{checked} fused spatial transforms match the chain");
    }

    #[test]
    fn fused_spatial_transform_leaves_integer_images_to_the_chain() {
        let image = DynamicImage::ImageRgb8(ImageBuffer::new(4, 4));
        assert!(
            fused_spatial_transform(&image, 1, true, false, 3.0, &Value::Null, false).is_none()
        );
    }
}

#[cfg(test)]
mod base_look_exposure_tests {
    use super::get_all_adjustments_from_json;
    use serde_json::json;

    #[test]
    fn standard_exposure_is_one_stop_per_unit_and_classic_keeps_its_scale() {
        let mask = json!({"id":"m","name":"M","visible":true,"invert":false,"opacity":100,
            "subMasks":[{"id":"s","type":"all","visible":true,"mode":"additive","parameters":{}}],
            "adjustments":{"exposure":-0.5}});
        let standard = get_all_adjustments_from_json(
            &json!({"exposure":1.0,"masks":[mask.clone()]}),
            true,
            None,
        );
        assert_eq!(standard.global.tonemapper_mode, 2);
        assert!((standard.global.exposure - 1.0).abs() < 1e-6);
        assert!((standard.mask_adjustments[0].exposure + 0.5).abs() < 1e-6);
        let classic = get_all_adjustments_from_json(
            &json!({"toneMapper":"basic","exposure":1.0,"masks":[mask]}),
            true,
            None,
        );
        assert!((classic.global.exposure - 1.25).abs() < 1e-6);
        assert!((classic.mask_adjustments[0].exposure + 0.625).abs() < 1e-6);
    }
}

#[cfg(test)]
mod grain_structure_tests {
    use super::get_all_adjustments_from_json;
    use serde_json::json;

    #[test]
    fn recipes_without_a_structure_keep_the_even_grain() {
        let structure = |recipe| {
            get_all_adjustments_from_json(&recipe, true, None)
                .global
                .grain_structure
        };
        assert_eq!(structure(json!({"grainAmount": 40})), 0);
        assert_eq!(
            structure(json!({"grainAmount": 40, "grainStructure": "even"})),
            0
        );
        assert_eq!(
            structure(json!({"grainAmount": 40, "grainStructure": "unknown"})),
            0
        );
        for (name, index) in [("soft", 1), ("clumped", 2), ("speckled", 3), ("gritty", 4)] {
            assert_eq!(
                structure(json!({"grainAmount": 40, "grainStructure": name})),
                index
            );
        }
    }

    #[test]
    fn recipes_without_a_grain_version_keep_the_first_grain() {
        let version = |recipe| {
            get_all_adjustments_from_json(&recipe, true, None)
                .global
                .grain_version
        };
        assert_eq!(version(json!({"grainAmount": 40})), 1);
        assert_eq!(version(json!({"grainAmount": 40, "grainVersion": 0})), 1);
        assert_eq!(version(json!({"grainAmount": 40, "grainVersion": 2})), 2);
        assert_eq!(
            version(json!({"grainAmount": 40, "grainVersion": 9})),
            super::GRAIN_VERSION as u32
        );
    }
}

#[cfg(test)]
mod tone_version_tests {
    use super::{TONE_VERSION, get_all_adjustments_from_json};
    use serde_json::json;

    #[test]
    fn recipes_without_a_tone_version_keep_the_first_response() {
        let version = |recipe| {
            get_all_adjustments_from_json(&recipe, true, None)
                .global
                .tone_version
        };
        assert_eq!(version(json!({"shadows": 80})), 1.0);
        assert_eq!(version(json!({"shadows": 80, "toneVersion": 1})), 1.0);
        assert_eq!(version(json!({"shadows": 80, "toneVersion": 2})), 2.0);
        // Version 3 (lowered Highlights adapted to the image key) is known.
        assert_eq!(version(json!({"highlights": -60, "toneVersion": 3})), 3.0);
        // Version 4 (also adapted to bright frames) is known.
        assert_eq!(version(json!({"highlights": -60, "toneVersion": 4})), 4.0);
        // A newer version than this renderer knows renders with its newest.
        assert_eq!(
            version(json!({"shadows": 20, "toneVersion": TONE_VERSION + 1})),
            TONE_VERSION as f32
        );
        // Version 6 (raised Shadows keeps lifted texture) is known.
        assert_eq!(version(json!({"shadows": 20, "toneVersion": 6})), 6.0);
        // Version 7 (night frames' lowered Highlights capped) is known.
        assert_eq!(version(json!({"highlights": -60, "toneVersion": 7})), 7.0);
        // Version 8 (raised Whites sets the white point) is known.
        assert_eq!(version(json!({"whites": 60, "toneVersion": 8})), 8.0);
        // Version 9 (lowered Blacks sets a display black point) is known.
        assert_eq!(version(json!({"blacks": -60, "toneVersion": 9})), 9.0);
        // Version 10 (lowered Whites at a local base) is known.
        assert_eq!(version(json!({"whites": -60, "toneVersion": 10})), 10.0);
    }
}

#[cfg(test)]
mod vibrance_version_tests {
    use super::{VIBRANCE_VERSION, get_all_adjustments_from_json};
    use serde_json::json;

    /// The shader's `GlobalAdjustments` ends with `vibrance_version`,
    /// `structure_version`, `dehaze_version`, `airlight`,
    /// `bw_toning_active` with its padding and the B&W Toning table, and is
    /// rounded up to 16 bytes
    /// (it holds vec4s); the Rust struct must be exactly as long, or every
    /// field of `AllAdjustments` after it moves.
    #[test]
    fn global_adjustments_match_the_shader_layout() {
        use super::GlobalAdjustments;
        let shader_end = std::mem::offset_of!(GlobalAdjustments, bw_toning_lut)
            + 16 * crate::bw_toning::BW_TONING_LUT_SIZE;
        assert_eq!(
            std::mem::offset_of!(GlobalAdjustments, airlight),
            std::mem::offset_of!(GlobalAdjustments, dehaze_version) + 4
        );
        assert_eq!(
            std::mem::offset_of!(GlobalAdjustments, bw_toning_active),
            std::mem::offset_of!(GlobalAdjustments, airlight) + 4
        );
        assert!(std::mem::offset_of!(GlobalAdjustments, bw_toning_lut).is_multiple_of(16));
        assert_eq!(
            std::mem::offset_of!(GlobalAdjustments, structure_version),
            std::mem::offset_of!(GlobalAdjustments, vibrance_version) + 4
        );
        assert_eq!(
            std::mem::size_of::<GlobalAdjustments>(),
            shader_end.div_ceil(16) * 16
        );
    }

    #[test]
    fn recipes_without_a_vibrance_version_keep_the_first_response() {
        let version = |recipe| {
            get_all_adjustments_from_json(&recipe, true, None)
                .global
                .vibrance_version
        };
        assert_eq!(version(json!({"vibrance": 40})), 1);
        assert_eq!(version(json!({"vibrance": 40, "vibranceVersion": 2})), 2);
        assert_eq!(
            version(json!({"vibranceVersion": 9})),
            VIBRANCE_VERSION as u32
        );
    }
}

#[cfg(test)]
mod structure_version_tests {
    use super::{
        SCALES, STRUCTURE_VERSION, STRUCTURE3_LOWER, STRUCTURE3_RAISE,
        get_all_adjustments_from_json, structure_amount_v2, structure_amount_v3,
    };
    use serde_json::json;

    fn amounts(recipe: serde_json::Value) -> (f32, f32) {
        let prepared = get_all_adjustments_from_json(&recipe, true, None);
        (
            prepared.global.structure,
            prepared.mask_adjustments[0].structure,
        )
    }

    fn with_layer(structure: f64, version: Option<u64>) -> serde_json::Value {
        let mut recipe = json!({
            "structure": structure,
            "masks": [{"id": "m", "name": "m", "visible": true, "invert": false, "opacity": 100,
                       "subMasks": [{"id": "s", "type": "all", "mode": "additive", "visible": true, "invert": false, "opacity": 100, "parameters": {}}],
                       "adjustments": {"structure": structure}}]
        });
        if let Some(v) = version {
            recipe["structureVersion"] = json!(v);
        }
        recipe
    }

    #[test]
    fn recipes_without_a_structure_version_keep_the_slider_value_as_amount() {
        for version in [None, Some(1)] {
            let (global, layer) = amounts(with_layer(50.0, version));
            assert_eq!(
                global.to_bits(),
                (50.0f64 as f32 / SCALES.structure).to_bits()
            );
            assert_eq!(layer.to_bits(), global.to_bits());
        }
    }

    #[test]
    fn version_two_follows_the_measured_travel_on_the_photo_and_its_layers() {
        for (value, amount) in [
            (50.0, 18.625),
            (100.0, 29.5),
            (-50.0, -25.25),
            (-100.0, -41.0),
        ] {
            assert!(
                (structure_amount_v2(value) - amount).abs() < 1e-9,
                "{value}"
            );
            let (global, layer) = amounts(with_layer(value, Some(2)));
            assert_eq!(
                global.to_bits(),
                (amount as f32 / SCALES.structure).to_bits()
            );
            assert_eq!(layer.to_bits(), global.to_bits());
        }
        // A newer version than this renderer knows renders with its newest.
        assert_eq!(
            amounts(with_layer(50.0, Some(9))).0,
            amounts(with_layer(50.0, Some(STRUCTURE_VERSION))).0
        );
        assert_eq!(structure_amount_v2(0.0), 0.0);
        // Rises over the whole range.
        let mut last = structure_amount_v2(-100.0);
        for i in -99..=100 {
            let next = structure_amount_v2(f64::from(i));
            assert!(next > last, "{i}");
            last = next;
        }
    }

    #[test]
    fn version_three_scales_version_two_on_the_photo_and_its_layers() {
        for value in [-100.0, -50.0, -1.0, 1.0, 50.0, 100.0] {
            let factor = if value > 0.0 {
                STRUCTURE3_RAISE
            } else {
                STRUCTURE3_LOWER
            };
            let amount = structure_amount_v2(value) * factor;
            assert_eq!(
                structure_amount_v3(value).to_bits(),
                amount.to_bits(),
                "{value}"
            );
            let (global, layer) = amounts(with_layer(value, Some(3)));
            assert_eq!(
                global.to_bits(),
                (amount as f32 / SCALES.structure).to_bits()
            );
            assert_eq!(layer.to_bits(), global.to_bits());
            let prepared = get_all_adjustments_from_json(&with_layer(value, Some(3)), true, None);
            assert_eq!(prepared.global.structure_version, 3);
        }
        assert_eq!(structure_amount_v3(0.0), 0.0);
        let prepared = get_all_adjustments_from_json(&with_layer(50.0, Some(2)), true, None);
        assert_eq!(prepared.global.structure_version, 2);
    }

    #[test]
    fn version_four_uses_version_two_travel_on_the_photo_and_its_layers() {
        for value in [-100.0, -50.0, -1.0, 0.0, 1.0, 50.0, 100.0] {
            let amount = structure_amount_v2(value);
            let (global, layer) = amounts(with_layer(value, Some(4)));
            assert_eq!(
                global.to_bits(),
                (amount as f32 / SCALES.structure).to_bits(),
                "{value}"
            );
            assert_eq!(layer.to_bits(), global.to_bits());
            let prepared = get_all_adjustments_from_json(&with_layer(value, Some(4)), true, None);
            assert_eq!(prepared.global.structure_version, 4);
        }
    }
}

#[cfg(test)]
mod blacks_travel_tests {
    use super::{
        SCALES, blacks_amount_v18, blacks_value_v18, express_pasted_blacks,
        get_all_adjustments_from_json,
    };
    use serde_json::json;

    fn amounts(blacks: f64, tone: Option<u64>, is_raw: bool, mapper: Option<&str>) -> (f32, f32) {
        let mut recipe = json!({
            "blacks": blacks,
            "masks": [{"id": "m", "name": "m", "visible": true, "invert": false, "opacity": 100,
                       "subMasks": [{"id": "s", "type": "all", "mode": "additive", "visible": true, "invert": false, "opacity": 100, "parameters": {}}],
                       "adjustments": {"blacks": blacks}}]
        });
        if let Some(v) = tone {
            recipe["toneVersion"] = json!(v);
        }
        if let Some(m) = mapper {
            recipe["toneMapper"] = json!(m);
        }
        let prepared = get_all_adjustments_from_json(&recipe, is_raw, None);
        (prepared.global.blacks, prepared.mask_adjustments[0].blacks)
    }

    #[test]
    fn tone_versions_before_18_and_other_photos_keep_the_slider_value_as_amount() {
        let cases = [
            (None, true, None),
            (Some(16), true, None),
            (Some(17), true, None),
            // Version 18 without the RAW look's black point.
            (Some(18), false, None),
            (Some(18), true, Some("agx")),
            (Some(18), true, Some("basic")),
        ];
        for (tone, is_raw, mapper) in cases {
            for blacks in [-100.0, -60.0, 40.0] {
                let (global, layer) = amounts(blacks, tone, is_raw, mapper);
                assert_eq!(global.to_bits(), (blacks as f32 / SCALES.blacks).to_bits());
                assert_eq!(layer.to_bits(), global.to_bits());
            }
        }
    }

    #[test]
    fn version_18_moves_lowered_blacks_at_capture_ones_pace() {
        // −50 as version 16, version 16's −100 at about −72, twice as deep a
        // black point at −100; raised Blacks unchanged.
        for (value, amount) in [
            (0.0, 0.0),
            (-30.0, -30.0),
            (-50.0, -50.0),
            (-100.0, -200.0),
            (60.0, 60.0),
        ] {
            assert!((blacks_amount_v18(value) - amount).abs() < 1e-9, "{value}");
            let (global, layer) = amounts(value, Some(18), true, None);
            assert_eq!(global.to_bits(), (amount as f32 / SCALES.blacks).to_bits());
            assert_eq!(layer.to_bits(), global.to_bits());
        }
        assert!((blacks_value_v18(-100.0) - -71.551_724).abs() < 1e-5);
        // Falls over the whole lowered range, without a dead end; from −50 to
        // −72 the share of version 16's −100 change that its black point
        // renders (1 − (1 − a)^2.32) rises along its tangent at −50, so the
        // slider's pace has no kink there.
        let share = |value: f64| 1.0 - (1.0 + blacks_amount_v18(value) / 100.0).powf(2.32);
        let mut last = 0.0;
        for i in 1..=1000 {
            let value = -f64::from(i) / 10.0;
            let next = blacks_amount_v18(value);
            assert!(last - next > 0.05, "{i}");
            if (-71.5..=-50.0).contains(&value) {
                let pace = 2.32 * 0.5_f64.powf(1.32) / 100.0;
                assert!(
                    (share(value) - share(-50.0) - pace * (-50.0 - value)).abs() < 1e-9,
                    "{value}"
                );
            }
            last = next;
        }
    }

    #[test]
    fn a_copied_blacks_amount_comes_back_as_the_slider_value_it_was() {
        for value in -100..=100 {
            let value = f64::from(value);
            assert_eq!(blacks_value_v18(blacks_amount_v18(value)), value, "{value}");
        }
        for amount in [-150.0, -87.5, -100.0] {
            assert!((blacks_amount_v18(blacks_value_v18(amount)) - amount).abs() < 1e-9);
        }
        // Deeper than the reach: −100.
        assert_eq!(blacks_value_v18(-250.0), -100.0);
    }

    #[test]
    fn pasted_blacks_are_expressed_in_the_destinations_response() {
        let pasted = || json!({"blacks": -200.0, "masks": [{"adjustments": {"blacks": -100.0}}, {"adjustments": {}}]});
        let mut onto_18 = pasted();
        express_pasted_blacks(&mut onto_18, &json!({"toneVersion": 18}), true);
        assert_eq!(onto_18["blacks"], -100.0);
        assert!(
            (onto_18["masks"][0]["adjustments"]["blacks"]
                .as_f64()
                .unwrap()
                - -71.551_724)
                .abs()
                < 1e-5
        );
        assert_eq!(onto_18["masks"][1]["adjustments"], json!({}));
        // Photos without the black point (a JPEG,
        // an AgX or Classic RAW): the amount, at most −100.
        for (destination, is_raw) in [
            (json!({"toneVersion": 18}), false),
            (json!({"toneVersion": 18, "toneMapper": "agx"}), true),
            (json!({"toneVersion": 18, "toneMapper": "basic"}), true),
        ] {
            let mut onto = pasted();
            express_pasted_blacks(&mut onto, &destination, is_raw);
            assert_eq!(onto["blacks"], -100.0, "{destination}");
            assert_eq!(onto["masks"][0]["adjustments"]["blacks"], -100.0);
        }
        let mut jpeg = json!({"blacks": -72.0});
        express_pasted_blacks(&mut jpeg, &json!({"toneVersion": 18}), false);
        assert_eq!(jpeg["blacks"], -72.0);
        // The tone version and look the settings bring decide when they name them.
        let mut named = json!({"blacks": -100.0, "toneVersion": 18});
        express_pasted_blacks(&mut named, &json!({"toneVersion": 16}), true);
        assert!((named["blacks"].as_f64().unwrap() - -71.551_724).abs() < 1e-5);
        let mut agx = json!({"blacks": -100.0, "toneMapper": "agx"});
        express_pasted_blacks(&mut agx, &json!({"toneVersion": 18}), true);
        assert_eq!(agx["blacks"], -100.0);
    }
}

#[cfg(test)]
mod whites_travel_tests {
    use super::{
        SCALES, express_pasted_whites, get_all_adjustments_from_json, whites_amount_v17,
        whites_value_v17,
    };
    use serde_json::json;

    fn amounts(whites: f64, tone: Option<u64>) -> (f32, f32) {
        let mut recipe = json!({
            "whites": whites,
            "masks": [{"id": "m", "name": "m", "visible": true, "invert": false, "opacity": 100,
                       "subMasks": [{"id": "s", "type": "all", "mode": "additive", "visible": true, "invert": false, "opacity": 100, "parameters": {}}],
                       "adjustments": {"whites": whites}}]
        });
        if let Some(v) = tone {
            recipe["toneVersion"] = json!(v);
        }
        let prepared = get_all_adjustments_from_json(&recipe, true, None);
        (prepared.global.whites, prepared.mask_adjustments[0].whites)
    }

    #[test]
    fn tone_versions_before_17_keep_the_slider_value_as_amount() {
        for tone in [None, Some(12), Some(16)] {
            for whites in [-60.0, 40.0] {
                let (global, layer) = amounts(whites, tone);
                assert_eq!(global.to_bits(), (whites as f32 / SCALES.whites).to_bits());
                assert_eq!(layer.to_bits(), global.to_bits());
            }
        }
    }

    #[test]
    fn version_17_moves_raised_whites_at_the_references_pace() {
        for (value, amount) in [(50.0, 74.0), (100.0, 100.0), (-60.0, -60.0), (0.0, 0.0)] {
            assert!((whites_amount_v17(value) - amount).abs() < 1e-9, "{value}");
            let (global, layer) = amounts(value, Some(17));
            assert_eq!(global.to_bits(), (amount as f32 / SCALES.whites).to_bits());
            assert_eq!(layer.to_bits(), global.to_bits());
        }
        // Rises over the whole raised range, without a dead end.
        let mut last = 0.0;
        for i in 1..=100 {
            let next = whites_amount_v17(f64::from(i));
            assert!(next > last + 0.2, "{i}");
            last = next;
        }
    }

    #[test]
    fn a_copied_whites_amount_comes_back_as_the_slider_value_it_was() {
        for value in -100..=100 {
            let value = f64::from(value);
            assert_eq!(whites_value_v17(whites_amount_v17(value)), value, "{value}");
        }
        assert!((whites_amount_v17(whites_value_v17(90.0)) - 90.0).abs() < 1e-9);
    }

    #[test]
    fn pasted_whites_are_expressed_in_the_destinations_response() {
        let pasted = || json!({"whites": 74.0, "masks": [{"adjustments": {"whites": 74.0}}, {"adjustments": {}}]});
        let mut onto_17 = pasted();
        express_pasted_whites(&mut onto_17, &json!({"toneVersion": 17}));
        assert_eq!(onto_17["whites"], 50.0);
        assert_eq!(onto_17["masks"][0]["adjustments"]["whites"], 50.0);
        assert_eq!(onto_17["masks"][1]["adjustments"], json!({}));
        for destination in [json!({}), json!({"toneVersion": 16})] {
            let mut onto_old = pasted();
            express_pasted_whites(&mut onto_old, &destination);
            assert_eq!(onto_old, onto_17);
        }
        // Settings with their own tone version mean that version's values.
        let mut named = json!({"whites": 50.0, "toneVersion": 17});
        express_pasted_whites(&mut named, &json!({"toneVersion": 16}));
        assert_eq!(named["whites"], 50.0);
    }
}

#[cfg(test)]
mod clarity_version_tests {
    use super::{CLARITY_VERSION, get_all_adjustments_from_json};
    use serde_json::json;

    #[test]
    fn recipes_without_a_clarity_version_keep_the_first_response() {
        let version = |recipe| {
            get_all_adjustments_from_json(&recipe, true, None)
                .global
                .clarity_version
        };
        assert_eq!(version(json!({"clarity": 40})), 1);
        assert_eq!(version(json!({"clarity": 40, "clarityVersion": 1})), 1);
        assert_eq!(version(json!({"clarity": 40, "clarityVersion": 2})), 2);
        assert_eq!(version(json!({"clarity": 40, "clarityVersion": 3})), 3);
        // A newer version than this renderer knows renders with its newest.
        assert_eq!(
            version(json!({"clarityVersion": 9})),
            CLARITY_VERSION as u32
        );
    }
}

#[cfg(test)]
mod dehaze_version_tests {
    use super::{DEHAZE_VERSION, get_all_adjustments_from_json, new_edit_responses};
    use serde_json::json;

    #[test]
    fn recipes_without_a_dehaze_version_keep_the_first_response() {
        let version = |recipe| {
            get_all_adjustments_from_json(&recipe, true, None)
                .global
                .dehaze_version
        };
        assert_eq!(version(json!({"dehaze": -40})), 1);
        assert_eq!(version(json!({"dehaze": -40, "dehazeVersion": 1})), 1);
        assert_eq!(version(json!({"dehaze": -40, "dehazeVersion": 2})), 2);
        assert_eq!(version(json!({"dehaze": -40, "dehazeVersion": 3})), 3);
        // A newer version than this renderer knows renders with its newest.
        assert_eq!(version(json!({"dehazeVersion": 9})), DEHAZE_VERSION as u32);
        for raw in [true, false] {
            assert_eq!(
                new_edit_responses(raw)["dehazeVersion"],
                json!(DEHAZE_VERSION)
            );
        }
    }

    #[test]
    fn level_field_dehaze_renders_as_version_3_beside_clarity_2_to_4() {
        let version = |recipe| {
            get_all_adjustments_from_json(&recipe, true, None)
                .global
                .dehaze_version
        };
        // Clarity 5 (or 1, or none) leaves the large blur's alpha to the level
        // fields Dehaze 4 reads.
        for clarity in [json!(null), json!(1), json!(5)] {
            assert_eq!(
                version(
                    json!({"dehaze": 40, "dehazeVersion": 4, "clarity": 20, "clarityVersion": clarity})
                ),
                4
            );
        }
        // Clarity 2–4 keep their own data there, moved or not.
        for clarity in [2, 3, 4] {
            for amount in [0, 20] {
                assert_eq!(
                    version(
                        json!({"dehaze": 40, "dehazeVersion": 4, "clarity": amount, "clarityVersion": clarity})
                    ),
                    3
                );
            }
        }
        // Older Dehaze versions are not touched.
        assert_eq!(
            version(json!({"dehaze": 40, "dehazeVersion": 2, "clarity": 20, "clarityVersion": 3})),
            2
        );
    }
}

#[cfg(test)]
mod raw_detail_default_tests {
    use super::get_all_adjustments_from_json;
    use serde_json::json;

    #[test]
    fn new_raw_photos_get_lightroom_detail_defaults_only_when_unset() {
        let fresh = get_all_adjustments_from_json(&json!({}), true, None).global;
        assert_eq!(fresh.sharpness, 40.0 / 50.0);
        assert_eq!(fresh.color_noise_reduction, 0.25);
        let saved = get_all_adjustments_from_json(
            &json!({"sharpness": 0, "colorNoiseReduction": 0}),
            true,
            None,
        )
        .global;
        assert_eq!((saved.sharpness, saved.color_noise_reduction), (0.0, 0.0));
        let jpeg = get_all_adjustments_from_json(&json!({}), false, None).global;
        assert_eq!((jpeg.sharpness, jpeg.color_noise_reduction), (0.0, 0.0));
        let hidden = get_all_adjustments_from_json(
            &json!({"sectionVisibility": {"details": false}}),
            true,
            None,
        )
        .global;
        assert_eq!((hidden.sharpness, hidden.color_noise_reduction), (0.0, 0.0));
    }

    #[test]
    fn per_tool_switches_turn_off_only_their_tool() {
        let recipe = |visibility: serde_json::Value| {
            get_all_adjustments_from_json(
                &json!({
                    "temperature": 20, "saturation": 30, "clarity": 10, "exposure": 1,
                    "sharpness": 50, "colorNoiseReduction": 40,
                    "sectionVisibility": visibility,
                }),
                true,
                None,
            )
            .global
        };
        let all = recipe(json!({}));
        let no_wb = recipe(json!({"whiteBalance": false}));
        assert_eq!(no_wb.temperature, 0.0);
        assert_eq!(no_wb.saturation, all.saturation);
        let no_presence = recipe(json!({"presence": false}));
        assert_eq!((no_presence.saturation, no_presence.clarity), (0.0, 0.0));
        assert_eq!(no_presence.temperature, all.temperature);
        assert_eq!(no_presence.exposure, all.exposure);
        let no_sharpening = recipe(json!({"sharpening": false}));
        assert_eq!(no_sharpening.sharpness, 0.0);
        assert_eq!(
            no_sharpening.color_noise_reduction,
            all.color_noise_reduction
        );
        let no_nr = recipe(json!({"noiseReduction": false}));
        assert_eq!(no_nr.color_noise_reduction, 0.0);
        assert_eq!(no_nr.sharpness, all.sharpness);
        assert_ne!(all.temperature, 0.0);
    }
}

#[cfg(test)]
mod editing_tool_tests {
    #[test]
    fn relight_reflections_preserve_old_recipes() {
        let settings = |v: serde_json::Value| {
            super::get_all_adjustments_from_json(&v, false, None)
                .global
                .relight_surface[3]
        };
        assert_eq!(settings(serde_json::json!({})), 0.);
        assert_eq!(
            settings(serde_json::json!({"relightDepth":{"version":2}})),
            0.
        );
        assert_eq!(
            settings(serde_json::json!({"relightDepth":{"version":3}})),
            0.25
        );
        assert_eq!(
            settings(serde_json::json!({"relightDepth":{"version":3},"relightSkinReflections":0})),
            0.
        );
        assert_eq!(
            settings(serde_json::json!({"relightSkinReflections":120})),
            1.
        );
        assert_eq!(
            settings(serde_json::json!({"relightSkinReflections":-10})),
            0.
        );
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn levels_are_off_until_a_channel_leaves_identity() {
        let neutral = get_global_adjustments_from_json(&json!({"levels": {}}), true, None);
        assert_eq!(neutral.levels_active[0], 0);
        let set = get_global_adjustments_from_json(
            &json!({"levels": {"green": {"inBlack": 51, "gamma": 2.0, "outWhite": 204}}}),
            true,
            None,
        );
        assert_eq!(set.levels_active[0], 1);
        assert!((set.levels[2][0] - 0.2).abs() < 1e-6);
        assert!((set.levels[2][2] - 0.5).abs() < 1e-6);
        assert!((set.levels_white[2] - 0.8).abs() < 1e-6);
        // Composite and other channels stay identity.
        assert_eq!(set.levels[0], [0.0, 1.0, 1.0, 0.0]);
        // The tool switch turns it off.
        let off = get_global_adjustments_from_json(
            &json!({"levels": {"rgb": {"inBlack": 30}}, "sectionVisibility": {"levels": false}}),
            true,
            None,
        );
        assert_eq!(off.levels_active[0], 0);
    }

    #[test]
    fn moire_amount_and_pattern_map_to_the_shader() {
        let off = get_global_adjustments_from_json(&json!({"moirePattern": 80}), true, None);
        assert_eq!(off.moire, [0.0; 4]);
        let on = get_global_adjustments_from_json(
            &json!({"moireAmount": 50, "moirePattern": 100}),
            true,
            None,
        );
        assert_eq!(on.moire[0], 0.5);
        assert_eq!(on.moire[1], 8.0);
        let default_pattern =
            get_global_adjustments_from_json(&json!({"moireAmount": 100}), true, None);
        assert!((default_pattern.moire[1] - 3.1).abs() < 1e-6);
    }

    #[test]
    fn defringe_ranges_follow_lightroom_sliders() {
        let g = get_global_adjustments_from_json(
            &json!({"defringePurpleAmount": 10, "defringeGreenAmount": 20}),
            true,
            None,
        );
        assert_eq!(g.defringe[0][0], 0.5);
        // Default purple 30–70 spans Oklab 282°–358°, green 40–60 136°–174°
        // (Camera Raw's slider mapping).
        assert!((g.defringe[0][1] - 282.0).abs() < 1e-3 && (g.defringe[0][2] - 358.0).abs() < 1e-3);
        assert_eq!(g.defringe[1][0], 1.0);
        assert!((g.defringe[1][1] - 136.0).abs() < 1e-3 && (g.defringe[1][2] - 174.0).abs() < 1e-3);
    }

    #[test]
    fn sharpen_version_reaches_the_shader() {
        let version = |recipe: serde_json::Value| {
            get_global_adjustments_from_json(&recipe, true, None).sharpen_falloff[3]
        };
        // Recipes without the key keep the first response.
        assert_eq!(version(json!({"sharpness": 80})), 1.0);
        assert_eq!(version(json!({"sharpness": 80, "sharpenVersion": 2})), 2.0);
        assert_eq!(version(json!({"sharpness": 80, "sharpenVersion": 3})), 3.0);
        assert_eq!(version(json!({"sharpness": 80, "sharpenVersion": 4})), 4.0);
        assert_eq!(version(json!({"sharpness": 80, "sharpenVersion": 5})), 5.0);
        assert_eq!(version(json!({"sharpness": 80, "sharpenVersion": 6})), 6.0);
        assert_eq!(version(json!({"sharpness": 80, "sharpenVersion": 7})), 7.0);
        assert_eq!(version(json!({"sharpness": 80, "sharpenVersion": 8})), 8.0);
        assert_eq!(
            version(json!({"sharpenVersion": 9})),
            SHARPEN_VERSION as f32
        );
        assert_eq!(version(json!({"sharpenVersion": 0})), 1.0);
        // Layers' sharpening follows it when the photo's Detail tool is hidden.
        assert_eq!(
            version(json!({"sharpenVersion": 2, "sectionVisibility": {"details": false}})),
            2.0
        );
    }

    #[test]
    fn luma_noise_version_reaches_the_shader() {
        let speck = |recipe: serde_json::Value| {
            get_global_adjustments_from_json(&recipe, true, None).luma_speck
        };
        // Recipes without the key keep the first luminance noise reduction.
        assert_eq!(speck(json!({"lumaNoiseReduction": 30})), 0.0);
        assert_eq!(speck(json!({"lumaNoiseVersion": 1})), 0.0);
        assert_eq!(speck(json!({"lumaNoiseVersion": 2})), 1.0);
        assert_eq!(speck(json!({"lumaNoiseVersion": 9})), 1.0);
        assert_eq!(luma_noise_version(&json!({"lumaNoiseVersion": 0})), 1);
        // Layers' luminance noise reduction follows it when the photo's
        // Detail tool is hidden.
        assert_eq!(
            speck(json!({"lumaNoiseVersion": 2, "sectionVisibility": {"details": false}})),
            1.0
        );
    }

    #[test]
    fn defringe_version_reaches_the_shader() {
        let version = |recipe: serde_json::Value| {
            get_global_adjustments_from_json(&recipe, true, None).defringe[0][3]
        };
        // Recipes without the key keep the first detector.
        assert_eq!(version(json!({"defringePurpleAmount": 10})), 1.0);
        assert_eq!(
            version(json!({"defringePurpleAmount": 10, "defringeVersion": 2})),
            2.0
        );
        assert_eq!(
            version(json!({"defringeVersion": 7})),
            DEFRINGE_VERSION as f32
        );
        // Layers' Defringe reads it too when the photo's Detail tool is hidden.
        assert_eq!(
            version(json!({"defringeVersion": 2, "sectionVisibility": {"details": false}})),
            2.0
        );
    }

    #[test]
    fn black_and_white_reads_the_mix() {
        let g = get_global_adjustments_from_json(
            &json!({"blackAndWhite": true, "grayMixer": {"red": -50, "magenta": 150}}),
            true,
            None,
        );
        assert_eq!(g.bw_enabled, 1);
        assert_eq!(g.bw_mix[0][0], -0.5);
        assert_eq!(g.bw_mix[1][3], 1.0);
        let colour =
            get_global_adjustments_from_json(&json!({"grayMixer": {"red": 20}}), true, None);
        assert_eq!(colour.bw_enabled, 0);
    }

    /// A built-in look on a black-and-white photo reads the grey only in
    /// recipes of `lutVersion` 3 or later, and on a colour photo comes before
    /// grading only from 4 on (uniform 2, shader `SCENE_LOOK_FIRST`);
    /// display-referred LUTs, hidden looks and saved recipes of version 1 or
    /// 2 (3 for colour photos) keep their uniform.
    #[test]
    fn a_built_in_look_reads_the_grey_from_lut_version_3() {
        let uniform = |extra: Value| {
            let mut recipe = json!({"lutPath": "/looks/a.cube", "lutIsSceneReferred": true, "blackAndWhite": true});
            for (key, value) in extra.as_object().unwrap() {
                recipe[key] = value.clone();
            }
            get_global_adjustments_from_json(&recipe, true, None).lut_is_scene_referred
        };
        assert_eq!(uniform(json!({"lutVersion": 3})), 2);
        assert_eq!(uniform(json!({"lutVersion": 4})), 2);
        assert_eq!(uniform(json!({"lutVersion": 2})), 1);
        assert_eq!(uniform(json!({"lutVersion": 1})), 1);
        assert_eq!(uniform(json!({})), 1);
        assert_eq!(uniform(json!({"lutVersion": 3, "blackAndWhite": false})), 1);
        // lutVersion 4: a look on a colour photo comes before grading too.
        assert_eq!(uniform(json!({"lutVersion": 4, "blackAndWhite": false})), 2);
        assert_eq!(uniform(json!({"lutVersion": 2, "blackAndWhite": false})), 1);
        assert_eq!(
            uniform(json!({"lutVersion": 4, "blackAndWhite": false, "lutIsSceneReferred": false})),
            0
        );
        assert_eq!(
            uniform(json!({"lutVersion": 4, "blackAndWhite": false, "lutPath": null})),
            1
        );
        assert_eq!(
            uniform(json!({"lutVersion": 3, "lutIsSceneReferred": false})),
            0
        );
        assert_eq!(uniform(json!({"lutVersion": 3, "lutPath": null})), 1);
        assert_eq!(
            uniform(json!({"lutVersion": 3, "sectionVisibility": {"effects": false}})),
            0
        );
    }

    /// The recipe's `colorGradingVersion` chooses the grading table of the
    /// photo and of its layers (which follow the photo's).
    #[test]
    fn colour_grading_renders_with_its_response() {
        use crate::color_grading::{Grading, lut};
        use crate::recipe_versions::ColorGradingVersion;
        let grading = json!({"shadows": {"hue": 220, "saturation": 40, "luminance": 0},
            "highlights": {"hue": 40, "saturation": 30, "luminance": -30}, "balance": 20});
        let layer = json!({"id": "a", "name": "A", "visible": true, "invert": false, "opacity": 100,
            "subMasks": [{"id": "s", "type": "all", "visible": true, "mode": "additive", "parameters": {}}],
            "adjustments": {"colorGrading": grading}});
        let tables = |version: serde_json::Value| {
            let mut recipe = json!({"colorGrading": grading, "masks": [layer]});
            if !version.is_null() {
                recipe[COLOR_GRADING_VERSION_KEY] = version;
            }
            let prepared = get_all_adjustments_from_json(&recipe, true, None);
            // The shader's path: the table's shift, or from version 3 on
            // limited per channel with the Luminance curve per channel
            // (this grading lowers the Highlights luminance), from 4 on
            // with the tint per channel too.
            let version = ColorGradingVersion::of(&recipe);
            let path = if version.tint_per_channel() {
                5
            } else if version.per_channel() {
                3
            } else {
                1
            };
            assert_eq!(prepared.uniforms.global.grading_active, path);
            assert_eq!(prepared.uniforms.mask_adjustments[0].grading_active, path);
            (
                prepared.uniforms.global.grading_lut,
                prepared.uniforms.mask_adjustments[0].grading_lut,
            )
        };
        let of = |version: u64| {
            lut(
                &Grading::from_json(&grading),
                ColorGradingVersion::of(&json!({ COLOR_GRADING_VERSION_KEY: version })),
            )
        };
        assert_ne!(of(1), of(2));
        // Recipes without the key keep the first response.
        assert_eq!(tables(serde_json::Value::Null), (of(1), of(1)));
        assert_eq!(tables(json!(1)), (of(1), of(1)));
        assert_eq!(tables(json!(2)), (of(2), of(2)));
        assert_ne!(of(2), of(3));
        assert_eq!(tables(json!(3)), (of(3), of(3)));
        assert_ne!(of(3), of(4));
        assert_eq!(tables(json!(4)), (of(4), of(4)));
        // Without Luminance the shader skips the curve.
        for (version, path) in [(3, 2), (4, 4)] {
            let tint_only = get_all_adjustments_from_json(
                &json!({"colorGrading": {"global": {"hue": 30, "saturation": 20}},
                    COLOR_GRADING_VERSION_KEY: version}),
                true,
                None,
            );
            assert_eq!(tint_only.uniforms.global.grading_active, path);
        }
        // Never newer than the renderer knows.
        assert_eq!(
            tables(json!(9)),
            (of(COLOR_GRADING_VERSION), of(COLOR_GRADING_VERSION))
        );
        assert!(
            new_edit_responses(true)[COLOR_GRADING_VERSION_KEY] == json!(COLOR_GRADING_VERSION)
        );
    }

    #[test]
    fn colour_mixer_carries_its_response() {
        let response = |recipe: serde_json::Value| {
            let global = get_global_adjustments_from_json(&recipe, true, None);
            (global.hsl[0].response, global.hsl[1].response)
        };
        // Recipes without the key keep the first response.
        assert_eq!(response(json!({})), (0.0, 0.0));
        assert_eq!(response(json!({"hslVersion": 1})), (0.0, 0.0));
        assert_eq!(response(json!({"hslVersion": 2})), (1.0, 0.0));
        assert_eq!(response(json!({"hslVersion": 3})), (2.0, 0.0));
        // Never newer than the renderer knows.
        assert_eq!(
            response(json!({"hslVersion": 9})),
            ((HSL_VERSION - 1) as f32, 0.0)
        );
        assert!(new_edit_responses(true)[HSL_VERSION_KEY] == json!(HSL_VERSION));
    }

    #[test]
    fn black_and_white_carries_its_mix_response() {
        let enabled = |recipe: serde_json::Value| {
            get_global_adjustments_from_json(&recipe, true, None).bw_enabled
        };
        // Recipes without the key keep the first response.
        assert_eq!(enabled(json!({"blackAndWhite": true})), 1);
        assert_eq!(enabled(json!({"blackAndWhite": true, "bwVersion": 2})), 2);
        // Never newer than the renderer knows.
        assert_eq!(
            enabled(json!({"blackAndWhite": true, "bwVersion": 9})),
            BW_VERSION as u32
        );
        assert_eq!(enabled(json!({"blackAndWhite": false, "bwVersion": 2})), 0);
        assert_eq!(
            enabled(
                json!({"blackAndWhite": true, "bwVersion": 2, "sectionVisibility": {"color": false}})
            ),
            0
        );
    }

    #[test]
    fn resolved_mixer_and_grading_match_previous_parsers() {
        for nested in [
            json!(null),
            json!([]),
            json!({}),
            json!({"reds": {"hue": 150.25, "saturation": -250, "luminance": "bad"}, "blues": null, "shadows": {"hue": -721, "saturation": 110, "luminance": -140}, "blending": 120, "balance": -130}),
        ] {
            let recipe = json!({"hsl": nested, "colorGrading": nested});
            let resolved = rawtonic_recipe::normalize(StoredRef::new(&recipe), true);
            let old_hsl = parse_hsl_adjustments(&nested);
            let new_hsl = get_global_adjustments_from_json(&recipe, true, None).hsl;
            assert_eq!(bytemuck::bytes_of(&old_hsl), bytemuck::bytes_of(&new_hsl));
            assert_eq!(
                crate::color_grading::Grading::from_json(&nested),
                crate::color_grading::Grading::from_recipe(resolved.color.grading)
            );
        }
    }

    #[test]
    fn resolved_ranges_match_previous_packing() {
        for value in [
            json!(null),
            json!([]),
            json!([{}, null, {"id": "a", "hue": -31.5, "chroma": -1, "chromaRange": 130, "hueRange": 0, "lightness": 5, "smoothness": -1, "hueShift": 200, "saturation": -150, "lightnessShift": 33, "hueUniformity": 123, "saturationUniformity": 42, "lightnessUniformity": 17}]),
        ] {
            let recipe = json!({"colorRanges": value, "colorRangeShow": "a"});
            let old = pack_color_ranges(&recipe["colorRanges"], 8);
            let actual = get_global_adjustments_from_json(&recipe, true, None);
            assert_eq!(actual.color_range_count[0] as usize, old.len());
            for (i, range) in old.iter().enumerate() {
                assert_eq!(&actual.color_ranges[i * 4..i * 4 + 4], range);
            }
        }
    }

    #[test]
    fn colour_ranges_reach_photo_and_layers() {
        let range =
            |hue: f64| json!({"id": format!("r{hue}"), "hue": hue, "chroma": 0.1, "hueShift": 50});
        let ranges: Vec<_> = (0..10).map(|i| range(i as f64 * 30.0)).collect();
        let all = get_all_adjustments_from_json(
            &json!({"colorRanges": ranges, "colorRangeShow": "r60",
                "masks": [{"id": "a", "name": "A", "visible": true, "invert": false, "opacity": 100,
                "subMasks": [{"id": "s", "type": "all", "visible": true, "mode": "additive", "parameters": {}}],
                "adjustments": {"colorRanges": ranges}}]}),
            true,
            None,
        );
        // Eight for the photo and per layer; the shown range is the third.
        assert_eq!(all.global.color_range_count[0], 8);
        assert_eq!(all.global.show_clipping, 2 + 2);
        assert_eq!(all.mask_adjustments[0].color_range_count, 8);
        assert!((all.mask_adjustments[0].color_ranges[4][0] - 30.0).abs() < 1e-6);
        assert!((all.mask_adjustments[0].color_ranges[28][0] - 210.0).abs() < 1e-6);
        assert_eq!(
            all.mask_adjustments[0].color_ranges, all.global.color_ranges,
            "a layer packs its ranges as the photo does"
        );
        assert!((all.mask_adjustments[0].color_ranges[2][0] - 25.0).abs() < 1e-6);
    }

    #[test]
    fn clipping_side_flags_stay_apart_from_the_colour_range_view() {
        let flags = |value: serde_json::Value| {
            get_global_adjustments_from_json(&json!({"showClipping": value}), true, None)
                .show_clipping
        };
        assert_eq!(flags(json!(null)), 0);
        assert_eq!(flags(json!(false)), 0);
        assert_eq!(flags(json!(true)), 1);
        assert_eq!(
            flags(json!(SHOW_CLIPPING_HIGHLIGHTS)),
            SHOW_CLIPPING_HIGHLIGHTS
        );
        assert_eq!(flags(json!(SHOW_CLIPPING_SHADOWS)), SHOW_CLIPPING_SHADOWS);
        // The range view is 2 + index, and nothing beyond the ranges counts.
        assert_eq!(color_range_view_index(0), None);
        assert_eq!(color_range_view_index(1), None);
        assert_eq!(color_range_view_index(2), Some(0));
        assert_eq!(color_range_view_index(2 + 7), Some(7));
        assert_eq!(color_range_view_index(2 + 8), None);
        assert_eq!(color_range_view_index(SHOW_CLIPPING_HIGHLIGHTS), None);
        assert_eq!(color_range_view_index(SHOW_CLIPPING_SHADOWS), None);
        // A warning on takes the view state over; off again, the range shows.
        let mut ranges = json!({"colorRanges": [{"id": "r1"}], "colorRangeShow": "r1"});
        assert_eq!(
            get_global_adjustments_from_json(&ranges, true, None).show_clipping,
            2
        );
        ranges["showClipping"] = json!(SHOW_CLIPPING_SHADOWS);
        assert_eq!(
            get_global_adjustments_from_json(&ranges, true, None).show_clipping,
            SHOW_CLIPPING_SHADOWS
        );
    }

    #[test]
    fn sharpening_view_is_read_from_the_editor_payload() {
        let view = |payload: serde_json::Value| {
            get_global_adjustments_from_json(&payload, true, None).show_clipping
        };
        // The exact payloads `withViewStates` sends (its test compares them
        // with this fixture: src/hooks/useImageProcessing.test.ts).
        let sent: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/sharpen-view-payloads.json"))
                .unwrap();
        assert_eq!(view(sent["mask"].clone()), SHARPEN_VIEW_MASK);
        assert_eq!(view(sent["grey"].clone()), SHARPEN_VIEW_GREY);
        assert_eq!(view(json!({"sharpenView": "mask"})), SHARPEN_VIEW_MASK);
        assert_eq!(view(json!({"sharpenView": "grey"})), SHARPEN_VIEW_GREY);
        // It hides the clipping warnings and the colour-range view while it shows.
        assert_eq!(
            view(json!({"sharpenView": "mask", "showClipping": true,
                "colorRanges": [{"id": "r1"}], "colorRangeShow": "r1"})),
            SHARPEN_VIEW_MASK
        );
        // Absent, null or unknown: the clipping warnings as before.
        assert_eq!(view(json!({"showClipping": true})), 1);
        assert_eq!(view(json!({"sharpenView": null, "showClipping": true})), 1);
        assert_eq!(view(json!({"sharpenView": "other"})), 0);
        for value in [SHARPEN_VIEW_MASK, SHARPEN_VIEW_GREY] {
            assert!(is_sharpen_view(value));
            assert_eq!(color_range_view_index(value), None);
            assert!(value != SHOW_CLIPPING_HIGHLIGHTS && value != SHOW_CLIPPING_SHADOWS);
        }
        assert!(!is_sharpen_view(0) && !is_sharpen_view(1) && !is_sharpen_view(2));
    }

    #[test]
    fn clipping_view_is_read_from_the_editor_payload() {
        let view = |payload: serde_json::Value| {
            get_global_adjustments_from_json(&payload, true, None).show_clipping
        };
        // The exact payloads `withViewStates` sends (its test compares them
        // with this fixture: src/hooks/useImageProcessing.test.ts), also
        // with the clipping warnings (J) on: the view hides them.
        let sent: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/clipping-view-payloads.json"
        ))
        .unwrap();
        assert_eq!(view(sent["highlights"].clone()), CLIPPING_VIEW_HIGHLIGHTS);
        assert_eq!(view(sent["shadows"].clone()), CLIPPING_VIEW_SHADOWS);
        assert_eq!(
            view(sent["highlightsWithWarnings"].clone()),
            CLIPPING_VIEW_HIGHLIGHTS
        );
        // Absent, null or unknown: the clipping warnings as before.
        assert_eq!(view(json!({"clippingView": null, "showClipping": true})), 1);
        assert_eq!(view(json!({"clippingView": "other"})), 0);
        // The sharpening view wins (only one slider drags at a time).
        assert_eq!(
            view(json!({"sharpenView": "grey", "clippingView": "shadows"})),
            SHARPEN_VIEW_GREY
        );
        for value in [CLIPPING_VIEW_HIGHLIGHTS, CLIPPING_VIEW_SHADOWS] {
            assert!(is_clipping_view(value) && uses_view_variant(value));
            assert!(!is_sharpen_view(value));
            assert_eq!(color_range_view_index(value), None);
            assert!(
                ![
                    1,
                    SHOW_CLIPPING_HIGHLIGHTS,
                    SHOW_CLIPPING_SHADOWS,
                    SHARPEN_VIEW_MASK,
                    SHARPEN_VIEW_GREY
                ]
                .contains(&value)
            );
        }
        assert!(uses_view_variant(SHARPEN_VIEW_MASK) && uses_view_variant(SHARPEN_VIEW_GREY));
        assert!(!uses_view_variant(0) && !uses_view_variant(1) && !uses_view_variant(2));
    }

    #[test]
    fn soft_proofing_is_read_from_the_view_state() {
        let off = get_global_adjustments_from_json(&json!({}), true, None);
        assert_eq!(off.output_space, [0; 4]);
        let on = get_global_adjustments_from_json(
            &json!({ "softProof": "proPhoto", "softProofWarning": true }),
            true,
            None,
        );
        assert_eq!(on.output_space, [0, 4, 1, 0]);
        let srgb = get_global_adjustments_from_json(&json!({ "softProof": "srgb" }), true, None);
        assert_eq!(srgb.output_space, [0, 1, 0, 0]);
        assert_eq!(
            get_global_adjustments_from_json(&json!({ "softProof": "cmyk" }), true, None)
                .output_space,
            [0; 4]
        );
    }

    #[test]
    fn noise_reduction_refinements_default_to_lightroom_and_clamp() {
        let defaults = get_global_adjustments_from_json(&json!({}), true, None);
        assert_eq!(defaults.noise_detail, [0.5, 0.0, 0.5, 0.5]);
        let set = get_global_adjustments_from_json(
            &json!({"lumaNoiseDetail": 80, "lumaNoiseContrast": 140, "colorNoiseDetail": 0,
                "colorNoiseSmoothness": 25}),
            true,
            None,
        );
        assert_eq!(set.noise_detail, [0.8, 1.0, 0.0, 0.25]);
    }

    #[test]
    fn modern_grading_replaces_the_inherited_operator() {
        let recipe =
            json!({"colorGrading": {"shadows": {"hue": 220, "saturation": 40, "luminance": 10}}});
        let standard = get_global_adjustments_from_json(&recipe, true, None);
        assert_eq!(standard.grading_active, 1);
        assert_eq!(standard.color_grading_shadows.saturation, 0.0);
        assert!(standard.grading_lut.iter().any(|row| row[2] != 0.0));
        // Classic edits keep the inherited colour grading.
        let classic = get_global_adjustments_from_json(
            &json!({"toneMapper": "basic", "colorGrading": recipe["colorGrading"]}),
            true,
            None,
        );
        assert_eq!(classic.grading_active, 0);
        assert!(classic.color_grading_shadows.saturation > 0.0);
        // Layers follow the photo's tone mapper.
        let all = get_all_adjustments_from_json(
            &json!({"masks": [{"id": "a", "name": "A", "visible": true, "invert": false, "opacity": 100,
                "subMasks": [{"id": "s", "type": "all", "visible": true, "mode": "additive", "parameters": {}}],
                "adjustments": recipe}]}),
            true,
            None,
        );
        assert_eq!(all.mask_count, 1);
        assert_eq!(all.mask_adjustments[0].grading_active, 1);
    }
}

#[cfg(test)]
mod manual_distortion_tests {
    use super::*;

    #[test]
    fn manual_distortion_follows_camera_raw_and_keeps_the_corners() {
        // Camera Raw at −50: centre sampled at 0.75 of its radius; +100 at
        // 1.4; the corners (r = 1) stay put.
        assert!((manual_distortion_factor(0.0, -50.0) - 0.75).abs() < 1e-12);
        assert!((manual_distortion_factor(0.0, 100.0) - 1.4).abs() < 1e-12);
        for amount in [-100.0, -30.0, 40.0, 100.0] {
            assert!((manual_distortion_factor(1.0, amount) - 1.0).abs() < 1e-12);
            // The inverse undoes the mapping.
            for r in [0.1, 0.4, 0.8] {
                let source = r * manual_distortion_factor(r * r, amount);
                assert!(
                    (manual_distortion_inverse(source, amount) - r).abs() < 1e-9,
                    "{amount} {r}"
                );
            }
        }
    }

    /// A lensfun profile under its own conventions is framed by the
    /// largest crop the corrected photo fills: every border pixel samples
    /// inside it, a slightly wider framing would not, and the zoom may be
    /// below 1 (a corrected barrel at Lensfun's focal-preserving scale) or
    /// above (a corrected pincushion), about the middle of the pixel grid.
    #[test]
    fn lensfun_profiles_fill_the_frame_with_the_widest_field() {
        let (w, h) = (1200u32, 800u32);
        let border = |warp: &WarpPoints| {
            let (last_x, last_y) = ((w - 1) as f32, (h - 1) as f32);
            (0..w)
                .flat_map(|x| [(x as f32, 0.0), (x as f32, last_y)])
                .chain((0..h).flat_map(|y| [(0.0, y as f32), (last_x, y as f32)]))
                .map(|(x, y)| {
                    let (sx, sy) = warp.to_source(x, y).unwrap();
                    sx.min(sy).min(last_x - sx).min(last_y - sy)
                })
                .fold(f32::MAX, f32::min)
        };
        for (k1, k2, k3, below_one) in [(0.002, -0.06, 0.004, true), (-0.01, 0.04, -0.02, false)] {
            let params = GeometryParams {
                lens_model: crate::lens_correction::MODEL_PTLENS_UNSCALED,
                lens_dist_k1: k1,
                lens_dist_k2: k2,
                lens_dist_k3: k3,
                lens_fill_exact: true,
                ..Default::default()
            };
            let warp = WarpPoints::new(&params, w, h);
            let zoom = warp.framing_zoom();
            assert_eq!(zoom < 1.0, below_one, "{zoom}");
            // Inside, within the scan's 0.01 px allowance.
            let margin = border(&warp);
            assert!((0.0..0.02).contains(&margin), "{zoom}: {margin}");
            assert_eq!((warp.lcx, warp.lcy), (599.5, 399.5));
            let wider = WarpPoints {
                auto_crop_scale: zoom * (1.0 - 1e-4),
                ..warp
            };
            assert!(border(&wider) < 0.0, "{zoom}");
        }
    }

    #[test]
    fn the_auto_crop_scale_fills_the_frame_for_pincushion_amounts() {
        let (w, h) = (3000.0f32, 2000.0f32);
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let half_diagonal = (cx * cx + cy * cy).sqrt();
        for amount in [30.0f32, 100.0] {
            let params = GeometryParams {
                distortion: amount,
                ..Default::default()
            };
            let s = compute_lens_auto_crop_scale(&params, w, h);
            // The top edge's middle, divided by the zoom and mapped, stays
            // inside the frame (the inherited one-pass scale left black rows).
            let r = cy / s;
            let source = r * manual_distortion_factor((r / half_diagonal).powi(2), amount as f64);
            assert!(
                source <= cy + 1e-6,
                "{amount}: zoom {s} maps the edge to {source}"
            );
            assert!(s > 1.0);
        }
        // Barrel amounts need no zoom.
        let params = GeometryParams {
            distortion: -80.0,
            ..Default::default()
        };
        assert_eq!(compute_lens_auto_crop_scale(&params, w, h), 1.0);
    }

    #[test]
    fn an_exact_lens_zoom_is_the_framing_unless_an_edge_needs_more() {
        let (w, h) = (3000.0f32, 2000.0f32);
        // A zoom that keeps every edge inside (the top edge's middle maps
        // just inside, as Sony's camera framing): exactly that zoom, where
        // the warp's own framing adds its margin on top.
        let framed = GeometryParams {
            lens_distortion_enabled: true,
            lens_distortion_amount: 1.0,
            lens_profile_exact: true,
            lens_model: 1,
            lens_dist_k3: -0.0215,
            lens_zoom: 1.01,
            ..Default::default()
        };
        let exact = GeometryParams {
            lens_zoom_exact: true,
            ..framed.clone()
        };
        assert_eq!(compute_lens_auto_crop_scale(&exact, w, h), 1.01f32 as f64);
        assert!(compute_lens_auto_crop_scale(&framed, w, h) > 1.01f32 as f64 + 1e-3);
        // A zoom too small for the edges grows until they stay inside.
        let short = GeometryParams {
            lens_zoom: 1.0,
            lens_dist_k3: -0.06,
            ..exact
        };
        let s = compute_lens_auto_crop_scale(&short, w, h);
        let source = |r: f64| {
            let c = short.lens_dist_k3 as f64;
            r * (c * r + 1.0 - c)
        };
        let edge = 1000.0 / 1500.0f64.hypot(1000.0);
        assert!(s > 1.0 && source(edge / s) <= edge + 1e-9, "zoom {s}");
    }

    /// A compact's built-in correction stood in for by lensfun
    /// (`LensDistortionParams::keeping_centre_scale`): a strong barrel
    /// mapped corner to corner would frame at the widest fill, showing more
    /// field than the uncorrected photo's centre scale; it keeps that scale
    /// instead (the PowerShot G7 X's wide end as the default resolves it).
    #[test]
    fn a_built_in_framing_keeps_the_centre_scale_of_a_strong_barrel() {
        let (w, h) = (5472.0f32, 3648.0f32);
        let (a, b, c) = (0.25746152609592377, -0.578546185682173, 0.05287245978667535);
        let d = 1.0 - a - b - c;
        let filled = GeometryParams {
            lens_distortion_enabled: true,
            lens_distortion_amount: 1.0,
            lens_model: 1,
            lens_dist_k1: a as f32,
            lens_dist_k2: b as f32,
            lens_dist_k3: c as f32,
            ..Default::default()
        };
        let widest = compute_lens_auto_crop_scale(&filled, w, h);
        // The centre's scale against the uncorrected photo is zoom / d.
        assert!(widest / d < 0.93, "widest fill {widest}, d {d}");
        let params = crate::lens_correction::LensDistortionParams::ptlens(a, b, c, [0.0; 3])
            .keeping_centre_scale();
        let framed = GeometryParams {
            lens_zoom: serde_json::to_value(&params).unwrap()["zoom"]
                .as_f64()
                .unwrap() as f32,
            ..filled
        };
        let scale = compute_lens_auto_crop_scale(&framed, w, h);
        assert!(
            ((scale / d) - 1.0).abs() < 1e-6,
            "centre scale {}",
            scale / d
        );
    }
}

#[cfg(test)]
mod manual_transform_tests {
    use super::*;

    /// The homography in half diagonals, normalised to h[2][2] = 1.
    fn normalised(params: &GeometryParams, width: f64, height: f64) -> [[f64; 3]; 3] {
        let hd = width.hypot(height) / 2.0;
        let m = manual_transform(params, width, height);
        let h = [
            [m[0][0], m[0][1], m[0][2] / hd],
            [m[1][0], m[1][1], m[1][2] / hd],
            [m[2][0] * hd, m[2][1] * hd, m[2][2]],
        ];
        h.map(|row| row.map(|v| v / h[2][2]))
    }

    #[test]
    fn transform_sliders_follow_camera_raw() {
        let (w, h) = (6000.0, 4000.0);
        let close = |a: f64, b: f64| (a - b).abs() < 2e-3;
        // Camera Raw, D850 frame (notes: reference/transform.md).
        let v50 = normalised(
            &GeometryParams {
                vertical: 50.0,
                ..Default::default()
            },
            w,
            h,
        );
        assert!(close(v50[2][1], -0.3) && close(v50[1][1], 1.1074) && close(v50[0][0], 1.0));
        let v100 = normalised(
            &GeometryParams {
                vertical: 100.0,
                ..Default::default()
            },
            w,
            h,
        );
        assert!(close(v100[2][1], -0.6) && close(v100[1][1], 1.6799));
        // Combined perspective stretches along p only.
        let both = normalised(
            &GeometryParams {
                vertical: 50.0,
                horizontal: 50.0,
                ..Default::default()
            },
            w,
            h,
        );
        assert!(close(both[0][0], 1.1381) && close(both[0][1], 0.1379));
        let a50 = normalised(
            &GeometryParams {
                aspect: 50.0,
                ..Default::default()
            },
            w,
            h,
        );
        assert!(close(a50[0][0], 0.9535) && close(a50[1][1], 1.0488));
        let r5 = normalised(
            &GeometryParams {
                rotate: 5.0,
                ..Default::default()
            },
            w,
            h,
        );
        assert!(close(r5[1][0], 0.0872) && close(r5[0][1], -0.0871));
        // Offsets: 0.811 of the width / height per 100, Y up.
        let x20 = manual_transform(
            &GeometryParams {
                x_offset: 20.0,
                ..Default::default()
            },
            w,
            h,
        );
        assert!((x20[0][2] - 0.2 * 0.811 * w).abs() < 1e-6);
        let y20 = manual_transform(
            &GeometryParams {
                y_offset: 20.0,
                ..Default::default()
            },
            w,
            h,
        );
        assert!((y20[1][2] + 0.2 * 0.811 * h).abs() < 1e-6);
        // Rotate first, then perspective: p turns with the frame.
        let v50r5 = normalised(
            &GeometryParams {
                vertical: 50.0,
                rotate: 5.0,
                ..Default::default()
            },
            w,
            h,
        );
        assert!(close(v50r5[2][0], -0.0262) && close(v50r5[1][0], 0.0965));
        assert_eq!(
            manual_transform(&GeometryParams::default(), w, h),
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        );
    }
}

#[cfg(test)]
mod warp_points_tests {
    use super::*;

    /// A frame whose red and green channels are each pixel's own x and y.
    fn coordinates(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb32F(image::ImageBuffer::from_fn(width, height, |x, y| {
            image::Rgb([x as f32, y as f32, 0.0])
        }))
    }

    /// Lateral CA growing only with the radius itself (lensfun's poly3
    /// linear term, neutral constant and quadratic terms) is a warp.
    #[test]
    fn a_linear_only_lateral_ca_is_no_identity() {
        let params = get_geometry_params_from_json(&serde_json::json!({
            "lensDistortionParams": {"tca_vr1": 0.0004, "convention": 1}
        }));
        assert!(!is_geometry_identity(&params));
        let blue = GeometryParams {
            tca_vb1: -0.0003,
            ..Default::default()
        };
        assert!(!is_geometry_identity(&blue));
        assert!(is_geometry_identity(&GeometryParams::default()));
    }

    /// A warp that moves no pixel (vignetting only, automatic CA that found
    /// nothing) keeps the last row and column instead of leaving them black.
    #[test]
    fn unmoved_warps_keep_the_last_row_and_column() {
        let (w, h) = (64u32, 48u32);
        let grey = image::Rgb([0.5f32, 0.5, 0.5]);
        let flat = DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(w, h, grey));
        let vignette = get_geometry_params_from_json(&serde_json::json!({
            "lensVignetteAmount": 50.0, "lensDistortionParams": {"vig_k1": -0.3}
        }));
        let auto_ca = GeometryParams {
            auto_ca: true,
            auto_ca_version: 3,
            ..Default::default()
        };
        for (name, params) in [("vignette", vignette), ("auto CA", auto_ca)] {
            assert!(!is_geometry_identity(&params), "{name}");
            let out = warp_image_geometry(&flat, params).unwrap().into_rgb32f();
            for (x, y) in [(w - 1, 10), (10, h - 1), (w - 1, h - 1)] {
                let inner = out.get_pixel(x.min(w - 2), y.min(h - 2))[0];
                let edge = out.get_pixel(x, y)[0];
                assert!(
                    edge > 0.4 && (edge - inner).abs() < 0.05,
                    "{name} ({x},{y}): {edge} vs {inner}"
                );
            }
        }
    }

    /// Lens vignetting is a loss of linear light: on a photograph's
    /// sRGB-encoded values it lifts the decoded light by the model's gain,
    /// as on a RAW's linear decode, in the f64 and the f32 warp alike. (It
    /// lifted the encoded values: about the gain to the 2.4th power in light,
    /// notes: parity-gaps/G71.) Values above 1 are not clamped.
    #[test]
    fn vignetting_lifts_encoded_photographs_in_linear_light() {
        let (w, h) = (64u32, 48u32);
        let decode = |v: f32| ((v + 0.055) / 1.055).powf(2.4);
        for version in [1, F32_WARP_RENDER_VERSION] {
            let recipe = serde_json::json!({
                "renderVersion": version, "lensDistortionParams": {"vig_k1": -0.3}
            });
            for value in [0.5f32, 1.2] {
                let flat = DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(
                    w,
                    h,
                    image::Rgb([value; 3]),
                ));
                let linear = apply_geometry_warp(&flat, &recipe, true).unwrap();
                let encoded = apply_geometry_warp(&flat, &recipe, false).unwrap();
                let (linear, encoded) = (linear.to_rgb32f(), encoded.to_rgb32f());
                let corner_gain = linear.get_pixel(0, 0)[0] / value;
                assert!(corner_gain > 1.2, "{version}: {corner_gain}");
                for (l, e) in linear.pixels().zip(encoded.pixels()) {
                    let gain = l[0] / value;
                    let lifted = decode(e[0]) / decode(value);
                    assert!(
                        (lifted / gain - 1.0).abs() < 1e-4,
                        "{version} {value}: light × {lifted}, gain {gain}"
                    );
                }
            }
        }
    }

    /// With the camera's framing exact (no margin), a binding edge still
    /// keeps its last row and column (barrel data whose edges move out).
    #[test]
    fn an_exact_lens_zoom_leaves_no_black_border() {
        let (w, h) = (1500u32, 1000u32);
        let grey = image::Rgb([0.5f32, 0.5, 0.5]);
        let flat = DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(w, h, grey));
        // The last: a maximum inside the top edge, between its middle and
        // corner (PTLens b −0.3, c 0.414).
        for (k2, k3, zoom) in [
            (0.0f32, -0.02f32, 1.0f32),
            (0.0, -0.0215, 1.01),
            (0.0, -0.06, 1.0),
            (-0.3, 0.414, 1.0),
        ] {
            let params = GeometryParams {
                lens_distortion_enabled: true,
                lens_distortion_amount: 1.0,
                lens_profile_exact: true,
                lens_model: 1,
                lens_dist_k2: k2,
                lens_dist_k3: k3,
                lens_zoom: zoom,
                lens_zoom_exact: true,
                ..Default::default()
            };
            let out = warp_image_geometry(&flat, params).unwrap().into_rgb32f();
            let border = (0..w)
                .flat_map(|x| [(x, 0), (x, h - 1)])
                .chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]));
            for (x, y) in border {
                let value = out.get_pixel(x, y)[0];
                assert!(
                    value > 0.4,
                    "k2 {k2} k3 {k3} zoom {zoom}: ({x},{y}) = {value}"
                );
            }
        }
    }

    /// Lens model 2 (a camera's knot table, `RadialTable`) maps like the
    /// formula models everywhere a warp is used: the image warp, its
    /// inverse, point mapping both ways and the frame's zoom, which leaves
    /// no black border.
    #[test]
    fn a_tabulated_lens_distortion_warps_like_its_table_everywhere() {
        let (w, h) = (1500u32, 1000u32);
        // RX100 III knots (strong barrel), as the warp's T(q) = z k(z q).
        let knots = [
            1265.0f64, 1218.0, 1083.0, 860.0, 562.0, 209.0, -179.0, -580.0, -972.0, -1353.0,
            -1725.0,
        ];
        let zoom = 1.15f64;
        let table: Vec<f32> = knots
            .iter()
            .map(|v| (zoom * (1.0 + v / 16384.0)) as f32)
            .collect();
        let end = (1.0 / zoom) as f32;
        let recipe = json!({
            "lensCorrectionMode": "camera",
            "lensDistortionParams": {"k1": 0.0, "k2": 0.0, "k3": 0.0, "model": 2,
                "tca_vr": 1.0, "tca_vb": 1.0, "vig_k1": 0.0, "vig_k2": 0.0, "vig_k3": 0.0,
                "zoom": zoom, "exact_zoom": true, "table": table, "table_end": end},
        });
        let params = get_geometry_params_from_json(&recipe);
        assert_eq!((params.lens_model, params.lens_table.len()), (2, 11));
        assert!(!is_geometry_identity(&params));
        let lens = RadialTable::new(
            &table.iter().map(|&v| f64::from(v)).collect::<Vec<_>>(),
            f64::from(end),
        )
        .unwrap();
        let scale = compute_lens_auto_crop_scale(&params, w as f32, h as f32);
        // The top edge's middle samples just beyond the frame at the
        // table's own zoom: zoomed in a little further.
        assert!((zoom..zoom * 1.001).contains(&scale), "{scale}");
        let points = WarpPoints::new(&params, w, h);
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let hd = cx.hypot(cy);
        for (x, y) in [
            (10.0f32, 20.0f32),
            (750.0, 3.0),
            (1400.0, 900.0),
            (900.0, 600.0),
        ] {
            let (sx, sy) = points.to_source(x, y).unwrap();
            // The table's own mapping.
            let r = (x as f64 - cx).hypot(y as f64 - cy) / hd / scale;
            let expected = r * lens.at(r) * hd;
            let got = (sx as f64 - cx).hypot(sy as f64 - cy);
            assert!(
                (got - expected).abs() < 1e-2,
                "({x},{y}): {got} vs {expected}"
            );
            // Back again.
            let (bx, by) = points.to_output(sx, sy).unwrap();
            assert!(
                (bx - x).abs() < 1e-2 && (by - y).abs() < 1e-2,
                "({x},{y}) -> ({bx},{by})"
            );
            let (px, py) = inverse_transform_point(x as f64, y as f64, w as f64, h as f64, &recipe);
            assert!((px - sx as f64).abs() < 1e-2 && (py - sy as f64).abs() < 1e-2);
        }
        // The image warp: no black border; unwarping returns the frame.
        let flat = DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(
            w,
            h,
            image::Rgb([0.5f32; 3]),
        ));
        let out = warp_image_geometry(&flat, params.clone())
            .unwrap()
            .into_rgb32f();
        for (x, y) in (0..w)
            .flat_map(|x| [(x, 0), (x, h - 1)])
            .chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]))
        {
            assert!(out.get_pixel(x, y)[0] > 0.4, "({x},{y})");
        }
        let image = coordinates(w, h);
        let back = unwarp_image_geometry(
            &warp_image_geometry(&image, params.clone()).unwrap(),
            params,
        )
        .into_rgb32f();
        let source = image.to_rgb32f();
        for (x, y) in [(400u32, 300u32), (750, 500), (1100, 700)] {
            let (a, b) = (back.get_pixel(x, y), source.get_pixel(x, y));
            assert!(
                (a[0] - b[0]).abs() < 0.05 && (a[1] - b[1]).abs() < 0.05,
                "({x},{y}): {a:?} vs {b:?}"
            );
        }
    }

    /// Lens model 3 (a camera's knots at their own radii, linear in r²,
    /// `RadialTable::knots`) maps like its table in the warp, its inverse,
    /// point mapping and the frame's zoom.
    #[test]
    fn a_knot_table_lens_distortion_warps_like_its_table() {
        let (w, h) = (1500u32, 1000u32);
        // X-T5 + XF18mm knots (barrel) from the centre, as T(q) = z k(z q).
        let values = [
            0.0f64, -0.7726, -1.6704, -2.5795, -3.4967, -4.4829, -5.5478, -6.7090, -8.0085, -9.3079,
        ];
        let zoom = 1.06f64;
        let table: Vec<f32> = values
            .iter()
            .map(|v| (zoom * (1.0 + v / 100.0)) as f32)
            .collect();
        let radii: Vec<f32> = (0..10)
            .map(|i| ((i as f64 / 8.0).sqrt() / zoom) as f32)
            .collect();
        let recipe = json!({
            "lensCorrectionMode": "camera",
            "lensDistortionParams": {"k1": 0.0, "k2": 0.0, "k3": 0.0, "model": 3,
                "tca_vr": 1.0, "tca_vb": 1.0, "vig_k1": 0.0, "vig_k2": 0.0, "vig_k3": 0.0,
                "zoom": zoom, "exact_zoom": true, "table": table, "table_radii": radii},
        });
        let params = get_geometry_params_from_json(&recipe);
        assert_eq!(
            (
                params.lens_model,
                params.lens_table.len(),
                params.lens_table_radii.len()
            ),
            (3, 10, 10)
        );
        assert!(!is_geometry_identity(&params));
        let lens = RadialTable::knots(
            &radii.iter().map(|&r| f64::from(r)).collect::<Vec<_>>(),
            &table.iter().map(|&v| f64::from(v)).collect::<Vec<_>>(),
        )
        .unwrap();
        let scale = compute_lens_auto_crop_scale(&params, w as f32, h as f32);
        assert!((zoom * 0.9999..zoom * 1.01).contains(&scale), "{scale}");
        let points = WarpPoints::new(&params, w, h);
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let hd = cx.hypot(cy);
        for (x, y) in [
            (10.0f32, 20.0f32),
            (750.0, 3.0),
            (1400.0, 900.0),
            (900.0, 600.0),
            (760.0, 510.0),
        ] {
            let (sx, sy) = points.to_source(x, y).unwrap();
            let r = (x as f64 - cx).hypot(y as f64 - cy) / hd / scale;
            let expected = r * lens.at(r) * hd;
            let got = (sx as f64 - cx).hypot(sy as f64 - cy);
            assert!(
                (got - expected).abs() < 1e-2,
                "({x},{y}): {got} vs {expected}"
            );
            let (bx, by) = points.to_output(sx, sy).unwrap();
            assert!(
                (bx - x).abs() < 1e-2 && (by - y).abs() < 1e-2,
                "({x},{y}) -> ({bx},{by})"
            );
            let (px, py) = inverse_transform_point(x as f64, y as f64, w as f64, h as f64, &recipe);
            assert!((px - sx as f64).abs() < 1e-2 && (py - sy as f64).abs() < 1e-2);
        }
        let flat = DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(
            w,
            h,
            image::Rgb([0.5f32; 3]),
        ));
        let out = warp_image_geometry(&flat, params).unwrap().into_rgb32f();
        for (x, y) in (0..w)
            .flat_map(|x| [(x, 0), (x, h - 1)])
            .chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]))
        {
            assert!(out.get_pixel(x, y)[0] > 0.4, "({x},{y})");
        }
    }

    /// At a distortion amount of 0 the exact framing moves no pixel: the
    /// same image as with the distortion switched off.
    #[test]
    fn an_exact_lens_zoom_at_zero_amount_is_the_unwarped_image() {
        let (w, h) = (600u32, 400u32);
        let image = coordinates(w, h);
        let exact = GeometryParams {
            lens_distortion_enabled: true,
            lens_distortion_amount: 0.0,
            lens_profile_exact: true,
            lens_model: 1,
            lens_dist_k3: -0.02,
            lens_zoom: 1.0,
            lens_zoom_exact: true,
            ..Default::default()
        };
        assert_eq!(
            compute_lens_auto_crop_scale(&exact, w as f32, h as f32),
            1.0
        );
        let off = GeometryParams {
            lens_distortion_enabled: false,
            ..exact.clone()
        };
        let a = warp_image_geometry(&image, exact).unwrap().into_rgb32f();
        let b = warp_image_geometry(&image, off).unwrap().into_rgb32f();
        assert_eq!(a.as_raw(), b.as_raw());
    }

    /// Samsung's model in camera mode: an output pixel at r pixels from the
    /// centre samples the frame at r (c0 + c1 r² + c2 r⁴), r in the frame's
    /// own pixels, without any further zoom (barrel data stay inside).
    #[test]
    fn samsung_camera_data_sample_the_cameras_pixel_radius_polynomial() {
        let (w, h) = (1200u32, 800u32);
        let half_diagonal = (w as f64).hypot(h as f64) / 2.0;
        // NX200 + 16 mm's coefficients, scaled to this frame's radius.
        let s = 3288.0 / half_diagonal;
        let c1 = -8576e-12 * s * s;
        let c2 = 1672e-19 * s.powi(4);
        let data = crate::embedded_lens::samsung_curve(
            &[1.0, 0.0, -8576.0, -12.0, 1672.0, -19.0, 0.0, 0.0],
            half_diagonal * s,
        )
        .expect("Samsung model");
        let params = crate::embedded_lens::to_params(&data).expect("parameters");
        let adjustments = serde_json::json!({
            "lensCorrectionMode": "camera",
            "lensDistortionParams": params,
        });
        let geometry = get_geometry_params_from_json(&adjustments);
        assert_eq!(
            compute_lens_auto_crop_scale(&geometry, w as f32, h as f32),
            1.0
        );
        let out = warp_image_geometry(&coordinates(w, h), geometry)
            .unwrap()
            .into_rgb32f();
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        for (x, y) in [
            (1100u32, 700u32),
            (100, 100),
            (600, 50),
            (900, 400),
            (1199, 799),
        ] {
            let (dx, dy) = (x as f64 - cx, y as f64 - cy);
            let r2 = dx * dx + dy * dy;
            let k = 1.0 + c1 * r2 + c2 * r2 * r2;
            let pixel = out.get_pixel(x, y);
            let (sx, sy) = (pixel[0] as f64, pixel[1] as f64);
            assert!(
                (sx - (cx + dx * k)).abs() < 0.02 && (sy - (cy + dy * k)).abs() < 0.02,
                "({x},{y}) samples ({sx},{sy}), expected ({},{})",
                cx + dx * k,
                cy + dy * k
            );
        }
    }

    /// A distortion centre off the frame's centre (Nikon Z's per-shot
    /// optical centre, `centre_x`/`centre_y`): the zoom and the distortion
    /// run about it, so an output pixel at q samples o + (q − o) T(|q − o|)
    /// with o that centre, in the image warp, its inverse, the point
    /// mappings and `inverse_transform_point`, with no black border; without
    /// the camera's exact framing the offset is not read.
    #[test]
    fn an_off_centre_lens_distortion_runs_about_its_centre_everywhere() {
        let (w, h) = (1200u32, 800u32);
        let hd = (w as f64).hypot(h as f64) / 2.0;
        let (ox, oy) = (-0.05f64, 0.02f64);
        let lens = serde_json::json!({"k1": 0.012, "k2": -0.03, "k3": 0.01, "model": 1,
            "zoom": 1.01, "exact_zoom": true, "centre_x": ox, "centre_y": oy});
        let adjustments = serde_json::json!({
            "lensCorrectionMode": "camera", "lensDistortionParams": lens,
        });
        let geometry = get_geometry_params_from_json(&adjustments);
        assert_eq!(geometry.lens_centre, [ox as f32, oy as f32]);
        let zoom = compute_lens_auto_crop_scale(&geometry, w as f32, h as f32);
        assert!(zoom >= 1.01f32 as f64 && zoom < 1.03, "zoom {zoom}");
        let (lx, ly) = (w as f64 / 2.0 + ox * hd, h as f64 / 2.0 + oy * hd);
        let ptlens = |r: f64| {
            let (a, b, c) = (0.012f32 as f64, -0.03f32 as f64, 0.01f32 as f64);
            a * r * r * r + b * r * r + c * r + 1.0 - a - b - c
        };
        let expected = |x: f64, y: f64| {
            let (dx, dy) = ((x - lx) / zoom, (y - ly) / zoom);
            let k = ptlens(dx.hypot(dy) / hd);
            (lx + dx * k, ly + dy * k)
        };
        let out = warp_image_geometry(&coordinates(w, h), geometry.clone())
            .unwrap()
            .into_rgb32f();
        let points = WarpPoints::new(&geometry, w, h);
        for (x, y) in [
            (1100u32, 700u32),
            (100, 100),
            (600, 50),
            (900, 400),
            (lx as u32, ly as u32),
        ] {
            let (ex, ey) = expected(x as f64, y as f64);
            let pixel = out.get_pixel(x, y);
            let close = |a: f64, b: f64| (a - b).abs() < 0.02;
            assert!(
                close(pixel[0] as f64, ex) && close(pixel[1] as f64, ey),
                "({x},{y}) samples ({},{}), expected ({ex},{ey})",
                pixel[0],
                pixel[1]
            );
            let (sx, sy) = points.to_source(x as f32, y as f32).unwrap();
            assert!(
                close(sx as f64, ex) && close(sy as f64, ey),
                "to_source ({x},{y})"
            );
            let (bx, by) = points.to_output(sx, sy).unwrap();
            assert!(
                close(bx as f64, x as f64) && close(by as f64, y as f64),
                "to_output ({x},{y})"
            );
            let (px, py) =
                inverse_transform_point(x as f64, y as f64, w as f64, h as f64, &adjustments);
            assert!(
                close(px, ex) && close(py, ey),
                "inverse_transform_point ({x},{y})"
            );
        }
        // The unwarp brings the warped frame back.
        let back = unwarp_image_geometry(&DynamicImage::ImageRgb32F(out.clone()), geometry.clone())
            .into_rgb32f();
        let pixel = back.get_pixel(300, 500);
        assert!(
            (pixel[0] - 300.0).abs() < 0.1 && (pixel[1] - 500.0).abs() < 0.1,
            "{pixel:?}"
        );
        // No black border.
        let grey = image::Rgb([0.5f32, 0.5, 0.5]);
        let flat = DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(w, h, grey));
        let framed = warp_image_geometry(&flat, geometry.clone())
            .unwrap()
            .into_rgb32f();
        let border = (0..w)
            .flat_map(|x| [(x, 0), (x, h - 1)])
            .chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]));
        for (x, y) in border {
            assert!(framed.get_pixel(x, y)[0] > 0.4, "({x},{y})");
        }
        // The f32 warp (renderVersion 6) samples where the f64 warp does.
        let p = warp_f32_displacement(&geometry, 8256, 5504, 13);
        assert!(p.pixels > 200_000 && p.new.0 < 0.005, "{p:?}");
        // Without the camera's exact framing the offset is not read, and
        // without an offset the warp is the centred one.
        let mut loose = adjustments.clone();
        loose["lensDistortionParams"]["exact_zoom"] = serde_json::json!(false);
        let mut centred = loose.clone();
        centred["lensDistortionParams"]["centre_x"] = serde_json::json!(0.0);
        centred["lensDistortionParams"]["centre_y"] = serde_json::json!(0.0);
        let [a, b] = [loose, centred].map(|a| {
            warp_image_geometry(&coordinates(w, h), get_geometry_params_from_json(&a))
                .unwrap()
                .into_rgb32f()
                .into_raw()
        });
        assert!(a == b);
    }

    #[test]
    fn warp_points_land_where_the_image_warp_samples() {
        let (w, h) = (240u32, 160u32);
        let image = coordinates(w, h);
        for adjustments in [
            serde_json::json!({"transformVertical": 30.0, "transformRotate": -4.0}),
            serde_json::json!({"transformHorizontal": -20.0, "transformScale": 90.0, "transformXOffset": 5.0}),
            serde_json::json!({"lensDistortionParams": {"k1": -0.1, "k2": 0.02, "k3": 0.0, "model": 0}}),
            serde_json::json!({"transformDistortion": 35.0, "transformAspect": 20.0}),
        ] {
            let params = get_geometry_params_from_json(&adjustments);
            let points = WarpPoints::new(&params, w, h);
            let warped = warp_image_geometry(&image, params.clone())
                .unwrap()
                .into_rgb32f();
            let unwarped = unwarp_image_geometry(&image, params).into_rgb32f();
            let mut checked = 0;
            for y in (20..h - 20).step_by(7) {
                for x in (20..w - 20).step_by(7) {
                    // A linear ramp interpolates exactly: the warped image's
                    // value is the source point it sampled.
                    let p = warped.get_pixel(x, y);
                    if p[0] > 2.0 && p[1] > 2.0 && p[0] < w as f32 - 3.0 && p[1] < h as f32 - 3.0 {
                        let (sx, sy) = points.to_source(x as f32, y as f32).unwrap();
                        assert!(
                            (sx - p[0]).abs() < 0.05 && (sy - p[1]).abs() < 0.05,
                            "{adjustments} to_source({x},{y}) = ({sx},{sy}), warp sampled ({},{})",
                            p[0],
                            p[1]
                        );
                        // And back: the source point lands on the pixel.
                        let (ox, oy) = points.to_output(sx, sy).unwrap();
                        assert!((ox - x as f32).abs() < 0.05 && (oy - y as f32).abs() < 0.05);
                        checked += 1;
                    }
                    let q = unwarped.get_pixel(x, y);
                    if q[0] > 2.0 && q[1] > 2.0 && q[0] < w as f32 - 3.0 && q[1] < h as f32 - 3.0 {
                        let (ox, oy) = points.to_output(x as f32, y as f32).unwrap();
                        assert!(
                            (ox - q[0]).abs() < 0.05 && (oy - q[1]).abs() < 0.05,
                            "{adjustments} to_output({x},{y}) = ({ox},{oy}), unwarp sampled ({},{})",
                            q[0],
                            q[1]
                        );
                    }
                }
            }
            assert!(checked > 300, "{adjustments}: {checked}");
        }
    }
}

#[cfg(test)]
mod region_tests {
    use super::*;
    use crate::adjustment_utils::apply_spatial_transformations;

    fn frame(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb32F(image::ImageBuffer::from_fn(width, height, |x, y| {
            let v = |c: u32| ((x * 37 + y * 101 + c * 13 + x * y % 7) % 211) as f32 / 97.0;
            image::Rgb([v(0), v(1) * 0.5, v(2) + 0.25])
        }))
    }

    fn bits(image: &DynamicImage) -> Vec<u32> {
        match image {
            DynamicImage::ImageRgb32F(i) => i.as_raw().iter().map(|v| v.to_bits()).collect(),
            DynamicImage::ImageRgba32F(i) => i.as_raw().iter().map(|v| v.to_bits()).collect(),
            _ => panic!("float images only"),
        }
    }

    /// Columns `cols` of rows `rows` of an RGB frame `width` wide.
    fn crop_rows(raw: &[f32], width: u32, cols: (u32, u32), rows: (u32, u32)) -> Vec<f32> {
        let stride = width as usize * 3;
        (rows.0..rows.1)
            .flat_map(|y| {
                let start = y as usize * stride;
                raw[start + cols.0 as usize * 3..start + cols.1 as usize * 3].to_vec()
            })
            .collect()
    }

    fn recipes() -> Vec<Value> {
        let lens = json!({"k1": -0.12, "k2": 0.03, "k3": 0.0, "model": 0,
            "tca_vr": 1.0012, "tca_vb": 0.9991, "tca_vr2": 0.0004, "vig_k1": -0.4, "vig_k2": 0.1});
        vec![
            json!({}),
            json!({"crop": {"x": 31.0, "y": 17.4, "width": 180.0, "height": 120.0}}),
            json!({"lensDistortionParams": lens}),
            json!({"lensDistortionParams": {"k1": 0.02, "k2": -0.01, "k3": 0.004, "model": 1},
                "lensCorrectionMode": "camera"}),
            json!({"lensDistortionParams": lens, "orientationSteps": 1, "flipHorizontal": true,
                "crop": {"x": 10.0, "y": 22.0, "width": 150.0, "height": 230.0}}),
            json!({"transformVertical": 25.0, "transformRotate": -3.0, "rotation": 3.5,
                "crop": {"x": 20.0, "y": 15.0, "width": 240.0, "height": 160.0}}),
            json!({"transformDistortion": 35.0, "orientationSteps": 2, "flipVertical": true}),
            json!({"rotation": -12.25, "orientationSteps": 3}),
            // A warp that moves no pixel samples the last row and column.
            json!({"lensVignetteAmount": 50.0, "lensDistortionParams": {"vig_k1": -0.3}}),
            json!({"transformHorizontal": -20.0, "transformScale": 90.0, "transformXOffset": 5.0,
                "lensDistortionParams": lens, "rotation": 1.0}),
        ]
        .into_iter()
        // Each also with the f32 warp (`F32_WARP_RENDER_VERSION`).
        .flat_map(|recipe| {
            let mut single = recipe.clone();
            single[RENDER_VERSION_KEY] = json!(F32_WARP_RENDER_VERSION);
            [recipe, single]
        })
        .collect()
    }

    #[test]
    fn a_window_of_held_rows_holds_their_pixels() {
        let (w, h) = (9u32, 7u32);
        let raw: Vec<f32> = (0..w * h * 3).map(|v| v as f32).collect();
        // Rows 2..6 of the frame held, all columns.
        let held = SourceRows {
            pixels: &raw[2 * 27..6 * 27],
            width: w,
            height: h,
            row0: 2,
            col0: 0,
            cols: w,
        };
        let pixel = |s: &SourceRows, x: u32, y: u32| {
            let i = (((y - s.row0) * s.cols + (x - s.col0)) * 3) as usize;
            s.pixels[i..i + 3].to_vec()
        };
        for (cols, rows) in [((0, w), (3, 5)), ((2, 7), (2, 6)), ((8, 9), (5, 6))] {
            let window = held.window(cols, rows);
            let part = window.rows();
            assert_eq!(
                (part.row0, part.col0, part.cols),
                (rows.0, cols.0, cols.1 - cols.0)
            );
            assert_eq!(part.rows(), rows.1 - rows.0);
            assert_eq!(
                matches!(window.pixels, Cow::Borrowed(_)),
                cols == (0, w),
                "whole rows are borrowed"
            );
            for y in rows.0..rows.1 {
                for x in cols.0..cols.1 {
                    assert_eq!(pixel(&part, x, y), pixel(&held, x, y), "{x} {y}");
                }
            }
        }
    }

    #[test]
    fn a_region_is_the_same_pixels_as_the_whole_frame() {
        let (w, h) = (301u32, 211u32);
        let image = frame(w, h);
        let raw = image.as_rgb32f().unwrap().as_raw().clone();
        let mut checked = 0;
        for adjustments in recipes() {
            let warped = apply_geometry_warp(&image, &adjustments, true).unwrap();
            let (whole, _) = apply_spatial_transformations(warped, &adjustments);
            let (fw, fh) = whole.dimensions();
            for rect in [
                [0, 0, fw, fh],
                [5, 7, 40, 30],
                [fw / 3, fh / 2, 50, 41],
                [fw - 20, fh - 9, 60, 60],
                [0, fh - 1, 10, 10],
                [fw / 2, 0, 1, 1],
            ] {
                let plan = plan_transformed_region(w, h, &adjustments, rect).expect("plannable");
                assert_eq!(plan.frame, (fw, fh), "{adjustments}");
                let [x, y, rw, rh] = plan.rect;
                let expected = whole.crop_imm(x, y, rw, rh);
                // Only the planned rows and columns.
                let ((c0, c1), (r0, r1)) = (plan.cols, plan.rows);
                let part = crop_rows(&raw, w, (c0, c1), (r0, r1));
                let source = SourceRows {
                    pixels: &part,
                    width: w,
                    height: h,
                    row0: r0,
                    col0: c0,
                    cols: c1 - c0,
                };
                let region = transformed_region(&source, &adjustments, &plan, true)
                    .unwrap_or_else(|| panic!("{adjustments} {rect:?} {plan:?}"));
                assert_eq!(region.color(), expected.color(), "{adjustments} {rect:?}");
                assert_eq!(
                    region.dimensions(),
                    expected.dimensions(),
                    "{adjustments} {rect:?}"
                );
                assert_eq!(bits(&region), bits(&expected), "{adjustments} {rect:?}");
                // The whole frame as the source gives the same.
                let all = SourceRows::whole(&raw, w, h);
                let again = transformed_region(&all, &adjustments, &plan, true).unwrap();
                assert_eq!(bits(&again), bits(&expected), "{adjustments} {rect:?}");
                checked += 1;
            }
        }
        assert_eq!(checked, recipes().len() * 6);
    }

    #[test]
    fn a_region_with_measured_ca_is_the_same_pixels_given_the_estimate() {
        let (w, h) = (301u32, 211u32);
        let image = frame(w, h);
        let rgb = image.as_rgb32f().unwrap();
        let raw = rgb.as_raw().clone();
        let lens = json!({"k1": -0.12, "k2": 0.03, "k3": 0.0, "model": 0,
            "tca_vr": 1.0012, "tca_vb": 0.9991, "tca_vr2": 0.0004});
        for adjustments in [
            json!({"lensDistortionParams": {"k1": -0.1}, "autoCaVersion": 2}),
            json!({"lensDistortionParams": lens, "autoChromaticAberration": true,
                "rotation": 2.0, "crop": {"x": 20.0, "y": 15.0, "width": 240.0, "height": 160.0}}),
            json!({"lensDistortionParams": lens, "lensCorrectionMode": "camera", "autoCaVersion": 3}),
        ] {
            let params = get_geometry_params_from_json(&adjustments);
            assert!(params.auto_ca, "{adjustments}");
            let measures = RegionMeasures::of(rgb, &adjustments, true).unwrap();
            assert!(measures.ca.is_some());
            assert!(RegionMeasures::inputs_key(&adjustments).is_some());
            let warped = apply_geometry_warp(&image, &adjustments, true).unwrap();
            let (whole, _) = apply_spatial_transformations(warped, &adjustments);
            let (fw, fh) = whole.dimensions();
            for rect in [[0, 0, fw, fh], [5, 7, 40, 30], [fw - 20, fh - 9, 60, 60]] {
                // Without the estimate the warp cannot be planned.
                assert!(plan_transformed_region(w, h, &adjustments, rect).is_none());
                let plan = plan_transformed_region_with(w, h, &adjustments, rect, Some(measures))
                    .expect("plannable with the estimate");
                let [x, y, rw, rh] = plan.rect;
                let expected = whole.crop_imm(x, y, rw, rh);
                let ((c0, c1), (r0, r1)) = (plan.cols, plan.rows);
                let part = crop_rows(&raw, w, (c0, c1), (r0, r1));
                let source = SourceRows {
                    pixels: &part,
                    width: w,
                    height: h,
                    row0: r0,
                    col0: c0,
                    cols: c1 - c0,
                };
                let region = transformed_region(&source, &adjustments, &plan, true)
                    .unwrap_or_else(|| panic!("{adjustments} {rect:?}"));
                assert_eq!(bits(&region), bits(&expected), "{adjustments} {rect:?}");
            }
        }
        // No automatic lateral CA: no estimate, and none needed.
        assert_eq!(MeasuredCa::of(rgb, &json!({})), None);
        assert_eq!(RegionMeasures::inputs_key(&json!({})), None);
    }

    /// A smooth photograph with a fringed edge: low noise (fringe radius 3).
    fn fringed_frame(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb32F(image::ImageBuffer::from_fn(width, height, |x, y| {
            let base = 0.1 + 0.3 * x as f32 / width as f32 + 0.1 * y as f32 / height as f32;
            let edge = x as i64 - (width as i64 / 2 + (y as i64 / 9));
            let bright = if edge >= 0 { 0.6 } else { 0.0 };
            // Red leads and blue trails the edge by a pixel or two.
            let red = if (-1..2).contains(&edge) { 0.25 } else { 0.0 };
            let blue = if (-3..0).contains(&edge) { 0.2 } else { 0.0 };
            image::Rgb([base + bright + red, base + bright, base + bright + blue])
        }))
    }

    /// A diagonal bright edge whose blue is blurred wider (axial chromatic
    /// aberration): version 4's first stage corrects it along the edge.
    fn axial_frame(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb32F(image::ImageBuffer::from_fn(width, height, |x, y| {
            let d = (x as f32 * 0.83 + y as f32 * 0.56) - 0.5 * width as f32;
            let step = |s: f32| 0.02 + 0.78 / (1.0 + (-d / s).exp());
            image::Rgb([step(0.7), step(0.7), step(2.2)])
        }))
    }

    #[test]
    fn a_region_with_fringe_suppression_is_the_same_pixels_given_the_plan() {
        let (w, h) = (301u32, 211u32);
        let lens = json!({"k1": -0.12, "k2": 0.03, "k3": 0.0, "model": 0,
            "tca_vr": 1.0012, "tca_vb": 0.9991, "tca_vr2": 0.0004});
        let mut radii = std::collections::BTreeSet::new();
        for image in [frame(w, h), fringed_frame(w, h), axial_frame(w, h)] {
            let rgb = image.as_rgb32f().unwrap();
            let raw = rgb.as_raw().clone();
            for adjustments in [
                json!({"fringeVersion": 2}),
                json!({"fringeVersion": 1, "crop": {"x": 31.0, "y": 17.4, "width": 180.0, "height": 120.0}}),
                json!({"fringeVersion": 2, "lensDistortionParams": lens, "rotation": 2.0}),
                json!({"fringeVersion": 2, "lensDistortionParams": {"k1": -0.1}, "autoCaVersion": 2,
                    "orientationSteps": 1, "flipHorizontal": true}),
                json!({"fringeVersion": 3}),
                json!({"fringeVersion": 3, "lensDistortionParams": lens, "rotation": 2.0,
                    "crop": {"x": 31.0, "y": 17.4, "width": 180.0, "height": 120.0}}),
                json!({"fringeVersion": 4}),
                json!({"fringeVersion": 4, "lensDistortionParams": lens, "rotation": 2.0,
                    "crop": {"x": 31.0, "y": 17.4, "width": 180.0, "height": 120.0}}),
            ] {
                let measures = RegionMeasures::of(rgb, &adjustments, true).unwrap();
                let fringe = measures.fringe.expect("a fringe plan");
                radii.insert((fringe.radius, fringe.colour_lines, fringe.axial.is_some()));
                assert!(RegionMeasures::inputs_key(&adjustments).is_some());
                let warped = apply_geometry_warp(&image, &adjustments, true).unwrap();
                let plain = apply_spatial_transformations(warped.clone(), &adjustments)
                    .0
                    .into_owned();
                let fringed =
                    crate::edge_fringe::apply_for_recipe(warped, &adjustments, 1.0).unwrap();
                let (whole, _) = apply_spatial_transformations(fringed, &adjustments);
                assert_ne!(bits(&plain), bits(&whole), "the pass changes {adjustments}");
                let (fw, fh) = whole.dimensions();
                for rect in [
                    [0, 0, fw, fh],
                    [5, 7, 40, 30],
                    [fw / 3, fh / 2, 50, 41],
                    [fw - 20, fh - 9, 60, 60],
                ] {
                    // Without the plan the fringe pass cannot be planned.
                    assert!(plan_transformed_region(w, h, &adjustments, rect).is_none());
                    let plan =
                        plan_transformed_region_with(w, h, &adjustments, rect, Some(measures))
                            .expect("plannable with the measures");
                    let [x, y, rw, rh] = plan.rect;
                    let expected = whole.crop_imm(x, y, rw, rh);
                    let ((c0, c1), (r0, r1)) = (plan.cols, plan.rows);
                    let part = crop_rows(&raw, w, (c0, c1), (r0, r1));
                    let source = SourceRows {
                        pixels: &part,
                        width: w,
                        height: h,
                        row0: r0,
                        col0: c0,
                        cols: c1 - c0,
                    };
                    let region = transformed_region(&source, &adjustments, &plan, true)
                        .unwrap_or_else(|| panic!("{adjustments} {rect:?}"));
                    assert_eq!(bits(&region), bits(&expected), "{adjustments} {rect:?}");
                }
            }
        }
        // Both radii occur (noisy texture, smooth photograph), the colour
        // lines of version 3 on the smooth one, and version 4's
        // chromatic-aberration stage on both.
        assert_eq!(
            radii.into_iter().collect::<Vec<_>>(),
            vec![
                (2, false, false),
                (2, false, true),
                (3, false, false),
                (3, true, false),
                (3, true, true)
            ]
        );
    }

    #[test]
    fn a_small_region_reads_few_rows_and_refuses_too_few() {
        let (w, h) = (400u32, 300u32);
        let adjustments =
            json!({"lensDistortionParams": {"k1": -0.05, "k2": 0.0, "k3": 0.0, "model": 0}});
        let plan = plan_transformed_region(w, h, &adjustments, [180, 140, 40, 20]).unwrap();
        let ((c0, c1), (r0, r1)) = (plan.cols, plan.rows);
        assert!(r0 > 100 && r1 < 200, "{plan:?}");
        assert!(c0 > 150 && c1 < 250, "{plan:?}");
        let image = frame(w, h);
        let raw = image.as_rgb32f().unwrap().as_raw();
        let short_rows = crop_rows(raw, w, (c0, c1), (r0 + 1, r1));
        let short = SourceRows {
            pixels: &short_rows,
            width: w,
            height: h,
            row0: r0 + 1,
            col0: c0,
            cols: c1 - c0,
        };
        assert!(transformed_region(&short, &adjustments, &plan, true).is_none());
        let narrow_cols = crop_rows(raw, w, (c0 + 1, c1), (r0, r1));
        let narrow = SourceRows {
            pixels: &narrow_cols,
            width: w,
            height: h,
            row0: r0,
            col0: c0 + 1,
            cols: c1 - c0 - 1,
        };
        assert!(transformed_region(&narrow, &adjustments, &plan, true).is_none());
    }

    #[test]
    fn lens_blur_and_measured_ca_need_the_whole_frame() {
        let blur = json!({"lensBlurEnabled": true});
        assert!(plan_transformed_region(100, 80, &blur, [0, 0, 10, 10]).is_none());
        let auto_ca =
            json!({"lensDistortionParams": {"k1": -0.1}, "autoChromaticAberration": true});
        assert!(plan_transformed_region(100, 80, &auto_ca, [0, 0, 10, 10]).is_none());
        // New RAW edits measure it by default.
        let new_edit = json!({"lensDistortionParams": {"k1": -0.1}, "autoCaVersion": 2});
        assert!(plan_transformed_region(100, 80, &new_edit, [0, 0, 10, 10]).is_none());
    }

    #[test]
    fn the_measured_ca_default_gives_way_to_the_lens_data() {
        let params = |v: serde_json::Value| get_geometry_params_from_json(&v);
        // Saved recipes: only when switched on, with the first estimate.
        assert!(!params(json!({})).auto_ca);
        let on = params(json!({"autoChromaticAberration": true}));
        assert!(on.auto_ca && on.auto_ca_version == 1);
        // New edits: by default, unless the camera data or profile corrects CA.
        let new = params(json!({"autoCaVersion": 2}));
        assert!(new.auto_ca && new.auto_ca_version == 2 && !is_geometry_identity(&new));
        let camera = json!({"autoCaVersion": 2, "lensCorrectionMode": "camera",
            "lensDistortionParams": {"k1": 0.0, "tca_vr": 1.0004, "tca_vb": 0.9997}});
        assert!(!params(camera.clone()).auto_ca);
        let mut tca_off = camera.clone();
        tca_off["lensTcaEnabled"] = json!(false);
        assert!(params(tca_off).auto_ca);
        let mut forced = camera;
        forced["autoChromaticAberration"] = json!(true);
        assert!(params(forced).auto_ca);
        assert!(!params(json!({"autoCaVersion": 2, "autoChromaticAberration": false})).auto_ca);
    }

    #[test]
    fn version_3_competes_with_the_lens_data_unless_the_user_chose() {
        let params = |v: serde_json::Value| get_geometry_params_from_json(&v);
        let camera = json!({"autoCaVersion": 3, "lensCorrectionMode": "camera",
            "lensDistortionParams": {"k1": 0.0, "tca_vr": 1.0004, "tca_vb": 0.9997, "tca_vr2": 0.0002}});
        let p = params(camera.clone());
        assert!(p.auto_ca && p.auto_ca_versus_own);
        let own = own_tca_model(&p);
        assert!((own.red.0 - 0.0004).abs() < 1e-6 && (own.blue.0 + 0.0003).abs() < 1e-6);
        assert!((own.red.1 - 0.0002).abs() < 1e-9);
        // Without lens CA data version 3 is version 2: always measured.
        let p = params(json!({"autoCaVersion": 3}));
        assert!(p.auto_ca && !p.auto_ca_versus_own);
        // The user's choices: off keeps the camera data, on replaces it, a
        // changed CA amount is kept as set.
        let mut off = camera.clone();
        off["autoChromaticAberration"] = json!(false);
        assert!(!params(off).auto_ca);
        let mut on = camera.clone();
        on["autoChromaticAberration"] = json!(true);
        let p = params(on);
        assert!(p.auto_ca && !p.auto_ca_versus_own);
        let mut amount = camera.clone();
        amount["lensTcaAmount"] = json!(150);
        assert!(!params(amount).auto_ca);
        let mut disabled = camera;
        disabled["lensTcaEnabled"] = json!(false);
        let p = params(disabled);
        assert!(p.auto_ca && !p.auto_ca_versus_own);
    }
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;

    #[test]
    fn float_thumbnails_keep_their_values() {
        let image = DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(
            400,
            300,
            image::Rgb([0.1f32, 0.5, 0.9]),
        ));
        let small = thumbnail(&image, 160, 160).to_rgb32f();
        assert_eq!(small.dimensions(), (160, 120));
        let p = small.get_pixel(80, 60);
        for (v, want) in p.0.iter().zip([0.1, 0.5, 0.9]) {
            assert!((v - want).abs() < 1e-5, "{v} vs {want}");
        }
        // Integer images keep the crate's thumbnail.
        let eight = DynamicImage::ImageRgb8(image::ImageBuffer::from_pixel(
            400,
            300,
            image::Rgb([10, 128, 230]),
        ));
        assert_eq!(thumbnail(&eight, 160, 160), eight.thumbnail(160, 160));
    }
}

#[cfg(test)]
mod render_version_tests {
    use super::*;
    use serde_json::json;

    /// Non-RAW photos leave the knee of 12 out from `renderVersion` 21
    /// (clipped at their hue, 1); RAWs keep it, saved non-RAW edits of
    /// 12–20 keep theirs.
    #[test]
    fn non_raw_photos_leave_the_gamut_knee_out_from_render_version_21() {
        let mapping = |version: u64, is_raw: bool| {
            get_global_adjustments_from_json(&json!({ "renderVersion": version }), is_raw, None)
                .gamut_mapping
        };
        assert_eq!(mapping(SOURCE_GAMUT_RENDER_VERSION, false), 1);
        assert_eq!(mapping(SOURCE_GAMUT_RENDER_VERSION, true), 2);
        assert_eq!(mapping(SOURCE_GAMUT_RENDER_VERSION - 1, false), 2);
        assert_eq!(mapping(GAMUT_KNEE_RENDER_VERSION - 1, false), 1);
    }

    /// Colours outside the output space keep their hue from `renderVersion`
    /// 4 on; saved edits made before it, and recipes without the key, clip.
    #[test]
    fn gamut_mapping_starts_with_render_version_4() {
        let mapping = |recipe: serde_json::Value| {
            get_global_adjustments_from_json(&recipe, true, None).gamut_mapping
        };
        assert_eq!(mapping(json!({})), 0);
        assert_eq!(mapping(json!({"renderVersion": 3, "exposure": 1})), 0);
        assert_eq!(mapping(json!({"renderVersion": 4})), 1);
        assert_eq!(mapping(json!({"renderVersion": 11})), 1);
        assert_eq!(mapping(json!({"renderVersion": 12})), 2);
        let mut new_edit = serde_json::Value::Null;
        apply_render_default(&mut new_edit);
        assert_eq!(mapping(new_edit), 2);
    }

    /// A recipe started by a batch edit (paste, preset, Auto) or for a
    /// never-edited render gets the current render version first; a saved
    /// recipe, also a partial one without a lens mode, keeps its own.
    #[test]
    fn only_new_recipes_start_on_the_current_render_version() {
        let lens_stamp = json!({crate::lens_recipe::LENS_PROFILE_FOR: "[\"manual\"]"});
        for new in [serde_json::Value::Null, json!({}), lens_stamp] {
            let mut recipe = new.clone();
            apply_render_default(&mut recipe);
            assert_eq!(recipe[RENDER_VERSION_KEY], RENDER_VERSION, "{new}");
            // The sharpening response too: response 3 differs from 1 at the
            // RAW default Amount 40, so a never-edited or reset RAW would
            // otherwise render with 1 outside the editor.
            assert_eq!(recipe[SHARPEN_VERSION_KEY], SHARPEN_VERSION, "{new}");
        }
        for saved in [
            json!({"clarity": 30}),
            json!({"renderVersion": 1, "exposure": 1}),
        ] {
            let mut recipe = saved.clone();
            apply_render_default(&mut recipe);
            assert_eq!(recipe, saved);
        }
    }

    /// Render requests move by value through every render frame: the
    /// uniform block stays on the heap, so a move copies a pointer, not
    /// the block (gap G74: six frames of 250-500 KB overflowed RADV's
    /// export threads). Exact boxed copies keep exports byte-identical.
    #[test]
    fn prepared_adjustments_keep_the_uniform_block_off_the_stack() {
        assert!(std::mem::size_of::<AllAdjustments>() > 64 * 1024);
        assert!(std::mem::size_of::<PreparedAdjustments>() <= 128);
        let prepared = get_all_adjustments_from_json(&json!({"exposure": 0.7}), true, None);
        let copy = boxed_uniforms(&prepared.uniforms);
        assert_eq!(
            bytemuck::bytes_of(&*copy),
            bytemuck::bytes_of(&*prepared.uniforms)
        );
    }

    /// The Classic look's inherited Color Grading and Calibration, on the
    /// photo and a layer, with both tool switches off.
    fn classic(version: u64, on: bool) -> PreparedAdjustments {
        let grading = json!({"shadows": {"hue": 220, "saturation": 40, "luminance": 10},
            "highlights": {"hue": 40, "saturation": 30, "luminance": 0}, "balance": 20});
        let switches = json!({"colorGrading": on, "calibration": on});
        let layer = json!({"id": "a", "name": "A", "visible": true, "invert": false, "opacity": 100,
            "subMasks": [{"id": "s", "type": "all", "visible": true, "mode": "additive", "parameters": {}}],
            "adjustments": {"colorGrading": grading, "sectionVisibility": switches}});
        get_all_adjustments_from_json(
            &json!({"toneMapper": "basic", "colorGrading": grading,
                "colorCalibration": {"redHue": 30, "blueSaturation": -20, "shadowsTint": 15},
                "sectionVisibility": switches, "masks": [layer], "renderVersion": version}),
            true,
            None,
        )
    }

    /// From `renderVersion` 2 the Classic and AgX looks' grading and
    /// calibration follow their tool switches, as the other looks' do;
    /// switched on, nothing changes.
    #[test]
    fn classic_grading_and_calibration_follow_their_switches() {
        let old = classic(1, false);
        assert!(old.global.color_grading_shadows.saturation > 0.0);
        assert!(old.global.color_calibration.red_hue != 0.0);
        assert!(old.mask_adjustments[0].color_grading_shadows.saturation > 0.0);
        let new = classic(2, false);
        let none = get_all_adjustments_from_json(
            &json!({"toneMapper": "basic", "renderVersion": 2,
                "masks": [{"id": "a", "name": "A", "visible": true, "invert": false, "opacity": 100,
                "subMasks": [{"id": "s", "type": "all", "visible": true, "mode": "additive", "parameters": {}}],
                "adjustments": {}}]}),
            true,
            None,
        );
        assert_eq!(
            bytemuck::bytes_of(&new.global.color_grading_shadows),
            bytemuck::bytes_of(&none.global.color_grading_shadows)
        );
        assert_eq!(
            new.global.color_grading_balance,
            none.global.color_grading_balance
        );
        assert_eq!(
            bytemuck::bytes_of(&new.global.color_calibration),
            bytemuck::bytes_of(&none.global.color_calibration)
        );
        assert_eq!(
            bytemuck::bytes_of(&new.mask_adjustments[0]),
            bytemuck::bytes_of(&none.mask_adjustments[0])
        );
        assert_eq!(
            bytemuck::bytes_of(&*classic(1, true).uniforms),
            bytemuck::bytes_of(&*classic(2, true).uniforms)
        );
    }

    /// A frame whose left half holds a colour beyond sRGB (negative red),
    /// with an edge for the bicubic weights to ring at.
    fn wide_gamut(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(width, height, |x, y| {
            if x < width / 2 {
                image::Rgb([-0.2, 0.3 + 0.001 * y as f32, 0.6])
            } else {
                image::Rgb([0.9, 0.05, 0.05])
            }
        }))
    }

    /// The lowest red away from the frame's edge (the last pixels are
    /// sampled bilinearly, which never clipped).
    fn lowest_red(image: &DynamicImage) -> f32 {
        let rgb = image.to_rgb32f();
        let (w, h) = rgb.dimensions();
        rgb.enumerate_pixels()
            .filter(|(x, y, _)| (8..w - 8).contains(x) && (8..h - 8).contains(y))
            .map(|(_, _, p)| p.0[0])
            .fold(f32::MAX, f32::min)
    }

    /// From `renderVersion` 2 lens warps and straightening keep negative
    /// channels the source has, instead of clipping them to 0; an image
    /// without negative values renders exactly as before.
    #[test]
    fn warps_and_straightening_keep_wide_gamut_channels() {
        let source = wide_gamut(160, 120);
        let recipe = |version: u64| {
            json!({"lensDistortionParams": {"k1": -0.05, "k2": 0.02, "k3": 0.0, "model": 1,
                "tca_vr": 1.001, "tca_vb": 0.999, "vig_k1": 0.0, "vig_k2": 0.0, "vig_k3": 0.0},
                "lensCorrectionMode": "manual", "rotation": 3.0, "renderVersion": version})
        };
        for version in [1, 2] {
            let warped = apply_geometry_warp(&source, &recipe(version), true).unwrap();
            let (turned, _) =
                crate::adjustment_utils::apply_spatial_transformations(&source, &recipe(version));
            for (name, image) in [("warp", warped.as_ref()), ("straighten", turned.as_ref())] {
                let low = lowest_red(image);
                if version == 1 {
                    assert!(low >= 0.0, "{name} v1: {low}");
                } else {
                    assert!((low + 0.2).abs() < 1e-4, "{name} v2: {low}");
                }
            }
        }
        // Without negative channels both versions are the same, ringing cut
        // off at 0 included.
        let plain = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(160, 120, |x, _| {
            if x < 80 {
                image::Rgb([0.0, 0.01, 0.0])
            } else {
                image::Rgb([1.0, 0.9, 0.8])
            }
        }));
        let v1 = apply_geometry_warp(&plain, &recipe(1), true)
            .unwrap()
            .to_rgb32f();
        let v2 = apply_geometry_warp(&plain, &recipe(2), true)
            .unwrap()
            .to_rgb32f();
        assert_eq!(v1.as_raw(), v2.as_raw());
        let (t1, _) = crate::adjustment_utils::apply_spatial_transformations(&plain, &recipe(1));
        let (t2, _) = crate::adjustment_utils::apply_spatial_transformations(&plain, &recipe(2));
        assert_eq!(t1.to_rgba32f().as_raw(), t2.to_rgba32f().as_raw());
    }
}

#[cfg(test)]
mod resample_tests {
    use super::{downscale_f32_image, resample_display_image, resample_f32_image};
    use image::{DynamicImage, GenericImageView, Rgb32FImage, RgbImage};

    /// Vertical stripes of `cycles` per output pixel after reducing `factor`×.
    fn stripes(width: u32, height: u32, factor: f32, cycles: f32) -> DynamicImage {
        let mut image = Rgb32FImage::new(width, height);
        for (x, _, p) in image.enumerate_pixels_mut() {
            let v = 0.25 + 0.2 * (2.0 * std::f32::consts::PI * cycles * x as f32 / factor).sin();
            *p = image::Rgb([v, v, v]);
        }
        DynamicImage::ImageRgb32F(image)
    }

    fn row_spread(image: &DynamicImage) -> f32 {
        let rgb = image.to_rgb32f();
        let y = rgb.height() / 2;
        let row: Vec<f32> = (8..rgb.width() - 8)
            .map(|x| rgb.get_pixel(x, y)[1])
            .collect();
        let mean = row.iter().sum::<f32>() / row.len() as f32;
        (row.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / row.len() as f32).sqrt()
    }

    /// A colour beyond sRGB (negative red) keeps its channels in the reduced
    /// copy the display renders from, as the export's full-resolution
    /// develop keeps them (notes: benchmark-results/pvx1-2026-11-21).
    #[test]
    fn reduced_copy_keeps_colours_beyond_srgb() {
        let source = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(240, 160, |x, _| {
            if x < 120 {
                image::Rgb([-0.16, 0.087, 1.24])
            } else {
                image::Rgb([0.3, 0.2, 0.1])
            }
        }));
        let reduced = resample_f32_image(&source, 80, 80).to_rgb32f();
        let p = reduced.get_pixel(10, 20).0;
        assert!((p[0] + 0.16).abs() < 1e-4, "{p:?}");
        assert!((p[2] - 1.24).abs() < 1e-4, "{p:?}");
    }

    #[test]
    fn reduced_copies_keep_the_detail_the_export_resize_keeps() {
        // Detail at 0.35 cycles per view pixel, reduced as the fit view is
        // (to 1.25× the view as headroom, then to the view; 2.9× in all, a
        // 6000 px photo in a 2070 px view): two area averages keep 0.62 of
        // its contrast, the export's Lanczos filter 0.93.
        let source = stripes(1740, 64, 2.9, 0.35);
        let full = 0.2 / 2f32.sqrt();
        let chain = |reduce: fn(&DynamicImage, u32, u32) -> DynamicImage| {
            reduce(&reduce(&source, 750, 750), 600, 600)
        };
        let lanczos = row_spread(&chain(resample_f32_image)) / full;
        let area = row_spread(&chain(downscale_f32_image)) / full;
        println!("contrast kept: lanczos {lanczos:.2}, area {area:.2}");
        assert!(lanczos > 0.9, "lanczos keeps {lanczos:.2}");
        assert!(area < 0.75, "area keeps {area:.2}");
        let reduced = resample_f32_image(&source, 600, 600);
        assert_eq!(reduced.dimensions(), (600, 22));
        assert!(reduced.as_rgb32f().is_some());
    }

    #[test]
    fn reduced_copies_keep_highlights_clamp_ringing_and_never_enlarge() {
        // A bright line on black rings below zero with Lanczos; the copy
        // keeps no negative values (as the area average).
        let mut image = Rgb32FImage::new(64, 16);
        for y in 0..16 {
            image.put_pixel(32, y, image::Rgb([8.0, 8.0, 8.0]));
        }
        let source = DynamicImage::ImageRgb32F(image);
        let reduced = resample_f32_image(&source, 20, 20);
        assert!(reduced.to_rgb32f().iter().all(|v| *v >= 0.0));
        // Above white stays above white (a RAW's highlights): the line's
        // energy is kept, not clipped at 1.0.
        let peak = reduced.to_rgb32f().iter().fold(0.0f32, |m, v| m.max(*v));
        assert!(peak > 2.0, "peak {peak}");
        let mut bright = Rgb32FImage::new(60, 30);
        for p in bright.pixels_mut() {
            *p = image::Rgb([3.0, 1.5, 0.2]);
        }
        let reduced = resample_f32_image(&DynamicImage::ImageRgb32F(bright), 20, 20);
        for p in reduced.to_rgb32f().pixels() {
            assert!(
                (p[0] - 3.0).abs() < 1e-4 && (p[1] - 1.5).abs() < 1e-4,
                "{p:?}"
            );
        }
        assert_eq!(resample_f32_image(&source, 128, 128).dimensions(), (64, 16));
    }

    #[test]
    fn the_small_tile_from_the_large_one_keeps_the_direct_reductions_detail() {
        // A 6000 px camera JPEG's tiles: 1280 and 480 px. Detail from a
        // tenth to 0.45 cycles per small-tile pixel keeps nearly the contrast
        // the direct reduction keeps.
        let factor = 6000.0 / 480.0;
        for cycles in [0.1, 0.25, 0.35, 0.45] {
            let mut image = RgbImage::new(6000, 40);
            for (x, _, p) in image.enumerate_pixels_mut() {
                let v =
                    0.5 + 0.35 * (2.0 * std::f32::consts::PI * cycles * x as f32 / factor).sin();
                *p = image::Rgb([(v * 255.0).round() as u8; 3]);
            }
            let source = DynamicImage::ImageRgb8(image);
            let direct = resample_display_image(&source, 480, 480);
            let (large, small) = super::resample_display_pair(&source, 1280, 480);
            assert_eq!(large.dimensions(), (1280, 9));
            assert_eq!(small.dimensions(), direct.dimensions());
            let spread = |image: &DynamicImage| {
                let rgb = image.to_rgb32f();
                let row: Vec<f32> = (8..rgb.width() - 8)
                    .map(|x| rgb.get_pixel(x, 1)[1])
                    .collect();
                let mean = row.iter().sum::<f32>() / row.len() as f32;
                (row.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / row.len() as f32).sqrt()
            };
            let kept = spread(&small) / spread(&direct);
            println!("{cycles} cycles per pixel: the cascade keeps {kept:.3}");
            assert!((0.98..1.02).contains(&kept), "{cycles}: {kept:.3}");
        }
        // At the default sizes the small tile is reduced from the large one
        // (fine detail makes the two ways differ).
        let source = DynamicImage::ImageRgb8(RgbImage::from_fn(6000, 4000, |x, y| {
            let v = if (x + y / 3) % 3 == 0 { 255 } else { 0 };
            image::Rgb([v, (x % 7 * 36) as u8, (y % 5 * 51) as u8])
        }));
        let (large, small) = super::resample_display_pair(&source, 1280, 480);
        assert!(small.as_bytes() == resample_display_image(&large, 480, 480).as_bytes());
        assert!(small.as_bytes() != resample_display_image(&source, 480, 480).as_bytes());
        // A large tile under 2.5 times the small one: the small one is
        // reduced from the source (640 from 1280, or a source under 1200 px).
        let source = DynamicImage::ImageRgb8(RgbImage::from_fn(3000, 2000, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x * y) % 256) as u8])
        }));
        let (_, small) = super::resample_display_pair(&source, 1280, 640);
        assert!(small.as_bytes() == resample_display_image(&source, 640, 640).as_bytes());
        let source = DynamicImage::ImageRgb8(RgbImage::new(900, 600));
        let (_, small) = super::resample_display_pair(&source, 1280, 480);
        assert!(small.as_bytes() == resample_display_image(&source, 480, 480).as_bytes());
        // The small tile has the direct fit's size: 6000 x 3992 fits 480 x 319
        // (the 1280 tile's 852 rows would round to 320).
        let source = DynamicImage::ImageRgb8(RgbImage::new(6000, 3992));
        let (large, small) = super::resample_display_pair(&source, 1280, 480);
        assert_eq!(large.dimensions(), (1280, 852));
        assert_eq!(small.dimensions(), (480, 319));
        assert_eq!(
            small.dimensions(),
            resample_display_image(&source, 480, 480).dimensions()
        );
    }

    #[test]
    fn eight_bit_tiles_match_the_float_reduction_bit_for_bit() {
        // A camera JPEG's tile is read through the linear table, without a
        // float copy of the whole image: the same bytes as through the copy.
        let mut state = 0x2545_f491_u32;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        let rgb = RgbImage::from_fn(613, 409, |x, y| {
            let n = next();
            // Smooth gradients with noise and hard edges (ringing).
            let edge = if (x / 37 + y / 23) % 2 == 0 { 0 } else { 200 };
            image::Rgb([
                (n & 0xff) as u8,
                ((x * 255 / 612) as u8).wrapping_add(edge),
                ((y * 255 / 408) as u8) ^ ((n >> 8) as u8 & 0x0f),
            ])
        });
        let images = [
            DynamicImage::ImageRgb8(rgb.clone()),
            DynamicImage::ImageRgba8(DynamicImage::ImageRgb8(rgb).to_rgba8()),
        ];
        for image in &images {
            for (w, h) in [(480, 480), (100, 300), (612, 612), (37, 37)] {
                let fast = resample_display_image(image, w, h);
                let float = super::resample_display_image_via_float(image, w, h);
                assert_eq!(fast.dimensions(), float.dimensions());
                assert!(
                    fast.as_bytes() == float.as_bytes(),
                    "{:?} to {w}x{h}",
                    image.color()
                );
            }
        }
    }

    #[test]
    fn display_tiles_are_reduced_in_linear_light() {
        // Alternating black and white columns reduced 2×: the linear-light
        // mean is 0.5, sRGB 188 (an sRGB-value average would give 128).
        let mut image = RgbImage::new(64, 8);
        for (x, _, p) in image.enumerate_pixels_mut() {
            let v = if x % 2 == 0 { 0 } else { 255 };
            *p = image::Rgb([v, v, v]);
        }
        let tile = resample_display_image(&DynamicImage::ImageRgb8(image), 32, 32);
        assert_eq!(tile.dimensions(), (32, 4));
        let rgb = tile.as_rgb8().expect("8-bit tile");
        let centre = rgb.get_pixel(16, 2)[0];
        assert!((180..=196).contains(&centre), "centre {centre}");
    }
}

#[cfg(test)]
mod signed_downscale_tests {
    use super::{block_extreme_pixels, downscale_f32_image, downscale_f32_image_signed};
    use image::{DynamicImage, GenericImageView, Rgb32FImage};

    #[test]
    fn the_block_extremes_keep_a_one_pixel_highlight_and_shadow_as_real_pixels() {
        let mut base = Rgb32FImage::from_pixel(64, 48, image::Rgb([0.5, 0.4, 0.3]));
        base.put_pixel(33, 17, image::Rgb([40.0, 30.0, 20.0]));
        base.put_pixel(50, 40, image::Rgb([-0.3, 0.2, 0.1]));
        // Brighter in green than the clipped pixel, in the same block: the
        // copy keeps the clipped pixel whole (40, 30, 20), never the mix
        // (40, 35, 20) that no pixel has.
        base.put_pixel(34, 17, image::Rgb([0.6, 35.0, 0.0]));
        let image = DynamicImage::ImageRgb32F(base);
        let averaged = downscale_f32_image_signed(&image, 16, 12);
        assert_eq!(averaged.dimensions(), (16, 12));
        assert!(
            averaged
                .to_rgb32f()
                .pixels()
                .all(|p| p[0] < 5.0 && p[0] > 0.0)
        );
        let extremes = block_extreme_pixels(&image, 16, 12);
        assert_eq!(extremes.brightest.dimensions(), (16, 12));
        assert_eq!(extremes.darkest.dimensions(), (16, 12));
        let (bright, dark) = (extremes.brightest.to_rgb32f(), extremes.darkest.to_rgb32f());
        // Pixel (33, 17) lies in block (8, 4) of 4 x 4 pixels, and the copy
        // says where it came from.
        assert_eq!(bright.get_pixel(8, 4).0, [40.0, 30.0, 20.0]);
        assert_eq!(extremes.brightest_at[4 * 16 + 8], 17 * 64 + 33);
        assert_eq!(dark.get_pixel(12, 10).0, [-0.3, 0.2, 0.1]);
        assert_eq!(extremes.darkest_at[10 * 16 + 12], 40 * 64 + 50);
        assert_eq!(bright.get_pixel(0, 0).0, [0.5, 0.4, 0.3]);
        // Every pixel of every copy is a pixel of the frame.
        let frame = image.to_rgb32f();
        for copy in [&bright, &dark] {
            assert!(copy.pixels().all(|p| frame.pixels().any(|q| q == p)));
        }
    }

    #[test]
    fn the_block_extremes_cover_every_pixel_of_an_uneven_grid() {
        // 7 x 5 over 3 x 2 blocks: each frame pixel falls in exactly one.
        let mut base = Rgb32FImage::from_pixel(7, 5, image::Rgb([0.5; 3]));
        base.put_pixel(6, 4, image::Rgb([9.0; 3]));
        base.put_pixel(0, 0, image::Rgb([-1.0; 3]));
        let extremes = block_extreme_pixels(&DynamicImage::ImageRgb32F(base), 3, 2);
        assert_eq!(extremes.brightest.to_rgb32f().get_pixel(2, 1).0, [9.0; 3]);
        assert_eq!(extremes.brightest_at[5], 4 * 7 + 6);
        assert_eq!(extremes.darkest.to_rgb32f().get_pixel(0, 0).0, [-1.0; 3]);
        assert_eq!(extremes.darkest_at[0], 0);
    }

    #[test]
    fn the_signed_copy_keeps_wide_gamut_negatives() {
        let image =
            DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(8, 8, image::Rgb([-0.2, 0.5, 0.3])));
        let signed = downscale_f32_image_signed(&image, 4, 4).to_rgb32f();
        let clamped = downscale_f32_image(&image, 4, 4).to_rgb32f();
        assert!((signed.get_pixel(1, 1)[0] + 0.2).abs() < 1e-6);
        assert_eq!(clamped.get_pixel(1, 1)[0], 0.0);
    }
}

#[cfg(test)]
mod keyless_luma_noise_tests {
    use super::*;
    use serde_json::json;

    /// A saved RAW recipe without `lumaNoiseReduction` (a batch edit of a
    /// never-opened photo from before new edits named it, an import, a
    /// sidecar of another program, the CLI's partial recipe) renders with 15
    /// whatever a new edit starts with, and nothing writes one into it.
    #[test]
    fn a_saved_recipe_without_the_amount_renders_with_15() {
        let amount = |recipe: &serde_json::Value, is_raw| {
            let uniforms = get_all_adjustments_from_json(recipe, is_raw, None).uniforms;
            uniforms.global.luma_noise_reduction * SCALES.luma_noise_reduction
        };
        for saved in [
            json!({"exposure": 0.5}),
            json!({"renderVersion": RENDER_VERSION, "lumaNoiseVersion": LUMA_NOISE_VERSION}),
        ] {
            let mut recipe = saved.clone();
            start_new_edit(&mut recipe, true);
            assert_eq!(recipe, saved, "a saved recipe is left as it is");
            assert!((amount(&recipe, true) - 15.0).abs() < 1e-4, "{recipe}");
            assert_eq!(amount(&recipe, false), 0.0);
        }
        let mut new = json!({});
        start_new_edit(&mut new, true);
        let start = detail::NEW_RAW_EDIT_LUMA_NOISE_REDUCTION as f32;
        assert!((amount(&new, true) - start).abs() < 1e-4);
    }
}

#[cfg(test)]
mod reset_recipe_edited_tests {
    use super::*;
    use serde_json::json;

    /// A Reset (Develop or Library) saves `{}` or only the photograph's frame;
    /// a session read adds the library colour label. None of them is an edit,
    /// so the Library's edited badge stays off after a restart.
    #[test]
    fn a_reset_recipe_is_not_edited_as_saved_or_as_read_from_a_library() {
        for is_raw in [true, false] {
            for recipe in [
                json!({}),
                json!({"colorLabel": ""}),
                json!({"colorLabel": "Red"}),
                json!({"sourceFrameVersion": 0}),
                json!({"sourceFrameVersion": 3, "colorLabel": ""}),
                json!({"lensProfileFor": "x", "colorLabel": ""}),
            ] {
                assert!(
                    !is_image_edited(&recipe, is_raw, None),
                    "{recipe} (raw {is_raw}) must not count as edited"
                );
            }
            assert!(is_image_edited(
                &json!({"exposure": 0.5, "colorLabel": ""}),
                is_raw,
                None
            ));
        }
    }

    /// The recipe a Develop Reset saves (the editor's initial settings, with
    /// the current versions stamped) is no edit either; a changed setting
    /// still is, under any versions.
    #[test]
    fn a_reset_recipe_stamped_with_versions_is_not_edited() {
        let stamped = json!({
            "renderVersion": 11, "toneVersion": 10, "sharpenVersion": 8, "lumaNoiseVersion": 2,
            "colorNoiseVersion": 11, "defringeVersion": 2, "grainVersion": 3, "clarityVersion": 2,
            "bwVersion": 2, "autoCaVersion": 3, "sourceFrameVersion": 3, "colorLabel": ""
        });
        for is_raw in [true, false] {
            let mut stamped = stamped.clone();
            if is_raw {
                // The initial settings of a new RAW edit.
                stamped["sharpness"] = json!(40);
                stamped["colorNoiseReduction"] = json!(25);
                assert!(!is_image_edited(&stamped, is_raw, None), "no amount");
                // Its noise response is from when new edits started with 15:
                // 5 there was set by hand and must not pass for unedited
                // (Find Duplicates preselects unedited copies for the Trash).
                stamped["lumaNoiseReduction"] = json!(5);
                assert!(is_image_edited(&stamped, is_raw, None), "set by hand");
                stamped["lumaNoiseReduction"] = json!(15);
                assert!(!is_image_edited(&stamped, is_raw, None), "its start");
                let mut moved = stamped.clone();
                moved["lumaNoiseReduction"] = json!(40);
                assert!(is_image_edited(&moved, is_raw, None), "another amount");
                // Set to today's start by hand: the picture of a new edit,
                // so Find Duplicates loses no look by taking either copy.
                let mut new = json!({});
                start_new_edit(&mut new, true);
                let mut by_hand = new.clone();
                by_hand["lumaNoiseReduction"] = json!(5.0);
                assert!(!is_image_edited(&by_hand, is_raw, None));
                let uniforms = |recipe: &serde_json::Value| {
                    let all = get_all_adjustments_from_json(recipe, true, None);
                    bytemuck::bytes_of(&*all.uniforms).to_vec()
                };
                assert!(uniforms(&by_hand) == uniforms(&new));
            }
            assert!(!is_image_edited(&stamped, is_raw, None), "raw {is_raw}");
            let mut edited = stamped.clone();
            edited["exposure"] = json!(0.5);
            assert!(is_image_edited(&edited, is_raw, None), "raw {is_raw}");
        }
        // Switching the automatic CA correction off is a change from the new edit.
        let mut off = stamped.clone();
        off["autoChromaticAberration"] = json!(false);
        assert!(is_image_edited(&off, true, None));
        let old = json!({"renderVersion": 1, "exposure": 0.5});
        assert!(is_image_edited(&old, true, None));
    }
}

#[cfg(test)]
#[path = "image_processing_uniform_tests.rs"]
mod uniform_snapshot_tests;

#[cfg(test)]
#[path = "image_processing_geometry_tests.rs"]
mod geometry_recipe_tests;

#[cfg(test)]
#[path = "image_processing_effects_tests.rs"]
mod effects_uniform_tests;

#[cfg(test)]
#[path = "image_processing_lens_tests.rs"]
mod lens_recipe_tests;

#[cfg(test)]
#[path = "image_processing_mask_tests.rs"]
mod mask_recipe_tests;
#[cfg(test)]
use mask_recipe_tests::{pack_color_ranges, parse_hsl_adjustments};

#[cfg(test)]
mod temperature_version_tests {
    use super::{
        TEMPERATURE_VERSION, TINT_VERSION, get_all_adjustments_from_json, new_edit_responses,
    };
    use serde_json::json;

    fn uniform(recipe: serde_json::Value) -> u32 {
        get_all_adjustments_from_json(&recipe, true, None)
            .global
            .temperature_version
    }

    #[test]
    fn recipes_without_a_temperature_version_keep_the_first_response() {
        assert_eq!(uniform(json!({"temperature": 40})) & 0xff, 1);
        assert_eq!(
            uniform(json!({"temperature": 40, "temperatureVersion": 2})) & 0xff,
            2
        );
        assert_eq!(
            uniform(json!({"temperatureVersion": 9})) & 0xff,
            TEMPERATURE_VERSION as u32
        );
        for raw in [true, false] {
            assert_eq!(
                new_edit_responses(raw)["temperatureVersion"],
                json!(TEMPERATURE_VERSION)
            );
            assert_eq!(new_edit_responses(raw)["tintVersion"], json!(TINT_VERSION));
        }
    }

    /// Each white-balance slider has its own response, so a preset that
    /// carries only one of them never changes how the other renders.
    #[test]
    fn temperature_and_tint_versions_are_independent() {
        assert_eq!(uniform(json!({"tint": 40})), 0x101);
        assert_eq!(uniform(json!({"tint": 40, "tintVersion": 2})), 0x201);
        assert_eq!(
            uniform(json!({"tint": 40, "tintVersion": 2, "temperatureVersion": 1})),
            0x201
        );
        assert_eq!(uniform(json!({"temperatureVersion": 2})), 0x102);
        assert_eq!(uniform(json!({"tintVersion": 9})) >> 8, TINT_VERSION as u32);
    }
}

#[cfg(test)]
mod shadows_travel_tests {
    use super::{
        SCALES, express_pasted_whites, get_all_adjustments_from_json, shadows_amount_v21,
        shadows_value_v21,
    };
    use serde_json::json;

    fn amounts(shadows: f64, tone: Option<u64>) -> (f32, f32) {
        let mut recipe = json!({
            "shadows": shadows,
            "masks": [{"id": "m", "name": "m", "visible": true, "invert": false, "opacity": 100,
                       "subMasks": [{"id": "s", "type": "all", "mode": "additive", "visible": true, "invert": false, "opacity": 100, "parameters": {}}],
                       "adjustments": {"shadows": shadows}}]
        });
        if let Some(v) = tone {
            recipe["toneVersion"] = json!(v);
        }
        let prepared = get_all_adjustments_from_json(&recipe, true, None);
        (
            prepared.global.shadows,
            prepared.mask_adjustments[0].shadows,
        )
    }

    #[test]
    fn tone_versions_before_21_keep_the_slider_value_as_amount() {
        for tone in [None, Some(13), Some(19), Some(20)] {
            for shadows in [-60.0, 25.0, 50.0, 100.0] {
                let (global, layer) = amounts(shadows, tone);
                assert_eq!(
                    global.to_bits(),
                    (shadows as f32 / SCALES.shadows).to_bits()
                );
                assert_eq!(layer.to_bits(), global.to_bits());
            }
        }
    }

    #[test]
    fn version_21_moves_raised_shadows_at_camera_raws_pace() {
        // Version 20's Shadows that lift the darkest quarter as Camera Raw's
        // +25 / +50 / +75 do (notes: benchmark-results/shg4-2026-11-22);
        // +100 stays where it was.
        for (value, amount) in [
            (25.0, 35.4),
            (50.0, 61.0),
            (75.0, 83.0),
            (100.0, 100.0),
            (150.0, 100.0),
            (-60.0, -60.0),
            (0.0, 0.0),
        ] {
            assert!((shadows_amount_v21(value) - amount).abs() < 1e-9, "{value}");
            let (global, layer) = amounts(value, Some(21));
            assert_eq!(global.to_bits(), (amount as f32 / SCALES.shadows).to_bits());
            assert_eq!(layer.to_bits(), global.to_bits());
        }
        // Rises over the whole raised range, ahead of version 20, without a
        // dead end.
        let mut last = 0.0;
        for i in 1..=100 {
            let value = f64::from(i);
            let next = shadows_amount_v21(value);
            assert!(next > last + 0.5, "{i}");
            assert!(i == 100 || next > value, "{i}");
            last = next;
        }
    }

    #[test]
    fn a_copied_shadows_amount_comes_back_as_the_slider_value_it_was() {
        for value in -100..=100 {
            let value = f64::from(value);
            assert_eq!(
                shadows_value_v21(shadows_amount_v21(value)),
                value,
                "{value}"
            );
        }
        assert!((shadows_amount_v21(shadows_value_v21(90.0)) - 90.0).abs() < 1e-9);
        assert_eq!(shadows_value_v21(61.0), 50.0);
    }

    #[test]
    fn pasted_shadows_are_expressed_in_the_destinations_response() {
        let pasted = || json!({"shadows": 61.0, "masks": [{"adjustments": {"shadows": 61.0}}, {"adjustments": {}}]});
        let mut onto_21 = pasted();
        express_pasted_whites(&mut onto_21, &json!({"toneVersion": 21}));
        assert_eq!(onto_21["shadows"], 50.0);
        assert_eq!(onto_21["masks"][0]["adjustments"]["shadows"], 50.0);
        assert_eq!(onto_21["masks"][1]["adjustments"], json!({}));
        for destination in [json!({}), json!({"toneVersion": 20})] {
            let mut onto = pasted();
            express_pasted_whites(&mut onto, &destination);
            assert_eq!(onto, onto_21, "{destination}");
        }
        // Settings that name their tone version keep its values.
        let mut named = json!({"shadows": 61.0, "toneVersion": 20});
        express_pasted_whites(&mut named, &json!({"toneVersion": 21}));
        assert_eq!(named["shadows"], 50.0);
    }
}
