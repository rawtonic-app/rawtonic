//! Film negatives: the Develop tool that turns a scanned (or camera-scanned)
//! negative into a positive without writing a new file.
//!
//! For RAW scans, `rawdecode` develops directly into non-negative sensor-linear
//! camera RGB before white balance, camera matrix, highlight reconstruction or
//! gamut clipping (`DecodeVariant::raw_transmission`), so out-of-sRGB channels
//! (such as a strongly orange colour mask) are never driven negative or clamped
//! opaque. The inversion pass then runs on that decode before anything else
//! that changes pixels (`image_loader::prepare_render_base`: before retouching,
//! reduction, the geometry warp, the fringe pass, the blurs, noise reduction,
//! white balance, tone and curves, which all work on the positive), with the
//! lens vignetting corrected in linear light on the scan; the warp of the
//! converted base ([`converted_base_recipe`]) corrects none. Every path that
//! builds a base (previews, exports, thumbnails, masks, AI and Auto inputs)
//! does this, so the GPU display and the CPU-read exports render the same
//! pixels. Recipes without the key are not touched.
//!
//! Model (notes: parity-gaps/G64 "Negative"). A negative's density above
//! the film base, `D = log10(base / T)` per channel (`T` the transmitted
//! light, `base` that of the unexposed film), is close to linear in the
//! scene's log exposure over the useful range. Each channel is scaled so
//! that the frame's densest neutral area (`highlight`, density `Dh`) has the
//! same density in every channel; the film base is black for all of them.
//! Neutral greys between those two ends then stay neutral when the layers'
//! gammas are proportional, which per-channel Density balance corrects when
//! they are not. As a darkroom printer picks the paper grade that fits the
//! negative's density range onto the paper, the frame's range becomes a
//! fixed range of print exposure (`PRINT_STOPS`, times 2^(grade / 100)):
//! scans of the same film made with different scanner contrast give the
//! same positive. The positive is scene-linear:
//! `log2 E = S · (D / Dh − 1) + exposure + log2(HIGHLIGHT_LINEAR)`.

use std::borrow::Cow;

use image::{DynamicImage, GrayImage, Rgb32FImage};
use rawtonic_rawdecode::raw_processing::SensorClip;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The recipe key holding the tool's settings (an object, see
/// [`Negative`]); missing or `null` renders the photo as it is.
pub const KEY: &str = "negative";
/// The newest conversion: 1 (2026-10-25) as described above. Recipes with
/// a newer version than the build knows render without the conversion
/// rather than with a different one.
pub const VERSION: u64 = 1;

/// Stops of scene exposure between the film base (black) and the frame's
/// highlight at Print grade 0. A normally exposed negative holds about 1.0–
/// 1.3 density between the base and diffuse white at a gamma of about 0.6
/// (textbook figures): 5.5–7 stops, with middle grey about 0.4 density
/// below the highlight, so 6.5 puts middle grey near 0.18 (−2.3 EV from
/// `HIGHLIGHT_LINEAR`).
const PRINT_STOPS: f32 = 6.5;
/// Scene-linear level the frame's densest neutral area (its highlights)
/// becomes at Print exposure 0: diffuse white just under 1.0, so specular
/// highlights beyond it still have headroom in the tone mapper.
const HIGHLIGHT_LINEAR: f32 = 0.9;
/// The positive's range in log2: 2^12 = 4096 stays far below half-float's
/// 65504 (also sRGB-encoded); 2^-24 is black.
const MAX_LOG2: f32 = 12.0;
const MIN_LOG2: f32 = -24.0;
/// Transmittance floor: an opaque area (or a black frame edge) stays finite.
const MIN_TRANSMITTANCE: f32 = 1e-6;
/// The smallest density range a channel may have between base and
/// highlight: a nearly blank frame does not blow up.
const MIN_RANGE: f32 = 0.05;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A colour negative: each channel inverted on its own.
    #[default]
    Color,
    /// A black-and-white negative: one density for all channels (the mean
    /// of the balanced channels), a neutral positive.
    Bw,
}

/// The tool's settings (`adjustments.negative`, docs/RECIPE_SCHEMA.md).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Negative {
    pub version: u64,
    pub enabled: bool,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// Linear RGB of the unexposed film (the rebate between frames), in the
    /// transmission basis (sensor-linear camera RGB for RAW decodes, linearised
    /// sRGB for non-RAW scans).
    pub base: [f32; 3],
    /// Linear RGB of the frame's densest neutral area (its highlights).
    pub highlight: [f32; 3],
    /// Density balance per channel, −100…100: scales that channel's density
    /// range by 2^(value / 200) (a crossover the base and highlight do not
    /// fix: colour that changes from shadows to highlights).
    pub balance: [f32; 3],
    /// Print exposure in EV.
    pub exposure: f32,
    /// Print grade, −100…100: the positive's contrast, the frame's range in
    /// stops times 2^(grade / 100).
    pub grade: f32,
}

impl Default for Negative {
    fn default() -> Self {
        Self {
            version: VERSION,
            enabled: false,
            kind: Kind::Color,
            base: [1.0; 3],
            highlight: [0.1; 3],
            balance: [0.0; 3],
            exposure: 0.0,
            grade: 0.0,
        }
    }
}

/// The settings of `adjustments` when the conversion is on and its version
/// is known, else None.
pub fn settings(adjustments: &Value) -> Option<Negative> {
    let value = adjustments.get(KEY).filter(|v| v.is_object())?;
    let negative: Negative = serde_json::from_value(value.clone()).ok()?;
    let finite = negative
        .base
        .iter()
        .chain(&negative.highlight)
        .chain(&negative.balance)
        .chain([&negative.exposure, &negative.grade])
        .all(|v| v.is_finite());
    (negative.enabled && (1..=VERSION).contains(&negative.version) && finite).then_some(negative)
}

/// Whether `adjustments` converts the photo from a negative.
pub fn is_active(adjustments: &Value) -> bool {
    settings(adjustments).is_some()
}

/// Marks a recipe copy whose base [`apply_for_recipe`] has converted, the
/// lens vignetting corrected on the scan (never saved: base builders set
/// it on their own copy).
pub const CONVERTED_KEY: &str = "negativeConvertedBase";

/// The recipe a base converted by [`apply_for_recipe`] is warped with:
/// `adjustments` marked [`CONVERTED_KEY`] when the conversion is on, so the
/// warp does not correct the vignetting a second time.
pub fn converted_base_recipe(adjustments: &Value) -> Cow<'_, Value> {
    if !is_active(adjustments) {
        return Cow::Borrowed(adjustments);
    }
    let mut recipe = adjustments.clone();
    recipe[CONVERTED_KEY] = Value::Bool(true);
    Cow::Owned(recipe)
}

/// A transient key (never saved) of the recipe a preview base is built from
/// while a control is dragged: the scan is converted after it is reduced to
/// the preview's size, and the positive's measures come from that frame,
/// instead of converting and measuring at full resolution (about 150 ms of
/// a 200 ms base for a 24 MP scan, measured in NG2B). The frame after the
/// drag builds the base again as exports do.
pub const DRAFT_KEY: &str = "negativeDraft";

/// Whether `adjustments` is such a draft of an active conversion.
pub fn is_draft(adjustments: &Value) -> bool {
    adjustments.get(DRAFT_KEY).and_then(Value::as_bool) == Some(true) && is_active(adjustments)
}

/// Whether `adjustments` is a recipe from [`converted_base_recipe`].
pub fn is_converted(adjustments: &Value) -> bool {
    adjustments.get(CONVERTED_KEY).and_then(Value::as_bool) == Some(true) && is_active(adjustments)
}

/// The per-pixel conversion of [`Negative`], prepared once per image.
#[derive(Debug, Clone, Copy)]
pub struct Conversion {
    kind: Kind,
    log_base: [f32; 3],
    /// 1 / the balanced density range of each channel.
    inv_range: [f32; 3],
    stops: f32,
    offset: f32,
}

impl Conversion {
    pub fn new(n: &Negative) -> Self {
        let mut log_base = [0.0; 3];
        let mut inv_range = [0.0; 3];
        for c in 0..3 {
            let base = n.base[c].max(MIN_TRANSMITTANCE);
            let highlight = n.highlight[c].max(MIN_TRANSMITTANCE);
            log_base[c] = base.log10();
            let range = (log_base[c] - highlight.log10()).max(MIN_RANGE);
            let balance = n.balance[c].clamp(-100.0, 100.0);
            inv_range[c] = (balance / 200.0).exp2() / range;
        }
        let stops = PRINT_STOPS * (n.grade.clamp(-100.0, 100.0) / 100.0).exp2();
        Self {
            kind: n.kind,
            log_base,
            inv_range,
            stops,
            offset: n.exposure.clamp(-10.0, 10.0) + HIGHLIGHT_LINEAR.log2(),
        }
    }

    /// The positive (scene-linear) of linear transmittance `t`.
    pub fn positive(&self, t: [f32; 3]) -> [f32; 3] {
        let mut u = [0.0f32; 3];
        for c in 0..3 {
            let density = self.log_base[c] - t[c].max(MIN_TRANSMITTANCE).log10();
            u[c] = density * self.inv_range[c];
        }
        if self.kind == Kind::Bw {
            let mean = (u[0] + u[1] + u[2]) / 3.0;
            u = [mean; 3];
        }
        // Within what the renderer's half-float input holds, whatever the
        // pixel (an opaque holder, a blank frame).
        u.map(|u| {
            (self.stops * (u - 1.0) + self.offset)
                .clamp(MIN_LOG2, MAX_LOG2)
                .exp2()
        })
    }
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Converts `pixels` (interleaved rows of `width`, `channels` per pixel,
/// the first three RGB) in place. `linear`: the values are linear light
/// (RAW transmission decodes), else sRGB-encoded (they are decoded,
/// vignetting-corrected in linear light, converted and encoded again, as
/// the renderer decodes such bases). `vignette`: the lens vignetting
/// correction, applied to the scan's linear values first, as the warp
/// applies it to a base.
pub fn apply(
    pixels: &mut [f32],
    width: usize,
    channels: usize,
    linear: bool,
    negative: &Negative,
    vignette: Option<crate::image_processing::VignetteGain>,
) {
    let conversion = Conversion::new(negative);
    pixels
        .par_chunks_mut(channels * width.max(1))
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.chunks_exact_mut(channels).enumerate() {
                let mut t = [pixel[0], pixel[1], pixel[2]];
                if !linear {
                    t = t.map(srgb_to_linear);
                }
                if let Some(vignette) = vignette {
                    let gain = vignette.at(x as f32, y as f32);
                    for value in &mut t {
                        *value *= gain;
                    }
                }
                let mut e = conversion.positive(t);
                if !linear {
                    e = e.map(linear_to_srgb);
                }
                pixel[..3].copy_from_slice(&e);
            }
        });
}

/// The base image converted when `adjustments` holds an active negative;
/// otherwise `image` itself. `is_raw`: the base holds linear values (else
/// sRGB-encoded ones).
pub fn apply_for_recipe<'a>(
    image: Cow<'a, DynamicImage>,
    adjustments: &Value,
    is_raw: bool,
) -> Cow<'a, DynamicImage> {
    let Some(negative) = settings(adjustments) else {
        return image;
    };
    let mut image = match image.into_owned() {
        image @ (DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_)) => image,
        other => DynamicImage::ImageRgb32F(other.into_rgb32f()),
    };
    let (width, height) = (image.width(), image.height());
    // The scan's vignetting, also when `adjustments` is a converted base's
    // recipe (whose warp leaves it to this pass).
    let unmarked = if adjustments.get(CONVERTED_KEY).is_some() {
        let mut recipe = adjustments.clone();
        if let Some(object) = recipe.as_object_mut() {
            object.remove(CONVERTED_KEY);
        }
        Cow::Owned(recipe)
    } else {
        Cow::Borrowed(adjustments)
    };
    let vignette = crate::image_processing::VignetteGain::of(
        &crate::image_processing::get_geometry_params_from_json(&unmarked),
        width,
        height,
    );
    let width = width as usize;
    match &mut image {
        DynamicImage::ImageRgb32F(buffer) => apply(buffer, width, 3, is_raw, &negative, vignette),
        DynamicImage::ImageRgba32F(buffer) => apply(buffer, width, 4, is_raw, &negative, vignette),
        _ => unreachable!("converted to 32-bit float above"),
    }
    Cow::Owned(image)
}

/// Whether `adjustments` carries a non-empty crop rectangle.
pub fn has_crop(adjustments: &Value) -> bool {
    adjustments
        .get("crop")
        .and_then(|c| serde_json::from_value::<crate::image_processing::Crop>(c.clone()).ok())
        .is_some_and(|c| c.width > 0.0 && c.height > 0.0)
}

/// Recomputes `DecodeMeasures` (`image_key`, `noise_level`, `block_noise_level`,
/// `airlight`) on an already rendered (converted, warped, rotated, cropped)
/// positive frame so Shadows, Highlights, Dehaze and Luminance Noise Reduction
/// adapt to the exact rendered frame across Develop previews, thumbnails and
/// exports.
pub fn positive_measures_of_frame(
    rendered_frame: &DynamicImage,
    is_raw: bool,
) -> crate::image_loader::DecodeMeasures {
    if is_raw {
        crate::image_loader::DecodeMeasures::of(rendered_frame)
    } else {
        // Non-RAW bases are sRGB-encoded after `apply_for_recipe`; decode to
        // linear light so `DecodeMeasures` sees physical luminance.
        let mut linear = rendered_frame.to_rgb32f();
        linear.as_mut().par_iter_mut().for_each(|v| {
            *v = srgb_to_linear(*v);
        });
        crate::image_loader::DecodeMeasures::of(&DynamicImage::ImageRgb32F(linear))
    }
}

/// Recomputes `DecodeMeasures` on a full-resolution converted positive base
/// before retouching (Face Retouch / Even Skin, AI patches, spots), edge-fringe
/// passes and lens blur: applies the recipe's geometry warp (without
/// re-applying vignetting already done in [`apply_for_recipe`]) and spatial
/// transformations (orientation, flips, rotation, crop) so `crop` is always
/// evaluated in warped coordinates, then measures with
/// [`positive_measures_of_frame`].
///
/// Measuring before Face Retouch and Edge Fringe matches how non-negative RAWs
/// measure `DecodeMeasures` on the decoded base, prevents skin smoothing from
/// collapsing grain estimates across the rest of the frame, and keeps fit view,
/// 100 % zoom and export on the exact same measurement basis without forcing
/// full-resolution retouching in fit view.
pub fn positive_measures(
    positive_full: &DynamicImage,
    adjustments: &Value,
    is_raw: bool,
) -> crate::image_loader::DecodeMeasures {
    let warped = crate::image_processing::apply_geometry_warp(
        Cow::Borrowed(positive_full),
        &converted_base_recipe(adjustments),
        is_raw,
    )
    .unwrap_or(Cow::Borrowed(positive_full));
    let framed = crate::adjustment_utils::apply_spatial_transformations(warped, adjustments).0;
    positive_measures_of_frame(&framed, is_raw)
}

/// Cache key covering every recipe input that affects [`positive_measures`]:
/// negative conversion parameters, geometry warp keys (excluding edge-fringe
/// and retouching), spatial framing (orientation, flips, rotation, crop) and
/// render version's negative-value handling.
pub fn positive_measures_key(adjustments: &Value) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    if let Some(neg) = adjustments.get(KEY) {
        neg.to_string().hash(&mut hasher);
    }
    for key in crate::cache_utils::GEOMETRY_KEYS {
        if *key == crate::edge_fringe::VERSION_KEY {
            continue;
        }
        if let Some(val) = adjustments.get(*key) {
            key.hash(&mut hasher);
            val.to_string().hash(&mut hasher);
        }
    }
    let spatial = rawtonic_recipe::geometry::resolve(rawtonic_recipe::StoredRef::new(adjustments));
    spatial.orientation_steps.get().hash(&mut hasher);
    spatial.rotation.get().to_bits().hash(&mut hasher);
    spatial.flip_horizontal.hash(&mut hasher);
    spatial.flip_vertical.hash(&mut hasher);
    if let Some(crop) = spatial.crop {
        crop.x.to_bits().hash(&mut hasher);
        crop.y.to_bits().hash(&mut hasher);
        crop.width.to_bits().hash(&mut hasher);
        crop.height.to_bits().hash(&mut hasher);
    }
    crate::recipe_versions::RenderVersion::of(adjustments)
        .keeps_negative()
        .hash(&mut hasher);
    hasher.finish()
}

/// Prepares `source` for Auto Tone (`auto_adjustments_json`): converts an
/// active film negative into its positive first, and when a crop is set
/// applies the recipe's geometry warp and spatial transformations so the crop
/// is evaluated in warped coordinates and a film holder or light table border
/// outside the crop cannot skew Auto Exposure, Highlights, Whites, Shadows or
/// black point.
pub fn auto_tone_source<'a>(
    source: &'a DynamicImage,
    adjustments: &Value,
    is_raw: bool,
) -> Cow<'a, DynamicImage> {
    let positive = apply_for_recipe(Cow::Borrowed(source), adjustments, is_raw);
    if has_crop(adjustments) {
        let warped = crate::image_processing::apply_geometry_warp(
            positive,
            &converted_base_recipe(adjustments),
            is_raw,
        )
        .unwrap_or_else(|_| apply_for_recipe(Cow::Borrowed(source), adjustments, is_raw));
        crate::adjustment_utils::apply_spatial_transformations(warped, adjustments).0
    } else {
        positive
    }
}

/// What [`analyze`] finds in a frame: the recipe's `base` and `highlight`.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub base: [f32; 3],
    pub highlight: [f32; 3],
    /// Whether the base was found on the frame border (unexposed film);
    /// false when it came from the thinnest part of the frame itself.
    pub base_from_border: bool,
}

/// The recipe [`analyze`]'s image is made with from the photo's recipe
/// `adjustments` (its geometry without the crop, the conversion, retouching
/// and lens blur: the scan as it is) and the crop (x, y, w, h in that
/// image's full-resolution pixels), if any.
pub fn analysis_recipe(adjustments: &Value) -> (Value, Option<[f32; 4]>) {
    let mut recipe = adjustments.clone();
    let crop = adjustments
        .get("crop")
        .and_then(|c| serde_json::from_value::<crate::image_processing::Crop>(c.clone()).ok())
        .filter(|c| c.width > 0.0 && c.height > 0.0)
        .map(|c| [c.x as f32, c.y as f32, c.width as f32, c.height as f32]);
    if let Some(object) = recipe.as_object_mut() {
        for key in [
            KEY,
            "crop",
            "aiPatches",
            "spots",
            "redEyes",
            "faceRetouch",
            "lensBlurEnabled",
        ] {
            object.remove(key);
        }
    }
    (recipe, crop)
}

/// Long side, in pixels, of the image [`analyze`] looks at.
pub const ANALYSIS_DIM: u32 = 1600;

/// What [`analyze`] looks at: the scan as shown (lens-corrected) and its
/// frame, the same scan before vignetting correction when no sensor clip mask
/// is available, and sensor-level clipping information from `rawdecode`
/// (`clip_mask` and per-channel `clip_thresholds`).
pub struct AnalysisImage {
    pub image: DynamicImage,
    pub frame: Option<[f32; 4]>,
    pub uncorrected: Option<DynamicImage>,
    /// Sensor-level clipping mask aligned pixel-for-pixel with `image`
    /// (`> 32` = clipped on the sensor before WB, matrix, highlight rebuild
    /// and vignetting). Built from `SensorClip::mask` when present.
    pub clip_mask: Option<GrayImage>,
    /// Per-channel linear saturation thresholds used when `clip_mask` is None.
    pub clip_thresholds: [f32; 3],
}

/// Conservative max-pool downscale of a sensor clip mask (`255` = clipped) so
/// thin clipped borders or sprocket holes are never averaged below threshold.
fn max_pool_mask(mask: &GrayImage, out_w: u32, out_h: u32) -> GrayImage {
    let (w, h) = mask.dimensions();
    if w == out_w && h == out_h {
        return mask.clone();
    }
    let src = mask.as_raw();
    let (w, h, ow, oh) = (w as usize, h as usize, out_w as usize, out_h as usize);
    let mut out = vec![0u8; ow * oh];
    out.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
        let y0 = oy * h / oh;
        let y1 = ((oy + 1) * h).div_ceil(oh).min(h).max(y0 + 1);
        for (ox, dst) in row.iter_mut().enumerate() {
            let x0 = ox * w / ow;
            let x1 = ((ox + 1) * w).div_ceil(ow).min(w).max(x0 + 1);
            let mut hit = 0u8;
            'cell: for y in y0..y1 {
                let srow = &src[y * w..];
                for &v in &srow[x0..x1] {
                    if v != 0 {
                        hit = 255;
                        break 'cell;
                    }
                }
            }
            *dst = hit;
        }
    });
    GrayImage::from_raw(out_w, out_h, out).expect("max-pooled mask size matches")
}

/// Warps and spatially transforms a clip mask identically to the scan image
/// (without vignetting or lateral CA).
fn transform_clip_mask(mask: &GrayImage, plain_recipe: &Value) -> GrayImage {
    let (w, h) = mask.dimensions();
    let rgb = Rgb32FImage::from_fn(w, h, |x, y| {
        let v = f32::from(mask.get_pixel(x, y)[0]) / 255.0;
        image::Rgb([v; 3])
    });
    let img = DynamicImage::ImageRgb32F(rgb);
    let warped = crate::image_processing::apply_geometry_warp(Cow::Owned(img), plain_recipe, true)
        .unwrap_or_else(|_| {
            Cow::Owned(DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(
                w,
                h,
                |x, y| {
                    let v = f32::from(mask.get_pixel(x, y)[0]) / 255.0;
                    image::Rgb([v; 3])
                },
            )))
        });
    let transformed = crate::adjustment_utils::apply_spatial_transformations(warped, plain_recipe)
        .0
        .to_rgb32f();
    let (tw, th) = transformed.dimensions();
    let raw = transformed.as_raw();
    let out: Vec<u8> = raw
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| (p[0].clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect();
    GrayImage::from_raw(tw, th, out).expect("transformed mask size matches")
}

/// The [`AnalysisImage`] of `source` (the photo's decode, `is_raw` as for
/// [`apply_for_recipe`]): reduced to [`ANALYSIS_DIM`], warped and turned as
/// `adjustments` show it, without crop, conversion or retouching
/// ([`analysis_recipe`]), and the crop in its pixels.
pub fn analysis_image(source: &DynamicImage, adjustments: &Value) -> AnalysisImage {
    analysis_image_with_clip(source, adjustments, true, None)
}

/// [`analysis_image`] with `is_raw` and optional sensor-level clipping
/// information from `rawdecode::raw_processing::develop_raw_image_transmission`.
/// The editor's Auto and `rawtonic export --negative` both analyse this.
pub fn analysis_image_with_clip(
    source: &DynamicImage,
    adjustments: &Value,
    is_raw: bool,
    sensor_clip: Option<&SensorClip>,
) -> AnalysisImage {
    let (recipe, crop) = analysis_recipe(adjustments);
    let (w, h) = (source.width().max(1), source.height().max(1));
    let scale = (ANALYSIS_DIM as f32 / w.max(h) as f32).min(1.0);
    let reduced = if scale < 1.0 {
        Cow::Owned(crate::image_processing::downscale_f32_image(
            source,
            ((w as f32 * scale).round() as u32).max(1),
            ((h as f32 * scale).round() as u32).max(1),
        ))
    } else {
        Cow::Borrowed(source)
    };
    let actual = reduced.width() as f32 / w as f32;
    let (rw, rh) = (reduced.width(), reduced.height());
    let shown = |recipe: &Value, reduced: &DynamicImage| {
        let warped =
            crate::image_processing::apply_geometry_warp(Cow::Borrowed(reduced), recipe, is_raw)
                .unwrap_or(Cow::Borrowed(reduced));
        crate::adjustment_utils::apply_spatial_transformations(warped, recipe)
            .0
            .into_owned()
    };
    let mut plain = recipe.clone();
    plain["lensVignetteEnabled"] = Value::Bool(false);
    plain["autoChromaticAberration"] = Value::Bool(false);
    plain["lensTcaEnabled"] = Value::Bool(false);
    let clip_mask = sensor_clip
        .and_then(|clip| clip.mask.as_ref())
        .filter(|mask| mask.dimensions() == (w, h))
        .map(|mask| {
            let pooled = max_pool_mask(mask, rw, rh);
            transform_clip_mask(&pooled, &plain)
        });
    let vignetting = crate::image_processing::VignetteGain::of(
        &crate::image_processing::get_geometry_params_from_json(&recipe),
        rw,
        rh,
    )
    .is_some();
    let uncorrected = (clip_mask.is_none() && vignetting).then(|| {
        let mut no_vig = recipe.clone();
        no_vig["lensVignetteEnabled"] = Value::Bool(false);
        no_vig["lensManualVignetteAmount"] = Value::from(0.0);
        shown(&no_vig, &reduced)
    });
    let clip_thresholds = sensor_clip.map_or([SCAN_WHITE; 3], |clip| clip.thresholds);
    AnalysisImage {
        image: shown(&recipe, &reduced),
        frame: crop.map(|rect| rect.map(|v| v * actual)),
        uncorrected,
        clip_mask,
        clip_thresholds,
    }
}

/// Without a crop: the image's border strip (share of each side) searched
/// for film base.
const BORDER: f32 = 0.06;
/// Without a crop: the share of each side left out of the frame whose
/// densities set the highlight (the scan around it).
const INTERIOR_MARGIN: f32 = 0.12;
/// With a crop: the share of each side of the crop left out of the frame
/// (a frame edge cropped tightly).
const CROP_INSET: f32 = 0.03;
/// Percentile of the frame's density taken as its highlight.
const HIGHLIGHT_PERCENTILE: f32 = 0.995;
/// Percentile of the frame's transmittance the film base must reach (the
/// base is thinner than anything exposed).
const THINNEST_PERCENTILE: f32 = 0.999;
/// Density the film base may lie below the frame's thinnest part (its
/// deepest shadows: fog and shadow exposure). The light source beside the
/// film lies a whole base density (a colour mask's blue density of about
/// 0.8, a black-and-white base of about 0.3) below the base, so a border
/// brighter than this is not film.
const BASE_BELOW_SHADOWS: f32 = 0.4;
/// Fallback saturation level when no sensor clip threshold was measured
/// (non-RAW scans: code 253 and up in linear/sRGB; synthetic RAWs without
/// rawdecode metadata: sensor white 0.98 in camera RGB).
const SCAN_WHITE: f32 = 0.98;
/// Mask threshold after geometric warp interpolation (`0..=255`).
const CLIP_MASK_THRESHOLD: u8 = 32;

/// Whether linear sample `p` reached sensor/scanner saturation in any channel.
/// Both non-RAW linear sRGB (`0..=1`) and un-white-balanced RAW camera RGB
/// (`0..=1` in sensor-white units) clip per channel at `thresholds[c]`.
fn clipped_by_threshold(p: &[f32; 3], thresholds: &[f32; 3]) -> bool {
    p[0] >= thresholds[0] || p[1] >= thresholds[1] || p[2] >= thresholds[2]
}

/// A channel is clipped to black where at least this share of the frame's
/// samples pile up at its lowest value and that value is at most
/// `BLACK_FLOOR` of the channel's brightest (an 8-bit scan's code 0, a
/// RAW's black level): those tell no density. A deeper scan's (16 bits,
/// RAW) values that merely lie low, and a dense flat area, are kept.
const BLACK_PILE_SHARE: f32 = 0.002;
const BLACK_FLOOR: f32 = 1e-4;

/// Per channel, the level at or below which `samples` are clipped to black
/// (`BLACK_PILE_SHARE`), or −∞ when nothing piles up at the bottom.
fn black_levels(samples: &[[f32; 3]]) -> [f32; 3] {
    std::array::from_fn(|c| {
        let low = samples.iter().map(|p| p[c]).fold(f32::INFINITY, f32::min);
        let high = samples
            .iter()
            .map(|p| p[c])
            .fold(f32::NEG_INFINITY, f32::max);
        let at_low = samples.iter().filter(|p| p[c] <= low).count();
        if low.is_finite()
            && low <= BLACK_FLOOR * high
            && at_low as f32 >= BLACK_PILE_SHARE * samples.len() as f32
        {
            low
        } else {
            f32::NEG_INFINITY
        }
    })
}
/// At most this many samples per region.
const MAX_SAMPLES: usize = 200_000;

fn luminance(p: [f32; 3]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

fn percentile(values: &mut [f32], p: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let index = ((values.len() - 1) as f32 * p).round() as usize;
    let (_, value, _) = values.select_nth_unstable_by(index, f32::total_cmp);
    *value
}

fn median3(samples: &[[f32; 3]]) -> [f32; 3] {
    let mut out = [0.0; 3];
    for (c, out) in out.iter_mut().enumerate() {
        let mut channel: Vec<f32> = samples.iter().map(|p| p[c]).collect();
        *out = percentile(&mut channel, 0.5);
    }
    out
}

/// Splits sorted `values` in two (Otsu's threshold); the index of the
/// first value of the upper class, and the gap between the class means.
fn otsu_split(values: &[f32]) -> (usize, f32) {
    let n = values.len();
    let total: f64 = values.iter().map(|&v| v as f64).sum();
    let (mut best, mut best_index, mut lower_sum) = (0.0f64, 0, 0.0f64);
    for i in 1..n {
        lower_sum += values[i - 1] as f64;
        let (w0, w1) = (i as f64, (n - i) as f64);
        let (m0, m1) = (lower_sum / w0, (total - lower_sum) / w1);
        let between = w0 * w1 * (m0 - m1) * (m0 - m1);
        if between > best {
            best = between;
            best_index = i;
        }
    }
    if best_index == 0 {
        return (0, 0.0);
    }
    let lower = values[..best_index].iter().sum::<f32>() / best_index as f32;
    let upper = values[best_index..].iter().sum::<f32>() / (n - best_index) as f32;
    (best_index, upper - lower)
}

/// Finds the film base and the frame's highlight in `image`: the decode as
/// shown before its crop (warped, turned, straightened, see
/// [`analysis_recipe`]; `is_raw` as for [`apply_for_recipe`]), `frame` the
/// crop in its pixels (x, y, w, h), if any. The highlight is the frame's
/// densest area, per channel. The base is the unexposed film beside the
/// frame (outside the crop, else on the image's border): pixels at least as
/// thin as the frame's thinnest (its deepest shadows) and at most
/// `BASE_BELOW_SHADOWS` thinner (so not the light source beside the film),
/// not clipped to white, and of those the darker group
/// when two groups a clear density apart remain. Without such pixels (a scan
/// cropped to the frame or masked black) the frame's own thinnest part
/// stands in.
pub fn analyze(image: &DynamicImage, is_raw: bool, frame: Option<[f32; 4]>) -> Option<Analysis> {
    analyze_scan(image, None, None, [SCAN_WHITE; 3], is_raw, frame)
}

/// [`analyze`] of an [`AnalysisImage`].
pub fn analyze_image(scan: &AnalysisImage, is_raw: bool) -> Option<Analysis> {
    analyze_scan(
        &scan.image,
        scan.uncorrected.as_ref(),
        scan.clip_mask.as_ref(),
        scan.clip_thresholds,
        is_raw,
        scan.frame,
    )
}

/// [`analyze`], sensor clipping read from `clip_mask` (when carried from
/// `rawdecode`) or from `uncorrected` against per-channel `clip_thresholds`.
fn analyze_scan(
    image: &DynamicImage,
    uncorrected: Option<&DynamicImage>,
    clip_mask: Option<&GrayImage>,
    clip_thresholds: [f32; 3],
    is_raw: bool,
    frame: Option<[f32; 4]>,
) -> Option<Analysis> {
    let rgb = match image {
        DynamicImage::ImageRgb32F(buffer) => Cow::Borrowed(buffer),
        other => Cow::<Rgb32FImage>::Owned(other.to_rgb32f()),
    };
    let (w, h) = rgb.dimensions();
    if w < 8 || h < 8 {
        return None;
    }
    let linear = |p: &image::Rgb<f32>| -> [f32; 3] {
        let p = [p[0], p[1], p[2]];
        if is_raw { p } else { p.map(srgb_to_linear) }
    };
    let clip_mask = clip_mask.filter(|m| m.dimensions() == (w, h));
    let uncorrected = uncorrected
        .filter(|_| clip_mask.is_none())
        .map(DynamicImage::to_rgb32f)
        .filter(|u| u.dimensions() == (w, h));
    let (fw, fh) = (w as f32, h as f32);
    // The frame (x0, y0, x1, y1) and whether a pixel is beside it.
    let crop = frame
        .map(|[x, y, cw, ch]| {
            let x0 = x.clamp(0.0, fw);
            let y0 = y.clamp(0.0, fh);
            [x0, y0, (x + cw).clamp(x0, fw), (y + ch).clamp(y0, fh)]
        })
        .filter(|[x0, y0, x1, y1]| x1 - x0 >= 8.0 && y1 - y0 >= 8.0);
    let interior = match crop {
        Some([x0, y0, x1, y1]) => {
            let (dx, dy) = ((x1 - x0) * CROP_INSET, (y1 - y0) * CROP_INSET);
            [x0 + dx, y0 + dy, x1 - dx, y1 - dy]
        }
        None => [
            fw * INTERIOR_MARGIN,
            fh * INTERIOR_MARGIN,
            fw * (1.0 - INTERIOR_MARGIN),
            fh * (1.0 - INTERIOR_MARGIN),
        ],
    };
    let beside = |x: f32, y: f32| match crop {
        Some([x0, y0, x1, y1]) => x < x0 || x >= x1 || y < y0 || y >= y1,
        None => {
            let (bx, by) = ((fw * BORDER).max(1.0), (fh * BORDER).max(1.0));
            x < bx || x >= fw - bx || y < by || y >= fh - by
        }
    };
    let inside =
        |x: f32, y: f32, [x0, y0, x1, y1]: [f32; 4]| x >= x0 && x < x1 && y >= y0 && y < y1;
    let step = (((w as f64 * h as f64) / MAX_SAMPLES as f64).sqrt().ceil() as u32).max(1);
    let mut border = Vec::new();
    let mut frame_samples = Vec::new();
    for y in (0..h).step_by(step as usize) {
        for x in (0..w).step_by(step as usize) {
            let p = linear(rgb.get_pixel(x, y));
            if !p.iter().all(|v| v.is_finite()) {
                continue;
            }
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            if beside(px, py) {
                let is_clipped = if let Some(mask) = clip_mask {
                    mask.get_pixel(x, y)[0] > CLIP_MASK_THRESHOLD
                } else {
                    let recorded = uncorrected
                        .as_ref()
                        .map_or(p, |u| linear(u.get_pixel(x, y)));
                    clipped_by_threshold(&recorded, &clip_thresholds)
                };
                if !is_clipped {
                    border.push(p);
                }
            } else if inside(px, py, interior) {
                frame_samples.push(p);
            }
        }
    }
    if frame_samples.is_empty() {
        return None;
    }
    // The frame's thinnest per channel: the film base is at least that.
    let mut thinnest = [0.0f32; 3];
    for (c, thinnest) in thinnest.iter_mut().enumerate() {
        let mut channel: Vec<f32> = frame_samples.iter().map(|p| p[c]).collect();
        *thinnest = percentile(&mut channel, THINNEST_PERCENTILE);
    }
    let thinner = 10f32.powf(BASE_BELOW_SHADOWS);
    let mut candidates: Vec<[f32; 3]> = border
        .into_iter()
        .filter(|p| (0..3).all(|c| p[c] >= 0.9 * thinnest[c] && p[c] <= thinner * thinnest[c]))
        .collect();
    // Enough of the border must be film for a reliable base.
    let base_from_border = candidates.len() >= 64;
    let base = if base_from_border {
        candidates.sort_by(|a, b| luminance(*a).total_cmp(&luminance(*b)));
        let logs: Vec<f32> = candidates
            .iter()
            .map(|p| luminance(*p).max(MIN_TRANSMITTANCE).log10())
            .collect();
        let (split, gap) = otsu_split(&logs);
        // Two groups a clear density apart: film and something thinner.
        let chosen = if gap > 0.1 && split >= 16 {
            &candidates[..split]
        } else {
            &candidates[..]
        };
        median3(chosen)
    } else {
        thinnest
    };
    let base = base.map(|v| v.max(MIN_TRANSMITTANCE));
    let black = black_levels(&frame_samples);
    let mut highlight = [0.0f32; 3];
    for c in 0..3 {
        // A scan clipped to black there (an 8-bit scan of dense
        // highlights) tells no density.
        let mut density: Vec<f32> = frame_samples
            .iter()
            .filter(|p| p[c] > black[c])
            .map(|p| (base[c] / p[c]).log10())
            .collect();
        let dh = percentile(&mut density, HIGHLIGHT_PERCENTILE).max(MIN_RANGE);
        highlight[c] = base[c] / 10f32.powf(dh);
    }
    Some(Analysis {
        base,
        highlight,
        base_from_border,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn recipe(negative: Value) -> Value {
        json!({ "exposure": 0.3, KEY: negative })
    }

    fn on() -> Value {
        json!({
            "version": 1, "enabled": true, "type": "color",
            "base": [0.8, 0.5, 0.3], "highlight": [0.08, 0.04, 0.02],
            "balance": [0, 0, 0], "exposure": 0, "grade": 0
        })
    }

    #[test]
    fn recipes_without_the_tool_are_left_alone() {
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(4, 4, image::Rgb([0.2; 3])));
        for adjustments in [
            json!({}),
            recipe(Value::Null),
            recipe(json!({ "enabled": false, "base": [0.8, 0.5, 0.3] })),
            // A version this build does not know.
            recipe(json!({ "version": 2, "enabled": true })),
        ] {
            let out = apply_for_recipe(Cow::Borrowed(&image), &adjustments, true);
            assert!(matches!(out, Cow::Borrowed(_)), "{adjustments}");
        }
    }

    #[test]
    fn the_film_base_is_black_and_the_highlight_is_white() {
        let n: Negative = serde_json::from_value(on()).unwrap();
        let conversion = Conversion::new(&n);
        let black = conversion.positive(n.base);
        let white = conversion.positive(n.highlight);
        for c in 0..3 {
            // About six stops below the highlight, the same in every channel.
            assert!(black[c] < 0.02 * white[c], "{black:?} {white:?}");
            assert!((black[c] - black[0]).abs() < 1e-6, "{black:?}");
            assert!((white[c] - HIGHLIGHT_LINEAR).abs() < 1e-5, "{white:?}");
        }
    }

    #[test]
    fn densities_between_base_and_highlight_stay_neutral() {
        let n: Negative = serde_json::from_value(on()).unwrap();
        let conversion = Conversion::new(&n);
        for share in [0.1f32, 0.3, 0.5, 0.7, 0.9] {
            let t: [f32; 3] =
                std::array::from_fn(|c| n.base[c] * (n.highlight[c] / n.base[c]).powf(share));
            let p = conversion.positive(t);
            assert!((p[0] - p[1]).abs() < 1e-4 * p[1] && (p[2] - p[1]).abs() < 1e-4 * p[1]);
        }
    }

    #[test]
    fn denser_negative_is_brighter_and_the_frame_spans_the_print_range() {
        let n: Negative = serde_json::from_value(on()).unwrap();
        let conversion = Conversion::new(&n);
        let range = |c: usize| (n.base[c] / n.highlight[c]).log10();
        let stops = PRINT_STOPS;
        let a = conversion.positive([0.4, 0.25, 0.15]);
        let b = conversion.positive([0.2, 0.125, 0.075]);
        let expected = stops * std::f32::consts::LOG10_2 / range(0);
        assert!(b[0] > a[0]);
        assert!(((b[0] / a[0]).log2() - expected).abs() < 1e-3);
    }

    #[test]
    fn print_exposure_and_grade() {
        let mut n: Negative = serde_json::from_value(on()).unwrap();
        let mid: [f32; 3] = std::array::from_fn(|c| (n.base[c] * n.highlight[c]).sqrt());
        let plain = Conversion::new(&n).positive(mid);
        n.exposure = 1.0;
        let brighter = Conversion::new(&n).positive(mid);
        assert!((brighter[1] / plain[1] - 2.0).abs() < 1e-4);
        n.exposure = 0.0;
        n.grade = 100.0;
        let harder = Conversion::new(&n);
        let hard = harder.positive(mid);
        let ratio = (HIGHLIGHT_LINEAR / hard[1]).log2() / (HIGHLIGHT_LINEAR / plain[1]).log2();
        assert!((ratio - 2.0).abs() < 1e-3, "{ratio}");
        assert!((harder.positive(n.highlight)[1] - HIGHLIGHT_LINEAR).abs() < 1e-5);
    }

    #[test]
    fn density_balance_moves_one_channel() {
        let mut n: Negative = serde_json::from_value(on()).unwrap();
        let mid: [f32; 3] = std::array::from_fn(|c| (n.base[c] * n.highlight[c]).sqrt());
        let plain = Conversion::new(&n).positive(mid);
        n.balance = [0.0, 0.0, 50.0];
        let warm = Conversion::new(&n).positive(mid);
        assert_eq!(plain[0], warm[0]);
        assert_eq!(plain[1], warm[1]);
        assert!(warm[2] > plain[2]);
    }

    #[test]
    fn opaque_and_blank_pixels_stay_within_half_float() {
        let mut n: Negative = serde_json::from_value(on()).unwrap();
        for highlight in [n.highlight, n.base] {
            n.highlight = highlight;
            let conversion = Conversion::new(&n);
            for t in [[0.0; 3], [1e9; 3], [f32::NAN; 3], [-1.0; 3]] {
                for v in conversion.positive(t) {
                    assert!(v.is_finite() && (0.0..65504.0).contains(&v), "{t:?} -> {v}");
                    assert!(linear_to_srgb(v) < 65504.0);
                }
            }
        }
    }

    #[test]
    fn the_scan_is_corrected_for_vignetting_once() {
        use crate::image_processing::{apply_geometry_warp, get_geometry_params_from_json};
        let lens = json!({"lensCorrectionMode": "manual", "lensVignetteAmount": 100.0,
            "lensDistortionParams": {"vig_k1": -0.4, "vig_k2": 0.1}});
        for (kind, is_raw) in [("color", true), ("bw", true), ("color", false)] {
            let mut v = on();
            v["type"] = json!(kind);
            let mut adjustments = lens.clone();
            adjustments[KEY] = v;
            assert!(get_geometry_params_from_json(&adjustments).lens_vignette_enabled);
            let scan = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(64, 48, |x, y| {
                image::Rgb([
                    0.1 + 0.01 * x as f32,
                    0.05 + 0.005 * y as f32,
                    0.03 + 0.002 * (x + y) as f32,
                ])
            }));
            // The scan corrected by the warp, then converted (no geometry
            // but vignetting: the warp samples whole pixels).
            let mut plain = adjustments.clone();
            plain.as_object_mut().unwrap().remove(KEY);
            let corrected = apply_geometry_warp(&scan, &plain, is_raw)
                .unwrap()
                .into_owned();
            let mut expected = corrected.to_rgb32f();
            apply(
                &mut expected,
                64,
                3,
                is_raw,
                &settings(&adjustments).unwrap(),
                None,
            );
            // Converted with the correction, then warped with the marked
            // recipe: no second correction.
            let converted = apply_for_recipe(Cow::Borrowed(&scan), &adjustments, is_raw);
            let marked = converted_base_recipe(&adjustments);
            assert!(is_converted(&marked) && !is_converted(&adjustments));
            assert!(!get_geometry_params_from_json(&marked).lens_vignette_enabled);
            let actual = apply_geometry_warp(converted, &marked, is_raw)
                .unwrap()
                .to_rgb32f();
            for (a, e) in actual.pixels().zip(expected.pixels()) {
                for c in 0..3 {
                    assert!(
                        (a[c] / e[c] - 1.0).abs() < 1e-3,
                        "{kind} {is_raw}: {a:?} vs {e:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn black_and_white_negatives_give_a_neutral_positive() {
        let mut v = on();
        v["type"] = json!("bw");
        let n: Negative = serde_json::from_value(v).unwrap();
        let p = Conversion::new(&n).positive([0.5, 0.2, 0.25]);
        assert_eq!(p[0], p[1]);
        assert_eq!(p[1], p[2]);
    }

    #[test]
    fn srgb_encoded_bases_are_converted_in_linear_light() {
        let adjustments = recipe(on());
        let n = settings(&adjustments).unwrap();
        let t = [0.3f32, 0.2, 0.1];
        let linear = DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(2, 2, image::Rgb(t)));
        let encoded = DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            2,
            2,
            image::Rgb(t.map(linear_to_srgb)),
        ));
        let a = apply_for_recipe(Cow::Borrowed(&linear), &adjustments, true).into_owned();
        let b = apply_for_recipe(Cow::Borrowed(&encoded), &adjustments, false).into_owned();
        let expected = Conversion::new(&n).positive(t);
        let (a, b) = (a.to_rgb32f(), b.to_rgb32f());
        for (c, expected) in expected.into_iter().enumerate() {
            assert!((a.get_pixel(0, 0)[c] - expected).abs() < 1e-6);
            assert!((srgb_to_linear(b.get_pixel(1, 1)[c]) - expected).abs() < 1e-4 * expected);
        }
    }

    #[test]
    fn alpha_is_kept() {
        let adjustments = recipe(on());
        let image = DynamicImage::ImageRgba32F(image::Rgba32FImage::from_pixel(
            2,
            2,
            image::Rgba([0.3, 0.2, 0.1, 0.25]),
        ));
        let out = apply_for_recipe(Cow::Borrowed(&image), &adjustments, true);
        assert_eq!(out.as_rgba32f().unwrap().get_pixel(0, 0)[3], 0.25);
    }

    /// A synthetic camera scan: light table (bright, neutral) at the left
    /// edge, film rebate (orange base) around the frame, a frame of greys
    /// whose density rises from base to `dmax` per channel.
    fn scan(light_table: Option<f32>) -> (DynamicImage, [f32; 3], [f32; 3]) {
        let base = [0.7f32, 0.42, 0.2];
        let dmax = [1.1f32, 1.3, 1.5];
        let (w, h) = (400u32, 300u32);
        let image = Rgb32FImage::from_fn(w, h, |x, y| {
            if let Some(level) = light_table
                && x < 10
            {
                return image::Rgb([level; 3]);
            }
            let inside = x >= 30 && x < w - 30 && y >= 30 && y < h - 30;
            if !inside {
                return image::Rgb(base);
            }
            // Unexposed film (deep shadows) up to x 60, the densest from
            // x 247 on.
            let share = ((x as f32 - 60.0) / (w as f32 - 120.0) * 1.5).clamp(0.0, 1.0);
            image::Rgb(std::array::from_fn(|c| {
                base[c] / 10f32.powf(dmax[c] * share)
            }))
        });
        let highlight = std::array::from_fn(|c| base[c] / 10f32.powf(dmax[c]));
        (DynamicImage::ImageRgb32F(image), base, highlight)
    }

    #[test]
    fn the_film_base_is_found_on_the_rebate_beside_the_light_table() {
        for light_table in [None, Some(0.95), Some(1.0)] {
            let (image, base, highlight) = scan(light_table);
            let found = analyze(&image, true, None).unwrap();
            assert!(found.base_from_border);
            for c in 0..3 {
                assert!((found.base[c] / base[c] - 1.0).abs() < 0.01, "{found:?}");
                assert!(
                    (found.highlight[c] / highlight[c] - 1.0).abs() < 0.01,
                    "{found:?}"
                );
            }
        }
    }

    #[test]
    fn sensor_clip_mask_rejects_clipped_border_even_below_0_98_green() {
        // Simulates a Sony SR2 / Fuji-style sensor clipping where green is
        // only 0.90 (below 0.98) or only red clipped on the sensor, carried
        // via `SensorClip` from rawdecode.
        let (w, h) = (200u32, 150u32);
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(w, h, |x, y| {
            let border = !(14..186).contains(&x) || !(14..136).contains(&y);
            if border {
                image::Rgb([0.92, 0.72, 0.45])
            } else {
                let s = x as f32 / w as f32;
                image::Rgb([
                    0.5 * 0.1f32.powf(s),
                    0.4 * 0.1f32.powf(s),
                    0.25 * 0.1f32.powf(s),
                ])
            }
        }));
        let mask = GrayImage::from_fn(w, h, |x, y| {
            let border = !(14..186).contains(&x) || !(14..136).contains(&y);
            image::Luma([if border { 255 } else { 0 }])
        });
        let sensor_clip = SensorClip {
            thresholds: [0.91, 0.98, 0.98],
            mask: Some(mask),
        };
        let scan = analysis_image_with_clip(&image, &json!({}), true, Some(&sensor_clip));
        let found = analyze_image(&scan, true).unwrap();
        assert!(!found.base_from_border, "{found:?}");
        assert!(found.base[0] < 0.6, "{found:?}");

        // Also verified via per-channel threshold without a mask (red clipped
        // at 0.91 while green is only 0.72).
        let threshold_only = SensorClip {
            thresholds: [0.91, 0.98, 0.98],
            mask: None,
        };
        let scan_t = analysis_image_with_clip(&image, &json!({}), true, Some(&threshold_only));
        let found_t = analyze_image(&scan_t, true).unwrap();
        assert!(!found_t.base_from_border, "{found_t:?}");
        assert!(found_t.base[0] < 0.6, "{found_t:?}");
    }

    #[test]
    fn a_crop_is_the_frame_and_the_film_beside_it_the_base() {
        let (scan, base, highlight) = scan(None);
        let mut rgb = scan.into_rgb32f();
        let (w, h) = rgb.dimensions();
        for (x, y, p) in rgb.enumerate_pixels_mut() {
            if x < 12 || y < 6 || y >= h - 6 {
                *p = image::Rgb([0.9; 3]);
            } else if (12..30).contains(&x) && (100..140).contains(&y) {
                *p = image::Rgb([0.01, 0.002, 0.03]);
            }
        }
        let image = DynamicImage::ImageRgb32F(rgb);
        let crop = [30.0, 30.0, w as f32 - 60.0, h as f32 - 60.0];
        let found = analyze(&image, true, Some(crop)).unwrap();
        assert!(found.base_from_border);
        for c in 0..3 {
            assert!((found.base[c] / base[c] - 1.0).abs() < 0.01, "{found:?}");
            assert!(
                (found.highlight[c] / highlight[c] - 1.0).abs() < 0.01,
                "{found:?}"
            );
        }
        let uncropped = analyze(&image, true, None).unwrap();
        assert!(
            (uncropped.base[2] / base[2] - 1.0).abs() < 0.01,
            "{uncropped:?}"
        );
    }

    #[test]
    fn pixels_a_scan_clipped_to_black_tell_no_density() {
        let (scan, base, highlight) = scan(None);
        let mut rgb = scan.into_rgb32f();
        for (x, _, p) in rgb.enumerate_pixels_mut() {
            if (300..330).contains(&x) {
                p[2] = 0.0;
            }
        }
        let found = analyze(&DynamicImage::ImageRgb32F(rgb), true, None).unwrap();
        assert!(
            (found.highlight[2] / highlight[2] - 1.0).abs() < 0.01,
            "{found:?}"
        );
        assert!((found.base[2] / base[2] - 1.0).abs() < 0.01, "{found:?}");
    }

    #[test]
    fn white_clipping_is_read_before_vignetting_correction() {
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(200, 150, |x, y| {
            let border = !(14..186).contains(&x) || !(14..136).contains(&y);
            let v = if border {
                0.855
            } else {
                0.5 * 0.1f32.powf(x as f32 / 200.0)
            };
            image::Rgb([v; 3])
        }));
        let recipe = json!({"lensCorrectionMode": "camera", "lensVignetteAmount": 100.0,
            "lensDistortionParams": {"vig_k1": -0.8}});
        let scan = analysis_image(&image, &recipe);
        assert!(scan.uncorrected.is_some());
        let lifted = scan.image.to_rgb32f();
        assert!(
            lifted.get_pixel(0, 0)[1] > 1.0,
            "{:?}",
            lifted.get_pixel(0, 0)
        );
        let found = analyze_image(&scan, true).unwrap();
        assert!(found.base_from_border, "{found:?}");
    }

    #[test]
    fn deep_scans_keep_their_dense_highlights() {
        let base = [0.6f32, 0.35, 0.2];
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(400, 300, |x, _| {
            let share = (x as f32 / 399.0 * 1.5).min(1.0);
            image::Rgb(std::array::from_fn(|c| base[c] * 10f32.powf(-3.5 * share)))
        }));
        let found = analyze(&image, true, None).unwrap();
        for (highlight, base) in found.highlight.into_iter().zip(base) {
            let expected = base * 10f32.powf(-3.5);
            assert!(expected < 3.1e-4);
            assert!((highlight / expected - 1.0).abs() < 0.05, "{found:?}");
        }
    }

    #[test]
    fn a_converted_base_recipe_converts_a_decode_alike() {
        let mut adjustments = json!({"lensCorrectionMode": "manual", "lensVignetteAmount": 100.0,
            "lensDistortionParams": {"vig_k1": -0.4}});
        adjustments[KEY] = on();
        let scan = DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            32,
            24,
            image::Rgb([0.2, 0.1, 0.05]),
        ));
        let plain = apply_for_recipe(Cow::Borrowed(&scan), &adjustments, true).into_owned();
        let marked = apply_for_recipe(
            Cow::Borrowed(&scan),
            &converted_base_recipe(&adjustments),
            true,
        )
        .into_owned();
        assert_eq!(plain.to_rgb32f().as_raw(), marked.to_rgb32f().as_raw());
        let rgb = plain.to_rgb32f();
        assert_ne!(rgb.get_pixel(0, 0), rgb.get_pixel(16, 12));
    }

    #[test]
    fn a_clipped_border_is_not_film() {
        for is_raw in [true, false] {
            let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(200, 150, |x, y| {
                let border = !(12..188).contains(&x) || !(12..138).contains(&y);
                let v = if border {
                    1.0
                } else {
                    0.5 * 0.1f32.powf(x as f32 / 200.0)
                };
                let v = if is_raw { v } else { linear_to_srgb(v) };
                image::Rgb([v; 3])
            }));
            let found = analyze(&image, is_raw, None).unwrap();
            assert!(!found.base_from_border, "{is_raw}: {found:?}");
            assert!(found.base[1] < 0.6, "{is_raw}: {found:?}");
        }
    }

    #[test]
    fn the_analysis_image_is_reduced_with_its_frame() {
        let (small, base, highlight) = scan(Some(0.95));
        let big = DynamicImage::ImageRgb32F(image::imageops::resize(
            &small.to_rgb32f(),
            1600 * 2,
            1200 * 2,
            image::imageops::FilterType::Nearest,
        ));
        let crop = json!({"crop": {"x": 240.0, "y": 240.0, "width": 2720.0, "height": 1920.0}});
        let scan = analysis_image(&big, &crop);
        assert_eq!((scan.image.width(), scan.image.height()), (1600, 1200));
        assert_eq!(scan.frame, Some([120.0, 120.0, 1360.0, 960.0]));
        assert!(scan.uncorrected.is_none());
        let found = analyze_image(&scan, true).unwrap();
        for c in 0..3 {
            assert!((found.base[c] / base[c] - 1.0).abs() < 0.01, "{found:?}");
            assert!(
                (found.highlight[c] / highlight[c] - 1.0).abs() < 0.02,
                "{found:?}"
            );
        }
    }

    #[test]
    fn the_analysis_sees_the_scan_without_crop_or_conversion() {
        let adjustments = json!({
            "rotation": 1.5, "crop": {"x": 10.0, "y": 20.0, "width": 300.0, "height": 200.0},
            KEY: on(), "spots": [], "exposure": 1.0
        });
        let (recipe, crop) = analysis_recipe(&adjustments);
        assert_eq!(crop, Some([10.0, 20.0, 300.0, 200.0]));
        assert_eq!(recipe, json!({"rotation": 1.5, "exposure": 1.0}));
        assert_eq!(analysis_recipe(&json!({"crop": null})).1, None);
    }

    #[test]
    fn without_rebate_the_thinnest_part_of_the_frame_stands_in() {
        let (image, base, _) = scan(None);
        let mut rgb = image.into_rgb32f();
        let (w, h) = rgb.dimensions();
        for (x, y, p) in rgb.enumerate_pixels_mut() {
            if x < 30 || x >= w - 30 || y < 30 || y >= h - 30 {
                *p = image::Rgb([0.001; 3]);
            }
        }
        let found = analyze(&DynamicImage::ImageRgb32F(rgb), true, None).unwrap();
        assert!(!found.base_from_border);
        for (found_base, base) in found.base.into_iter().zip(base) {
            assert!((found_base / base - 1.0).abs() < 0.01, "{found:?}");
        }
    }

    #[test]
    fn an_analysed_scan_converts_its_ramp_to_neutral_greys() {
        let (image, _, _) = scan(Some(0.95));
        let found = analyze(&image, true, None).unwrap();
        let mut negative: Negative = serde_json::from_value(on()).unwrap();
        negative.base = found.base;
        negative.highlight = found.highlight;
        let conversion = Conversion::new(&negative);
        let rgb = image.to_rgb32f();
        for x in [60u32, 150, 250, 340] {
            let p = conversion.positive(rgb.get_pixel(x, 150).0);
            let spread = (p[0].max(p[1]).max(p[2]) / p[0].min(p[1]).min(p[2])).log2();
            assert!(spread < 0.05, "x {x}: {p:?}");
        }
    }

    #[test]
    fn film_holder_outside_crop_does_not_skew_negative_auto_dehaze_measures_or_auto_tone() {
        // Synthetic camera scan with an opaque black film holder (transmittance
        // 0.0 -> blinding white 4096 after inversion!) and a clipped light-table
        // strip outside the crop, surrounding a clean mid-grey-to-highlight
        // negative frame inside the crop.
        let base = [0.70f32, 0.42, 0.20];
        let dmax = [1.0f32, 1.15, 1.3];
        let (w, h) = (600u32, 480u32);
        let (cx, cy, cw, ch) = (120u32, 96u32, 360u32, 288u32);

        let frame_pixel = |x: u32, y: u32| -> image::Rgb<f32> {
            let u = ((x - cx) as f32 / (cw - 1) as f32).clamp(0.0, 1.0);
            let v = ((y - cy) as f32 / (ch - 1) as f32).clamp(0.0, 1.0);
            // Smooth scene ranging from shadow (density 0.15*dmax) to mid-bright
            // (density 0.85*dmax), with no white clipping inside the crop.
            let share = 0.15 + 0.70 * (0.7 * u + 0.3 * v);
            image::Rgb(std::array::from_fn(|c| {
                base[c] / 10f32.powf(dmax[c] * share)
            }))
        };

        let with_holder = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(w, h, |x, y| {
            if x >= cx && x < cx + cw && y >= cy && y < cy + ch {
                frame_pixel(x, y)
            } else if x < 30 {
                // Clipped light table beside holder.
                image::Rgb([1.0, 1.0, 1.0])
            } else {
                // Opaque black film holder around the cropped frame.
                image::Rgb([0.0, 0.0, 0.0])
            }
        }));
        let crop_only = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(cw, ch, |x, y| {
            frame_pixel(cx + x, cy + y)
        }));

        let crop_rect =
            json!({"x": cx as f64, "y": cy as f64, "width": cw as f64, "height": ch as f64});
        let analysis_holder = analyze_image(
            &analysis_image(&with_holder, &json!({"crop": crop_rect})),
            true,
        )
        .unwrap();
        let analysis_clean =
            analyze(&crop_only, true, Some([0.0, 0.0, cw as f32, ch as f32])).unwrap();
        // Negative-Auto inside crop matches the holder-free frame closely: both
        // the opaque holder and the clipped light-table strip outside the crop
        // are ignored.
        assert!(!analysis_holder.base_from_border);
        for c in 0..3 {
            assert!(
                (analysis_holder.highlight[c] / analysis_clean.highlight[c] - 1.0).abs() < 0.02,
                "highlight skewed by holder: {analysis_holder:?} vs {analysis_clean:?}"
            );
            assert!(
                (analysis_holder.base[c] / analysis_clean.base[c] - 1.0).abs() < 0.02,
                "base skewed by holder: {analysis_holder:?} vs {analysis_clean:?}"
            );
        }

        let neg_json = json!({
            "version": 1, "enabled": true, "type": "color",
            "base": base,
            "highlight": analysis_holder.highlight,
            "balance": [0, 0, 0], "exposure": 0, "grade": 0
        });
        let recipe_holder = json!({ KEY: neg_json, "crop": crop_rect });
        let recipe_clean = json!({ KEY: neg_json });

        // Positive conversion + DecodeMeasures (image_key & Dehaze airlight):
        // without cropping, the opaque holder becomes 4096.0 linear white!
        let pos_holder = apply_for_recipe(Cow::Borrowed(&with_holder), &recipe_holder, true);
        let pos_clean = apply_for_recipe(Cow::Borrowed(&crop_only), &recipe_clean, true);
        let uncropped_measures = crate::image_loader::DecodeMeasures::of(&pos_holder);
        let cropped_measures = positive_measures(&pos_holder, &recipe_holder, true);
        let clean_measures = positive_measures(&pos_clean, &recipe_clean, true);

        // Verify the test actually catches the bug if crop were ignored:
        assert!(
            uncropped_measures.airlight.unwrap_or(0.0) > 100.0,
            "uncropped holder should blow up airlight: {uncropped_measures:?}"
        );
        // With crop respected, airlight (Dehaze) and image_key match the clean frame!
        assert!(
            (cropped_measures.airlight.unwrap() - clean_measures.airlight.unwrap()).abs() < 1e-4,
            "Dehaze airlight skewed by holder: {cropped_measures:?} vs {clean_measures:?}"
        );
        assert_eq!(cropped_measures.image_key, clean_measures.image_key);

        // Auto Tone (Exposure, Highlights, Whites / white-point, Shadows, Contrast):
        let auto_src_holder = auto_tone_source(&with_holder, &recipe_holder, true);
        let auto_src_clean = auto_tone_source(&crop_only, &recipe_clean, true);
        let auto_holder = crate::auto_adjust::standard_auto_adjustments(
            &auto_src_holder,
            0.0,
            crate::auto_adjust::DisplayCurve::Standard,
            0,
        );
        let auto_clean = crate::auto_adjust::standard_auto_adjustments(
            &auto_src_clean,
            0.0,
            crate::auto_adjust::DisplayCurve::Standard,
            0,
        );
        let auto_uncropped = crate::auto_adjust::standard_auto_adjustments(
            &pos_holder,
            0.0,
            crate::auto_adjust::DisplayCurve::Standard,
            0,
        );
        assert!(
            (auto_uncropped.exposure - auto_clean.exposure).abs() > 0.5
                || (auto_uncropped.highlights - auto_clean.highlights).abs() > 10.0,
            "uncropped holder should skew auto tone: {auto_uncropped:?} vs {auto_clean:?}"
        );
        assert!(
            (auto_holder.exposure - auto_clean.exposure).abs() < 1e-4
                && (auto_holder.highlights - auto_clean.highlights).abs() < 1e-4
                && (auto_holder.whites - auto_clean.whites).abs() < 1e-4
                && (auto_holder.shadows - auto_clean.shadows).abs() < 1e-4
                && (auto_holder.black_point - auto_clean.black_point).abs() < 1e-4,
            "Auto tone skewed by holder: {auto_holder:?} vs {auto_clean:?}"
        );
    }

    #[test]
    fn perspective_warp_plus_crop_excludes_holder_from_measures_and_auto_tone() {
        // A scan whose opaque black film holder occupies the bottom 30 % of
        // the unwarped frame. A strong vertical perspective shift moves the
        // image upward so a crop placed in warped coordinates sits strictly
        // inside the shifted scene, while applying that same crop to the
        // unwarped image would include the inverted holder (4096 linear white).
        let (w, h) = (400u32, 400u32);
        let base = [0.70f32, 0.42, 0.20];
        let dmax = [1.0f32, 1.1, 1.2];
        let scan = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(w, h, |x, y| {
            // Holder at the top 100 px of the unwarped scan; scene below.
            if y < 100 {
                image::Rgb([0.0, 0.0, 0.0])
            } else {
                let u = x as f32 / w as f32;
                let v = (y - 100) as f32 / (h - 100) as f32;
                let share = 0.2 + 0.55 * (0.5 * u + 0.5 * v);
                image::Rgb(std::array::from_fn(|c| {
                    base[c] / 10f32.powf(dmax[c] * share)
                }))
            }
        }));
        let neg = json!({
            "version": 1, "enabled": true, "type": "color",
            "base": base,
            "highlight": [0.07, 0.033, 0.012],
            "balance": [0, 0, 0], "exposure": 0, "grade": 0
        });
        // Vertical perspective + Y-offset shifts scene pixels into y = 40..240
        // (where unwarped y = 40..100 held the opaque holder!).
        let mut recipe = json!({
            KEY: neg,
            "transformVertical": 45.0,
            "transformYOffset": 35.0,
            "crop": {"x": 80.0, "y": 40.0, "width": 240.0, "height": 200.0},
        });
        let pos = apply_for_recipe(Cow::Borrowed(&scan), &recipe, true);
        let (warped_and_cropped, _) = crate::adjustment_utils::apply_all_transformations(
            Cow::Borrowed(pos.as_ref()),
            &converted_base_recipe(&recipe),
            true,
        )
        .unwrap();
        // Verify the warped+cropped frame actually has no holder pixels (< 10.0)
        // whereas unwarped crop would contain the 4096.0 inverted holder.
        let warped_max = warped_and_cropped
            .to_rgb32f()
            .as_raw()
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        assert!(
            warped_max < 10.0,
            "warped+cropped frame should exclude holder, max={warped_max}"
        );
        let unwarped_cropped = crate::adjustment_utils::apply_spatial_transformations(
            Cow::Borrowed(pos.as_ref()),
            &recipe,
        )
        .0;
        let unwarped_max = unwarped_cropped
            .to_rgb32f()
            .as_raw()
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        assert!(
            unwarped_max > 100.0,
            "unwarped crop should hit holder to prove the bug, max={unwarped_max}"
        );

        let shared_measures = positive_measures_of_frame(&warped_and_cropped, true);
        let recipe_measures = positive_measures(&pos, &recipe, true);
        assert_eq!(recipe_measures, shared_measures);
        assert!(
            recipe_measures.airlight.unwrap() < 2.0,
            "Dehaze airlight must not be skewed by holder under perspective: {recipe_measures:?}"
        );

        let auto_src = auto_tone_source(&scan, &recipe, true);
        let auto_max = auto_src
            .to_rgb32f()
            .as_raw()
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        assert!(
            auto_max < 10.0,
            "Auto tone source must evaluate crop in warped coordinates, max={auto_max}"
        );
        recipe["negative"]["enabled"] = Value::Bool(true);
    }
}

#[cfg(test)]
mod manual_vignette_tests {
    use super::*;
    use image::{DynamicImage, Rgb, Rgb32FImage};
    use serde_json::json;

    fn spread(image: &Rgb32FImage) -> f32 {
        let (w, h) = image.dimensions();
        let at = |x: u32, y: u32| image.get_pixel(x, y).0[1];
        let centre = at(w / 2, h / 2);
        [
            at(2, 2),
            at(w - 3, 2),
            at(2, h - 3),
            at(w - 3, h - 3),
            at(w / 2, 2),
        ]
        .iter()
        .map(|v| (v / centre).ln().abs())
        .fold(0.0, f32::max)
    }

    /// Review NG2B r1: manual lens vignetting corrects the scan before the
    /// conversion, as the lens profile's does, so the film base picker and
    /// Auto (which look at the corrected scan) and the conversion share one
    /// transmission: a scan darkened by exactly the falloff the setting
    /// corrects shows flat before and after the conversion.
    #[test]
    fn manual_lens_vignetting_corrects_the_scan_before_the_conversion() {
        let (w, h) = (300u32, 200u32);
        let lens = json!({"lensManualVignetteAmount": 60.0, "lensManualVignetteMidpoint": 50.0});
        let gain = crate::image_processing::VignetteGain::of(
            &crate::image_processing::get_geometry_params_from_json(&lens),
            w,
            h,
        )
        .expect("manual vignetting");
        assert!(gain.at(0.0, 0.0) > 1.2, "the corners are brightened");
        let scan = Rgb32FImage::from_fn(w, h, |x, y| {
            let g = gain.at(x as f32 + 0.5, y as f32 + 0.5);
            Rgb([0.30 / g, 0.20 / g, 0.10 / g])
        });
        let shown = crate::image_processing::apply_geometry_warp(
            Cow::Owned(DynamicImage::ImageRgb32F(scan.clone())),
            &lens,
            true,
        )
        .unwrap()
        .to_rgb32f();
        assert!(spread(&shown) < 0.02, "scan as shown: {}", spread(&shown));
        let mut recipe = lens.clone();
        recipe[KEY] = json!({"version": 1, "enabled": true, "type": "color",
            "base": [0.30, 0.20, 0.10], "highlight": [0.02, 0.015, 0.01]});
        // A thinner, exposed frame so the positive is not black.
        let frame = Rgb32FImage::from_fn(w, h, |x, y| {
            let p = scan.get_pixel(x, y).0;
            Rgb([p[0] * 0.3, p[1] * 0.3, p[2] * 0.3])
        });
        let convert = |recipe: &Value| {
            let positive = apply_for_recipe(
                Cow::Owned(DynamicImage::ImageRgb32F(frame.clone())),
                recipe,
                true,
            );
            crate::image_processing::apply_geometry_warp(
                positive,
                &converted_base_recipe(recipe),
                true,
            )
            .unwrap()
            .to_rgb32f()
        };
        // The conversion's contrast steepens the scan's small sampling
        // residue (`shown`), so the positive is held against the falloff it
        // would keep without the correction, not against zero.
        let corrected = spread(&convert(&recipe));
        let mut uncorrected_recipe = recipe.clone();
        uncorrected_recipe["lensManualVignetteAmount"] = json!(0.0);
        let uncorrected = spread(&convert(&uncorrected_recipe));
        assert!(
            corrected < 0.03 && corrected * 5.0 < uncorrected,
            "positive: {corrected} corrected, {uncorrected} without"
        );
    }
}
