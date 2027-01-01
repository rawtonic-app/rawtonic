use rawtonic_engine::image_loader::DecodeMeasures;
use rawtonic_engine::recipe_versions::RecipeVersions;
use rawtonic_recipe::effects;
use rawtonic_recipe::masks;
use std::borrow::Cow;
use std::io::{Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use image::{
    DynamicImage, GenericImageView, GrayImage, ImageBuffer, ImageEncoder, ImageFormat, imageops,
};
use jxl_encoder::{
    LosslessConfig, LossyConfig, PixelLayout,
    api::{calibrated_jxl_quality, quality_to_distance},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::adjustment_utils::{apply_transformations_after_warp, apply_warp, crop_after_fringe};
use crate::cache_utils::calculate_full_job_hash;
use crate::gpu_processing::{
    BandPixels, GpuContext, GpuImageCache, GpuProcessorSlot, MaskUploader, ReadbackShader,
    RenderOutput, RenderOutputPrecision, RenderRequest, RenderSource, RowBand, RowStream,
    WarpedUpload, process_and_get_dynamic_image_inner, process_and_get_dynamic_images,
    upload_fringed_render_source, upload_render_source, upload_warped_render_source,
};
use crate::image_processing::{
    AllAdjustments, MAX_MASKS, PreparedAdjustments, get_all_adjustments_with_masks,
    mask_definitions_from_json,
};
use crate::lut::Lut;
use crate::mask_generation::{
    MaskBitmap, MaskDefinition, PhotoGeometry, generate_layer_mask, layer_mask_is_wide,
    prepare_parametric_mask_source,
};
use crate::output_color_space::OutputColorSpace;
use rayon::prelude::*;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(try_from = "u8", into = "u8")]
pub enum TiffBitDepth {
    Eight = 8,
    #[default]
    Sixteen = 16,
}

impl TryFrom<u8> for TiffBitDepth {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            8 => Ok(Self::Eight),
            16 => Ok(Self::Sixteen),
            _ => Err(format!(
                "Invalid TIFF bit depth '{}'; expected 8 or 16.",
                value
            )),
        }
    }
}

impl From<TiffBitDepth> for u8 {
    fn from(value: TiffBitDepth) -> Self {
        value as u8
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub enum ResizeMode {
    LongEdge,
    ShortEdge,
    Width,
    Height,
    /// `value` is the pixel budget in millions (1 MP = 1,000,000 pixels).
    Megapixels,
    /// `value` scales both sides, 100 = unchanged.
    Percentage,
    /// Fit inside `value` × `second_value` pixels, the box turned to the
    /// photo's orientation (Lightroom's Dimensions: 1920 × 1080 keeps a
    /// portrait photo within 1080 × 1920).
    Dimensions,
    /// Fit inside `value` wide × `second_value` high as given, never
    /// turned (a proof sheet's cell).
    FitBox,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ResizeOptions {
    pub mode: ResizeMode,
    /// Pixels for the edge modes (rounded), megapixels or percent otherwise.
    pub value: f64,
    pub dont_enlarge: bool,
    /// The box's other side for `Dimensions`.
    #[serde(default)]
    pub second_value: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::enum_variant_names)]
pub enum BorderBasis {
    #[default]
    LongEdge,
    ShortEdge,
    EachEdge,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BorderOptions {
    #[serde(default)]
    pub basis: BorderBasis,
    pub horizontal_percent: f32,
    pub vertical_percent: f32,
    pub color: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PadOptions {
    pub ratio_width: f32,
    pub ratio_height: f32,
    pub color: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ExportSettings {
    pub jpeg_quality: u8,
    #[serde(default)]
    pub tiff_bit_depth: TiffBitDepth,
    pub resize: Option<ResizeOptions>,
    #[serde(default)]
    pub border: Option<BorderOptions>,
    #[serde(default)]
    pub pad: Option<PadOptions>,
    pub keep_metadata: bool,
    /// Output colour space; the file carries its ICC profile.
    #[serde(default)]
    pub color_space: OutputColorSpace,
    #[serde(default)]
    pub preserve_timestamps: bool,
    pub strip_gps: bool,
    /// With metadata stripped, explicitly include creator contact details.
    #[serde(default)]
    pub keep_creator_contact: bool,
    /// The name template of recipes saved before `name_template`, in the
    /// first export tokens (`{original_filename}`, `{MM}` the month);
    /// read through `rawtonic_naming::translate_legacy_export`.
    pub filename_template: Option<String>,
    /// The name template in the naming tokens of ingest and rename
    /// (`rawtonic_naming`); outranks `filename_template`.
    #[serde(default)]
    pub name_template: Option<String>,
    /// The job name `{job}` fills, set once per export.
    #[serde(default)]
    pub job_name: Option<String>,
    /// The recipe's name, for `{recipe}`.
    #[serde(default)]
    pub recipe_name: Option<String>,
    /// Initial counter for this job. Absent in old recipes and queued jobs.
    #[serde(default)]
    pub sequence_start: Option<u32>,
    pub watermark: Option<WatermarkSettings>,
    #[serde(default)]
    pub export_masks: bool,
    #[serde(default)]
    pub preserve_folders: bool,
    #[serde(default)]
    pub destination_type: Option<String>,
    #[serde(default)]
    pub subfolder: Option<String>,
    /// Sharpening of the finished output, after the resize.
    #[serde(default)]
    pub output_sharpening: Option<crate::output_sharpening::OutputSharpening>,
    /// Super Resolution: the rendered photo is enlarged 2× by the AI model
    /// before the resize, border and output sharpening ([`Enlarger`]).
    #[serde(default)]
    pub super_resolution: bool,
    /// Super Resolution's quality: Full averages each tile's four
    /// right-angle rotations, Fast enlarges it once (a quarter of the work;
    /// on every backend). Recipes without the key are Full and keep their
    /// settings hash (`existing_files::settings_for_hash`): not written then.
    #[serde(default, skip_serializing_if = "SuperResolutionQuality::is_full")]
    pub super_resolution_quality: SuperResolutionQuality,
    /// Sign a provenance manifest (C2PA) into the file with the user's
    /// signing identity (`ExportOutput::provenance`); None (the default):
    /// no manifest, the file as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<ProvenanceSettings>,
    /// What happens when the file's name is taken ("If a file exists",
    /// `crate::existing_files`); Keep both by default.
    #[serde(default)]
    pub existing_files: crate::existing_files::ExistingFiles,
    /// JPEG only: the file (metadata and ICC profile included) may be at most
    /// this many kilobytes (1000 bytes); the quality is then the highest
    /// that fits (`crate::size_limit`) and `jpeg_quality` is not used. None
    /// (or 0): the quality alone decides, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_file_kb: Option<u32>,
}

/// What an export's provenance manifest holds besides its fixed content
/// (`crate::c2pa`).
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProvenanceSettings {
    /// Name the photo's creator (its metadata) as the author.
    #[serde(default)]
    pub include_author: bool,
    /// The fingerprint (SHA-256 of the signing certificate) of the identity
    /// the export was queued with: a job never signs with another one
    /// (`SigningIdentity::fingerprint`). None: the current identity (the CLI).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
}

impl ExportSettings {
    /// The name template in the naming tokens: `name_template`, else the
    /// saved `filename_template` translated, else the original name with
    /// `_edited`.
    pub fn naming_template(&self) -> std::borrow::Cow<'_, str> {
        match (&self.name_template, &self.filename_template) {
            (Some(template), _) => template.as_str().into(),
            (None, Some(legacy)) => rawtonic_naming::translate_legacy_export(legacy).into(),
            (None, None) => "{orig_base}_edited".into(),
        }
    }

    /// Whether the name or the folder template uses a token the
    /// photograph's metadata fills (`rawtonic_naming::Capture`).
    pub fn naming_needs_capture(&self) -> bool {
        rawtonic_naming::needs_capture(&self.naming_template())
            || self
                .subfolder
                .as_deref()
                .is_some_and(rawtonic_naming::needs_capture)
    }

    /// What the name and folder templates of `original_path`'s export
    /// (counter `sequence` of a batch ending at `last_sequence`) are filled
    /// with: its file, its capture date `file_date` (as the library
    /// corrected it; it outranks `capture`'s), its metadata `capture`, the
    /// job, recipe and `output_format`.
    pub fn naming_context(
        &self,
        original_path: &Path,
        sequence: usize,
        last_sequence: usize,
        file_date: &jiff::Timestamp,
        output_format: &str,
        capture: Option<&rawtonic_naming::Capture>,
    ) -> rawtonic_naming::Context {
        let name = original_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("image");
        let mut context = rawtonic_naming::Context::new(name, sequence as u64);
        context.sequence_start = self.sequence_start.unwrap_or(1).into();
        context.sequence_last = Some(last_sequence as u64);
        if let Some(capture) = capture {
            context.apply_capture(capture);
        }
        context.captured = file_date
            .to_zoned_datetime(rawtonic_runtime::local_time::zone())
            .datetime();
        let mut set = |token: &str, value: Option<&str>| {
            if let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) {
                context.values.insert(token.into(), value.into());
            }
        };
        set(
            "folder",
            original_path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str()),
        );
        set("job", self.job_name.as_deref());
        set("recipe", self.recipe_name.as_deref());
        set("format", Some(&format_name(output_format)));
        context
    }
}

/// The name `{format}` gives an output format: `JPEG`, `TIFF`, `PNG`, …
pub fn format_name(output_format: &str) -> String {
    match output_format.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "JPEG".into(),
        "tif" | "tiff" => "TIFF".into(),
        other => other.to_ascii_uppercase(),
    }
}

impl ExportSettings {
    /// Original job index, including on resume. The last counter sets padding.
    pub fn filename_counter(&self, index: usize, total: usize) -> (usize, usize) {
        let start = self.sequence_start.unwrap_or(1) as usize;
        (start + index, start + total.saturating_sub(1))
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub enum WatermarkAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WatermarkSettings {
    /// The watermark image; unused for a text watermark.
    #[serde(default)]
    pub path: String,
    pub anchor: WatermarkAnchor,
    /// Width in percent of the photograph's short edge.
    pub scale: f32,
    pub spacing: f32,
    pub opacity: f32,
    /// A text watermark instead of the image.
    #[serde(default)]
    pub text: Option<crate::text_watermark::TextWatermark>,
}

pub fn apply_watermark(
    base_image: &mut DynamicImage,
    watermark_settings: &WatermarkSettings,
) -> Result<(), String> {
    let (base_w, base_h) = base_image.dimensions();
    let base_min_dim = base_w.min(base_h) as f32;
    let watermark_img = match &watermark_settings.text {
        // Text is drawn at its final width, so it stays sharp.
        Some(text) => {
            let width = (base_min_dim * (watermark_settings.scale / 100.0)).round() as u32;
            match crate::text_watermark::render(text, width) {
                Some(rendered) => DynamicImage::ImageRgba8(rendered),
                None => return Ok(()),
            }
        }
        None => image::open(&watermark_settings.path)
            .map_err(|e| format!("Failed to open watermark image: {}", e))?,
    };

    let watermark_scale_factor =
        (base_min_dim * (watermark_settings.scale / 100.0)) / watermark_img.width().max(1) as f32;
    let new_wm_w = (watermark_img.width() as f32 * watermark_scale_factor).round() as u32;
    let new_wm_h = (watermark_img.height() as f32 * watermark_scale_factor).round() as u32;

    if new_wm_w == 0 || new_wm_h == 0 {
        return Ok(());
    }

    let scaled_watermark =
        watermark_img.resize_exact(new_wm_w, new_wm_h, image::imageops::FilterType::Lanczos3);
    let opacity_factor = (watermark_settings.opacity / 100.0).clamp(0.0, 1.0);

    let spacing_pixels = (base_min_dim * (watermark_settings.spacing / 100.0)) as i64;
    let (wm_w, wm_h) = scaled_watermark.dimensions();

    let x = match watermark_settings.anchor {
        WatermarkAnchor::TopLeft | WatermarkAnchor::CenterLeft | WatermarkAnchor::BottomLeft => {
            spacing_pixels
        }
        WatermarkAnchor::TopCenter | WatermarkAnchor::Center | WatermarkAnchor::BottomCenter => {
            (base_w as i64 - wm_w as i64) / 2
        }
        WatermarkAnchor::TopRight | WatermarkAnchor::CenterRight | WatermarkAnchor::BottomRight => {
            base_w as i64 - wm_w as i64 - spacing_pixels
        }
    };

    let y = match watermark_settings.anchor {
        WatermarkAnchor::TopLeft | WatermarkAnchor::TopCenter | WatermarkAnchor::TopRight => {
            spacing_pixels
        }
        WatermarkAnchor::CenterLeft | WatermarkAnchor::Center | WatermarkAnchor::CenterRight => {
            (base_h as i64 - wm_h as i64) / 2
        }
        WatermarkAnchor::BottomLeft
        | WatermarkAnchor::BottomCenter
        | WatermarkAnchor::BottomRight => base_h as i64 - wm_h as i64 - spacing_pixels,
    };

    if matches!(
        base_image,
        DynamicImage::ImageRgb16(_) | DynamicImage::ImageRgba16(_)
    ) {
        let mut base_rgba = base_image.to_rgba16();
        let mut watermark_rgba = scaled_watermark.to_rgba16();
        for pixel in watermark_rgba.pixels_mut() {
            pixel[3] = (pixel[3] as f32 * opacity_factor).round() as u16;
        }
        image::imageops::overlay(&mut base_rgba, &watermark_rgba, x, y);
        *base_image = DynamicImage::ImageRgba16(base_rgba);
    } else if matches!(
        base_image,
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_)
    ) {
        let mut base_rgba = base_image.to_rgba32f();
        let mut watermark_rgba = scaled_watermark.to_rgba32f();
        for pixel in watermark_rgba.pixels_mut() {
            pixel[3] *= opacity_factor;
        }
        image::imageops::overlay(&mut base_rgba, &watermark_rgba, x, y);
        *base_image = DynamicImage::ImageRgba32F(base_rgba);
    } else {
        let mut base_rgba = base_image.to_rgba8();
        let mut watermark_rgba = scaled_watermark.to_rgba8();
        for pixel in watermark_rgba.pixels_mut() {
            pixel[3] = (pixel[3] as f32 * opacity_factor).round() as u8;
        }
        image::imageops::overlay(&mut base_rgba, &watermark_rgba, x, y);
        *base_image = DynamicImage::ImageRgba8(base_rgba);
    }

    Ok(())
}

const PAD_RATIO_EPSILON: f64 = 0.001;
const MAX_PAD_DIMENSION: u32 = 65_535;
const MAX_BORDER_PERCENT: f64 = 100.0;

#[derive(Debug, Clone, Copy)]
pub struct ExportGeometry {
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub photo_w: u32,
    pub photo_h: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    pub border_x: u32,
    pub border_y: u32,
}

impl ExportGeometry {
    fn has_border(&self) -> bool {
        self.border_x > 0 || self.border_y > 0
    }

    pub fn is_identity(&self) -> bool {
        self.canvas_w == self.photo_w && self.canvas_h == self.photo_h
    }
}

pub fn calculate_resize_target(
    current_w: u32,
    current_h: u32,
    resize_opts: &ResizeOptions,
) -> (u32, u32) {
    let value = resize_opts.value;
    if !(value.is_finite() && value > 0.0) {
        return (current_w, current_h);
    }
    if matches!(
        resize_opts.mode,
        ResizeMode::Dimensions | ResizeMode::FitBox
    ) {
        let other = resize_opts.second_value;
        if !(other.is_finite() && other > 0.0) || current_w == 0 || current_h == 0 {
            return (current_w, current_h);
        }
        let scale = if matches!(resize_opts.mode, ResizeMode::FitBox) {
            (value / current_w as f64).min(other / current_h as f64)
        } else {
            let (box_long, box_short) = (value.max(other), value.min(other));
            let (long, short) = (
                current_w.max(current_h) as f64,
                current_w.min(current_h) as f64,
            );
            (box_long / long).min(box_short / short)
        };
        if resize_opts.dont_enlarge && scale >= 1.0 {
            return (current_w, current_h);
        }
        // Resolve the aspect ratio once, to the nearest whole pixel.
        let fit = |side: u32| ((side as f64 * scale).round() as u32).max(1);
        return (fit(current_w), fit(current_h));
    }
    let pixels = value.round() as u32;
    // (measured edge, whether the width is the edge that is fixed)
    let edge = match resize_opts.mode {
        ResizeMode::LongEdge => (current_w.max(current_h), current_w >= current_h),
        ResizeMode::ShortEdge => (current_w.min(current_h), current_w <= current_h),
        ResizeMode::Width => (current_w, true),
        ResizeMode::Height => (current_h, false),
        ResizeMode::Dimensions | ResizeMode::FitBox => return (current_w, current_h),
        ResizeMode::Megapixels | ResizeMode::Percentage => {
            let scale = if matches!(resize_opts.mode, ResizeMode::Megapixels) {
                (value * 1_000_000.0 / (current_w as f64 * current_h as f64).max(1.0)).sqrt()
            } else {
                value / 100.0
            };
            if resize_opts.dont_enlarge && scale >= 1.0 {
                return (current_w, current_h);
            }
            let (w, h) = (current_w as f64 * scale, current_h as f64 * scale);
            // A megapixel budget is a ceiling: round down so it is never exceeded.
            let (w, h) = if matches!(resize_opts.mode, ResizeMode::Megapixels) {
                (w.floor(), h.floor())
            } else {
                (w.round(), h.round())
            };
            return ((w as u32).max(1), (h as u32).max(1));
        }
    };
    let (measured, fix_width) = edge;
    if resize_opts.dont_enlarge && measured <= pixels {
        return (current_w, current_h);
    }

    if fix_width {
        let h = (pixels as f64 * (current_h as f64 / current_w as f64)).round() as u32;
        (pixels, h)
    } else {
        let w = (pixels as f64 * (current_w as f64 / current_h as f64)).round() as u32;
        (w, pixels)
    }
}

pub fn parse_hex_color(hex: &str) -> Option<[u8; 3]> {
    let raw = hex.trim().trim_start_matches('#');
    // Sliced by byte below: anything but hex digits is no colour.
    if !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let normalized: String = match raw.len() {
        3 => raw.chars().flat_map(|c| [c, c]).collect(),
        6 => raw.to_string(),
        8 => raw[..6].to_string(),
        _ => return None,
    };
    Some([
        u8::from_str_radix(&normalized[0..2], 16).ok()?,
        u8::from_str_radix(&normalized[2..4], 16).ok()?,
        u8::from_str_radix(&normalized[4..6], 16).ok()?,
    ])
}

pub fn fill_color(hex: Option<&str>) -> [u8; 3] {
    hex.and_then(parse_hex_color).unwrap_or([0, 0, 0])
}

pub fn resize_target(width: u32, height: u32, resize_opts: Option<&ResizeOptions>) -> (u32, u32) {
    match resize_opts {
        Some(opts) => calculate_resize_target(width, height, opts),
        None => (width, height),
    }
}

pub fn bordered_size(width: u32, height: u32, border_x: u32, border_y: u32) -> (u32, u32) {
    (
        width.saturating_add(border_x.saturating_mul(2)),
        height.saturating_add(border_y.saturating_mul(2)),
    )
}

pub fn exceeds_max_dimension(label: &str, width: u32, height: u32) -> bool {
    let exceeds = width > MAX_PAD_DIMENSION || height > MAX_PAD_DIMENSION;
    if exceeds {
        log::warn!(
            "{} {}x{} exceeds the maximum supported dimension; skipping.",
            label,
            width,
            height
        );
    }
    exceeds
}

pub fn calculate_pad_target(
    current_w: u32,
    current_h: u32,
    pad: &PadOptions,
) -> Option<(u32, u32)> {
    let ratio_w = pad.ratio_width as f64;
    let ratio_h = pad.ratio_height as f64;
    if !ratio_w.is_finite() || !ratio_h.is_finite() || ratio_w <= 0.0 || ratio_h <= 0.0 {
        return None;
    }

    let target_ratio = ratio_w / ratio_h;
    let original_ratio = current_w as f64 / current_h as f64;
    if (original_ratio - target_ratio).abs() < PAD_RATIO_EPSILON {
        return None;
    }

    let (new_w, new_h) = if original_ratio > target_ratio {
        (current_w, (current_w as f64 / target_ratio).round() as u32)
    } else {
        ((current_h as f64 * target_ratio).round() as u32, current_h)
    };

    let new_w = new_w.max(current_w);
    let new_h = new_h.max(current_h);

    if exceeds_max_dimension("Pad target", new_w, new_h)
        || (new_w == current_w && new_h == current_h)
    {
        return None;
    }

    Some((new_w, new_h))
}

pub fn calculate_border_thickness(
    src_w: u32,
    src_h: u32,
    border: &BorderOptions,
) -> Option<(u32, u32)> {
    let horizontal = border.horizontal_percent as f64;
    let vertical = border.vertical_percent as f64;
    if !horizontal.is_finite() || !vertical.is_finite() {
        return None;
    }

    if horizontal < 0.0
        || vertical < 0.0
        || horizontal > MAX_BORDER_PERCENT
        || vertical > MAX_BORDER_PERCENT
    {
        log::warn!(
            "Border percentages {}/{} are outside 0..={}; skipping border.",
            horizontal,
            vertical,
            MAX_BORDER_PERCENT
        );
        return None;
    }

    let (basis_x, basis_y) = match border.basis {
        BorderBasis::LongEdge => {
            let edge = src_w.max(src_h) as f64;
            (edge, edge)
        }
        BorderBasis::ShortEdge => {
            let edge = src_w.min(src_h) as f64;
            (edge, edge)
        }
        BorderBasis::EachEdge => (src_w as f64, src_h as f64),
    };

    let border_x = (basis_x * horizontal / 100.0).round() as u32;
    let border_y = (basis_y * vertical / 100.0).round() as u32;

    if border_x == 0 && border_y == 0 {
        return None;
    }

    let (bordered_w, bordered_h) = bordered_size(src_w, src_h, border_x, border_y);
    if exceeds_max_dimension("Bordered size", bordered_w, bordered_h) {
        return None;
    }

    Some((border_x, border_y))
}

pub fn compute_export_geometry(
    src_w: u32,
    src_h: u32,
    settings: &ExportSettings,
) -> Option<ExportGeometry> {
    if src_w == 0 || src_h == 0 {
        return None;
    }

    let border = settings
        .border
        .as_ref()
        .and_then(|border| calculate_border_thickness(src_w, src_h, border));
    let (border_src_x, border_src_y) = border.unwrap_or((0, 0));
    let (bordered_w, bordered_h) = bordered_size(src_w, src_h, border_src_x, border_src_y);

    let pad_target = settings
        .pad
        .as_ref()
        .and_then(|pad| calculate_pad_target(bordered_w, bordered_h, pad));

    if border.is_none() && pad_target.is_none() {
        return None;
    }

    let (canvas_w, canvas_h) = pad_target.unwrap_or((bordered_w, bordered_h));

    Some(compute_fused_geometry(
        src_w,
        src_h,
        border_src_x,
        border_src_y,
        canvas_w,
        canvas_h,
        settings.resize.as_ref(),
    ))
}

#[allow(clippy::too_many_arguments)]
pub fn compute_fused_geometry(
    src_w: u32,
    src_h: u32,
    border_src_x: u32,
    border_src_y: u32,
    canvas_w: u32,
    canvas_h: u32,
    resize_opts: Option<&ResizeOptions>,
) -> ExportGeometry {
    let (final_w, final_h) = resize_target(canvas_w, canvas_h, resize_opts);
    let (final_w, final_h) = (final_w.max(1), final_h.max(1));

    let photo_w =
        ((src_w as f64 * final_w as f64 / canvas_w as f64).round() as u32).clamp(1, final_w);
    let photo_h =
        ((src_h as f64 * final_h as f64 / canvas_h as f64).round() as u32).clamp(1, final_h);

    let border_x = ((border_src_x as f64 * final_w as f64 / canvas_w as f64).round() as u32)
        .min(final_w.saturating_sub(photo_w) / 2);
    let border_y = ((border_src_y as f64 * final_h as f64 / canvas_h as f64).round() as u32)
        .min(final_h.saturating_sub(photo_h) / 2);

    ExportGeometry {
        canvas_w: final_w,
        canvas_h: final_h,
        photo_w,
        photo_h,
        offset_x: (final_w - photo_w) / 2,
        offset_y: (final_h - photo_h) / 2,
        border_x,
        border_y,
    }
}

pub fn compute_export_output_size(src_w: u32, src_h: u32, settings: &ExportSettings) -> (u32, u32) {
    let (src_w, src_h) = super_resolution_size(src_w, src_h, settings);
    match compute_export_geometry(src_w, src_h, settings) {
        Some(geometry) => (geometry.canvas_w, geometry.canvas_h),
        None => resize_target(src_w, src_h, settings.resize.as_ref()),
    }
}

trait FillChannel: image::Primitive {
    fn from_u8(value: u8) -> Self;
}

impl FillChannel for u8 {
    fn from_u8(value: u8) -> Self {
        value
    }
}

impl FillChannel for u16 {
    fn from_u8(value: u8) -> Self {
        value as u16 * 257
    }
}

impl FillChannel for f32 {
    fn from_u8(value: u8) -> Self {
        value as f32 / 255.0
    }
}

trait SolidFill: image::Pixel + 'static {
    fn from_rgb8(color: [u8; 3]) -> Self;
}

impl<T: FillChannel> SolidFill for image::Rgb<T>
where
    image::Rgb<T>: image::Pixel<Subpixel = T> + 'static,
{
    fn from_rgb8([r, g, b]: [u8; 3]) -> Self {
        image::Rgb([T::from_u8(r), T::from_u8(g), T::from_u8(b)])
    }
}

impl<T: FillChannel> SolidFill for image::Rgba<T>
where
    image::Rgba<T>: image::Pixel<Subpixel = T> + 'static,
{
    fn from_rgb8([r, g, b]: [u8; 3]) -> Self {
        image::Rgba([
            T::from_u8(r),
            T::from_u8(g),
            T::from_u8(b),
            T::DEFAULT_MAX_VALUE,
        ])
    }
}

pub fn fill_border_frame<P>(
    canvas: &mut ImageBuffer<P, Vec<P::Subpixel>>,
    geometry: &ExportGeometry,
    fill: P,
) where
    P: image::Pixel + 'static,
    P::Subpixel: 'static,
{
    let box_x = geometry.offset_x.saturating_sub(geometry.border_x);
    let box_y = geometry.offset_y.saturating_sub(geometry.border_y);
    let box_w = geometry
        .photo_w
        .saturating_add(geometry.border_x.saturating_mul(2));
    let below_photo = geometry.offset_y.saturating_add(geometry.photo_h);
    let right_of_photo = geometry.offset_x.saturating_add(geometry.photo_w);

    let strips = [
        (box_x, box_y, box_w, geometry.border_y),
        (box_x, below_photo, box_w, geometry.border_y),
        (
            box_x,
            geometry.offset_y,
            geometry.border_x,
            geometry.photo_h,
        ),
        (
            right_of_photo,
            geometry.offset_y,
            geometry.border_x,
            geometry.photo_h,
        ),
    ];

    for (x, y, width, height) in strips {
        let x_end = x.saturating_add(width).min(canvas.width());
        let y_end = y.saturating_add(height).min(canvas.height());
        for row in y..y_end {
            for col in x..x_end {
                canvas.put_pixel(col, row, fill);
            }
        }
    }
}

pub fn place_photo_on_canvas<P>(
    src: &ImageBuffer<P, Vec<P::Subpixel>>,
    geometry: &ExportGeometry,
    outer_fill: P,
    border_fill: Option<P>,
) -> ImageBuffer<P, Vec<P::Subpixel>>
where
    P: image::Pixel + 'static,
    P::Subpixel: 'static,
{
    let mut canvas = ImageBuffer::from_pixel(geometry.canvas_w, geometry.canvas_h, outer_fill);

    if let Some(fill) = border_fill
        && geometry.has_border()
    {
        fill_border_frame(&mut canvas, geometry, fill);
    }

    imageops::replace(
        &mut canvas,
        src,
        geometry.offset_x as i64,
        geometry.offset_y as i64,
    );
    canvas
}

pub fn compose_image_on_canvas(
    image: &DynamicImage,
    geometry: &ExportGeometry,
    pad_color: [u8; 3],
    border_color: [u8; 3],
) -> DynamicImage {
    fn compose<P: SolidFill>(
        src: &ImageBuffer<P, Vec<P::Subpixel>>,
        geometry: &ExportGeometry,
        pad_color: [u8; 3],
        border_color: [u8; 3],
    ) -> ImageBuffer<P, Vec<P::Subpixel>>
    where
        P::Subpixel: 'static,
    {
        place_photo_on_canvas(
            src,
            geometry,
            P::from_rgb8(pad_color),
            Some(P::from_rgb8(border_color)),
        )
    }

    match image {
        DynamicImage::ImageRgb8(buffer) => {
            DynamicImage::ImageRgb8(compose(buffer, geometry, pad_color, border_color))
        }
        DynamicImage::ImageRgba8(buffer) => {
            DynamicImage::ImageRgba8(compose(buffer, geometry, pad_color, border_color))
        }
        DynamicImage::ImageRgb16(buffer) => {
            DynamicImage::ImageRgb16(compose(buffer, geometry, pad_color, border_color))
        }
        DynamicImage::ImageRgba16(buffer) => {
            DynamicImage::ImageRgba16(compose(buffer, geometry, pad_color, border_color))
        }
        DynamicImage::ImageRgb32F(buffer) => {
            DynamicImage::ImageRgb32F(compose(buffer, geometry, pad_color, border_color))
        }
        DynamicImage::ImageRgba32F(buffer) => {
            DynamicImage::ImageRgba32F(compose(buffer, geometry, pad_color, border_color))
        }
        other => DynamicImage::ImageRgba8(compose(
            &other.to_rgba8(),
            geometry,
            pad_color,
            border_color,
        )),
    }
}

pub fn relative_dir_is_safe(rel_dir: &Path) -> bool {
    rel_dir.components().all(|component| {
        matches!(
            component,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    })
}

#[cfg(windows)]
pub fn component_matches(left: std::path::Component<'_>, right: std::path::Component<'_>) -> bool {
    left.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
}

#[cfg(not(windows))]
pub fn component_matches(left: std::path::Component<'_>, right: std::path::Component<'_>) -> bool {
    left == right
}

pub fn strip_prefix_preserving_source_case(
    source_path: &Path,
    base_path: &Path,
) -> Option<PathBuf> {
    let source_components: Vec<_> = source_path.components().collect();
    let base_components: Vec<_> = base_path.components().collect();

    if base_components.len() > source_components.len() {
        return None;
    }

    if !source_components
        .iter()
        .zip(base_components.iter())
        .all(|(source, base)| component_matches(*source, *base))
    {
        return None;
    }

    Some(source_components[base_components.len()..].iter().collect())
}

pub fn relative_export_dir_for_preserved_folders(
    source_path: &Path,
    base_origin_folders: &[String],
) -> Option<PathBuf> {
    base_origin_folders
        .iter()
        .filter_map(|base| {
            let base_path = Path::new(base);
            strip_prefix_preserving_source_case(source_path, base_path)
                .map(|rel_path| (base_path.components().count(), rel_path))
        })
        .max_by_key(|(component_count, _)| *component_count)
        .and_then(|(_, rel_path)| {
            let rel_dir = rel_path.parent().unwrap_or_else(|| Path::new(""));
            if relative_dir_is_safe(rel_dir) {
                Some(rel_dir.to_path_buf())
            } else {
                None
            }
        })
}

/// The folder one photograph is exported to: beside its original
/// (`originalFolder`) or in the chosen folder, then the subfolder (for every
/// destination, as Lightroom's "Put in Subfolder" and Capture One's output
/// sub folder), then, in a chosen folder, the photograph's folders below its
/// library root when `preserve_folders` is set. A subfolder that would leave
/// the destination is refused.
/// The folder `source_path`'s export goes to: the destination (or the
/// original's folder), the recipe's subfolder template filled from
/// `naming` (`rawtonic_naming::render_folder`: never outside it), then the
/// kept folder structure.
pub fn export_directory(
    source_path: &Path,
    output_folder: &Path,
    settings: &ExportSettings,
    base_origin_folders: &[String],
    naming: &rawtonic_naming::Context,
) -> Result<PathBuf, String> {
    let beside_original = settings.destination_type.as_deref() == Some("originalFolder");
    let mut dir = if beside_original {
        source_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf()
    } else {
        output_folder.to_path_buf()
    };
    if let Some(sub) = settings.subfolder.as_deref() {
        let folder = rawtonic_naming::render_folder(sub.trim(), naming).map_err(|e| {
            format!(
                "The export subfolder '{}' must stay inside the destination folder: {e}",
                sub.trim()
            )
        })?;
        dir.push(folder);
    }
    if !beside_original
        && settings.preserve_folders
        && let Some(rel_dir) =
            relative_export_dir_for_preserved_folders(source_path, base_origin_folders)
    {
        dir.push(rel_dir);
    }
    Ok(dir)
}

pub fn apply_export_geometry(
    mut image: DynamicImage,
    export_settings: &ExportSettings,
) -> Result<(DynamicImage, ExportGeometry), String> {
    let (src_w, src_h) = image.dimensions();

    match compute_export_geometry(src_w, src_h, export_settings) {
        None => {
            let (target_w, target_h) = resize_target(src_w, src_h, export_settings.resize.as_ref());
            if target_w != src_w || target_h != src_h {
                // The target already preserves the aspect ratio to a whole pixel.
                // Fitting it again can shrink the requested edge (2048 -> 2047).
                image = rawtonic_engine::lanczos::resize_exact(&image, target_w, target_h);
            }
            if let Some(sharpening) = &export_settings.output_sharpening {
                crate::output_sharpening::apply(&mut image, sharpening);
            }

            let (width, height) = image.dimensions();
            Ok((
                image,
                ExportGeometry {
                    canvas_w: width,
                    canvas_h: height,
                    photo_w: width,
                    photo_h: height,
                    offset_x: 0,
                    offset_y: 0,
                    border_x: 0,
                    border_y: 0,
                },
            ))
        }
        Some(geometry) => {
            if geometry.photo_w != src_w || geometry.photo_h != src_h {
                image = rawtonic_engine::lanczos::resize_exact(
                    &image,
                    geometry.photo_w,
                    geometry.photo_h,
                );
            }
            if let Some(sharpening) = &export_settings.output_sharpening {
                crate::output_sharpening::apply(&mut image, sharpening);
            }

            let pad_color = fill_color(export_settings.pad.as_ref().map(|pad| pad.color.as_str()));
            let border_color = fill_color(
                export_settings
                    .border
                    .as_ref()
                    .map(|border| border.color.as_str()),
            );

            Ok((
                compose_image_on_canvas(&image, &geometry, pad_color, border_color),
                geometry,
            ))
        }
    }
}

pub fn apply_export_geometry_and_watermark(
    image: DynamicImage,
    export_settings: &ExportSettings,
) -> Result<(DynamicImage, ExportGeometry), String> {
    let (mut image, geometry) = apply_export_geometry(image, export_settings)?;

    if let Some(watermark_settings) = &export_settings.watermark {
        apply_watermark(&mut image, watermark_settings)?;
    }
    Ok((image, geometry))
}

pub fn ensure_export_not_cancelled(cancellation_token: &AtomicBool) -> Result<(), String> {
    if cancellation_token.load(Ordering::SeqCst) {
        Err("Export cancelled".to_string())
    } else {
        Ok(())
    }
}

/// What an export render needs besides the source and recipe. The app fills
/// it from its state and preferences; the CLI builds its own.
pub struct RenderEnv<'a> {
    pub context: &'a GpuContext,
    /// The GPU processor, created or resized by the render as needed.
    pub processor: &'a GpuProcessorSlot,
    /// Uploaded sources kept between renders of the same photo.
    pub image_cache: &'a Mutex<Option<GpuImageCache>>,
    /// The tone mapper forced by the preferences, by whether the source is a RAW.
    pub tonemapper_override: &'a dyn Fn(bool) -> Option<u32>,
    /// Loads the recipe's `lutPath`; `None` renders without the LUT.
    pub load_lut: &'a dyn Fn(&str) -> Option<Arc<Lut>>,
    /// Records the render's inputs (QA, [`crate::render_inputs`]); `None`
    /// in ordinary exports.
    pub render_inputs: Option<&'a crate::render_inputs::RenderInputs>,
}

/// Super Resolution's quality (`ExportSettings::super_resolution_quality`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SuperResolutionQuality {
    /// The four right-angle rotations of each tile enlarged and averaged.
    #[default]
    Full,
    /// Each tile enlarged once: 0.07 dB PSNR below Full on 34 crops of 17
    /// RAWs, LPIPS 0.001 better, nothing visible at 100 % (notes:
    /// benchmark-results/srr1-2026-11-25/REPORT.md).
    Fast,
}

impl SuperResolutionQuality {
    pub fn is_full(&self) -> bool {
        *self == Self::Full
    }
}

/// Enlarges a rendered export 2× for Super Resolution: the app and the CLI
/// run the AI model (`rawtonic-superres`) behind it. `image` is the render
/// in its output encoding; the result has exactly twice its width and
/// height and the same pixel type, at the recipe's `quality`. `cancelled`
/// may stop it between tiles.
pub trait Enlarger: Send + Sync {
    fn enlarge_2x(
        &self,
        image: DynamicImage,
        quality: SuperResolutionQuality,
        cancelled: &dyn Fn() -> Result<(), String>,
    ) -> Result<DynamicImage, String>;
}

/// The size a render of `width` × `height` has after Super Resolution.
pub fn super_resolution_size(width: u32, height: u32, settings: &ExportSettings) -> (u32, u32) {
    if settings.super_resolution {
        (width.saturating_mul(2), height.saturating_mul(2))
    } else {
        (width, height)
    }
}

/// Super Resolution of a rendered export, when the settings ask for it:
/// before the resize, border and output sharpening, so they apply to the
/// enlarged photo as they would to a larger original.
pub fn enlarge_for_export(
    image: DynamicImage,
    settings: &ExportSettings,
    enlarger: Option<&dyn Enlarger>,
    cancelled: &dyn Fn() -> Result<(), String>,
) -> Result<DynamicImage, String> {
    if !settings.super_resolution {
        return Ok(image);
    }
    let enlarger = enlarger
        .ok_or_else(|| "Super Resolution needs its AI model, which is not installed".to_string())?;
    let (width, height) = image.dimensions();
    let (target_w, target_h) = super_resolution_size(width, height, settings);
    if exceeds_max_dimension("Super Resolution size", target_w, target_h) {
        return Err(format!(
            "Super Resolution would make {target_w} × {target_h} pixels, more than an export can hold"
        ));
    }
    let enlarged = enlarger.enlarge_2x(image, settings.super_resolution_quality, cancelled)?;
    if enlarged.dimensions() != (target_w, target_h) {
        return Err(format!(
            "Super Resolution returned {:?} instead of {target_w} × {target_h} pixels",
            enlarged.dimensions()
        ));
    }
    Ok(enlarged)
}

/// The finishing every rendered file of an export gets, the main file and
/// each mask layer's image alike, so their sizes match: Super Resolution
/// (when set), then resize, border, output sharpening and watermark. The
/// geometry is that of the enlarged photo (mask alphas are fitted to it).
pub fn finish_rendered_export(
    image: DynamicImage,
    settings: &ExportSettings,
    enlarger: Option<&dyn Enlarger>,
    cancelled: &dyn Fn() -> Result<(), String>,
) -> Result<(DynamicImage, ExportGeometry), String> {
    let image = enlarge_for_export(image, settings, enlarger, cancelled)?;
    apply_export_geometry_and_watermark(image, settings)
}

/// Whether Super Resolution marks an export as containing generated content.
/// It does not (user decision 2026-11-09, docs/MODELS.md "Super
/// Resolution"): a faithful enlargement by an L1-trained regression model
/// that adds no content of its own (notes
/// benchmark-results/srx-super-resolution-2026-11-08), an assistive standard
/// edit under EU AI Act Art. 50(2); the export names the step in its
/// software field instead (`exif_processing::SUPER_RESOLUTION_NOTE`). This
/// is the one place to change if that decision changes.
pub const SUPER_RESOLUTION_IS_GENERATED: bool = false;

/// Whether an export's file is marked as containing generated content
/// (IPTC Digital Source Type, `export_metadata_with`): AI patches of the
/// recipe, and Super Resolution if [`SUPER_RESOLUTION_IS_GENERATED`].
pub fn export_marks_generated(js_adjustments: &Value, settings: &ExportSettings) -> bool {
    rawtonic_engine::image_loader::has_generated_areas(js_adjustments)
        || (settings.super_resolution && SUPER_RESOLUTION_IS_GENERATED)
}

/// EXIF tag names and display values, as the app caches them per source.
pub type ExifMap = std::collections::HashMap<String, String>;

/// Writes an encoded export to a path, given the lower-case extension
/// (`crate::output::write_new_export` in the app and the CLI).
pub type WriteExport<'a> = dyn Fn(&Path, &str, EncodedExport<'_>) -> Result<(), String> + 'a;

/// An encoded export, ready for its file. A TIFF is encoded into the file
/// itself as it is written ([`EncodedExport::write_to`]), so no full-size
/// encoded copy is held in memory (6 bytes per pixel at 16 bit, the 60 MP
/// export's peak; notes: benchmark-results/mem13-2026-11-17); a TIFF that
/// is its render unchanged is even rendered as it is written
/// ([`EncodedExport::streamed_tiff`]). Its bytes are those of
/// [`encode_with_metadata`].
pub struct EncodedExport<'a>(
    Encoded<'a>,
    Option<crate::size_limit::SizeLimitMiss>,
    /// The original it was made from ([`Self::of_original`]).
    Option<&'a crate::original::Original>,
);

/// Renders a photo into the stream it is given ([`RowStream`]).
pub type StreamedRender<'a> = Box<dyn FnOnce(RowStream<'_>) -> Result<(), String> + 'a>;

enum Encoded<'a> {
    Bytes(Vec<u8>),
    Tiff {
        image: DynamicImage,
        bit_depth: TiffBitDepth,
        color_space: OutputColorSpace,
        metadata: Option<crate::exif_processing::ExportMetadata>,
    },
    Streamed {
        size: (u32, u32),
        render: StreamedRender<'a>,
        bit_depth: TiffBitDepth,
        color_space: OutputColorSpace,
        metadata: Option<crate::exif_processing::ExportMetadata>,
    },
    /// A TIFF whose provenance manifest is signed in once the rest of the
    /// file is written.
    Signed {
        tiff: Box<Encoded<'a>>,
        plan: crate::c2pa::ManifestPlan,
        identity: &'a crate::c2pa::SigningIdentity,
    },
}

impl<'a> EncodedExport<'a> {
    /// A TIFF of `size` whose RGBA rows `render` streams in the samples of
    /// `bit_depth` while the file is written: the render holds a band of
    /// rows, not the whole photo (notes: benchmark-results/mem14-2026-11-17).
    /// A failed render fails the write (nothing is published).
    pub fn streamed_tiff(
        size: (u32, u32),
        render: StreamedRender<'a>,
        bit_depth: TiffBitDepth,
        color_space: OutputColorSpace,
        metadata: Option<crate::exif_processing::ExportMetadata>,
    ) -> Self {
        Self(
            Encoded::Streamed {
                size,
                render,
                bit_depth,
                color_space,
                metadata,
            },
            None,
            None,
        )
    }

    /// Published only while `original` is still the file it was made from
    /// ([`crate::output::Publish::write_export`]).
    pub fn of_original(mut self, original: Option<&'a crate::original::Original>) -> Self {
        self.2 = original;
        self
    }

    pub(crate) fn original(&self) -> Option<&'a crate::original::Original> {
        self.2
    }

    /// The file size limit of a JPEG export was not reachable: the smallest
    /// file was written (`ExportSettings::max_file_kb`).
    pub fn size_limit_miss(&self) -> Option<crate::size_limit::SizeLimitMiss> {
        self.1
    }

    /// Writes the file into `file`, which starts empty at position 0.
    pub fn write_to<S: Read + Write + Seek>(self, file: &mut S) -> Result<(), String> {
        match self.0 {
            Encoded::Bytes(bytes) => file.write_all(&bytes).map_err(|e| e.to_string()),
            Encoded::Tiff {
                image,
                bit_depth,
                color_space,
                metadata,
            } => write_tiff(
                &image,
                bit_depth,
                color_space,
                metadata.as_ref(),
                file,
                None,
            ),
            Encoded::Streamed {
                size,
                render,
                bit_depth,
                color_space,
                metadata,
            } => write_tiff_rows(
                file,
                size,
                bit_depth,
                color_space,
                metadata.as_ref(),
                render,
                None,
            ),
            // Hashed while the strips are written (`crate::signed_tiff`).
            Encoded::Signed {
                tiff,
                plan,
                identity,
            } => match *tiff {
                Encoded::Tiff {
                    image,
                    bit_depth,
                    color_space,
                    metadata,
                } => write_tiff(
                    &image,
                    bit_depth,
                    color_space,
                    metadata.as_ref(),
                    file,
                    Some((&plan, identity)),
                ),
                Encoded::Streamed {
                    size,
                    render,
                    bit_depth,
                    color_space,
                    metadata,
                } => write_tiff_rows(
                    file,
                    size,
                    bit_depth,
                    color_space,
                    metadata.as_ref(),
                    render,
                    Some((&plan, identity)),
                ),
                tiff => {
                    EncodedExport(tiff, None, None).write_to(file)?;
                    #[cfg(feature = "performance-profiling")]
                    let _stage = crate::performance::PerformanceStage::new("export_provenance");
                    crate::c2pa::sign_tiff(file, &plan, identity)
                }
            },
        }
    }

    /// The file's bytes in memory.
    pub fn into_bytes(self) -> Result<Vec<u8>, String> {
        match self.0 {
            Encoded::Bytes(bytes) => Ok(bytes),
            tiff => {
                let mut file = Cursor::new(Vec::new());
                EncodedExport(tiff, None, None).write_to(&mut file)?;
                Ok(file.into_inner())
            }
        }
    }
}

/// Where an export's file goes and where its metadata comes from: the app
/// reads its EXIF cache and the session catalog and may write to the
/// Android gallery; the CLI reads the source and writes the file.
pub struct ExportOutput<'a> {
    pub path: &'a Path,
    /// Format when `path` has no extension.
    pub format: &'a str,
    /// The user's changes to the source's EXIF: text edits and a corrected
    /// capture time (see [`export_metadata_with`](crate::exif_processing::export_metadata_with)).
    pub exif_sidecar: &'a dyn Fn() -> Option<ExifMap>,
    pub catalog: &'a dyn Fn() -> Option<rawtonic_metadata::Metadata>,
    /// Runs Super Resolution when the settings ask for it; `None` where the
    /// model is not available (such an export fails with a clear error).
    pub enlarger: Option<&'a dyn Enlarger>,
    /// Writes the encoded bytes for `path` with the given lower-case extension.
    pub write: &'a WriteExport<'a>,
    /// The identity provenance manifests are signed with, when the user set
    /// one up; an export asking for a manifest fails without it.
    pub provenance: Option<&'a crate::c2pa::SigningIdentity>,
    /// The source is a file Rawtonic rendered with generated areas (its
    /// library marked it, `Library::has_generated_provenance`): the export
    /// is marked as containing generated content whatever its own recipe.
    pub source_generated: bool,
    /// The original the export began with: its metadata is read from this
    /// file or the export fails, and the file is published only while it is
    /// still the same. None where no original stands behind the pixels.
    pub original: Option<&'a crate::original::Original>,
}

/// The source pixels of one export: refuses a RAW shown only through its
/// embedded preview, then composites AI patches and spots.
/// `measures`: those of the decode `pristine_source` is (None: a preview or
/// a non-RAW, `baseline_exposure::apply_base_look`).
pub fn prepare_export_source(
    source_path_str: &str,
    pristine_source: Arc<DynamicImage>,
    measures: Option<DecodeMeasures>,
    js_adjustments: &Value,
) -> Result<ExportSource, String> {
    rawtonic_engine::image_loader::ensure_raw_developed(source_path_str)
        .map_err(|e| e.to_string())?;
    // Never exported with another photograph's mask or without one.
    let pending = rawtonic_engine::masks::pending_detections(js_adjustments);
    if !pending.is_empty() {
        return Err(format!(
            "{source_path_str}: not exported, a pasted or synced AI selection waits for this photograph: {}",
            rawtonic_engine::masks::pending_detections_message(&pending)
        ));
    }
    // Automatic selections are computed before (`ai_selections::
    // detect_missing`); one still without its bitmap is never left out.
    let undetected = rawtonic_engine::ai_selections::undetected(js_adjustments);
    if !undetected.is_empty() {
        let layers: Vec<String> = undetected
            .iter()
            .map(|&(layer, _, selection)| {
                rawtonic_engine::ai_selections::undetected_message(js_adjustments, layer, selection)
            })
            .collect();
        return Err(format!(
            "{source_path_str}: not exported, an AI selection was not computed: {}",
            layers.join("; ")
        ));
    }
    let is_raw = rawtonic_engine::formats::is_raw_file(source_path_str);
    let converted = rawtonic_engine::negative::is_active(js_adjustments);
    let patched = match rawtonic_engine::image_loader::prepare_render_base(
        &pristine_source,
        js_adjustments,
        is_raw,
    )
    .map_err(|e| format!("Failed to composite AI patches: {}", e))?
    {
        Cow::Borrowed(_) => None,
        Cow::Owned(image) => Some(Arc::new(image)),
    };
    let measures = if converted { None } else { measures };
    Ok(ExportSource {
        pristine: pristine_source,
        patched,
        converted,
        measures,
        library: None,
        original: None,
    })
}

/// Encodes a rendered export with its metadata and writes it.
pub fn save_export_image(
    image: DynamicImage,
    source_path_str: &str,
    export_settings: &ExportSettings,
    generated: bool,
    output: &ExportOutput,
) -> Result<(), String> {
    let extension = output_extension(output);
    let metadata = export_file_metadata(
        source_path_str,
        &extension,
        export_settings,
        generated,
        output,
        image.dimensions(),
    )?;
    let encoded = encode_export(image, &extension, export_settings, metadata)?;
    #[cfg(feature = "performance-profiling")]
    let _write_stage = crate::performance::PerformanceStage::new("export_write");
    #[cfg(test)]
    crate::original::points::reach(crate::original::points::Point::Described);
    (output.write)(
        output.path,
        &extension,
        encoded.of_original(output.original),
    )
}

/// The lower-case extension of an export's file (its format's when the
/// path has none).
fn output_extension(output: &ExportOutput) -> String {
    output
        .path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or(output.format)
        .to_lowercase()
}

/// The EXIF and XMP of an export file of `width` × `height` pixels with
/// `extension` ([`crate::exif_processing::export_metadata_with`]), with
/// Super Resolution's software note when it ran.
fn export_file_metadata(
    source_path_str: &str,
    extension: &str,
    export_settings: &ExportSettings,
    generated: bool,
    output: &ExportOutput,
    (width, height): (u32, u32),
) -> Result<Option<crate::exif_processing::ExportMetadata>, String> {
    #[cfg(test)]
    crate::original::points::reach(crate::original::points::Point::Developed);
    let generated = generated || output.source_generated;
    let metadata = crate::original::read_of(output.original, || {
        crate::exif_processing::export_metadata_with(
            source_path_str,
            extension,
            export_settings.color_space,
            export_settings.keep_metadata,
            export_settings.strip_gps,
            export_settings.keep_creator_contact,
            width,
            height,
            generated,
            output.exif_sidecar,
            output.catalog,
        )
    })?;
    Ok(
        if export_settings.super_resolution && crate::exif_processing::embeds_metadata(extension) {
            use crate::exif_processing::{ExportMetadata, SUPER_RESOLUTION_NOTE};
            match metadata {
                Some(metadata) => Some(metadata.with_software_note(SUPER_RESOLUTION_NOTE)),
                None => ExportMetadata::software_note_only(SUPER_RESOLUTION_NOTE)
                    .map_err(|e| log::warn!("{e}"))
                    .ok(),
            }
        } else {
            metadata
        },
    )
}

/// Renders the main export file of a photo and saves it. With separate mask
/// files the main file is rendered without its mask layers. `versions`:
/// the recipe's, as `normalize` read them. `cancelled` runs between the
/// render and the write.
#[allow(clippy::too_many_arguments)]
pub fn render_and_save(
    source_path_str: &str,
    source: ExportSource,
    js_adjustments: &Value,
    versions: &RecipeVersions,
    export_settings: &ExportSettings,
    env: &RenderEnv,
    is_raw: bool,
    output: &ExportOutput,
    cancelled: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    #[cfg(feature = "performance-profiling")]
    let render_stage = crate::performance::PerformanceStage::new("export_render");
    let prepared = prepare_export_render(
        source_path_str,
        source,
        &main_export_adjustments(js_adjustments, export_settings),
        versions,
        env,
        is_raw,
    )?;
    #[cfg(feature = "performance-profiling")]
    drop(render_stage);
    if streams_into_file(&prepared, export_settings, output) {
        stream_prepared_and_save(
            source_path_str,
            &prepared,
            js_adjustments,
            export_settings,
            env,
            output,
            cancelled,
        )?;
        drop(prepared);
        crate::gpu_processing::free_dropped_resources(&env.context.device);
        return Ok(());
    }
    let processed = render_prepared(&prepared, export_settings, env, output)?;
    // Its textures are not read again: freed before the resize and encode
    // (notes: benchmark-results/mem11-2026-11-17).
    drop(prepared);
    crate::gpu_processing::free_dropped_resources(&env.context.device);
    save_rendered_export(
        processed,
        source_path_str,
        js_adjustments,
        export_settings,
        output,
        cancelled,
    )
}

/// The recipe a photo's main export file renders: without its mask layers
/// when they go to separate mask files.
pub fn main_export_adjustments<'a>(
    js_adjustments: &'a Value,
    export_settings: &ExportSettings,
) -> Cow<'a, Value> {
    if !export_settings.export_masks || !js_adjustments.is_object() {
        return Cow::Borrowed(js_adjustments);
    }
    let mut adjustments = js_adjustments.clone();
    if let Some(obj) = adjustments.as_object_mut() {
        obj.insert(masks::MASKS.name().to_string(), serde_json::json!([]));
    }
    Cow::Owned(adjustments)
}

/// Renders one recipe's main export file from a photo prepared with
/// [`main_export_adjustments`] and saves it. `cancelled` runs between the
/// render and the write.
pub fn render_prepared_and_save(
    source_path_str: &str,
    prepared: &PreparedExport,
    js_adjustments: &Value,
    export_settings: &ExportSettings,
    env: &RenderEnv,
    output: &ExportOutput,
    cancelled: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    if streams_into_file(prepared, export_settings, output) {
        return stream_prepared_and_save(
            source_path_str,
            prepared,
            js_adjustments,
            export_settings,
            env,
            output,
            cancelled,
        );
    }
    let processed = render_prepared(prepared, export_settings, env, output)?;
    save_rendered_export(
        processed,
        source_path_str,
        js_adjustments,
        export_settings,
        output,
        cancelled,
    )
}

/// Whether an export's file holds its render unchanged: no Super
/// Resolution, resize, border, output sharpening or watermark.
pub fn render_is_file(settings: &ExportSettings, (width, height): (u32, u32)) -> bool {
    !settings.super_resolution
        && settings.watermark.is_none()
        && settings.output_sharpening.is_none()
        && compute_export_geometry(width, height, settings).is_none()
        && resize_target(width, height, settings.resize.as_ref()) == (width, height)
}

/// Whether `output`'s render of `prepared` streams into its file as it is
/// rendered ([`EncodedExport::streamed_tiff`]): a TIFF that is its render
/// unchanged ([`render_is_file`]).
pub fn streams_into_file(
    prepared: &PreparedExport,
    settings: &ExportSettings,
    output: &ExportOutput,
) -> bool {
    is_tiff(&output_extension(output)) && render_is_file(settings, prepared.size())
}

/// The streamed TIFF of an export file ([`streams_into_file`]) whose render
/// `render` streams: its metadata is read before the render. `cancelled`
/// runs before the render and after it, before the file is published.
fn streamed_export<'a>(
    source_path_str: &str,
    size: (u32, u32),
    js_adjustments: &Value,
    export_settings: &ExportSettings,
    output: &ExportOutput<'a>,
    cancelled: &'a dyn Fn() -> Result<(), String>,
    render: impl FnOnce(RowStream<'_>) -> Result<(), String> + 'a,
) -> Result<EncodedExport<'a>, String> {
    cancelled()?;
    let generated = export_marks_generated(js_adjustments, export_settings);
    let metadata = export_file_metadata(
        source_path_str,
        &output_extension(output),
        export_settings,
        generated,
        output,
        size,
    )?;
    let encoded = EncodedExport::streamed_tiff(
        size,
        Box::new(move |stream| {
            render(stream)?;
            cancelled()
        }),
        export_settings.tiff_bit_depth,
        export_settings.color_space,
        metadata,
    );
    // The file is its render unchanged ([`render_is_file`]).
    with_provenance(
        encoded,
        &output_extension(output),
        source_path_str,
        js_adjustments,
        export_settings,
        output,
        crate::c2pa::OutputChanges::default(),
    )
}

/// [`render_prepared_and_save`] of a file that streams its render
/// ([`streams_into_file`]): the same file, written while it renders.
fn stream_prepared_and_save(
    source_path_str: &str,
    prepared: &PreparedExport,
    js_adjustments: &Value,
    export_settings: &ExportSettings,
    env: &RenderEnv,
    output: &ExportOutput,
    cancelled: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    let extension = output_extension(output);
    let precision = render_output_precision(&extension, export_settings);
    let encoded = streamed_export(
        source_path_str,
        prepared.size(),
        js_adjustments,
        export_settings,
        output,
        cancelled,
        |stream| {
            #[cfg(feature = "performance-profiling")]
            let _render_stage = crate::performance::PerformanceStage::new("export_render");
            stream_prepared_export(
                prepared,
                env,
                "process_image_for_export",
                precision,
                export_settings.color_space,
                stream,
            )
        },
    )?;
    #[cfg(test)]
    crate::original::points::reach(crate::original::points::Point::Described);
    (output.write)(
        output.path,
        &extension,
        encoded.of_original(output.original),
    )
}

/// One recipe's render of its main export file.
fn render_prepared(
    prepared: &PreparedExport,
    export_settings: &ExportSettings,
    env: &RenderEnv,
    output: &ExportOutput,
) -> Result<DynamicImage, String> {
    let actual_output_format = output
        .path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or(output.format);

    #[cfg(feature = "performance-profiling")]
    let _render_stage = crate::performance::PerformanceStage::new("export_render");
    render_prepared_export(
        prepared,
        env,
        "process_image_for_export",
        render_output_precision(actual_output_format, export_settings),
        export_settings.color_space,
    )
}

/// Resizes, sharpens, watermarks and saves one recipe's render (from
/// [`render_prepared_export`] or [`render_prepared_exports`]). `cancelled`
/// runs before the write.
pub fn save_rendered_export(
    processed: DynamicImage,
    source_path_str: &str,
    js_adjustments: &Value,
    export_settings: &ExportSettings,
    output: &ExportOutput,
    cancelled: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    #[cfg(feature = "performance-profiling")]
    let geometry_stage = crate::performance::PerformanceStage::new("export_geometry");
    let rendered_size = processed.dimensions();
    let final_image =
        finish_rendered_export(processed, export_settings, output.enlarger, cancelled)
            .map(|(image, _)| image)?;
    #[cfg(feature = "performance-profiling")]
    drop(geometry_stage);
    cancelled()?;
    let generated = export_marks_generated(js_adjustments, export_settings);
    let changes = crate::c2pa::OutputChanges {
        resized: final_image.dimensions() != rendered_size,
        framed_or_watermarked: export_settings.border.is_some()
            || export_settings.pad.is_some()
            || export_settings.watermark.is_some(),
    };
    let extension = output_extension(output);
    let metadata = export_file_metadata(
        source_path_str,
        &extension,
        export_settings,
        generated,
        output,
        final_image.dimensions(),
    )?;
    // A JPEG with a size limit is measured with its signature in: the
    // manifest is part of the file that must fit.
    let limited_jpeg = crate::size_limit::limit_bytes(export_settings.max_file_kb).is_some()
        && matches!(extension.as_str(), "jpg" | "jpeg");
    let signer = if limited_jpeg {
        provenance_signer(export_settings, output, &extension)?
    } else {
        None
    };
    let encoded = if let Some(identity) = signer {
        let plan = crate::original::read_of(output.original, || {
            provenance_plan(
                source_path_str,
                js_adjustments,
                export_settings,
                output.exif_sidecar,
                output.catalog,
                changes,
                output.source_generated,
            )
        })?;
        let sign = |bytes: Vec<u8>| crate::c2pa::sign_jpeg(&bytes, &plan, identity);
        encode_export_signing(
            final_image,
            &extension,
            export_settings,
            metadata,
            Some(&sign),
        )?
    } else {
        let encoded = encode_export(final_image, &extension, export_settings, metadata)?;
        with_provenance(
            encoded,
            &extension,
            source_path_str,
            js_adjustments,
            export_settings,
            output,
            changes,
        )?
    };
    #[cfg(feature = "performance-profiling")]
    let _write_stage = crate::performance::PerformanceStage::new("export_write");
    #[cfg(test)]
    crate::original::points::reach(crate::original::points::Point::Described);
    (output.write)(
        output.path,
        &extension,
        encoded.of_original(output.original),
    )
}

/// Why an export asking for a provenance manifest cannot sign it.
pub const PROVENANCE_NEEDS_IDENTITY: &str = "Provenance (C2PA) is on in this export recipe, but no signing certificate is set up: generate one or import yours in the Export panel's Provenance section, or turn the option off.";

/// The error for a format that cannot carry a manifest (`c2pa::supports`;
/// `extension` lower case).
pub fn provenance_format_error(extension: &str) -> Option<String> {
    (!crate::c2pa::supports(extension)).then(|| {
        format!(
            "Provenance (C2PA) cannot be written to {} files yet; export JPEG, PNG, TIFF, WebP, AVIF or JPEG XL, or turn the option off.",
            extension.to_uppercase()
        )
    })
}

/// The manifest an export of `source_path_str` gets (its recipe's
/// `provenance`): the actions of the adjustments its main file renders
/// ([`main_export_adjustments`]: mask layers that go to their own files are
/// not in it), and the author when asked: the creator its metadata embeds
/// ([`crate::exif_processing::export_rights`]).
pub fn provenance_plan(
    source_path_str: &str,
    js_adjustments: &Value,
    export_settings: &ExportSettings,
    exif_sidecar: &dyn Fn() -> Option<ExifMap>,
    catalog: &dyn Fn() -> Option<rawtonic_metadata::Metadata>,
    changes: crate::c2pa::OutputChanges,
    source_generated: bool,
) -> crate::c2pa::ManifestPlan {
    let author = export_settings
        .provenance
        .as_ref()
        .filter(|p| p.include_author)
        .map(|_| {
            crate::exif_processing::export_rights(source_path_str, exif_sidecar, catalog).creator
        });
    let mut plan = crate::c2pa::plan_for(
        source_path_str,
        &main_export_adjustments(js_adjustments, export_settings),
        changes,
        author.as_deref(),
    );
    // A source that already carries generated content (an Edit With render,
    // `ExportOutput::source_generated`) is marked in IPTC; the manifest
    // says so too, even when this recipe fills nothing itself.
    if source_generated && !plan.actions.iter().any(|a| a.digital_source_type.is_some()) {
        plan.actions.push(crate::c2pa::Action {
            action: "c2pa.edited",
            digital_source_type: Some(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI),
            description: Some("The source photo contains generated content".to_string()),
        });
    }
    plan
}

/// The identity `output` signs a file of `extension` with, when the export
/// asks for a manifest: Err when it cannot be signed (no identity, an expired
/// certificate, another identity than the job was queued with, a format
/// without manifests). Ok(None) when no manifest is asked for.
pub fn provenance_signer<'a>(
    export_settings: &ExportSettings,
    output: &ExportOutput<'a>,
    extension: &str,
) -> Result<Option<&'a crate::c2pa::SigningIdentity>, String> {
    let Some(provenance) = &export_settings.provenance else {
        return Ok(None);
    };
    let identity = output
        .provenance
        .ok_or_else(|| PROVENANCE_NEEDS_IDENTITY.to_string())?;
    if let Some(error) = provenance_format_error(extension) {
        return Err(error);
    }
    if let Some(signer) = &provenance.signer
        && *signer != identity.fingerprint()
    {
        return Err(PROVENANCE_SIGNER_CHANGED.to_string());
    }
    identity.check_usable()?;
    Ok(Some(identity))
}

/// Why a queued export no longer signs: its signing certificate was replaced
/// or removed after it was queued.
pub const PROVENANCE_SIGNER_CHANGED: &str = "The signing certificate was replaced after this export was queued, so it is not signed with another one: export again to sign with the current certificate.";

/// `encoded` with the provenance manifest its recipe asks for, signed in
/// after every other byte of the file (EXIF, XMP, ICC are written by then):
/// a JPEG now, a TIFF once it is written ([`EncodedExport::write_to`]).
/// Unchanged when the recipe asks for none.
fn with_provenance<'a>(
    encoded: EncodedExport<'a>,
    extension: &str,
    source_path_str: &str,
    js_adjustments: &Value,
    export_settings: &ExportSettings,
    output: &ExportOutput<'a>,
    changes: crate::c2pa::OutputChanges,
) -> Result<EncodedExport<'a>, String> {
    let Some(identity) = provenance_signer(export_settings, output, extension)? else {
        return Ok(encoded);
    };
    let plan = crate::original::read_of(output.original, || {
        provenance_plan(
            source_path_str,
            js_adjustments,
            export_settings,
            output.exif_sidecar,
            output.catalog,
            changes,
            output.source_generated,
        )
    })?;
    let (miss, original) = (encoded.1, encoded.2);
    Ok(EncodedExport(
        match encoded.0 {
            Encoded::Bytes(bytes) if is_tiff(extension) => {
                let mut file = Cursor::new(bytes);
                crate::c2pa::sign_tiff(&mut file, &plan, identity)?;
                Encoded::Bytes(file.into_inner())
            }
            Encoded::Bytes(bytes) => {
                #[cfg(feature = "performance-profiling")]
                let _stage = crate::performance::PerformanceStage::new("export_provenance");
                Encoded::Bytes(match extension {
                    "png" => crate::c2pa::sign_png(&bytes, &plan, identity)?,
                    "webp" => crate::c2pa::sign_webp(&bytes, &plan, identity)?,
                    "avif" => crate::c2pa::sign_avif(&bytes, &plan, identity)?,
                    "jxl" => crate::c2pa::sign_jxl(&bytes, &plan, identity)?,
                    _ => crate::c2pa::sign_jpeg(&bytes, &plan, identity)?,
                })
            }
            tiff => Encoded::Signed {
                tiff: Box::new(tiff),
                plan,
                identity,
            },
        },
        miss,
        original,
    ))
}

/// Full-resolution pixels an export renders from. Rendering takes ownership,
/// so copies only this export holds are released once they are on the GPU.
#[derive(Clone)]
pub struct ExportSource {
    pub pristine: Arc<DynamicImage>,
    /// AI patches composited over `pristine` (a film negative converted
    /// first), when the recipe has any.
    pub patched: Option<Arc<DynamicImage>>,
    /// `patched` holds a film negative's conversion
    /// (`image_loader::prepare_render_base`): render with
    /// [`render_recipe`](Self::render_recipe).
    pub converted: bool,
    /// The measures of the decode `pristine` is (`image_loader::DecodeMeasures`),
    /// or of the converted (and cropped) positive when `converted` is true.
    pub measures: Option<DecodeMeasures>,
    /// The library folder the photo belongs to, whose files its recipe names
    /// (a camera profile in `profiles/`); None for a photo of no library.
    pub library: Option<PathBuf>,
    /// The original it was decoded from, for an export: the rest of what
    /// the render reads (base look, camera profile, diffraction) comes from
    /// the same file or the export fails. None for previews and estimates,
    /// which render on without it.
    pub original: Option<Arc<crate::original::Original>>,
}

impl ExportSource {
    /// The same source, held to the `original` it was decoded from.
    pub fn of_original(mut self, original: Arc<crate::original::Original>) -> Self {
        self.original = Some(original);
        self
    }

    /// The same source as a photo of the library folder `library`.
    pub fn in_library(mut self, library: Option<PathBuf>) -> Self {
        self.library = library;
        self
    }

    pub fn base(&self) -> &DynamicImage {
        self.patched.as_deref().unwrap_or(&self.pristine)
    }

    /// The recipe [`base`](Self::base) renders with.
    pub fn render_recipe<'a>(&self, js_adjustments: &'a Value) -> Cow<'a, Value> {
        if self.converted {
            rawtonic_engine::negative::converted_base_recipe(js_adjustments)
        } else {
            Cow::Borrowed(js_adjustments)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn process_image_for_export_pipeline(
    path: &str,
    source: ExportSource,
    js_adjustments: &Value,
    versions: &RecipeVersions,
    env: &RenderEnv,
    is_raw: bool,
    debug_tag: &str,
    output_precision: RenderOutputPrecision,
    color_space: OutputColorSpace,
) -> Result<DynamicImage, String> {
    let prepared = prepare_export_render(path, source, js_adjustments, versions, env, is_raw)?;
    render_prepared_export(&prepared, env, debug_tag, output_precision, color_space)
}

/// A photo developed for its exports up to the GPU render: transformed,
/// uploaded with its mask layers and its adjustments resolved. Each recipe
/// renders from it in its own colour space and precision
/// ([`render_prepared_export`]), so a photo exported with several recipes is
/// loaded, transformed and uploaded once (notes: parity-gaps/G43, F10).
pub struct PreparedExport {
    target: PreparedTarget,
    /// Before the output colour space, which each render sets.
    adjustments: PreparedAdjustments,
    lut: Option<Arc<Lut>>,
}

impl PreparedExport {
    /// Global shader uniforms prepared for this export (including resolved
    /// `DecodeMeasures` such as `noise_level` and `luma_nr_noise`).
    pub fn global_adjustments(&self) -> &rawtonic_engine::image_processing::GlobalAdjustments {
        &self.adjustments.global
    }
}

enum PreparedTarget {
    Gpu(crate::gpu_processing::KeptUpload),
    /// Too large for one texture: rendered in windows from CPU masks.
    Windows {
        image: DynamicImage,
        transform_hash: u64,
        mask_bitmaps: Vec<Arc<MaskBitmap>>,
    },
}

/// The adjustments an export of `js_adjustments` renders, before the output
/// colour space: the recipe's uniforms with the photo's base look (from the
/// decode's `measures`; `library`: the photo's library folder, None outside
/// any; `versions`: the recipe's), never showing clipping.
#[allow(clippy::too_many_arguments)]
pub fn export_adjustments(
    path: &str,
    js_adjustments: &Value,
    versions: &RecipeVersions,
    is_raw: bool,
    tonemapper_override: Option<u32>,
    mask_definitions: &[MaskDefinition],
    measures: Option<&DecodeMeasures>,
    library: Option<&Path>,
) -> PreparedAdjustments {
    let mut all_adjustments = get_all_adjustments_with_masks(
        js_adjustments,
        is_raw,
        tonemapper_override,
        mask_definitions,
        versions,
    );
    crate::baseline_exposure::apply_base_look(&mut all_adjustments.global, path, measures, library);
    all_adjustments.global.show_clipping = 0;
    all_adjustments
}

/// Prepares `source` with `js_adjustments` (whose `versions` the caller read
/// once, with `normalize`) for [`render_prepared_export`].
pub fn prepare_export_render(
    path: &str,
    source: ExportSource,
    js_adjustments: &Value,
    versions: &RecipeVersions,
    env: &RenderEnv,
    is_raw: bool,
) -> Result<PreparedExport, String> {
    // Under a compile limit no shader compile runs beside the export's
    // textures (G76/WCC8: 8.3 GB on a Radeon 680M).
    rawtonic_gpu::gpu_processing::wait_for_running_compiles("export");
    // The warp, edge-fringe pass and upload allocate photo-sized buffers
    // (8-12 bytes a pixel each) right after the decode and develop freed
    // others: those are returned to the system now, and pages freed meanwhile
    // at once instead of after mimalloc's purge delay (1 s). A 60 MP photo
    // held a freed 12 B/px copy beside its GPU upload on Windows (3.06 ->
    // 2.0 GB at that point; notes: benchmark-results/wmema-2026-11-18).
    // mimalloc v3 skips the arena purge queue when the delay is zero,
    // even during a forced collection. Drain it before changing the delay.
    crate::allocator::release_freed_memory();
    let _purge = crate::allocator::ImmediatePurge::begin();
    let context = env.context;
    let mask_definitions = mask_definitions_from_json(js_adjustments);
    let tm_override = (env.tonemapper_override)(is_raw);
    let negative_active = source.converted || rawtonic_engine::negative::is_active(js_adjustments);
    let source_measures = source.measures;
    let source_library = source.library.clone();
    let original = source.original.clone();
    let mut all_adjustments = crate::original::read_of(original.as_deref(), || {
        export_adjustments(
            path,
            js_adjustments,
            versions,
            is_raw,
            tm_override,
            &mask_definitions,
            source_measures.as_ref(),
            source_library.as_deref(),
        )
    })?;

    let lut_path = js_adjustments[effects::LUT_PATH.into_name()].as_str();
    let lut = lut_path.and_then(|p| (env.load_lut)(p));

    let unique_hash = calculate_full_job_hash(path, js_adjustments);

    // The multi-scale colour noise reduction measures the full-resolution
    // source while its CPU pixels exist; so does the luminance noise
    // profile of a version-2 recipe at Color 0 (gpu_processing
    // `luma_profile_wanted`), else the export loses it.
    let global = &all_adjustments.global;
    let color_noise = (global.color_noise[0] > 0.0
        && (global.color_noise_reduction > 0.0 || global.luma_noise_reduction > 0.0))
        .then(|| {
            (
                is_raw,
                rawtonic_gpu::gpu_processing::color_noise_tuning(global).1,
            )
        });

    #[cfg(feature = "performance-profiling")]
    let transform_stage = crate::performance::PerformanceStage::new("export_transform");
    // Where only a crop follows the edge-fringe pass, the pass writes its
    // result straight into the render's input texture: no readback, no
    // conversion and upload of the pixels on the CPU; a `renderVersion` 7
    // warp before it stays on the GPU too (notes: parity-gaps/G43, tasks
    // BX7, GW). The warp keeps the frame's size.
    let (source_w, source_h) = source.base().dimensions();
    let (photo_w, photo_h) = source.pristine.dimensions();
    // Active film negatives compute positive `DecodeMeasures` on the actual
    // warped and cropped frame (`positive_measures_of_frame`), matching Develop
    // previews even when perspective/lens distortion moves pixels across the
    // crop boundary. Non-negative exports keep the GPU-only shortcut untouched.
    let after_fringe = if negative_active {
        None
    } else {
        crop_after_fringe(js_adjustments, source_w, source_h)
    };
    // The pixels the transform reads. Only parametric mask layers read the
    // photo again (as decoded); otherwise this export's references go with
    // the upload, so a source loaded for this export alone is freed before
    // the warped frame is allocated (notes: benchmark-results/mem11-2026-11-17).
    let render_recipe = source.render_recipe(js_adjustments);
    // Keep a reference to the unretouched pristine decode only when an active
    // film negative also has base retouching (Face Retouch / AI patches / spots)
    // so `DecodeMeasures` is measured on the pre-retouch, pre-fringe warped +
    // cropped positive, matching Develop fit view and 100 % zoom.
    let unretouched_negative_pristine =
        (negative_active && source.patched.is_some()).then(|| Arc::clone(&source.pristine));
    let ExportSource {
        pristine,
        patched,
        converted,
        ..
    } = source;
    let mask_source = mask_definitions
        .iter()
        .any(MaskDefinition::requires_warped_image)
        .then(|| pristine.clone());
    let base = patched.unwrap_or(pristine);
    let (base, render_recipe) =
        if !converted && rawtonic_engine::negative::is_active(js_adjustments) {
            let pos = rawtonic_engine::negative::apply_for_recipe(
                Cow::Borrowed(base.as_ref()),
                js_adjustments,
                is_raw,
            )
            .into_owned();
            (
                Arc::new(pos),
                rawtonic_engine::negative::converted_base_recipe(js_adjustments),
            )
        } else {
            (base, render_recipe)
        };
    let mut transform_path = "gpu_warp";
    let (base, on_gpu) = match after_fringe {
        Some((window, offset)) => match upload_warped_render_source(
            context,
            base,
            &render_recipe,
            is_raw,
            window,
            unique_hash,
            color_noise,
        )? {
            WarpedUpload::Uploaded(uploaded) => (None, Some((uploaded, window, offset))),
            WarpedUpload::NotOnGpu(base) => (Some(base), None),
        },
        None => (Some(base), None),
    };
    let (warped, fringed) = match (on_gpu, &base) {
        (Some(uploaded), _) => (None, Some(uploaded)),
        (None, Some(base)) => {
            transform_path = "gpu_fringe";
            let warped = apply_warp(Cow::Borrowed(&**base), &render_recipe, is_raw)?;
            let fringed = after_fringe
                .map(|(window, offset)| {
                    upload_fringed_render_source(
                        context,
                        &warped,
                        js_adjustments,
                        window,
                        unique_hash,
                        color_noise,
                    )
                    .map(|uploaded| uploaded.map(|uploaded| (uploaded, window, offset)))
                })
                .transpose()?
                .flatten();
            (Some(warped), fringed)
        }
        (None, None) => unreachable!("the source unless uploaded"),
    };
    let mut negative_positive_measures = None;
    let (transformed_image, uploaded, (img_w, img_h), unscaled_crop_offset) = match fringed {
        Some((uploaded, [_, _, width, height], offset)) => {
            drop(warped);
            (None, Some(uploaded), (width, height), offset)
        }
        None => {
            transform_path = "cpu";
            let warped = warped.expect("warped on the CPU unless uploaded");
            if negative_active {
                negative_positive_measures =
                    Some(if let Some(pristine) = unretouched_negative_pristine {
                        let unretouched_positive = rawtonic_engine::negative::apply_for_recipe(
                            Cow::Borrowed(pristine.as_ref()),
                            js_adjustments,
                            is_raw,
                        );
                        rawtonic_engine::negative::positive_measures(
                            &unretouched_positive,
                            js_adjustments,
                            is_raw,
                        )
                    } else {
                        // Without base retouching, `warped` is already the full-resolution
                        // converted + geometry-warped positive before edge-fringe and lens blur.
                        let (pre_fringe_framed, _) =
                            rawtonic_engine::adjustment_utils::apply_spatial_transformations(
                                Cow::Borrowed(warped.as_ref()),
                                js_adjustments,
                            );
                        rawtonic_engine::negative::positive_measures_of_frame(
                            &pre_fringe_framed,
                            is_raw,
                        )
                    });
            }
            let (transformed, offset) = apply_transformations_after_warp(warped, js_adjustments)?;
            let size = transformed.dimensions();
            (Some(transformed), None, size, offset)
        }
    };
    #[cfg(feature = "performance-profiling")]
    drop(transform_stage);

    if let Some(positive_measures) = negative_positive_measures {
        all_adjustments = crate::original::read_of(original.as_deref(), || {
            export_adjustments(
                path,
                js_adjustments,
                versions,
                is_raw,
                tm_override,
                &mask_definitions,
                Some(&positive_measures),
                source_library.as_deref(),
            )
        })?;
    }

    let warped_image = mask_source
        .as_deref()
        .map(|pristine| prepare_parametric_mask_source(pristine, is_raw, 1.0, js_adjustments))
        .transpose()?;
    drop(mask_source);
    let mask_geometry =
        PhotoGeometry::from_adjustments(js_adjustments).with_decoded_size(photo_w, photo_h);
    if let Some(inputs) = env.render_inputs {
        inputs.geometry(
            transform_path,
            js_adjustments,
            is_raw,
            after_fringe,
            (img_w, img_h),
            unscaled_crop_offset,
            color_noise.map(|tuning| format!("{tuning:?}")),
            &mask_geometry,
            transformed_image.as_deref(),
        );
    }
    // The layers a render uses, in order.
    let layers: Vec<&MaskDefinition> = mask_definitions
        .iter()
        .filter(|def| def.produces_bitmap())
        .take(MAX_MASKS)
        .collect();
    let generate = |def: &MaskDefinition| {
        generate_layer_mask(
            def,
            img_w,
            img_h,
            1.0,
            unscaled_crop_offset,
            &mask_geometry,
            warped_image.as_ref(),
        )
        .ok_or_else(|| "A mask layer produced no bitmap.".to_string())
    };
    let render_inputs = env.render_inputs;
    let record_mask = |index: usize, mask: &MaskBitmap| {
        if let Some(inputs) = render_inputs {
            inputs.mask_bitmap(index, mask);
        }
    };

    let uploaded = match (uploaded, &transformed_image) {
        (Some(uploaded), _) => Some(uploaded),
        (None, Some(transformed)) => {
            upload_render_source(context, transformed, unique_hash, color_noise)?
        }
        (None, None) => unreachable!("a transformed image unless uploaded"),
    };
    let Some(uploaded) = uploaded else {
        #[cfg(feature = "performance-profiling")]
        let masks_stage = crate::performance::PerformanceStage::new("export_masks");
        let mask_bitmaps: Vec<Arc<MaskBitmap>> = layers
            .par_iter()
            .enumerate()
            .map(|(index, def)| {
                let mask = generate(def)?;
                record_mask(index, &mask);
                Ok(Arc::new(mask))
            })
            .collect::<Result<_, String>>()?;
        drop(warped_image);
        #[cfg(feature = "performance-profiling")]
        drop(masks_stage);
        return Ok(PreparedExport {
            target: PreparedTarget::Windows {
                image: transformed_image
                    .expect("not uploaded, so transformed")
                    .into_owned(),
                transform_hash: unique_hash,
                mask_bitmaps,
            },
            adjustments: all_adjustments,
            lut,
        });
    };
    // The GPU holds the pixels now. A source shared with the editor stays
    // alive there; a source loaded for this export is freed (0.6 GB at 50 MP).
    drop(transformed_image);
    drop(base);
    crate::allocator::release_freed_memory();

    // Layers are independent: generated side by side, as some (Auto Mask
    // strokes) keep few cores busy (notes: WP6 of
    // plans/local-adjustments-g29-g31.md). Each goes to the GPU as soon as it
    // is done and is freed, so only `MASK_GENERATORS` full-resolution masks
    // are on the CPU at once (32 16-bit layers of 45 MP held 4.4 GB; notes:
    // many-layer-performance).
    #[cfg(feature = "performance-profiling")]
    let masks_stage = crate::performance::PerformanceStage::new("export_masks");
    let uploaded = if layers.is_empty() {
        uploaded
    } else {
        let wide = layers.iter().any(|def| layer_mask_is_wide(def));
        let uploader = Mutex::new(MaskUploader::new(context, img_w, img_h, layers.len(), wide));
        let next = std::sync::atomic::AtomicUsize::new(0);
        run_mask_generators(crate::workers::limited_export(), layers.len(), || {
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(def) = layers.get(index) else {
                    return Ok(());
                };
                let mask = generate(def)?;
                record_mask(index, &mask);
                uploader
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push_at(context, index, &mask)?;
            }
        })?;
        let masks = uploader
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .finish(context)?;
        uploaded.with_masks(masks)
    };
    drop(warped_image);
    crate::allocator::release_freed_memory();
    #[cfg(feature = "performance-profiling")]
    drop(masks_stage);

    Ok(PreparedExport {
        target: PreparedTarget::Gpu(uploaded.keep()),
        adjustments: all_adjustments,
        lut,
    })
}

/// Renders a prepared photo into `color_space` at `output_precision`.
pub fn render_prepared_export(
    prepared: &PreparedExport,
    env: &RenderEnv,
    debug_tag: &str,
    output_precision: RenderOutputPrecision,
    color_space: OutputColorSpace,
) -> Result<DynamicImage, String> {
    render_prepared_export_region(
        prepared,
        env,
        debug_tag,
        output_precision,
        color_space,
        None,
    )
}

/// [`render_prepared_export`] of only `region` of the photo (within
/// [`PreparedExport::size`]; `None`: all of it): the region's pixels are
/// those of the whole render there, as the render keeps the whole photo's
/// geometry.
pub fn render_prepared_export_region(
    prepared: &PreparedExport,
    env: &RenderEnv,
    debug_tag: &str,
    output_precision: RenderOutputPrecision,
    color_space: OutputColorSpace,
    region: Option<rawtonic_gpu::gpu_processing::Roi>,
) -> Result<DynamicImage, String> {
    if let Some(region) = region {
        let (width, height) = prepared.size();
        if region.width == 0
            || region.height == 0
            || region
                .x
                .checked_add(region.width)
                .is_none_or(|end| end > width)
            || region
                .y
                .checked_add(region.height)
                .is_none_or(|end| end > height)
        {
            return Err("The region lies outside the photograph.".to_string());
        }
    }
    let (source, request) = prepared.render(env, output_precision, color_space, region);
    process_and_get_dynamic_image_inner(
        env.context,
        env.processor,
        env.image_cache,
        source,
        request,
        debug_tag,
        output_precision,
        false,
        None,
        None,
        ReadbackShader::Export,
    )
}

/// [`render_prepared_export`] whose rows go to `stream` as they are read
/// back: the same pixels, one band of rows held at a time.
pub fn stream_prepared_export(
    prepared: &PreparedExport,
    env: &RenderEnv,
    debug_tag: &str,
    output_precision: RenderOutputPrecision,
    color_space: OutputColorSpace,
    stream: RowStream<'_>,
) -> Result<(), String> {
    let (source, request) = prepared.render(env, output_precision, color_space, None);
    crate::gpu_processing::stream_export_image(
        env.context,
        env.processor,
        env.image_cache,
        source,
        request,
        debug_tag,
        output_precision,
        stream,
    )
}

impl PreparedExport {
    /// The source and request of a render in `color_space` (recorded in the
    /// environment's render inputs).
    fn render<'p>(
        &'p self,
        env: &RenderEnv,
        output_precision: RenderOutputPrecision,
        color_space: OutputColorSpace,
        region: Option<rawtonic_gpu::gpu_processing::Roi>,
    ) -> (RenderSource<'p>, RenderRequest<'p>) {
        let mut adjustments = self.adjustments.clone();
        set_output_color_space(&mut adjustments, color_space);
        if let Some(inputs) = env.render_inputs {
            inputs.render(
                &adjustments,
                self.lut.as_deref(),
                self.size(),
                output_precision,
                color_space,
            );
        }
        let (source, mask_bitmaps) = match &self.target {
            PreparedTarget::Gpu(kept) => (RenderSource::Kept(kept), &[][..]),
            PreparedTarget::Windows {
                image,
                transform_hash,
                mask_bitmaps,
            } => (
                RenderSource::Image {
                    image,
                    transform_hash: *transform_hash,
                },
                &mask_bitmaps[..],
            ),
        };
        (
            source,
            RenderRequest {
                adjustments,
                mask_bitmaps,
                lut: self.lut.clone(),
                roi: region,
            },
        )
    }

    /// Width and height of its renders.
    pub fn size(&self) -> (u32, u32) {
        match &self.target {
            PreparedTarget::Gpu(kept) => kept.size(),
            PreparedTarget::Windows { image, .. } => image.dimensions(),
        }
    }
}

/// Full-size rendered pixels an export keeps at once when several recipes
/// render together ([`render_groups`]). Two recipes (8 and 16 bit) of a
/// 61 MP photo fit (0.72 GB); more or larger ones render in groups, a
/// recipe whose render alone is larger on its own, as every recipe did
/// before they rendered together.
pub const RENDER_GROUP_BYTES: u64 = 768 << 20;

/// Splits renders of `size` in `precisions` into consecutive groups that
/// render together ([`render_prepared_exports`]): their RGBA pixels (4 bytes
/// a pixel at 8 bit, 8 at 16 bit) take at most [`RENDER_GROUP_BYTES`]
/// together, or a group is one render.
pub fn render_groups(
    (width, height): (u32, u32),
    precisions: &[RenderOutputPrecision],
) -> Vec<std::ops::Range<usize>> {
    let pixels = u64::from(width) * u64::from(height);
    let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
    let mut bytes = 0;
    for (index, precision) in precisions.iter().enumerate() {
        let render = pixels
            * match precision {
                RenderOutputPrecision::EightBit => 4,
                RenderOutputPrecision::SixteenBit => 8,
            };
        match groups.last_mut() {
            Some(group) if bytes + render <= RENDER_GROUP_BYTES => {
                group.end = index + 1;
                bytes += render;
            }
            _ => {
                groups.push(index..index + 1);
                bytes = render;
            }
        }
    }
    groups
}

/// The renders of one photo's recipe groups (`groups`, recipes in the
/// order they are saved, from [`render_groups`]): a group renders when its
/// first recipe is saved and keeps its renders until each is taken.
pub struct GroupRenders<T> {
    groups: Vec<Vec<usize>>,
    kept: std::collections::HashMap<usize, Result<T, String>>,
}

impl<T> GroupRenders<T> {
    pub fn new(groups: Vec<Vec<usize>>) -> Self {
        Self {
            groups,
            kept: Default::default(),
        }
    }

    /// `target`'s render, its group rendered by `render` if `target` is
    /// the first of it; `None` for a recipe that renders alone. Renders
    /// still kept for recipes passed over (their file could not be
    /// planned) are dropped first, so at most one group is kept.
    pub fn take(
        &mut self,
        target: usize,
        render: impl FnOnce(&[usize]) -> Result<Vec<T>, String>,
    ) -> Option<Result<T, String>> {
        if !self.kept.contains_key(&target) {
            self.kept.clear();
            if let Some(index) = self.groups.iter().position(|group| group.contains(&target)) {
                let group = self.groups.remove(index);
                match render(&group) {
                    Ok(renders) => self
                        .kept
                        .extend(group.into_iter().zip(renders.into_iter().map(Ok))),
                    Err(e) => self
                        .kept
                        .extend(group.into_iter().map(|target| (target, Err(e.clone())))),
                }
            }
        }
        self.kept.remove(&target)
    }

    /// Renders kept for recipes still to be saved.
    pub fn kept(&self) -> usize {
        self.kept.len()
    }
}

/// Renders a prepared photo into each `(precision, colour space)` of
/// `outputs`: on the GPU with one main pass for all of them (the same pixels
/// as one [`render_prepared_export`] each), in windows one by one. All
/// renders are kept until returned: bound `outputs` with [`render_groups`].
/// An output with a stream in `streams` (by index) hands its rows to it
/// as they are read back and comes back as an empty image.
pub fn render_prepared_exports(
    prepared: &PreparedExport,
    env: &RenderEnv,
    debug_tag: &str,
    outputs: &[(RenderOutputPrecision, OutputColorSpace)],
    streams: &mut [Option<RowStream<'_>>],
) -> Result<Vec<DynamicImage>, String> {
    let mut one_by_one = || {
        outputs
            .iter()
            .enumerate()
            .map(|(index, &(precision, space))| {
                match streams.get_mut(index).and_then(Option::take) {
                    Some(stream) => {
                        stream_prepared_export(prepared, env, debug_tag, precision, space, stream)
                            .map(|()| DynamicImage::new_rgba8(0, 0))
                    }
                    None => render_prepared_export(prepared, env, debug_tag, precision, space),
                }
            })
            .collect()
    };
    let PreparedTarget::Gpu(kept) = &prepared.target else {
        return one_by_one();
    };
    if outputs.len() == 1 {
        return one_by_one();
    }
    let render_outputs: Vec<RenderOutput> = outputs
        .iter()
        .map(|&(precision, space)| {
            let mut adjustments = prepared.adjustments.clone();
            set_output_color_space(&mut adjustments, space);
            RenderOutput {
                precision,
                output_space: adjustments.global.output_space,
                output_matrix: adjustments.global.output_matrix,
            }
        })
        .collect();
    process_and_get_dynamic_images(
        env.context,
        env.processor,
        kept,
        RenderRequest {
            adjustments: prepared.adjustments.clone(),
            mask_bitmaps: &[],
            lut: prepared.lut.clone(),
            roi: None,
        },
        debug_tag,
        &render_outputs,
        streams,
    )
}

/// Reorders a render group (`group`, its recipes in the order they are
/// saved) so that it renders for a TIFF whose file streams its render: the
/// group's first TIFF (`is_tiff`) moves to the front when its file streams
/// (`streams`: a full-size TIFF, [`streams_into_file`]); the recipes it
/// passes are of other formats, whose files never take its name, and TIFFs
/// keep their order among themselves, so every file keeps its name. A group
/// renders for its first recipe still to be saved and only that one's file
/// streams, so a JPEG asked for before a TIFF no longer keeps the TIFF's
/// render whole beside the others (notes: benchmark-results/mem15-2026-11-17).
pub fn streaming_tiff_first(
    group: &mut [usize],
    is_tiff: impl Fn(usize) -> bool,
    streams: impl Fn(usize) -> bool,
) {
    if let Some(first) = group.iter().position(|&target| is_tiff(target))
        && streams(group[first])
    {
        group[..=first].rotate_right(1);
    }
}

/// One render of a group ([`save_group_rendering`]).
pub enum GroupRender {
    Image(DynamicImage),
    /// Written into its file while the group rendered.
    Saved,
    /// Its file could not be written (the other renders are unaffected).
    Failed(String),
}

/// The renders of a recipe group ([`render_prepared_exports`] of
/// `outputs`), rendered for its member `own` (an index into `outputs`),
/// which is `output`'s and the first of the group still to be saved: when
/// `output`'s file streams its render ([`streams_into_file`]) it is written
/// while the group renders and comes back [`GroupRender::Saved`], so its
/// render is never held whole beside the others; a failed write comes back
/// [`GroupRender::Failed`] beside the others' renders. `cancelled` as in
/// [`save_rendered_export`].
#[allow(clippy::too_many_arguments)]
pub fn save_group_rendering(
    source_path_str: &str,
    prepared: &PreparedExport,
    js_adjustments: &Value,
    export_settings: &ExportSettings,
    env: &RenderEnv,
    output: &ExportOutput,
    cancelled: &dyn Fn() -> Result<(), String>,
    debug_tag: &str,
    outputs: &[(RenderOutputPrecision, OutputColorSpace)],
    own: usize,
) -> Result<Vec<GroupRender>, String> {
    let render_all = || render_prepared_exports(prepared, env, debug_tag, outputs, &mut []);
    if own >= outputs.len() || !streams_into_file(prepared, export_settings, output) {
        return render_all().map(|images| images.into_iter().map(GroupRender::Image).collect());
    }
    // A file that cannot be signed fails on its own, before anything is
    // rendered for it; the others still render.
    if let Err(error) = provenance_signer(export_settings, output, &output_extension(output)) {
        let others: Vec<_> = outputs
            .iter()
            .enumerate()
            .filter(|&(index, _)| index != own)
            .map(|(_, output)| *output)
            .collect();
        let mut renders: Vec<GroupRender> = if others.is_empty() {
            Vec::new()
        } else {
            render_prepared_exports(prepared, env, debug_tag, &others, &mut [])?
                .into_iter()
                .map(GroupRender::Image)
                .collect()
        };
        renders.insert(own, GroupRender::Failed(error));
        return Ok(renders);
    }
    let mut rendered = None;
    let encoded = streamed_export(
        source_path_str,
        prepared.size(),
        js_adjustments,
        export_settings,
        output,
        cancelled,
        |stream| {
            let mut streams: Vec<Option<RowStream<'_>>> = outputs.iter().map(|_| None).collect();
            streams[own] = Some(stream);
            rendered = Some(render_prepared_exports(
                prepared,
                env,
                debug_tag,
                outputs,
                &mut streams,
            )?);
            Ok(())
        },
    )?;
    let written = (output.write)(
        output.path,
        &output_extension(output),
        encoded.of_original(output.original),
    );
    group_renders_after_write(own, rendered, written, render_all)
}

/// The renders of a group whose member `own` streamed into its file
/// ([`save_group_rendering`]): `rendered` when the render completed (the
/// streamed member's entry empty), else rendered again by `render_again`
/// for the others (the file could not be created, or the render or its
/// write stopped part-way); `own` is [`GroupRender::Saved`] or carries its
/// write's error.
fn group_renders_after_write(
    own: usize,
    rendered: Option<Vec<DynamicImage>>,
    written: Result<(), String>,
    render_again: impl FnOnce() -> Result<Vec<DynamicImage>, String>,
) -> Result<Vec<GroupRender>, String> {
    let images = match (rendered, &written) {
        (Some(images), _) => images,
        (None, Ok(())) => return Err("A streamed export wrote no render.".to_string()),
        (None, Err(_)) => render_again()?,
    };
    let mut renders: Vec<GroupRender> = images.into_iter().map(GroupRender::Image).collect();
    if let Some(entry) = renders.get_mut(own) {
        *entry = match written {
            Ok(()) => GroupRender::Saved,
            Err(e) => GroupRender::Failed(e),
        };
    }
    Ok(renders)
}

/// Layer masks an export generates at once (each runs in parallel itself):
/// at 45 MP and 32 layers, 4 kept the mask stage at its time with all layers
/// at once (7.1 s) and the peak footprint at 6.7 GB (6 or more: 8.0–8.2 GB).
const MASK_GENERATORS: usize = 4;

fn run_mask_generators(
    limited: bool,
    layers: usize,
    generate: impl Fn() -> Result<(), String> + Sync,
) -> Result<(), String> {
    // A plain thread would send parallel mask work to the global pool.
    // Inside a bounded lane, process layers in order and let each layer
    // use that lane's Rayon workers, even when there is only one.
    if limited {
        // Match the error boundary of joining a generator thread. On panic
        // this photo's uploader is discarded and the batch can continue.
        return std::panic::catch_unwind(std::panic::AssertUnwindSafe(generate))
            .map_err(|_| "Mask generation panicked.".to_string())?;
    }
    std::thread::scope(|scope| {
        let generators: Vec<_> = (0..MASK_GENERATORS.min(layers))
            .map(|_| scope.spawn(&generate))
            .collect();
        generators.into_iter().try_for_each(|generator| {
            generator
                .join()
                .map_err(|_| "Mask generation panicked.".to_string())?
        })
    })
}

#[test]
#[cfg(panic = "unwind")]
fn bounded_mask_panic_fails_only_the_photo() {
    assert_eq!(
        run_mask_generators(true, 1, || panic!("test mask")),
        Err("Mask generation panicked.".to_string())
    );
}

#[test]
fn bounded_mask_work_stays_in_its_export_lane() {
    for threads in [1, 2] {
        let pools = crate::workers::lane_pools(1, threads, "bounded-mask", || {});
        pools[0].install(|| {
            run_mask_generators(true, 4, || {
                assert_eq!(rayon::current_num_threads(), threads);
                (0..64).into_par_iter().for_each(|_| {
                    assert!(
                        std::thread::current()
                            .name()
                            .unwrap()
                            .starts_with("bounded-mask-")
                    );
                });
                Ok(())
            })
            .unwrap();
        });
    }
}

// jxl-encoder's lossless effort for images zune-jpegxl refuses (a side of
// one pixel); see `encode_lossless_jxl`.
const LOSSLESS_JXL_EFFORT: u8 = 4;

fn is_tiff(extension: &str) -> bool {
    extension.eq_ignore_ascii_case("tif") || extension.eq_ignore_ascii_case("tiff")
}

/// [`encode_with_metadata`] for an export's file: a TIFF is encoded only as
/// it is written ([`EncodedExport`]), other formats now.
pub fn encode_export(
    image: DynamicImage,
    extension: &str,
    export_settings: &ExportSettings,
    metadata: Option<crate::exif_processing::ExportMetadata>,
) -> Result<EncodedExport<'static>, String> {
    encode_export_signing(image, extension, export_settings, metadata, None)
}

/// A JPEG's final step inside the size search: the provenance manifest.
type FinishJpeg<'a> = dyn Fn(Vec<u8>) -> Result<Vec<u8>, String> + 'a;

/// [`encode_export`] where a JPEG with a size limit measures its final
/// file: `finish` (the provenance signature) runs on every candidate.
fn encode_export_signing(
    image: DynamicImage,
    extension: &str,
    export_settings: &ExportSettings,
    metadata: Option<crate::exif_processing::ExportMetadata>,
    finish: Option<&FinishJpeg<'_>>,
) -> Result<EncodedExport<'static>, String> {
    if is_tiff(extension) {
        // TIFF stores RGB (`write_tiff` leaves alpha out); the 8- or 16-bit
        // render matches the chosen depth.
        return Ok(EncodedExport(
            Encoded::Tiff {
                image,
                bit_depth: export_settings.tiff_bit_depth,
                color_space: export_settings.color_space,
                metadata,
            },
            None,
            None,
        ));
    }
    encode_limited(image, extension, export_settings, metadata.as_ref(), finish)
        .map(|(bytes, miss)| EncodedExport(Encoded::Bytes(bytes), miss, None))
}

/// Encodes an export render for `extension` and embeds `metadata` (EXIF and
/// XMP from [`exif_processing::export_metadata_with`](crate::exif_processing::export_metadata_with)).
pub fn encode_with_metadata(
    image: DynamicImage,
    extension: &str,
    export_settings: &ExportSettings,
    metadata: Option<&crate::exif_processing::ExportMetadata>,
) -> Result<Vec<u8>, String> {
    if is_tiff(extension) {
        let mut bytes = Vec::with_capacity(tiff_capacity(&image, export_settings.tiff_bit_depth));
        write_tiff(
            &image,
            export_settings.tiff_bit_depth,
            export_settings.color_space,
            metadata,
            &mut Cursor::new(&mut bytes),
            None,
        )?;
        return Ok(bytes);
    }
    let mut image_bytes = {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("export_encode");
        let avif_exif = match (metadata, extension) {
            (Some(metadata), "avif") => metadata
                .exif
                .encode()
                .map_err(|e| log::warn!("AVIF EXIF not written: {e}"))
                .ok(),
            _ => None,
        };
        if extension.eq_ignore_ascii_case("jxl") {
            encode_jxl(
                Cow::Owned(image),
                export_settings.jpeg_quality,
                export_settings.color_space,
            )?
        } else {
            encode_image_to_bytes(
                &image,
                extension,
                export_settings.jpeg_quality,
                export_settings.tiff_bit_depth,
                export_settings.color_space,
                avif_exif,
            )?
        }
    };
    #[cfg(feature = "performance-profiling")]
    let metadata_stage = crate::performance::PerformanceStage::new("export_metadata");

    if let Some(metadata) = metadata {
        embed_with_marking_fallback(&mut image_bytes, extension, metadata)?;
    }
    #[cfg(feature = "performance-profiling")]
    drop(metadata_stage);
    Ok(image_bytes)
}

/// Embeds `metadata` in an encoded file. A photo with generated areas is
/// never written without its AI marking: on a failure the marking alone,
/// else no export.
fn embed_with_marking_fallback(
    image_bytes: &mut Vec<u8>,
    extension: &str,
    metadata: &crate::exif_processing::ExportMetadata,
) -> Result<(), String> {
    let encoded = metadata.generated.then(|| image_bytes.clone());
    if let Err(e) = crate::exif_processing::embed_export_metadata(image_bytes, extension, metadata)
    {
        log::warn!("Failed to write metadata: {}", e);
        if let Some(mut bytes) = encoded {
            crate::exif_processing::ExportMetadata::marking_only()
                .and_then(|marking| {
                    crate::exif_processing::embed_export_metadata(&mut bytes, extension, &marking)
                })
                .map_err(|e| format!("The AI marking could not be written: {e}"))?;
            *image_bytes = bytes;
        }
    }
    Ok(())
}

/// [`encode_with_metadata`] with the file size limit of a JPEG
/// (`ExportSettings::max_file_kb`) applied: the highest quality (by binary search) whose whole
/// file fits, and the notice when even the lowest quality does not. Without
/// a limit, or for another format, the bytes of `encode_with_metadata`.
fn encode_limited(
    image: DynamicImage,
    extension: &str,
    export_settings: &ExportSettings,
    metadata: Option<&crate::exif_processing::ExportMetadata>,
    finish: Option<&FinishJpeg<'_>>,
) -> Result<(Vec<u8>, Option<crate::size_limit::SizeLimitMiss>), String> {
    let jpeg = extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg");
    let Some(limit) = crate::size_limit::limit_bytes(export_settings.max_file_kb).filter(|_| jpeg)
    else {
        return encode_with_metadata(image, extension, export_settings, metadata)
            .map(|bytes| (bytes, None));
    };
    let fit = crate::size_limit::fit_to_limit(limit, |quality| {
        let mut bytes = encode_image_to_bytes(
            &image,
            extension,
            quality,
            export_settings.tiff_bit_depth,
            export_settings.color_space,
            None,
        )?;
        if let Some(metadata) = metadata {
            embed_with_marking_fallback(&mut bytes, extension, metadata)?;
        }
        match finish {
            Some(finish) => finish(bytes),
            None => Ok(bytes),
        }
    })?;
    let miss = fit.miss(limit);
    Ok((fit.bytes, miss))
}

/// Sets an export file's access and modification times to the capture time;
/// a missing or pre-1970 capture date leaves "now".
pub fn set_capture_file_times(dst: &Path, capture_dt: jiff::Timestamp) {
    if capture_dt.as_second() <= 0 {
        let now = filetime::FileTime::now();
        if let Err(e) = filetime::set_file_times(dst, now, now) {
            log::warn!("Could not set timestamps on '{}': {}", dst.display(), e);
        }
        return;
    }

    let ft = filetime::FileTime::from_unix_time(
        capture_dt.as_second(),
        capture_dt.subsec_nanosecond().unsigned_abs(),
    );
    if let Err(e) = filetime::set_file_times(dst, ft, ft) {
        log::warn!("Could not set timestamps on '{}': {}", dst.display(), e);
    }
}

/// An export file name from a template: {original_filename}, {sequence}
/// (zero-padded to the batch size), {YYYY} {MM} {DD} {hh} {mm} in local time.
pub fn render_output_precision(
    output_format: &str,
    export_settings: &ExportSettings,
) -> RenderOutputPrecision {
    if matches!(output_format.to_lowercase().as_str(), "tif" | "tiff")
        && export_settings.tiff_bit_depth == TiffBitDepth::Sixteen
    {
        RenderOutputPrecision::SixteenBit
    } else {
        RenderOutputPrecision::EightBit
    }
}

/// Drops the alpha channel of 8- and 16-bit RGBA in place, exactly as
/// `to_rgb8`/`to_rgb16` would, without a second full-size buffer (300 MB for
/// a 16-bit 50 MP TIFF). Other images are returned unchanged.
pub fn drop_alpha_in_place(image: DynamicImage) -> DynamicImage {
    fn compact<T: Copy>(samples: &mut Vec<T>) {
        let pixels = samples.len() / 4;
        for pixel in 0..pixels {
            let (source, destination) = (pixel * 4, pixel * 3);
            samples[destination] = samples[source];
            samples[destination + 1] = samples[source + 1];
            samples[destination + 2] = samples[source + 2];
        }
        samples.truncate(pixels * 3);
    }
    match image {
        DynamicImage::ImageRgba8(rgba) => {
            let (width, height) = rgba.dimensions();
            let mut samples = rgba.into_raw();
            compact(&mut samples);
            DynamicImage::ImageRgb8(ImageBuffer::from_raw(width, height, samples).unwrap())
        }
        DynamicImage::ImageRgba16(rgba) => {
            let (width, height) = rgba.dimensions();
            let mut samples = rgba.into_raw();
            compact(&mut samples);
            DynamicImage::ImageRgb16(ImageBuffer::from_raw(width, height, samples).unwrap())
        }
        other => other,
    }
}

#[allow(clippy::too_many_arguments)]
/// Renders into `space`: sRGB leaves the uniforms at their defaults.
pub fn set_output_color_space(adjustments: &mut AllAdjustments, space: OutputColorSpace) {
    // Exports never soft-proof.
    adjustments.global.output_space = [space.shader_code(), 0, 0, 0];
    adjustments.global.output_matrix =
        crate::image_processing::gpu_mat3_from_rows(space.from_linear_srgb_f32());
}

#[allow(clippy::too_many_arguments)]
pub fn process_image_for_export(
    path: &str,
    source: ExportSource,
    js_adjustments: &Value,
    versions: &RecipeVersions,
    export_settings: &ExportSettings,
    env: &RenderEnv,
    is_raw: bool,
    output_format: &str,
) -> Result<DynamicImage, String> {
    let processed_image = process_image_for_export_pipeline(
        path,
        source,
        js_adjustments,
        versions,
        env,
        is_raw,
        "process_image_for_export",
        render_output_precision(output_format, export_settings),
        export_settings.color_space,
    )?;

    apply_export_geometry_and_watermark(processed_image, export_settings).map(|(image, _)| image)
}

pub fn build_single_mask_adjustments(
    all: &crate::image_processing::PreparedAdjustments,
    mask_index: usize,
) -> crate::image_processing::PreparedAdjustments {
    // Every field as `all`'s but the mask count, copied on the heap (gap G74).
    let mut single = crate::image_processing::boxed_uniforms(&all.uniforms);
    single.mask_count = 1;
    single.mask_adjustments[0] = all.mask_adjustments[mask_index];
    for i in 1..single.mask_adjustments.len() {
        single.mask_adjustments[i] = Default::default();
    }
    crate::image_processing::PreparedAdjustments {
        uniforms: single,
        relight_surface: all.relight_surface.clone(),
        relight_patterns: all.relight_patterns.clone(),
        whole_blur_radius: all.whole_blur_radius,
        specialized_export: all.specialized_export,
        detail_pass_export: all.detail_pass_export,
        curve_table: all.curve_table.clone(),
        lut_file_stage: all.lut_file_stage,
        color_noise_measurement: all.color_noise_measurement.clone(),
        photo_placement: all.photo_placement,
        flare_samples: all.flare_samples.clone(),
        region_frame: all.region_frame,
        drag_effects: all.drag_effects,
        layer_opacity: all.layer_opacity.as_ref().map(|opacity| {
            let mut single = [1.0; crate::image_processing::MAX_MASKS];
            single[0] = opacity[mask_index];
            std::sync::Arc::new(single)
        }),
    }
}

pub fn encode_grayscale_to_png(bitmap: &GrayImage) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let mut cursor = Cursor::new(&mut buf);
    bitmap
        .write_to(&mut cursor, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Encodes an export with the sRGB profile the renderer's output is in: as
/// an ICC profile in JPEG, PNG, TIFF and WebP; JPEG XL declares sRGB in its
/// codestream and AVIF without a `colr` box is read as sRGB. `avif_exif` is
/// TIFF-structured EXIF for AVIF, whose encoder writes it as an item.
pub fn encode_image_to_bytes(
    image: &DynamicImage,
    output_format: &str,
    jpeg_quality: u8,
    tiff_bit_depth: TiffBitDepth,
    color_space: OutputColorSpace,
    avif_exif: Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let icc = || crate::icc_profile::for_space(color_space).to_vec();
    let mut image_bytes = Vec::new();
    let mut cursor = Cursor::new(&mut image_bytes);

    match output_format.to_lowercase().as_str() {
        "jxl" => return encode_jxl(Cow::Borrowed(image), jpeg_quality, color_space),
        "webp" => {
            let encoder = webp::Encoder::from_image(image)
                .map_err(|_| "Failed to create WebP encoder".to_string())?;
            // `encode` panics where libwebp refuses the image (a side over
            // 16383 pixels): an error instead.
            let webp_mem = encoder
                .encode_simple(false, jpeg_quality as f32)
                .map_err(|e| format!("Failed to encode WebP: {e:?}"))?;
            return crate::webp_container::set_chunks(
                &webp_mem,
                Some(crate::icc_profile::for_space(color_space)),
                None,
                None,
            );
        }
        "jpg" | "jpeg" => {
            // libjpeg-turbo, 4:4:4 as before (image's encoder took 2.3x as
            // long). GPU readback is RGBA8; the alpha byte is skipped, so no
            // second full-resolution RGB copy is made.
            let converted;
            let (pixels, format, width, height) = match image {
                DynamicImage::ImageRgb8(rgb) => (
                    rgb.as_raw().as_slice(),
                    turbojpeg::PixelFormat::RGB,
                    rgb.width(),
                    rgb.height(),
                ),
                DynamicImage::ImageRgba8(rgba) => (
                    rgba.as_raw().as_slice(),
                    turbojpeg::PixelFormat::RGBX,
                    rgba.width(),
                    rgba.height(),
                ),
                other => {
                    converted = other.to_rgb8();
                    (
                        converted.as_raw().as_slice(),
                        turbojpeg::PixelFormat::RGB,
                        converted.width(),
                        converted.height(),
                    )
                }
            };
            let channels = format.size();
            let mut compressor = turbojpeg::Compressor::new().map_err(|e| e.to_string())?;
            compressor
                .set_quality(i32::from(jpeg_quality.clamp(1, 100)))
                .map_err(|e| e.to_string())?;
            compressor
                .set_subsamp(turbojpeg::Subsamp::None)
                .map_err(|e| e.to_string())?;
            let jpeg = compressor
                .compress_to_vec(turbojpeg::Image {
                    pixels,
                    width: width as usize,
                    pitch: width as usize * channels,
                    height: height as usize,
                    format,
                })
                .map_err(|e| e.to_string())?;
            std::io::Write::write_all(&mut cursor, &with_icc_profile(&jpeg, &icc()))
                .map_err(|e| e.to_string())?;
        }
        "png" => {
            let image_to_encode = if image.as_rgb32f().is_some() {
                Cow::Owned(DynamicImage::ImageRgb16(image.to_rgb16()))
            } else {
                Cow::Borrowed(image)
            };

            let mut encoder = image::codecs::png::PngEncoder::new(&mut cursor);
            encoder.set_icc_profile(icc()).map_err(|e| e.to_string())?;
            image_to_encode
                .write_with_encoder(encoder)
                .map_err(|e| e.to_string())?;
        }
        "tif" | "tiff" => {
            cursor
                .get_mut()
                .reserve(tiff_capacity(image, tiff_bit_depth));
            write_tiff(image, tiff_bit_depth, color_space, None, &mut cursor, None)?;
        }
        "avif" => {
            // The export's quality as for JPEG and WebP (rav1e speed 4, as
            // the encoder's own default).
            let mut encoder = image::codecs::avif::AvifEncoder::new_with_speed_quality(
                &mut cursor,
                4,
                jpeg_quality.clamp(1, 100),
            );
            if let Some(exif) = avif_exif {
                encoder.set_exif_metadata(exif).map_err(|e| e.to_string())?;
            }
            image
                .write_with_encoder(encoder)
                .map_err(|e| e.to_string())?;
            // The encoder signals sRGB in the AV1 stream only; a wide space
            // gets its ICC profile as a colr property.
            if color_space.is_wide() {
                image_bytes = crate::avif_container::set_metadata(
                    &image_bytes,
                    Some(crate::icc_profile::for_space(color_space)),
                    None,
                )?;
            }
        }
        _ => return Err(format!("Unsupported file format: {}", output_format)),
    };
    Ok(image_bytes)
}

/// An uncompressed TIFF's size with room for its headers: reserved up front
/// rather than growing by doubling (up to 1.5x the file in flight).
fn tiff_capacity(image: &DynamicImage, tiff_bit_depth: TiffBitDepth) -> usize {
    let (width, height) = image.dimensions();
    let bytes_per_pixel = match tiff_bit_depth {
        TiffBitDepth::Eight => 3,
        TiffBitDepth::Sixteen => 6,
    };
    width as usize * height as usize * bytes_per_pixel + 64 * 1024
}

/// The TIFF encoder's writes are gathered into pieces of this size.
const TIFF_WRITE_BUFFER: usize = 1 << 20;

/// Encodes an uncompressed TIFF with the output space's ICC profile into
/// `file` (empty, at position 0) and appends `metadata`'s directories
/// ([`crate::tiff_exif::append_exif_to`]): the strips go to the file as the
/// encoder writes them. Metadata that cannot be written is left out with a
/// warning, but a photo with generated areas is never written without its
/// AI marking: then the marking alone, else an error.
fn write_tiff<S: Read + Write + Seek>(
    image: &DynamicImage,
    tiff_bit_depth: TiffBitDepth,
    color_space: OutputColorSpace,
    metadata: Option<&crate::exif_processing::ExportMetadata>,
    file: &mut S,
    signer: Option<TiffSigner<'_>>,
) -> Result<(), String> {
    let (width, height) = image.dimensions();
    let converted;
    let pixels = match (tiff_bit_depth, image) {
        (TiffBitDepth::Eight, DynamicImage::ImageRgba8(rgba)) => BandPixels::U8(rgba.as_raw()),
        (TiffBitDepth::Sixteen, DynamicImage::ImageRgba16(rgba)) => BandPixels::U16(rgba.as_raw()),
        (TiffBitDepth::Eight, _) => {
            converted = DynamicImage::ImageRgba8(image.to_rgba8());
            BandPixels::U8(converted.as_rgba8().expect("RGBA8").as_raw())
        }
        (TiffBitDepth::Sixteen, _) => {
            converted = DynamicImage::ImageRgba16(image.to_rgba16());
            BandPixels::U16(converted.as_rgba16().expect("RGBA16").as_raw())
        }
    };
    write_tiff_rows(
        file,
        (width, height),
        tiff_bit_depth,
        color_space,
        metadata,
        |stream| {
            stream(RowBand {
                first_row: 0,
                width,
                rows: height,
                pixels,
            })
        },
        signer,
    )
}

/// The manifest a TIFF is signed with, and its signer.
type TiffSigner<'a> = (
    &'a crate::c2pa::ManifestPlan,
    &'a crate::c2pa::SigningIdentity,
);

/// [`write_tiff`] of a render whose RGBA rows `render` hands to its stream
/// top to bottom (`rawtonic_gpu::gpu_processing::RowStream`), in the
/// samples of `tiff_bit_depth`: the strips are written as their rows come,
/// so neither the render nor the file is held whole. Its bytes are those of
/// the `image` crate's TIFF encoder for the RGB image (strips of the `tiff`
/// crate's default height, the ICC profile as the only extra tag).
fn write_tiff_rows<S: Read + Write + Seek>(
    file: &mut S,
    size: (u32, u32),
    tiff_bit_depth: TiffBitDepth,
    color_space: OutputColorSpace,
    metadata: Option<&crate::exif_processing::ExportMetadata>,
    render: impl FnOnce(RowStream<'_>) -> Result<(), String>,
    signer: Option<TiffSigner<'_>>,
) -> Result<(), String> {
    use tiff::encoder::colortype::{RGB8, RGB16};
    let icc = crate::icc_profile::for_space(color_space);
    if let Some((plan, identity)) = signer {
        // The same file with the manifest last, its hash taken as the
        // strips are written (`crate::signed_tiff`).
        return crate::signed_tiff::write(
            file,
            |writer, in_strip| match tiff_bit_depth {
                TiffBitDepth::Eight => tiff_layout::<RGB8, _>(writer, size, icc, in_strip),
                TiffBitDepth::Sixteen => tiff_layout::<RGB16, _>(writer, size, icc, in_strip),
            },
            |file| append_tiff_metadata(file, metadata),
            |writer| match tiff_bit_depth {
                TiffBitDepth::Eight => tiff_strips::<RGB8, _>(writer, size, icc, render),
                TiffBitDepth::Sixteen => tiff_strips::<RGB16, _>(writer, size, icc, render),
            },
            plan,
            identity,
        );
    }
    {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("export_encode");
        let mut writer = std::io::BufWriter::with_capacity(TIFF_WRITE_BUFFER, &mut *file);
        match tiff_bit_depth {
            TiffBitDepth::Eight => tiff_strips::<RGB8, _>(&mut writer, size, icc, render)?,
            TiffBitDepth::Sixteen => tiff_strips::<RGB16, _>(&mut writer, size, icc, render)?,
        }
        writer.flush().map_err(|e| e.to_string())?;
    }
    append_tiff_metadata(file, metadata)
}

/// Appends `metadata`'s directories to a complete TIFF in `file`
/// ([`crate::tiff_exif::append_exif_to`]); see [`write_tiff`].
fn append_tiff_metadata<S: Read + Write + Seek>(
    file: &mut S,
    metadata: Option<&crate::exif_processing::ExportMetadata>,
) -> Result<(), String> {
    let Some(metadata) = metadata else {
        return Ok(());
    };
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("export_metadata");
    use crate::tiff_exif::{AppendError, append_exif_to};
    let append = |file: &mut S, metadata: &crate::exif_processing::ExportMetadata| {
        append_exif_to(
            file,
            &metadata.exif,
            metadata.xmp.as_deref().map(str::as_bytes),
        )
    };
    match append(file, metadata) {
        Ok(()) => Ok(()),
        Err(AppendError::Io(e)) => Err(format!("Failed to write metadata: {e}")),
        // The file is unchanged.
        Err(AppendError::Metadata(e)) => {
            log::warn!("Failed to write metadata: {}", e);
            if metadata.generated {
                crate::exif_processing::ExportMetadata::marking_only()
                    .and_then(|marking| append(file, &marking).map_err(|e| e.to_string()))
                    .map_err(|e| format!("The AI marking could not be written: {e}"))?;
            }
            Ok(())
        }
    }
}

/// [`tiff_strips`] without pixels: the same calls with zero strips, each
/// written while `in_strip` is set, for the layout pass of a signed TIFF
/// (`crate::signed_tiff`).
fn tiff_layout<C, W>(
    writer: W,
    (width, height): (u32, u32),
    icc: &[u8],
    in_strip: &std::cell::Cell<bool>,
) -> Result<(), String>
where
    W: Write + Seek,
    C: tiff::encoder::colortype::ColorType,
    C::Inner: TiffSample,
    [C::Inner]: tiff::encoder::TiffValue,
{
    if width == 0 || height == 0 {
        return Err("A TIFF needs at least one pixel.".to_string());
    }
    let tiff_error = |e: tiff::TiffError| e.to_string();
    let mut encoder = tiff::encoder::TiffEncoder::new(writer).map_err(tiff_error)?;
    let mut image = encoder.new_image::<C>(width, height).map_err(tiff_error)?;
    image
        .encoder()
        .write_tag(tiff::tags::Tag::IccProfile, icc)
        .map_err(tiff_error)?;
    let zeros = vec![C::Inner::ZERO; usize::try_from(image.next_strip_sample_count()).unwrap_or(0)];
    loop {
        let samples = usize::try_from(image.next_strip_sample_count()).unwrap_or(0);
        if samples == 0 {
            break;
        }
        in_strip.set(true);
        let written = image.write_strip(&zeros[..samples]);
        in_strip.set(false);
        written.map_err(tiff_error)?;
    }
    image.finish().map_err(tiff_error)
}

/// A TIFF sample type and its RGBA samples in a [`RowBand`].
trait TiffSample: Copy {
    const ZERO: Self;
    fn of<'a>(pixels: &BandPixels<'a>) -> Option<&'a [Self]>;
}

impl TiffSample for u8 {
    const ZERO: Self = 0;
    fn of<'a>(pixels: &BandPixels<'a>) -> Option<&'a [u8]> {
        match *pixels {
            BandPixels::U8(samples) => Some(samples),
            BandPixels::U16(_) => None,
        }
    }
}

impl TiffSample for u16 {
    const ZERO: Self = 0;
    fn of<'a>(pixels: &BandPixels<'a>) -> Option<&'a [u16]> {
        match *pixels {
            BandPixels::U16(samples) => Some(samples),
            BandPixels::U8(_) => None,
        }
    }
}

/// The TIFF image of `C` (RGB) from the RGBA rows `render` streams: the
/// calls of `image::codecs::tiff::TiffEncoder` (`new_image`, the ICC tag,
/// `write_strip` per strip, `finish`), one strip of rows held at a time.
fn tiff_strips<C, W>(
    writer: W,
    (width, height): (u32, u32),
    icc: &[u8],
    render: impl FnOnce(RowStream<'_>) -> Result<(), String>,
) -> Result<(), String>
where
    W: Write + Seek,
    C: tiff::encoder::colortype::ColorType,
    C::Inner: TiffSample,
    [C::Inner]: tiff::encoder::TiffValue,
{
    if width == 0 || height == 0 {
        return Err("A TIFF needs at least one pixel.".to_string());
    }
    let tiff_error = |e: tiff::TiffError| e.to_string();
    let mut encoder = tiff::encoder::TiffEncoder::new(writer).map_err(tiff_error)?;
    let mut image = encoder.new_image::<C>(width, height).map_err(tiff_error)?;
    image
        .encoder()
        .write_tag(tiff::tags::Tag::IccProfile, icc)
        .map_err(tiff_error)?;
    let row_samples = width as usize * 4;
    let mut strip: Vec<C::Inner> =
        Vec::with_capacity(usize::try_from(image.next_strip_sample_count()).unwrap_or(0));
    let mut next_row = 0u32;
    render(&mut |band: RowBand<'_>| {
        let samples = C::Inner::of(&band.pixels)
            .ok_or("The render's precision differs from the TIFF's bit depth.")?;
        if band.width != width
            || band.first_row != next_row
            || band.rows > height - next_row
            || samples.len() != row_samples * band.rows as usize
        {
            return Err("The render's rows do not fit the TIFF.".to_string());
        }
        for row in samples.chunks_exact(row_samples) {
            strip.extend(
                row.as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2]]),
            );
            if strip.len() as u64 == image.next_strip_sample_count() {
                image.write_strip(&strip).map_err(tiff_error)?;
                strip.clear();
            }
        }
        next_row += band.rows;
        Ok(())
    })?;
    if next_row != height {
        return Err("The render ended before its last row.".to_string());
    }
    image.finish().map_err(tiff_error)
}

fn encode_jxl(
    image: Cow<'_, DynamicImage>,
    quality: u8,
    space: OutputColorSpace,
) -> Result<Vec<u8>, String> {
    // RAW readback also uses RGBA, so inspect the samples before choosing a
    // channel layout. Keep alpha if any pixel is less than fully opaque.
    let has_alpha = match image.as_ref() {
        DynamicImage::ImageRgba8(rgba) => rgba.pixels().any(|p| p.0[3] != u8::MAX),
        DynamicImage::ImageRgba16(rgba) => rgba.pixels().any(|p| p.0[3] != u16::MAX),
        DynamicImage::ImageRgba32F(rgba) => rgba.pixels().any(|p| p.0[3] != 1.0),
        DynamicImage::ImageLumaA8(la) => la.pixels().any(|p| p.0[1] != u8::MAX),
        DynamicImage::ImageLumaA16(la) => la.pixels().any(|p| p.0[1] != u16::MAX),
        _ => false,
    };

    if quality == 100 {
        // Compact owned GPU readbacks in place to keep the fast lossless
        // encoder from needing a second full-resolution buffer.
        let image = match image {
            Cow::Owned(image @ DynamicImage::ImageRgba8(_)) if !has_alpha => {
                Cow::Owned(drop_alpha_in_place(image))
            }
            image => image,
        };
        return encode_lossless_jxl(&image, space, has_alpha);
    }

    let distance = quality_to_distance(calibrated_jxl_quality(quality as f32));
    if space.is_wide() {
        return encode_wide_lossy_jxl(&image, distance, space, has_alpha);
    }

    let (width, height) = image.dimensions();
    let encoder = LossyConfig::new(distance);
    let result = if has_alpha {
        encoder.encode(image.to_rgba8().as_raw(), width, height, PixelLayout::Rgba8)
    } else {
        encoder.encode(image.to_rgb8().as_raw(), width, height, PixelLayout::Rgb8)
    };
    result.map_err(|e| format!("Failed to encode lossy JXL: {e}"))
}

/// Lossless JPEG XL with libjxl's fast-lossless method (zune-jpegxl): an
/// 8-bit render is read in place, and the encoder holds little beyond its
/// output. On the 36 MP benchmark it peaks at 1.7× an uncompressed TIFF's
/// memory in 0.05 s and writes 22 % less than jxl-encoder's effort 4
/// (2.8 GB, 2.2 s); on three 24–26 MP photographs 2–10 % less (notes:
/// benchmark-results/jxlm-2026-11-14/REPORT.md). Its output also decodes in
/// jxl-oxide, which rejected jxl-encoder's multi-group ANS streams.
///
/// zune-jpegxl declares sRGB; a wide space gets jxl-encoder's image header
/// with the space's colour encoding in front of zune's frame, which starts on
/// the byte after its own image header. (jxl-encoder 0.3.1's lossless encoder
/// declared sRGB whatever colour encoding it was given.)
fn encode_lossless_jxl(
    image: &DynamicImage,
    space: OutputColorSpace,
    has_alpha: bool,
) -> Result<Vec<u8>, String> {
    use zune_core::{bit_depth::BitDepth, colorspace::ColorSpace, options::EncoderOptions};
    let (width, height) = image.dimensions();
    let converted;
    let pixels: &[u8] = match image {
        DynamicImage::ImageRgb8(rgb) => rgb.as_raw(),
        DynamicImage::ImageRgba8(rgba) if has_alpha => rgba.as_raw(),
        _ if has_alpha => {
            converted = image.to_rgba8().into_raw();
            &converted
        }
        _ => {
            converted = image.to_rgb8().into_raw();
            &converted
        }
    };
    let (layout, colorspace) = if has_alpha {
        (PixelLayout::Rgba8, ColorSpace::RGBA)
    } else {
        (PixelLayout::Rgb8, ColorSpace::RGB)
    };
    let error = |e: &dyn std::fmt::Display| format!("Failed to encode lossless JXL: {e}");
    let image_header = |space: OutputColorSpace| {
        let mut header = if has_alpha {
            jxl_encoder::headers::FileHeader::new_rgba(width, height)
        } else {
            jxl_encoder::headers::FileHeader::new_rgb(width, height)
        };
        if space != OutputColorSpace::Srgb {
            header.metadata.color_encoding = jxl_color_encoding(space);
            // As jxl-encoder's lossy frames and libjxl's default.
            header.metadata.color_encoding.rendering_intent =
                jxl_encoder::RenderingIntent::Relative;
        }
        let mut writer = jxl_encoder::bit_writer::BitWriter::new();
        header.write(&mut writer).map_err(|e| error(&e))?;
        writer.zero_pad_to_byte();
        Ok::<_, String>(writer.finish())
    };
    let (encoded, frame) = if width < 2 || height < 2 {
        // zune-jpegxl refuses a side of one pixel. jxl-encoder writes its
        // sRGB image header, pads it to a byte and then the frame.
        let encoded = LosslessConfig::new()
            .with_effort(LOSSLESS_JXL_EFFORT)
            .encode(pixels, width, height, layout)
            .map_err(|e| error(&e))?;
        let own = image_header(OutputColorSpace::Srgb)?;
        if !encoded.starts_with(&own) {
            return Err(error(&"unexpected image header"));
        }
        (encoded, own.len())
    } else {
        let options =
            EncoderOptions::new(width as usize, height as usize, colorspace, BitDepth::Eight);
        let mut encoded = Vec::new();
        zune_jpegxl::JxlSimpleEncoder::new(pixels, options)
            .encode(&mut encoded)
            .map_err(|e| error(&format_args!("{e:?}")))?;
        (encoded, zune_image_header_bytes(width, height, has_alpha))
    };
    if space == OutputColorSpace::Srgb {
        return Ok(encoded);
    }
    let mut bytes = image_header(space)?;
    bytes.extend_from_slice(&encoded[frame..]);
    Ok(bytes)
}

/// The length of zune-jpegxl 0.5.2's image header (signature, size header,
/// image metadata and transform data, padded to a byte; `prepare_header` in
/// its encoder.rs) for an 8-bit RGB or RGBA image.
fn zune_image_header_bytes(width: u32, height: u32, has_alpha: bool) -> usize {
    let size = |side: u32| -> usize {
        2 + match side - 1 {
            0..512 => 9,
            512..8192 => 13,
            8192..262_144 => 18,
            _ => 30,
        }
    };
    // Signature, not small, height (+ ratio 0), width.
    let size_header = 16 + 1 + size(height) + 3 + size(width);
    // Not all_default, no extra fields, integer samples, 8 bits, 16-bit
    // buffer sufficient, extra channels (one default alpha), not XYB, sRGB,
    // no extensions; transform data all_default.
    let metadata = 1 + 1 + 1 + 2 + 1 + if has_alpha { 3 } else { 2 } + 1 + 1 + 2 + 1;
    (size_header + metadata).div_ceil(8)
}

/// The JPEG XL colour encoding of a wide output space.
fn jxl_color_encoding(space: OutputColorSpace) -> jxl_encoder::ColorEncoding {
    use jxl_encoder::{CIExy, ColorEncoding, CustomPrimaries};
    let [r, g, b] = space.primaries().map(|[x, y]| CIExy::new(x, y));
    let primaries = CustomPrimaries {
        red: r,
        green: g,
        blue: b,
    };
    let [wx, wy] = space.white();
    let mut encoding = match space {
        OutputColorSpace::Srgb => ColorEncoding::srgb(),
        OutputColorSpace::DisplayP3 => ColorEncoding::display_p3(),
        OutputColorSpace::AdobeRgb => ColorEncoding::with_custom_primaries(primaries),
        OutputColorSpace::ProPhoto => {
            ColorEncoding::with_custom_white_point_and_primaries(CIExy::new(wx, wy), primaries)
        }
    };
    if let crate::output_color_space::TransferCurve::Gamma(gamma) = space.transfer() {
        encoding.gamma = Some((1.0 / gamma) as f32);
    }
    encoding
}

/// Lossy JPEG XL takes linear values in the space's primaries. The encoder
/// converts those to linear sRGB for XYB as if every white were D65, so
/// ProPhoto's D50 values are first adapted to compensate.
fn encode_wide_lossy_jxl(
    image: &DynamicImage,
    distance: f32,
    space: OutputColorSpace,
    has_alpha: bool,
) -> Result<Vec<u8>, String> {
    let (width, height) = image.dimensions();
    let encoding = jxl_color_encoding(space);
    let compensate = (space.white() != OutputColorSpace::Srgb.white()).then(|| {
        use crate::output_color_space::{invert, multiply};
        multiply(
            &invert(&space.to_linear_srgb_with_d65_white()),
            &space.to_linear_srgb(),
        )
    });
    let transfer = space.transfer();
    let decode: Vec<f32> = (0..=255)
        .map(|v| transfer.to_linear(v as f64 / 255.0) as f32)
        .collect();
    let channels = if has_alpha { 4 } else { 3 };
    let source = image.to_rgba8();
    let mut linear = Vec::with_capacity(width as usize * height as usize * channels);
    for pixel in source.pixels() {
        let [r, g, b, a] = pixel.0.map(usize::from);
        let rgb = [decode[r], decode[g], decode[b]];
        match &compensate {
            Some(m) => {
                for row in m {
                    linear.push(
                        (row[0] * f64::from(rgb[0])
                            + row[1] * f64::from(rgb[1])
                            + row[2] * f64::from(rgb[2])) as f32,
                    );
                }
            }
            None => linear.extend(rgb),
        }
        if has_alpha {
            linear.push(a as f32 / 255.0);
        }
    }
    let layout = if has_alpha {
        PixelLayout::RgbaLinearF32
    } else {
        PixelLayout::RgbLinearF32
    };
    LossyConfig::new(distance)
        .encode_request(width, height, layout)
        .with_color_encoding(encoding)
        .encode(
            &linear
                .iter()
                .flat_map(|v| v.to_ne_bytes())
                .collect::<Vec<u8>>(),
        )
        .map_err(|e| format!("Failed to encode lossy JXL: {}", e))
}

/// Inserts an ICC profile into a baseline JPEG as APP2 "ICC_PROFILE"
/// segments (after SOI and a JFIF APP0), as image's encoder wrote it.
pub fn with_icc_profile(jpeg: &[u8], icc: &[u8]) -> Vec<u8> {
    const MAX_CHUNK: usize = 65_519;
    if icc.is_empty() || jpeg.len() < 4 || jpeg[..2] != [0xFF, 0xD8] {
        return jpeg.to_vec();
    }
    let mut at = 2;
    if jpeg[2..4] == [0xFF, 0xE0] && jpeg.len() >= 6 {
        at = 4 + u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize;
    }
    let chunks: Vec<&[u8]> = icc.chunks(MAX_CHUNK).collect();
    let mut out = Vec::with_capacity(jpeg.len() + icc.len() + 18 * chunks.len());
    out.extend_from_slice(&jpeg[..at]);
    for (index, chunk) in chunks.iter().enumerate() {
        out.extend_from_slice(&[0xFF, 0xE2]);
        out.extend_from_slice(&((chunk.len() + 16) as u16).to_be_bytes());
        out.extend_from_slice(b"ICC_PROFILE\0");
        out.push(index as u8 + 1);
        out.push(chunks.len() as u8);
        out.extend_from_slice(chunk);
    }
    out.extend_from_slice(&jpeg[at..]);
    out
}

#[cfg(test)]
mod directory_tests {
    use super::*;

    fn settings(
        destination: Option<&str>,
        subfolder: Option<&str>,
        preserve: bool,
    ) -> ExportSettings {
        serde_json::from_value(serde_json::json!({
            "jpegQuality": 90, "resize": null, "keepMetadata": true, "stripGps": false,
            "filenameTemplate": null, "watermark": null, "preserveFolders": preserve,
            "destinationType": destination, "subfolder": subfolder,
        }))
        .unwrap()
    }

    #[test]
    fn subfolder_applies_to_every_destination() {
        let source = Path::new("/lib/2026/day/a.raf");
        let out = Path::new("/out");
        let roots = ["/lib".to_string()];
        let naming = rawtonic_naming::Context::new("a.raf", 1);
        let dir = |s: ExportSettings| export_directory(source, out, &s, &roots, &naming).unwrap();
        assert_eq!(dir(settings(None, None, false)), Path::new("/out"));
        assert_eq!(
            dir(settings(None, Some(" Web "), false)),
            Path::new("/out/Web")
        );
        assert_eq!(
            dir(settings(None, Some("/Web/small"), false)),
            Path::new("/out/Web/small")
        );
        assert_eq!(
            dir(settings(Some("originalFolder"), Some("Exports"), false)),
            Path::new("/lib/2026/day/Exports")
        );
        // Folders below the library root are kept inside the subfolder.
        assert_eq!(
            dir(settings(None, Some("Web"), true)),
            Path::new("/out/Web/2026/day")
        );
        // Beside the original, the folder structure already is the original's.
        assert_eq!(
            dir(settings(Some("originalFolder"), None, true)),
            Path::new("/lib/2026/day")
        );
    }

    #[test]
    fn subfolder_cannot_leave_the_destination() {
        let roots: [String; 0] = [];
        for sub in ["..", "Web/../../etc", "a/.."] {
            let result = export_directory(
                Path::new("/lib/a.raf"),
                Path::new("/out"),
                &settings(None, Some(sub), false),
                &roots,
                &rawtonic_naming::Context::new("a.raf", 1),
            );
            assert!(result.is_err(), "{sub}");
        }
    }
}

#[cfg(test)]
mod super_resolution_tests {
    use super::*;

    fn settings(super_resolution: bool) -> ExportSettings {
        let mut settings: ExportSettings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 90, "keepMetadata": true, "stripGps": false,
            "filenameTemplate": null, "watermark": null, "resize": null,
        }))
        .unwrap();
        settings.super_resolution = super_resolution;
        settings
    }

    /// Nearest-neighbour 2×, or a wrong size when `wrong`.
    struct Doubler {
        wrong: bool,
    }

    impl Enlarger for Doubler {
        fn enlarge_2x(
            &self,
            image: DynamicImage,
            _quality: SuperResolutionQuality,
            cancelled: &dyn Fn() -> Result<(), String>,
        ) -> Result<DynamicImage, String> {
            cancelled()?;
            let (w, h) = image.dimensions();
            let w = if self.wrong { w } else { 2 * w };
            Ok(image.resize_exact(w, 2 * h, image::imageops::FilterType::Nearest))
        }
    }

    fn photo() -> DynamicImage {
        DynamicImage::ImageRgb16(image::ImageBuffer::from_pixel(
            30,
            20,
            image::Rgb([1000u16, 2000, 3000]),
        ))
    }

    #[test]
    fn older_settings_and_recipes_export_at_the_photos_size() {
        let settings = settings(false);
        assert!(!settings.super_resolution);
        let out = enlarge_for_export(photo(), &settings, Some(&Doubler { wrong: false }), &|| {
            Ok(())
        })
        .unwrap();
        assert_eq!(out.dimensions(), (30, 20));
        assert_eq!(compute_export_output_size(30, 20, &settings), (30, 20));
    }

    #[test]
    fn super_resolution_doubles_before_the_resize() {
        let mut settings = settings(true);
        let out = enlarge_for_export(photo(), &settings, Some(&Doubler { wrong: false }), &|| {
            Ok(())
        })
        .unwrap();
        assert_eq!(out.dimensions(), (60, 40));
        assert!(matches!(out, DynamicImage::ImageRgb16(_)));
        assert_eq!(compute_export_output_size(30, 20, &settings), (60, 40));
        // A long-edge resize applies to the enlarged photo.
        settings.resize = Some(ResizeOptions {
            mode: ResizeMode::LongEdge,
            value: 50.0,
            dont_enlarge: true,
            second_value: 0.0,
        });
        assert_eq!(compute_export_output_size(30, 20, &settings), (50, 33));
    }

    #[test]
    fn super_resolution_without_its_model_or_with_a_wrong_result_fails() {
        let settings = settings(true);
        let missing = enlarge_for_export(photo(), &settings, None, &|| Ok(())).unwrap_err();
        assert!(missing.contains("not installed"), "{missing}");
        let wrong = enlarge_for_export(photo(), &settings, Some(&Doubler { wrong: true }), &|| {
            Ok(())
        })
        .unwrap_err();
        assert!(wrong.contains("instead of 60 × 40"), "{wrong}");
        let cancelled =
            enlarge_for_export(photo(), &settings, Some(&Doubler { wrong: false }), &|| {
                Err("Export cancelled".to_string())
            })
            .unwrap_err();
        assert_eq!(cancelled, "Export cancelled");
    }

    #[test]
    fn super_resolution_is_noted_after_the_software_name() {
        use crate::exif_processing::{ExportMetadata, SOFTWARE, SUPER_RESOLUTION_NOTE};
        let tool = format!("{SOFTWARE} ({SUPER_RESOLUTION_NOTE})");
        // With the source's metadata stripped there is still the note.
        let only = ExportMetadata::software_note_only(SUPER_RESOLUTION_NOTE).unwrap();
        assert!(!only.generated);
        let xmp = only.xmp.unwrap();
        assert!(
            xmp.contains(&format!("xmp:CreatorTool=\"{tool}\"")),
            "{xmp}"
        );
        assert!(!xmp.contains("DigitalSourceType"), "{xmp}");
        // On top of an export's own packet the note replaces the plain name
        // and leaves an AI marking of generated areas as it was.
        let marked = ExportMetadata::marking_only()
            .unwrap()
            .with_software_note(SUPER_RESOLUTION_NOTE);
        assert!(marked.generated);
        let xmp = marked.xmp.unwrap();
        assert!(
            xmp.contains(&format!("xmp:CreatorTool=\"{tool}\"")),
            "{xmp}"
        );
        assert!(xmp.contains("DigitalSourceType"), "{xmp}");
    }

    /// Records the quality each enlargement was asked for.
    struct Recorder(std::sync::Mutex<Vec<SuperResolutionQuality>>);

    impl Enlarger for Recorder {
        fn enlarge_2x(
            &self,
            image: DynamicImage,
            quality: SuperResolutionQuality,
            _cancelled: &dyn Fn() -> Result<(), String>,
        ) -> Result<DynamicImage, String> {
            self.0.lock().unwrap().push(quality);
            let (w, h) = image.dimensions();
            Ok(image.resize_exact(2 * w, 2 * h, image::imageops::FilterType::Nearest))
        }
    }

    #[test]
    fn the_recipes_quality_reaches_the_enlarger_and_full_is_not_written() {
        use crate::existing_files::settings_for_hash;
        let mut settings = settings(true);
        let before = settings_for_hash(&settings);
        // Recipes saved before the choice: Full, and the same hash as before.
        assert_eq!(
            settings.super_resolution_quality,
            SuperResolutionQuality::Full
        );
        assert!(before.get("superResolutionQuality").is_none());
        let recorder = Recorder(std::sync::Mutex::new(Vec::new()));
        enlarge_for_export(photo(), &settings, Some(&recorder), &|| Ok(())).unwrap();
        let fast: ExportSettings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 90, "keepMetadata": true, "stripGps": false,
            "filenameTemplate": null, "watermark": null, "resize": null,
            "superResolution": true, "superResolutionQuality": "fast",
        }))
        .unwrap();
        enlarge_for_export(photo(), &fast, Some(&recorder), &|| Ok(())).unwrap();
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [SuperResolutionQuality::Full, SuperResolutionQuality::Fast]
        );
        // Fast is part of the settings an export record compares.
        assert_ne!(settings_for_hash(&fast), before);
        settings.super_resolution_quality = SuperResolutionQuality::Fast;
        assert_eq!(settings_for_hash(&settings), settings_for_hash(&fast));
    }

    #[test]
    fn mask_layer_images_get_the_main_files_size() {
        // Separate mask files, no resize: each layer's image and its alpha
        // are fitted to the same enlarged geometry as the main file.
        let mut settings = settings(true);
        settings.export_masks = true;
        let enlarger = Doubler { wrong: false };
        let (main, main_geometry) =
            finish_rendered_export(photo(), &settings, Some(&enlarger), &|| Ok(())).unwrap();
        let (layer, layer_geometry) =
            finish_rendered_export(photo(), &settings, Some(&enlarger), &|| Ok(())).unwrap();
        assert_eq!(main.dimensions(), (60, 40));
        assert_eq!(layer.dimensions(), main.dimensions());
        assert_eq!((layer_geometry.photo_w, layer_geometry.photo_h), (60, 40));
        assert_eq!(
            (main_geometry.canvas_w, main_geometry.canvas_h),
            (layer_geometry.canvas_w, layer_geometry.canvas_h)
        );
    }

    #[test]
    fn super_resolution_alone_does_not_mark_generated_content() {
        let plain = serde_json::json!({});
        assert!(!export_marks_generated(&plain, &settings(true)));
        assert!(!export_marks_generated(&plain, &settings(false)));
    }
}

#[cfg(test)]
fn export_settings(resize: Option<ResizeOptions>) -> ExportSettings {
    let mut settings: ExportSettings = serde_json::from_value(serde_json::json!({
        "jpegQuality": 90, "keepMetadata": true, "stripGps": false,
        "filenameTemplate": null, "watermark": null,
    }))
    .unwrap();
    settings.resize = resize;
    settings
}

#[cfg(test)]
mod resize_tests {
    use super::*;

    fn fit(mode: ResizeMode, value: f64, dont_enlarge: bool, w: u32, h: u32) -> (u32, u32) {
        calculate_resize_target(
            w,
            h,
            &ResizeOptions {
                mode,
                value,
                dont_enlarge,
                second_value: 0.0,
            },
        )
    }

    #[test]
    fn every_mode_resolves_odd_aspect_ratios() {
        // Explicit expected sizes, including the reported Fast (Web) source.
        let cases = [
            (
                (6000, 3376),
                [
                    (2048, 1152),
                    (3640, 2048),
                    (2048, 1152),
                    (3640, 2048),
                    (1919, 1080),
                    (1885, 1060),
                    (1998, 1124),
                ],
            ),
            (
                (6000, 4000),
                [
                    (2048, 1365),
                    (3072, 2048),
                    (2048, 1365),
                    (3072, 2048),
                    (1620, 1080),
                    (1732, 1154),
                    (1998, 1332),
                ],
            ),
            (
                (4000, 6000),
                [
                    (1365, 2048),
                    (2048, 3072),
                    (2048, 3072),
                    (1365, 2048),
                    (1080, 1620),
                    (1154, 1732),
                    (1332, 1998),
                ],
            ),
            (
                (5472, 3648),
                [
                    (2048, 1365),
                    (3072, 2048),
                    (2048, 1365),
                    (3072, 2048),
                    (1620, 1080),
                    (1732, 1154),
                    (1822, 1215),
                ],
            ),
        ];
        for ((w, h), expected_sizes) in cases {
            let modes = [
                ResizeMode::LongEdge,
                ResizeMode::ShortEdge,
                ResizeMode::Width,
                ResizeMode::Height,
                ResizeMode::Dimensions,
                ResizeMode::Megapixels,
                ResizeMode::Percentage,
            ];
            for (mode, expected) in modes.into_iter().zip(expected_sizes) {
                let value = match mode {
                    ResizeMode::Dimensions => 1920.0,
                    ResizeMode::Megapixels => 2.0,
                    ResizeMode::Percentage => 33.3,
                    _ => 2048.0,
                };
                let opts = ResizeOptions {
                    mode: mode.clone(),
                    value,
                    second_value: 1080.0,
                    dont_enlarge: true,
                };
                assert_eq!(
                    calculate_resize_target(w, h, &opts),
                    expected,
                    "{w}x{h} {mode:?}"
                );
            }
        }
    }

    #[test]
    fn web_export_uses_the_exact_width_without_fitting_it_again() {
        let settings = export_settings(Some(ResizeOptions {
            mode: ResizeMode::Width,
            value: 2048.0,
            second_value: 0.0,
            dont_enlarge: true,
        }));
        let (output, _) =
            apply_export_geometry(DynamicImage::new_luma8(6000, 3376), &settings).unwrap();
        assert_eq!(output.dimensions(), (2048, 1152));
    }

    #[test]
    fn non_resized_export_keeps_every_pixel_and_encoded_byte() {
        let image = DynamicImage::ImageRgb8(image::RgbImage::from_fn(91, 57, |x, y| {
            image::Rgb([(x * 17) as u8, (y * 29) as u8, (x + y * 3) as u8])
        }));
        let (output, _) = apply_export_geometry(image.clone(), &export_settings(None)).unwrap();
        assert_eq!(output.as_bytes(), image.as_bytes());
        for format in ["png", "jpg", "tiff"] {
            let encode = |image: &DynamicImage| {
                encode_image_to_bytes(
                    image,
                    format,
                    90,
                    TiffBitDepth::Sixteen,
                    OutputColorSpace::default(),
                    None,
                )
                .unwrap()
            };
            assert_eq!(encode(&output), encode(&image), "{format}");
        }
    }

    #[test]
    fn edge_modes_fit_the_named_side() {
        assert_eq!(
            fit(ResizeMode::LongEdge, 3000.0, true, 6000, 4000),
            (3000, 2000)
        );
        assert_eq!(
            fit(ResizeMode::LongEdge, 3000.0, true, 4000, 6000),
            (2000, 3000)
        );
        assert_eq!(
            fit(ResizeMode::ShortEdge, 1000.0, true, 6000, 4000),
            (1500, 1000)
        );
        assert_eq!(
            fit(ResizeMode::Width, 1200.0, true, 6000, 4000),
            (1200, 800)
        );
        assert_eq!(
            fit(ResizeMode::Height, 1200.0, true, 6000, 4000),
            (1800, 1200)
        );
        // Smaller photographs stay unless enlarging is allowed.
        assert_eq!(
            fit(ResizeMode::LongEdge, 8000.0, true, 6000, 4000),
            (6000, 4000)
        );
        assert_eq!(
            fit(ResizeMode::LongEdge, 8000.0, false, 6000, 4000),
            (8000, 5333)
        );
    }

    #[test]
    fn dimensions_fit_a_box_turned_to_the_photo() {
        let boxed = |value, second_value, dont_enlarge, w, h| {
            calculate_resize_target(
                w,
                h,
                &ResizeOptions {
                    mode: ResizeMode::Dimensions,
                    value,
                    second_value,
                    dont_enlarge,
                },
            )
        };
        // Landscape and portrait in the same 1920 x 1080 box.
        assert_eq!(boxed(1920.0, 1080.0, true, 6000, 4000), (1620, 1080));
        assert_eq!(boxed(1920.0, 1080.0, true, 4000, 6000), (1080, 1620));
        // A panorama is limited by its long side; the order of the sides does not matter.
        assert_eq!(boxed(1080.0, 1920.0, true, 9000, 3000), (1920, 640));
        assert_eq!(boxed(1920.0, 1080.0, true, 1000, 800), (1000, 800));
        assert_eq!(boxed(1920.0, 1080.0, false, 1000, 800), (1350, 1080));
        assert_eq!(boxed(1920.0, 0.0, true, 6000, 4000), (6000, 4000));
    }

    #[test]
    fn megapixels_never_exceed_the_budget() {
        let (w, h) = fit(ResizeMode::Megapixels, 2.0, true, 6000, 4000);
        assert!(w as u64 * h as u64 <= 2_000_000, "{w}x{h}");
        assert_eq!((w, h), (1732, 1154));
        // Aspect ratio is kept within a pixel.
        assert!((w as f64 / h as f64 - 1.5).abs() < 0.002);
        assert_eq!(
            fit(ResizeMode::Megapixels, 30.0, true, 6000, 4000),
            (6000, 4000)
        );
        let (w, h) = fit(ResizeMode::Megapixels, 96.0, false, 6000, 4000);
        assert!(w as u64 * h as u64 <= 96_000_000 && (w, h) == (12000, 8000));
    }

    #[test]
    fn percentage_scales_both_sides() {
        assert_eq!(
            fit(ResizeMode::Percentage, 50.0, true, 6000, 4001),
            (3000, 2001)
        );
        assert_eq!(
            fit(ResizeMode::Percentage, 150.0, true, 600, 400),
            (600, 400)
        );
        assert_eq!(
            fit(ResizeMode::Percentage, 150.0, false, 600, 400),
            (900, 600)
        );
        assert_eq!(fit(ResizeMode::Percentage, 0.001, true, 600, 400), (1, 1));
    }

    #[test]
    fn invalid_values_leave_the_size_alone() {
        for value in [0.0, -5.0, f64::NAN, f64::INFINITY] {
            assert_eq!(fit(ResizeMode::LongEdge, value, true, 600, 400), (600, 400));
            assert_eq!(
                fit(ResizeMode::Megapixels, value, false, 600, 400),
                (600, 400)
            );
        }
    }

    #[test]
    fn resize_settings_read_whole_and_fractional_values() {
        let old: ResizeOptions =
            serde_json::from_str(r#"{"mode":"longEdge","value":3000,"dontEnlarge":true}"#).unwrap();
        assert_eq!(old.value, 3000.0);
        let mp: ResizeOptions =
            serde_json::from_str(r#"{"mode":"megapixels","value":2.5,"dontEnlarge":false}"#)
                .unwrap();
        assert!(matches!(mp.mode, ResizeMode::Megapixels));
        let pc: ResizeOptions =
            serde_json::from_str(r#"{"mode":"percentage","value":50,"dontEnlarge":true}"#).unwrap();
        assert!(matches!(pc.mode, ResizeMode::Percentage));
    }
}

#[cfg(test)]
mod encoding_memory_tests {
    use super::*;

    #[test]
    fn borrowed_jpeg_encoding_matches_previous_rgb_conversion_byte_for_byte() {
        // Odd sizes exercise partial JPEG blocks; transparent pixels must retain
        // their RGB values exactly as they did when alpha was discarded first.
        let rgba = image::RgbaImage::from_fn(19, 13, |x, y| {
            image::Rgba([
                ((x * 37 + y * 17) % 256) as u8,
                ((x * 11 + y * 41) % 256) as u8,
                ((x * 73 + y * 3) % 256) as u8,
                ((x * 29 + y * 7) % 256) as u8,
            ])
        });
        let rgba = DynamicImage::ImageRgba8(rgba);
        let variants = [
            rgba.clone(),
            DynamicImage::ImageRgb8(rgba.to_rgb8()),
            DynamicImage::ImageRgb16(rgba.to_rgb16()),
            DynamicImage::ImageLuma8(rgba.to_luma8()),
        ];
        for source in &variants {
            for quality in [1, 75, 100] {
                let rgb = DynamicImage::ImageRgb8(source.to_rgb8());
                let previous = encode_image_to_bytes(
                    &rgb,
                    "jpeg",
                    quality,
                    TiffBitDepth::Sixteen,
                    OutputColorSpace::Srgb,
                    None,
                )
                .unwrap();
                let encoded = encode_image_to_bytes(
                    source,
                    "jpeg",
                    quality,
                    TiffBitDepth::Sixteen,
                    OutputColorSpace::Srgb,
                    None,
                )
                .unwrap();
                assert_eq!(
                    encoded,
                    previous,
                    "{:?}, quality {}",
                    source.color(),
                    quality
                );
                // sRGB profile embedded, file decodes at its size.
                let icc = crate::icc_profile::srgb();
                assert!(
                    encoded
                        .windows(icc.len().min(64))
                        .any(|w| w == &icc[..icc.len().min(64)])
                );
                assert!(encoded.windows(12).any(|w| w == b"ICC_PROFILE\0"));
                let decoded = image::load_from_memory(&encoded).unwrap();
                assert_eq!((decoded.width(), decoded.height()), (19, 13));
                if quality == 100 {
                    let want = rgb.to_rgb8();
                    let got = decoded.to_rgb8();
                    let worst = want
                        .as_raw()
                        .iter()
                        .zip(got.as_raw())
                        .map(|(a, b)| (*a as i32 - *b as i32).abs())
                        .max()
                        .unwrap();
                    assert!(worst <= 24, "worst {worst}");
                }
            }
        }
    }

    #[test]
    fn alpha_is_dropped_in_place_exactly_like_rgb_conversion() {
        let rgba16 = ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_fn(13, 7, |x, y| {
            image::Rgba([
                (x * 5003) as u16,
                (y * 9001) as u16,
                (x ^ y) as u16,
                (x * y) as u16,
            ])
        });
        let rgba16 = DynamicImage::ImageRgba16(rgba16);
        let rgba8 = DynamicImage::ImageRgba8(rgba16.to_rgba8());
        for (source, expected) in [
            (rgba16.clone(), DynamicImage::ImageRgb16(rgba16.to_rgb16())),
            (rgba8.clone(), DynamicImage::ImageRgb8(rgba8.to_rgb8())),
        ] {
            let compacted = drop_alpha_in_place(source);
            assert_eq!(compacted.color(), expected.color());
            assert_eq!(compacted.dimensions(), expected.dimensions());
            assert_eq!(compacted.as_bytes(), expected.as_bytes());
        }
        let luma = DynamicImage::ImageLuma8(rgba8.to_luma8());
        assert_eq!(
            drop_alpha_in_place(luma.clone()).as_bytes(),
            luma.as_bytes()
        );
    }

    #[test]
    fn borrowed_png_and_tiff_encoding_preserves_depth_and_pixels() {
        let rgb = DynamicImage::ImageRgb16(ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_fn(
            7,
            5,
            |x, y| image::Rgb([(x * 771 + y * 31) as u16, (y * 1201) as u16, 65535]),
        ));
        for source in [rgb.clone(), DynamicImage::ImageRgb8(rgb.to_rgb8())] {
            for (format, depth) in [
                ("png", TiffBitDepth::Sixteen),
                ("tiff", TiffBitDepth::Sixteen),
                ("tiff", TiffBitDepth::Eight),
            ] {
                let expected = match (format, depth) {
                    ("tiff", TiffBitDepth::Sixteen) => DynamicImage::ImageRgb16(source.to_rgb16()),
                    ("tiff", TiffBitDepth::Eight) => DynamicImage::ImageRgb8(source.to_rgb8()),
                    _ => source.clone(),
                };
                let encoded = encode_image_to_bytes(
                    &source,
                    format,
                    100,
                    depth,
                    OutputColorSpace::Srgb,
                    None,
                )
                .unwrap();
                let decoded = image::load_from_memory(&encoded).unwrap();
                assert_eq!(decoded.color(), expected.color());
                assert_eq!(decoded.as_bytes(), expected.as_bytes());
            }
        }
    }

    fn wide_test_image() -> DynamicImage {
        // Saturated primaries and secondaries of the output space, greys and
        // a ramp: a P3 or ProPhoto green is far outside sRGB.
        let mut img = image::RgbImage::new(64, 64);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let v = (x * 4) as u8;
            *p = image::Rgb(match y / 8 {
                0 => [255, 0, 0],
                1 => [0, 255, 0],
                2 => [0, 0, 255],
                3 => [0, 255, 255],
                4 => [255, 0, 255],
                5 => [v, v, v],
                6 => [v, 255 - v, 40],
                _ => [200, 120, 30],
            });
        }
        DynamicImage::ImageRgb8(img)
    }

    fn decode_jxl(bytes: &[u8]) -> Vec<f32> {
        let image = jxl_oxide::JxlImage::read_with_defaults(Cursor::new(bytes)).unwrap();
        let render = image.render_frame(0).unwrap();
        render.image_all_channels().buf().to_vec()
    }

    #[test]
    fn jxl_exports_alpha_only_when_a_pixel_is_transparent() {
        let mut settings = export_settings(None);
        for space in [OutputColorSpace::Srgb, OutputColorSpace::DisplayP3] {
            settings.color_space = space;
            for quality in [90, 100] {
                settings.jpeg_quality = quality;
                for alpha in [255, 127] {
                    let mut rgba = wide_test_image().to_rgba8();
                    rgba.get_pixel_mut(32, 32).0[3] = alpha;
                    let source = DynamicImage::ImageRgba8(rgba);
                    let borrowed = encode_image_to_bytes(
                        &source,
                        "jxl",
                        quality,
                        TiffBitDepth::Eight,
                        space,
                        None,
                    )
                    .unwrap();
                    let owned =
                        encode_with_metadata(source.clone(), "jxl", &settings, None).unwrap();
                    assert_eq!(borrowed, owned);
                    let decoder =
                        jxl_oxide::integration::JxlDecoder::new(Cursor::new(owned)).unwrap();
                    let decoded = DynamicImage::from_decoder(decoder).unwrap();
                    let case = format!("{space:?}, quality {quality}, alpha {alpha}");
                    assert_eq!(
                        decoded.color().channel_count(),
                        if alpha == 255 { 3 } else { 4 },
                        "{case}"
                    );
                    if quality == 100 {
                        assert_eq!(decoded.to_rgba8(), source.to_rgba8(), "{case}");
                    }
                    assert_eq!(decoded.to_rgba8().get_pixel(32, 32).0[3], alpha, "{case}");
                }
            }
        }
    }

    /// Multi-group encoding must also decode, not just the single-group
    /// colour swatches. Run with --ignored on native QA hosts.
    #[test]
    #[ignore = "36 MP encoder regression; requires the independent djxl executable"]
    fn lossless_jxl_36mp_export_preserves_every_sample() {
        let mut state = 123456789u32;
        let original = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(7360, 4912, |x, y| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let noise = (state & 15) as u8;
            image::Rgba([
                ((x * 255 / 7360) as u8).saturating_add(noise),
                ((y * 255 / 4912) as u8).saturating_add(noise),
                (((x + y) * 255 / 12272) as u8).saturating_add(noise),
                255,
            ])
        }));
        let mut settings = export_settings(None);
        settings.jpeg_quality = 100;
        let bytes = encode_with_metadata(original.clone(), "jxl", &settings, None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("export.jxl");
        crate::output::write_new_output(&source, bytes).unwrap();
        // An independent decoder: libjxl's.
        let decoded = std::process::Command::new("djxl")
            .arg(&source)
            .args(["-", "--output_format", "ppm"])
            .output()
            .expect("native QA requires libjxl's djxl decoder");
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        let decoded = image::load_from_memory(&decoded.stdout).unwrap();
        assert_eq!(decoded.to_rgb8(), original.to_rgb8());
    }

    #[test]
    fn lossless_jxl_export_preserves_every_rgb_sample() {
        let rgb = wide_test_image();
        let rgba = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(64, 64, |x, y| {
            image::Rgba([x as u8 * 4, y as u8 * 4, 90, (x + y) as u8 * 2])
        }));
        for original in [rgb, rgba] {
            let bytes = encode_image_to_bytes(
                &original,
                "jxl",
                100,
                TiffBitDepth::Eight,
                OutputColorSpace::Srgb,
                None,
            )
            .unwrap();
            let decoder = jxl_oxide::integration::JxlDecoder::new(Cursor::new(bytes)).unwrap();
            let decoded = DynamicImage::from_decoder(decoder).unwrap();
            assert_eq!(decoded.to_rgba8(), original.to_rgba8());
        }
    }

    /// Every size class of the image header zune's frame is spliced behind
    /// (9-, 13-, 18- and 30-bit sides), with and without alpha, in every
    /// space: identical samples and the space's colour encoding, as the
    /// lossy export declares it.
    #[test]
    fn lossless_jxl_keeps_samples_and_space_at_every_header_size() {
        let colour = |bytes: &[u8]| {
            let image = jxl_oxide::JxlImage::read_with_defaults(Cursor::new(bytes)).unwrap();
            format!("{:?}", image.image_header().metadata.colour_encoding)
        };
        let small = wide_test_image();
        let mut state = 99u32;
        let mut noise = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        };
        for space in [
            OutputColorSpace::Srgb,
            OutputColorSpace::DisplayP3,
            OutputColorSpace::AdobeRgb,
            OutputColorSpace::ProPhoto,
        ] {
            let declared = colour(
                &encode_image_to_bytes(&small, "jxl", 90, TiffBitDepth::Eight, space, None)
                    .unwrap(),
            );
            for (width, height) in [(513, 300), (300, 513), (8193, 2), (2, 262_145), (3, 1)] {
                for alpha in [false, true] {
                    let original = if alpha {
                        DynamicImage::ImageRgba8(image::RgbaImage::from_fn(
                            width,
                            height,
                            |_, _| image::Rgba([noise(), noise(), noise(), noise()]),
                        ))
                    } else {
                        DynamicImage::ImageRgb8(image::RgbImage::from_fn(width, height, |_, _| {
                            image::Rgb([noise(), noise(), noise()])
                        }))
                    };
                    let bytes = encode_image_to_bytes(
                        &original,
                        "jxl",
                        100,
                        TiffBitDepth::Eight,
                        space,
                        None,
                    )
                    .unwrap();
                    let case = format!("{space:?} {width}x{height} alpha {alpha}");
                    assert_eq!(colour(&bytes), declared, "{case}");
                    let decoder =
                        jxl_oxide::integration::JxlDecoder::new(Cursor::new(bytes)).unwrap();
                    let decoded = DynamicImage::from_decoder(decoder).unwrap();
                    assert_eq!(decoded.to_rgba8(), original.to_rgba8(), "{case}");
                }
            }
        }
    }

    #[test]
    fn wide_jpeg_xl_decodes_to_the_colours_of_its_space() {
        let image = wide_test_image();
        let source = image.to_rgb8();
        for space in [
            OutputColorSpace::DisplayP3,
            OutputColorSpace::AdobeRgb,
            OutputColorSpace::ProPhoto,
        ] {
            for (quality, tolerance) in [(100, 0.5 / 255.0), (95, 0.03)] {
                let bytes =
                    encode_image_to_bytes(&image, "jxl", quality, TiffBitDepth::Eight, space, None)
                        .unwrap();
                if let Ok(dir) = std::env::var("RAWTONIC_WIDE_JXL_DUMP") {
                    std::fs::write(format!("{dir}/{space:?}_{quality}.jxl"), &bytes).unwrap();
                }
                let decoded = decode_jxl(&bytes);
                assert_eq!(decoded.len(), source.as_raw().len(), "{space:?}");
                // jxl-oxide gamut-maps the lossy (XYB) images it renders, so
                // colour is judged on lossless files and lossy ones on the
                // greys; libjxl's djxl decodes the lossy files' saturated
                // rows to their values, mean error 0.005-0.016 (checked
                // 2026-10-09 with RAWTONIC_WIDE_JXL_DUMP).
                let in_srgb = |row: usize| quality == 100 || (40..48).contains(&row);
                let errors: Vec<f32> = decoded
                    .iter()
                    .zip(source.as_raw())
                    .enumerate()
                    .filter(|(i, _)| in_srgb(i / (64 * 3)))
                    .map(|(_, (d, s))| (d - *s as f32 / 255.0).abs())
                    .collect();
                let mean = errors.iter().sum::<f32>() / errors.len() as f32;
                assert!(
                    mean < tolerance,
                    "{space:?} quality {quality}: mean error {mean}"
                );
            }
        }
    }

    #[test]
    fn wide_exports_carry_their_profile() {
        let image = wide_test_image();
        for space in [
            OutputColorSpace::DisplayP3,
            OutputColorSpace::AdobeRgb,
            OutputColorSpace::ProPhoto,
        ] {
            let icc = crate::icc_profile::for_space(space);
            for format in ["jpg", "png", "tiff", "webp"] {
                let bytes =
                    encode_image_to_bytes(&image, format, 90, TiffBitDepth::Sixteen, space, None)
                        .unwrap();
                // PNG compresses its profile; JPEG splits nothing this small.
                let embedded = if format == "png" {
                    use image::ImageDecoder;
                    image::codecs::png::PngDecoder::new(Cursor::new(&bytes))
                        .unwrap()
                        .icc_profile()
                        .unwrap()
                        .unwrap()
                } else {
                    bytes.clone()
                };
                assert!(
                    embedded.windows(icc.len()).any(|w| w == icc),
                    "{format} {space:?} lacks its profile"
                );
            }
            let avif = encode_image_to_bytes(&image, "avif", 90, TiffBitDepth::Eight, space, None)
                .unwrap();
            assert!(avif.windows(icc.len()).any(|w| w == icc), "avif {space:?}");
        }
    }
}

#[cfg(test)]
mod encoding_input_tests {
    use super::*;

    #[test]
    fn colours_that_are_not_hex_digits_are_refused() {
        assert_eq!(parse_hex_color("#1a2B3c"), Some([0x1a, 0x2b, 0x3c]));
        assert_eq!(parse_hex_color("fa0"), Some([0xff, 0xaa, 0x00]));
        assert_eq!(parse_hex_color("#11223380"), Some([0x11, 0x22, 0x33]));
        // Six or eight bytes, not six characters: no panic.
        assert_eq!(parse_hex_color("#\u{20ac}abc"), None);
        assert_eq!(parse_hex_color("ab\u{e9}cdef"), None);
        assert_eq!(parse_hex_color("#12345g"), None);
    }

    #[test]
    fn a_webp_larger_than_libwebp_takes_is_an_error() {
        let image = DynamicImage::new_rgb8(16384, 1);
        let encoded = encode_image_to_bytes(
            &image,
            "webp",
            90,
            TiffBitDepth::default(),
            OutputColorSpace::Srgb,
            None,
        );
        assert!(encoded.is_err());
    }

    #[test]
    fn contact_retention_is_opt_in_and_keeps_rights_and_pixels() {
        let catalog = || {
            Some(rawtonic_metadata::Metadata {
                creator: "Creator".into(),
                copyright: "Copyright".into(),
                iptc: [
                    ("creatorEmail".into(), "photo@example.invalid".into()),
                    ("creatorAddress".into(), "Private address".into()),
                    ("usageTerms".into(), "Licensed use".into()),
                ]
                .into(),
                ..Default::default()
            })
        };
        let mut pixels = None;
        for keep in [None, Some(false), Some(true)] {
            let mut value = serde_json::json!({
                "jpegQuality": 85, "keepMetadata": false, "stripGps": false,
            });
            if let Some(keep) = keep {
                value["keepCreatorContact"] = serde_json::json!(keep);
            }
            let settings: ExportSettings = serde_json::from_value(value).unwrap();
            let written = Arc::new(std::sync::Mutex::new(None));
            let write = {
                let written = written.clone();
                move |_: &Path, _: &str, encoded: EncodedExport| {
                    *written.lock().unwrap() = Some(encoded.into_bytes()?);
                    Ok(())
                }
            };
            let output = ExportOutput {
                path: Path::new("/nowhere/photo.png"),
                format: "png",
                exif_sidecar: &|| panic!("catalog rights must avoid reading source metadata"),
                catalog: &catalog,
                write: &write,
                enlarger: None,
                provenance: None,
                source_generated: false,
                original: None,
            };
            save_export_image(
                DynamicImage::new_rgb8(4, 4),
                "/nowhere/source.jpg",
                &settings,
                true,
                &output,
            )
            .unwrap();
            let bytes = written.lock().unwrap().take().unwrap();
            // The XMP packet remains plaintext in PNG's iTXt chunk.
            let text = String::from_utf8_lossy(&bytes);
            assert!(
                text.contains("Creator")
                    && text.contains("Copyright")
                    && text.contains("Licensed use")
            );
            assert!(text.contains(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI));
            assert_eq!(
                text.contains("photo@example.invalid"),
                keep.unwrap_or(false)
            );
            assert_eq!(text.contains("Private address"), keep.unwrap_or(false));
            let decoded = image::load_from_memory(&bytes).unwrap().into_rgb8();
            if let Some(expected) = &pixels {
                assert_eq!(&decoded, expected);
            } else {
                pixels = Some(decoded);
            }
        }
    }

    /// `ExportOutput::format` names the format of a path without extension,
    /// for the encoder as for the render.
    #[test]
    fn an_output_without_extension_is_encoded_in_its_format() {
        let settings: ExportSettings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 85, "keepMetadata": false, "stripGps": false,
        }))
        .unwrap();
        let written = Arc::new(std::sync::Mutex::new(None));
        let write = {
            let written = written.clone();
            move |_: &Path, extension: &str, encoded: EncodedExport| {
                *written.lock().unwrap() = Some((extension.to_string(), encoded.into_bytes()?));
                Ok(())
            }
        };
        let output = ExportOutput {
            path: Path::new("/nowhere/photo"),
            format: "png",
            exif_sidecar: &|| None,
            catalog: &|| None,
            write: &write,
            enlarger: None,
            provenance: None,
            source_generated: false,
            original: None,
        };
        save_export_image(
            DynamicImage::new_rgb8(4, 4),
            "/nowhere/photo.jpg",
            &settings,
            false,
            &output,
        )
        .unwrap();
        let (extension, bytes) = written.lock().unwrap().take().unwrap();
        assert_eq!(extension, "png");
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::Png
        );
    }

    /// The manifest of a re-export of a marked Edit With render carries the
    /// generated action although the recipe fills nothing, once.
    #[test]
    fn the_manifest_of_a_generated_source_names_the_generated_content() {
        let settings: ExportSettings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 85, "keepMetadata": false, "stripGps": false,
        }))
        .unwrap();
        let plan = |adjustments: &Value, source_generated: bool| {
            provenance_plan(
                "/p/x.jpg",
                adjustments,
                &settings,
                &|| None,
                &|| None,
                crate::c2pa::OutputChanges::default(),
                source_generated,
            )
        };
        let generated = |plan: &crate::c2pa::ManifestPlan| {
            plan.actions
                .iter()
                .filter(|a| a.digital_source_type.is_some())
                .count()
        };
        assert_eq!(generated(&plan(&serde_json::json!({}), false)), 0);
        assert_eq!(generated(&plan(&serde_json::json!({}), true)), 1);
        let filled = plan(&serde_json::json!({}), true);
        assert_eq!(
            filled.actions.iter().find_map(|a| a.digital_source_type),
            Some(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI)
        );
    }

    /// A marked source whose recipe also has an AI fill: the manifest names
    /// the generated content exactly once, the same actions as without the
    /// source mark (the source mark adds nothing the fill already says).
    #[test]
    fn a_marked_source_with_an_ai_fill_names_the_generated_content_once() {
        let settings: ExportSettings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 85, "keepMetadata": false, "stripGps": false,
        }))
        .unwrap();
        let plan = |adjustments: &Value, source_generated: bool| {
            provenance_plan(
                "/p/x.jpg",
                adjustments,
                &settings,
                &|| None,
                &|| None,
                crate::c2pa::OutputChanges::default(),
                source_generated,
            )
        };
        let generated = |plan: &crate::c2pa::ManifestPlan| {
            plan.actions
                .iter()
                .filter(|a| a.digital_source_type.is_some())
                .count()
        };
        for patches in [1, 2] {
            let fills = serde_json::json!({
                "aiPatches": vec![serde_json::json!({"patchData": {"color": "pixels"}}); patches]
            });
            let own = plan(&fills, false);
            let marked = plan(&fills, true);
            assert_eq!(
                generated(&own),
                patches,
                "{patches} fill(s): one action each"
            );
            assert_eq!(
                generated(&marked),
                patches,
                "{patches} fill(s): no duplicate"
            );
            assert_eq!(
                own.actions.len(),
                marked.actions.len(),
                "{patches} fill(s): the mark adds no action"
            );
        }
    }

    /// A source its library marked as rendered with generated areas (an
    /// Edit With render, `ExportOutput::source_generated`) is exported with
    /// the AI marking although its own recipe has none: with or without its
    /// metadata, and when its metadata cannot be embedded (the marking
    /// alone is written then).
    #[test]
    fn a_source_with_generated_provenance_is_exported_marked() {
        let long = "C".repeat(70_000);
        for (format, keep, copyright) in [
            ("png", false, "(c) Ada"),
            ("png", true, "(c) Ada"),
            ("jpg", false, long.as_str()),
        ] {
            let catalog = || {
                Some(rawtonic_metadata::Metadata {
                    creator: "Ada".into(),
                    copyright: copyright.into(),
                    ..Default::default()
                })
            };
            let settings: ExportSettings = serde_json::from_value(serde_json::json!({
                "jpegQuality": 85, "keepMetadata": keep, "stripGps": false,
            }))
            .unwrap();
            for source_generated in [false, true] {
                let written = Arc::new(std::sync::Mutex::new(None));
                let write = {
                    let written = written.clone();
                    move |_: &Path, _: &str, encoded: EncodedExport| {
                        *written.lock().unwrap() = Some(encoded.into_bytes()?);
                        Ok(())
                    }
                };
                let path = std::path::PathBuf::from(format!("/nowhere/render.{format}"));
                let output = ExportOutput {
                    path: &path,
                    format,
                    exif_sidecar: &|| None,
                    catalog: &catalog,
                    write: &write,
                    enlarger: None,
                    provenance: None,
                    source_generated,
                    original: None,
                };
                save_export_image(
                    DynamicImage::new_rgb8(4, 4),
                    "/nowhere/render.tiff",
                    &settings,
                    false,
                    &output,
                )
                .unwrap();
                let bytes = written.lock().unwrap().take().unwrap();
                let text = String::from_utf8_lossy(&bytes);
                assert_eq!(
                    text.contains(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI),
                    source_generated,
                    "{format}, keep {keep}"
                );
            }
        }
    }
}

#[cfg(test)]
mod naming_counter_tests {
    use super::*;

    /// The first export naming, kept as the reference the translated
    /// templates are checked against.
    fn generate_filename_from_template(
        template: &str,
        original_path: &std::path::Path,
        sequence: usize,
        total: usize,
        file_date: &jiff::Timestamp,
    ) -> String {
        let stem = original_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("image");
        let sequence_str = format!(
            "{:0width$}",
            sequence,
            width = total.to_string().len().max(1)
        );
        let local_date = file_date.to_zoned_datetime(rawtonic_runtime::local_time::zone());

        let mut result = template.to_string();
        result = result.replace("{original_filename}", stem);
        result = result.replace("{sequence}", &sequence_str);
        result = result.replace("{YYYY}", &local_date.strftime("%Y").to_string());
        result = result.replace("{MM}", &local_date.strftime("%m").to_string());
        result = result.replace("{DD}", &local_date.strftime("%d").to_string());
        result = result.replace("{hh}", &local_date.strftime("%H").to_string());
        result = result.replace("{mm}", &local_date.strftime("%M").to_string());

        result
    }

    /// Recipes saved with the first export tokens name their files as they
    /// did (`ExportSettings::naming_template` translates them).
    #[test]
    fn saved_legacy_templates_name_files_as_before() {
        let date: jiff::Timestamp = "2026-03-07T21:05:02Z".parse().unwrap();
        let source = std::path::Path::new("/shoot/100ND750/DSC_0042.NEF");
        for template in [
            "{original_filename}",
            "{original_filename}_edited",
            "{original_filename}-edited",
            "{YYYY}{MM}{DD}_{original_filename}",
            "{original_filename}_{sequence}",
            "{hh}{mm}_{DD}.{MM}.{YYYY} Zürich {sequence}",
            "Hochzeit_{sequence}",
        ] {
            let settings: ExportSettings = serde_json::from_value(serde_json::json!({
                "jpegQuality": 90, "keepMetadata": true, "stripGps": false,
                "filenameTemplate": template, "sequenceStart": 7,
            }))
            .unwrap();
            for (index, total) in [(0, 1), (2, 3), (4, 120), (99, 2000)] {
                let (sequence, last) = settings.filename_counter(index, total);
                let naming = settings.naming_context(source, sequence, last, &date, "tiff", None);
                assert_eq!(
                    crate::sidecars::export_stem(&settings.naming_template(), &naming, 1, None),
                    Ok(generate_filename_from_template(
                        template, source, sequence, last, &date
                    )),
                    "{template} {index}/{total}"
                );
            }
        }
    }

    #[test]
    fn name_template_outranks_the_saved_one() {
        let settings: ExportSettings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 90, "keepMetadata": true, "stripGps": false,
            "filenameTemplate": "{original_filename}", "nameTemplate": "{job}_{format}_{seq:3}",
            "jobName": " Acme ", "recipeName": "Web",
        }))
        .unwrap();
        let date = jiff::Timestamp::now();
        let naming =
            settings.naming_context(std::path::Path::new("a.raf"), 4, 9, &date, "jpg", None);
        assert_eq!(
            crate::sidecars::export_stem(&settings.naming_template(), &naming, 1, None).unwrap(),
            "Acme_JPEG_004"
        );
        assert_eq!(rawtonic_naming::render("{recipe}", &naming).unwrap(), "Web");
        let unnamed: ExportSettings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 90, "keepMetadata": true, "stripGps": false,
        }))
        .unwrap();
        assert_eq!(unnamed.naming_template(), "{orig_base}_edited");
        assert!(!unnamed.naming_needs_capture());
    }

    #[test]
    fn counter_survives_queue_serialization_and_resume() {
        let old = serde_json::json!({"jpegQuality":90, "keepMetadata":true, "stripGps":false});
        let mut settings: ExportSettings = serde_json::from_value(old).unwrap();
        assert_eq!(settings.filename_counter(0, 3), (1, 3));
        settings.sequence_start = Some(98);
        let saved = serde_json::to_value(&settings).unwrap();
        let restored: ExportSettings = serde_json::from_value(saved).unwrap();
        let date = jiff::Timestamp::now();
        let stem = |sequence, last| {
            let naming = restored.naming_context(
                std::path::Path::new("a.raf"),
                sequence,
                last,
                &date,
                "jpg",
                None,
            );
            rawtonic_naming::render("{seq:auto}", &naming).unwrap()
        };
        let (first, last) = restored.filename_counter(0, 4);
        assert_eq!(stem(first, last), "098");
        let (first, last) = restored.filename_counter(0, 4);
        assert_eq!(
            generate_filename_from_template(
                "{sequence}",
                std::path::Path::new("a.raf"),
                first,
                last,
                &date
            ),
            "098"
        );
        let (resumed, last) = restored.filename_counter(2, 4);
        assert_eq!(
            generate_filename_from_template(
                "{sequence}",
                std::path::Path::new("a.raf"),
                resumed,
                last,
                &date
            ),
            "100"
        );
        settings.sequence_start = Some(0);
        assert_eq!(settings.filename_counter(0, 1), (0, 0));
    }
}

#[cfg(test)]
mod detection_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_photograph_waiting_for_its_ai_detection_is_not_exported() {
        let image = Arc::new(DynamicImage::new_rgb32f(4, 4));
        let layer = |parameters: Value| {
            json!({"masks": [{"id": "l", "visible": true, "subMasks": [
                {"id": "s", "type": "ai-sky", "visible": true, "mode": "additive", "parameters": parameters}]}]})
        };
        let pending = layer(json!({"maskDataBase64": null, "detectPending": true}));
        let error = prepare_export_source("/qa/a.jpg", image.clone(), None, &pending)
            .err()
            .expect("refused");
        assert!(error.contains("/qa/a.jpg"), "{error}");
        assert!(
            error.contains("open the photograph in Develop to detect its Sky selection"),
            "{error}"
        );
        // Detected on it (or never pasted): exported.
        let detected =
            layer(json!({"maskDataBase64": "data:image/png;base64,AAAA", "detectPending": true}));
        assert!(prepare_export_source("/qa/a.jpg", image.clone(), None, &detected).is_ok());
        assert!(
            prepare_export_source("/qa/a.jpg", image.clone(), None, &json!({"exposure": 1}))
                .is_ok()
        );
        // Imported without its bitmap and not computed before: refused, not
        // exported without the selection.
        let imported = layer(json!({"maskDataBase64": null, "grow": 0, "feather": 0}));
        let error = prepare_export_source("/qa/a.jpg", image.clone(), None, &imported)
            .err()
            .expect("refused");
        assert!(error.contains("its Sky selection"), "{error}");
        // A hidden layer needs none.
        let mut hidden = imported;
        hidden["masks"][0]["visible"] = json!(false);
        assert!(prepare_export_source("/qa/a.jpg", image, None, &hidden).is_ok());
    }
}

#[cfg(test)]
mod render_group_tests {
    use super::*;
    use RenderOutputPrecision::{EightBit, SixteenBit};

    #[test]
    fn a_group_renders_for_its_first_tiff_when_that_streams() {
        // 0, 2 JPEG; 1 full-size TIFF; 3 resized TIFF; 5 full-size TIFF.
        let is_tiff = |t: usize| matches!(t, 1 | 3 | 5);
        let streams = |t: usize| matches!(t, 1 | 5);
        let mut group = [0, 1, 2, 5];
        streaming_tiff_first(&mut group, is_tiff, streams);
        assert_eq!(group, [1, 0, 2, 5]);
        // A resized TIFF before the full-size one: the TIFFs keep their
        // order (and their names), nothing moves.
        let mut group = [0, 3, 2, 5];
        streaming_tiff_first(&mut group, is_tiff, streams);
        assert_eq!(group, [0, 3, 2, 5]);
        // Already first, or no TIFF: unchanged.
        let mut group = [1, 0];
        streaming_tiff_first(&mut group, is_tiff, streams);
        assert_eq!(group, [1, 0]);
        let mut group = [0, 2];
        streaming_tiff_first(&mut group, is_tiff, streams);
        assert_eq!(group, [0, 2]);
    }

    #[test]
    fn renders_of_recipes_passed_over_are_not_kept() {
        let mut renders = GroupRenders::new(vec![vec![0, 1], vec![3, 4]]);
        let render = |group: &[usize]| Ok(group.iter().map(|&t| t * 10).collect());
        assert_eq!(renders.take(0, render), Some(Ok(0)));
        assert_eq!(renders.kept(), 1);
        // Recipe 1's file could not be planned: recipe 2 renders alone
        // without recipe 1's render kept beside it.
        assert_eq!(renders.take(2, |_| panic!("renders alone")), None);
        assert_eq!(renders.kept(), 0);
        let failed = |_: &[usize]| Err("no GPU".to_string());
        assert_eq!(renders.take(3, failed), Some(Err("no GPU".into())));
        assert_eq!(
            renders.take(4, |_| panic!("rendered")),
            Some(Err("no GPU".into()))
        );
        assert_eq!(renders.kept(), 0);
    }

    #[test]
    fn renders_kept_together_stay_within_the_budget() {
        // A 45 MP web JPEG and print TIFF render together.
        assert_eq!(
            render_groups((8256, 5504), &[EightBit, SixteenBit]),
            vec![0..2]
        );
        // 24 MP: three 8-bit and two 16-bit (0.67 GB) fit, a third 16-bit
        // starts the next group.
        let five = [EightBit, EightBit, EightBit, SixteenBit, SixteenBit];
        assert_eq!(render_groups((6000, 4000), &five), vec![0..5]);
        let six = [&five[..], &[SixteenBit]].concat();
        assert_eq!(render_groups((6000, 4000), &six), [0..5, 5..6]);
        // 100 MP at 16 bit: each render alone is over the budget.
        assert_eq!(
            render_groups((11648, 8736), &[SixteenBit; 8]),
            (0..8).map(|i| i..i + 1).collect::<Vec<_>>()
        );
        for (size, precisions) in [
            (
                (8256, 5504),
                &[SixteenBit, SixteenBit, EightBit, SixteenBit][..],
            ),
            ((6000, 4000), &six[..]),
        ] {
            let pixels = u64::from(size.0) * u64::from(size.1);
            for group in render_groups(size, precisions) {
                let bytes: u64 = precisions[group.clone()]
                    .iter()
                    .map(|p| pixels * if *p == SixteenBit { 8 } else { 4 })
                    .sum();
                assert!(group.len() == 1 || bytes <= RENDER_GROUP_BYTES, "{group:?}");
            }
        }
    }
}

#[cfg(test)]
mod avif_export_tests {
    use super::*;

    /// RAWmakase 0.4.11 fixed 10/12-bit 4:2:0 AVIF showing every other pixel
    /// in the wrong colour on ARM. Our AVIF export is 8-bit 4:4:4 (ravif);
    /// this guards that its pixels decode to the exported ones with the same
    /// error on every pixel parity, also on fine saturated detail.
    #[test]
    fn avif_export_decodes_without_alternate_pixel_errors() {
        let (w, h) = (64u32, 48u32);
        let source = image::RgbImage::from_fn(w, h, |x, y| {
            if (16..48).contains(&x) && (12..36).contains(&y) {
                if (x + y) % 2 == 0 {
                    image::Rgb([240, 240, 12])
                } else {
                    image::Rgb([12, 76, 150])
                }
            } else {
                image::Rgb([(x * 4) as u8, (y * 5) as u8, 128])
            }
        });
        let image = DynamicImage::ImageRgb8(source.clone());
        let bytes = encode_image_to_bytes(
            &image,
            "avif",
            100,
            TiffBitDepth::Sixteen,
            OutputColorSpace::Srgb,
            None,
        )
        .unwrap();
        let decoded = rawtonic_engine::avif::decode(&bytes).unwrap();
        assert_eq!(decoded.image.width(), w);
        let decoded = rawtonic_engine::avif::to_working_space(decoded).to_rgb32f();
        let (mut sum, mut count) = ([0f64; 4], [0f64; 4]);
        for (x, y, p) in source.enumerate_pixels() {
            let q = decoded.get_pixel(x, y);
            let error: f32 = (0..3).map(|c| (f32::from(p[c]) - q[c] * 255.0).abs()).sum();
            let class = ((x & 1) + 2 * (y & 1)) as usize;
            sum[class] += f64::from(error) / 3.0;
            count[class] += 1.0;
        }
        let mean: Vec<f64> = (0..4).map(|c| sum[c] / count[c]).collect();
        let (low, high) = mean
            .iter()
            .fold((f64::MAX, 0f64), |(l, h), &v| (l.min(v), h.max(v)));
        assert!(high < 3.0, "mean error per parity class {mean:?}");
        assert!(high < 1.5 * low.max(0.3), "parity classes differ: {mean:?}");
    }
}

#[cfg(test)]
mod view_state_tests {
    use super::*;

    #[test]
    fn exports_never_carry_the_sharpening_view() {
        // An editor payload with the sharpening view (`withViewStates`) renders
        // the export's uniforms of the recipe without it, byte for byte.
        let recipe =
            serde_json::json!({"sharpness": 80, "sharpenMasking": 50, "sharpenVersion": 7});
        let uniforms = |payload: &Value| {
            let versions = RecipeVersions::of(payload, true);
            let prepared =
                export_adjustments("a.dng", payload, &versions, true, None, &[], None, None);
            bytemuck::bytes_of(&*prepared.uniforms).to_vec()
        };
        let plain = uniforms(&recipe);
        for view in ["mask", "grey"] {
            let mut payload = recipe.clone();
            payload["sharpenView"] = serde_json::json!(view);
            assert!(
                uniforms(&payload) == plain,
                "the {view} view reached an export"
            );
        }
        // Nor the clipping view of an Option drag on a tone slider.
        for view in ["highlights", "shadows"] {
            let mut payload = recipe.clone();
            payload["clippingView"] = serde_json::json!(view);
            assert!(
                uniforms(&payload) == plain,
                "the {view} clipping view reached an export"
            );
        }
    }
}

#[cfg(test)]
mod tiff_rows_tests {
    use super::*;

    #[test]
    fn a_stripped_tiff_embeds_rights_without_contact_or_location() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("photo.jpg");
        let metadata = rawtonic_metadata::Metadata {
            creator: "Ada".into(),
            copyright: "(c) Ada".into(),
            iptc: [
                ("creatorEmail".into(), "ada@example.org".into()),
                ("creatorPhone".into(), "+49 555 0100".into()),
                ("city".into(), "Kiel".into()),
                ("usageTerms".into(), "Editorial only".into()),
            ]
            .into(),
            ..Default::default()
        };
        let settings: ExportSettings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 90, "keepMetadata": false, "stripGps": true
        }))
        .unwrap();
        let tiff = tmp.path().join("stripped.tif");
        save_export_image(
            image::DynamicImage::new_rgb8(8, 8),
            source.to_str().unwrap(),
            &settings,
            false,
            &ExportOutput {
                path: &tiff,
                format: "tiff",
                exif_sidecar: &|| None,
                catalog: &|| Some(metadata.clone()),
                write: &|path, _, encoded| crate::output::write_new_export(path, encoded),
                enlarger: None,
                provenance: None,
                source_generated: false,
                original: None,
            },
        )
        .unwrap();
        let exif = exif::Reader::new()
            .read_from_container(&mut std::io::BufReader::new(
                std::fs::File::open(&tiff).unwrap(),
            ))
            .unwrap();
        let field = exif
            .get_field(exif::Tag(exif::Context::Tiff, 700), exif::In::PRIMARY)
            .expect("TIFF XMP tag");
        let exif::Value::Byte(packet) = &field.value else {
            panic!("TIFF XMP tag must contain bytes");
        };
        let packet = std::str::from_utf8(packet).unwrap();
        let (embedded, _) = rawtonic_metadata::read_xmp(packet).unwrap();
        assert_eq!(embedded.creator, "Ada");
        assert_eq!(embedded.copyright, "(c) Ada");
        assert_eq!(embedded.iptc["usageTerms"], "Editorial only");
        for private in ["ada@example.org", "+49 555 0100", "Kiel"] {
            assert!(
                !packet.contains(private),
                "private value in encoded TIFF XMP: {private}"
            );
        }
    }

    fn rgba(width: u32, height: u32, sixteen: bool) -> DynamicImage {
        let sample = |x: u32, y: u32, c: u32| (x * 7919 + y * 104_729 + c * 31) % 65_521;
        if sixteen {
            DynamicImage::ImageRgba16(ImageBuffer::from_fn(width, height, |x, y| {
                image::Rgba([0, 1, 2, 3].map(|c| sample(x, y, c) as u16))
            }))
        } else {
            DynamicImage::ImageRgba8(ImageBuffer::from_fn(width, height, |x, y| {
                image::Rgba([0, 1, 2, 3].map(|c| sample(x, y, c) as u8))
            }))
        }
    }

    /// The `image` crate's TIFF of the RGB image with the ICC profile.
    fn image_crate_tiff(image: &DynamicImage, space: OutputColorSpace) -> Vec<u8> {
        let rgb = if image.as_rgba16().is_some() {
            DynamicImage::ImageRgb16(image.to_rgb16())
        } else {
            DynamicImage::ImageRgb8(image.to_rgb8())
        };
        let mut bytes = Cursor::new(Vec::new());
        let mut encoder = image::codecs::tiff::TiffEncoder::new(&mut bytes);
        image::ImageEncoder::set_icc_profile(
            &mut encoder,
            crate::icc_profile::for_space(space).to_vec(),
        )
        .unwrap();
        rgb.write_with_encoder(encoder).unwrap();
        bytes.into_inner()
    }

    fn streamed(
        image: &DynamicImage,
        band_rows: u32,
        depth: TiffBitDepth,
    ) -> Result<Vec<u8>, String> {
        streamed_with(image, band_rows, depth, None, None)
    }

    fn streamed_with(
        image: &DynamicImage,
        band_rows: u32,
        depth: TiffBitDepth,
        metadata: Option<&crate::exif_processing::ExportMetadata>,
        signer: Option<TiffSigner<'_>>,
    ) -> Result<Vec<u8>, String> {
        let (width, height) = image.dimensions();
        let mut file = Cursor::new(Vec::new());
        write_tiff_rows(
            &mut file,
            (width, height),
            depth,
            OutputColorSpace::AdobeRgb,
            metadata,
            |stream| {
                let row = width as usize * 4;
                let mut first_row = 0;
                while first_row < height {
                    let rows = band_rows.min(height - first_row);
                    let range = first_row as usize * row..(first_row + rows) as usize * row;
                    let pixels = match image {
                        DynamicImage::ImageRgba16(image) => BandPixels::U16(&image.as_raw()[range]),
                        DynamicImage::ImageRgba8(image) => BandPixels::U8(&image.as_raw()[range]),
                        _ => unreachable!(),
                    };
                    stream(RowBand {
                        first_row,
                        width,
                        rows,
                        pixels,
                    })?;
                    first_row += rows;
                }
                Ok(())
            },
            signer,
        )?;
        Ok(file.into_inner())
    }

    /// The store's (start, length) in a signed TIFF (tag 0xCD41 of IFD0).
    fn manifest_range(tiff: &[u8]) -> (usize, usize) {
        let ifd = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(tiff[ifd..ifd + 2].try_into().unwrap()) as usize;
        let entry = (0..count)
            .map(|i| &tiff[ifd + 2 + i * 12..ifd + 14 + i * 12])
            .find(|e| u16::from_le_bytes([e[0], e[1]]) == crate::c2pa::TIFF_TAG)
            .expect("a C2PA tag");
        let len = u32::from_le_bytes(entry[4..8].try_into().unwrap()) as usize;
        let at = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        (at, len)
    }

    /// What signing adds to a 24 MP (6000 × 4000) TIFF export written to a
    /// file, the ADOPT2 bar (≤ 50 ms): the same render streamed in bands of
    /// 256 rows, unsigned and signed alternately, `C2PA_TIME_RUNS` times
    /// (default 15); p50/p90 of signed − unsigned per pair. Also the old
    /// way (write, then `c2pa::sign_tiff` reading the file back).
    /// `C2PA_TIME_DIR=<dir on the export disk> cargo test --release -p
    /// rawtonic-export --lib tiff_rows_tests::signed_tiff_overhead --
    /// --ignored --nocapture`.
    trait ReadWriteSeek: Read + Write + Seek {}
    impl<T: Read + Write + Seek> ReadWriteSeek for T {}

    #[test]
    #[ignore = "timing (release build, quiet host)"]
    fn signed_tiff_overhead_per_24mp_export() {
        use std::time::Instant;
        let dir = std::path::PathBuf::from(std::env::var("C2PA_TIME_DIR").expect("C2PA_TIME_DIR"));
        let runs: usize = std::env::var("C2PA_TIME_RUNS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(15);
        let keys = tempfile::tempdir().unwrap();
        crate::c2pa::identity::generate(keys.path(), "Test Signer").unwrap();
        let identity = crate::c2pa::identity::load(keys.path()).unwrap().unwrap();
        let plan = crate::c2pa::plan_for(
            "/photos/DSC0001.ARW",
            &serde_json::json!({"crop": {}}),
            crate::c2pa::OutputChanges::default(),
            Some("Ada Example"),
        );
        let metadata = crate::exif_processing::ExportMetadata::marking_only().unwrap();
        let (width, height) = (6000u32, 4000u32);
        for (sixteen, depth) in [(true, TiffBitDepth::Sixteen), (false, TiffBitDepth::Eight)] {
            let image = rgba(width, height, sixteen);
            let encode = |file: &mut Box<dyn ReadWriteSeek>, signer: Option<TiffSigner<'_>>| {
                let start = Instant::now();
                write_tiff_rows(
                    file,
                    (width, height),
                    depth,
                    OutputColorSpace::Srgb,
                    Some(&metadata),
                    |stream| {
                        let row = width as usize * 4;
                        let mut first_row = 0;
                        while first_row < height {
                            let rows = 256.min(height - first_row);
                            let range = first_row as usize * row..(first_row + rows) as usize * row;
                            let pixels = match &image {
                                DynamicImage::ImageRgba16(i) => BandPixels::U16(&i.as_raw()[range]),
                                DynamicImage::ImageRgba8(i) => BandPixels::U8(&i.as_raw()[range]),
                                _ => unreachable!(),
                            };
                            stream(RowBand {
                                first_row,
                                width,
                                rows,
                                pixels,
                            })?;
                            first_row += rows;
                        }
                        Ok(())
                    },
                    signer,
                )
                .unwrap();
                start.elapsed().as_secs_f64() * 1e3
            };
            // `memory`: into a buffer, without the disk's own variation.
            let in_memory = dir.as_os_str() == "memory";
            let capacity = tiff_capacity(&image, depth);
            let write = |path: &std::path::Path, signer: Option<TiffSigner<'_>>| {
                let mut file: Box<dyn ReadWriteSeek> = if in_memory {
                    Box::new(Cursor::new(Vec::with_capacity(capacity)))
                } else {
                    Box::new(std::fs::File::create_new(path).unwrap())
                };
                let elapsed = encode(&mut file, signer);
                (file, elapsed)
            };
            let (mut plain, mut signed, mut after) = (Vec::new(), Vec::new(), Vec::new());
            for i in 0..runs {
                let path = |what: &str| dir.join(format!("c2p2-timing-{what}-{i}.tif"));
                let order: &[&str] = if i % 2 == 0 {
                    &["plain", "signed", "after"]
                } else {
                    &["after", "signed", "plain"]
                };
                for &what in order {
                    let target = path(what);
                    match what {
                        "plain" => plain.push(write(&target, None).1),
                        "signed" => signed.push(write(&target, Some((&plan, &identity))).1),
                        _ => {
                            let (mut file, written) = write(&target, None);
                            let start = Instant::now();
                            crate::c2pa::sign_tiff(&mut file, &plan, &identity).unwrap();
                            after.push(written + start.elapsed().as_secs_f64() * 1e3);
                        }
                    }
                    if !in_memory {
                        std::fs::remove_file(&target).unwrap();
                    }
                }
            }
            let quantiles = |v: &[f64]| {
                let mut v = v.to_vec();
                v.sort_by(f64::total_cmp);
                let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
                (at(0.5), at(0.9))
            };
            let diff =
                |a: &[f64]| -> Vec<f64> { a.iter().zip(&plain).map(|(a, p)| a - p).collect() };
            let (p50, p90) = quantiles(&plain);
            eprintln!(
                "TIFF {} bit, {runs} runs: unsigned p50 {p50:.1} ms p90 {p90:.1} ms",
                if sixteen { 16 } else { 8 }
            );
            let (p50, p90) = quantiles(&signed);
            let (d50, d90) = quantiles(&diff(&signed));
            eprintln!(
                "  signed (hashed while written): p50 {p50:.1} ms p90 {p90:.1} ms; overhead p50 {d50:.1} ms p90 {d90:.1} ms"
            );
            let (p50, p90) = quantiles(&after);
            let (d50, d90) = quantiles(&diff(&after));
            eprintln!(
                "  written, then sign_tiff (read back): p50 {p50:.1} ms p90 {p90:.1} ms; overhead p50 {d50:.1} ms p90 {d90:.1} ms"
            );
        }
    }

    /// A signed TIFF hashed while its strips are written
    /// (`crate::signed_tiff`) is the file `c2pa::sign_tiff` makes of the
    /// finished TIFF: the same bytes but the store, whose binding is the
    /// hash of every byte before it. A render that stops early signs
    /// nothing.
    #[test]
    fn signed_tiffs_hashed_while_written_are_the_tiffs_signed_after() {
        let dir = tempfile::tempdir().unwrap();
        crate::c2pa::identity::generate(dir.path(), "Test Signer").unwrap();
        let identity = crate::c2pa::identity::load(dir.path()).unwrap().unwrap();
        let plan = crate::c2pa::plan_for(
            "/photos/DSC0001.ARW",
            &serde_json::json!({"aiPatches": [{"patchData": {}}]}),
            crate::c2pa::OutputChanges::default(),
            None,
        );
        let metadata = crate::exif_processing::ExportMetadata::marking_only().unwrap();
        for (sixteen, depth) in [(true, TiffBitDepth::Sixteen), (false, TiffBitDepth::Eight)] {
            for (width, height) in [(1, 1), (613, 700)] {
                let image = rgba(width, height, sixteen);
                let mut after =
                    Cursor::new(streamed_with(&image, 256, depth, Some(&metadata), None).unwrap());
                crate::c2pa::sign_tiff(&mut after, &plan, &identity).unwrap();
                let after = after.into_inner();
                let (at, len) = manifest_range(&after);
                for band_rows in [7, height] {
                    let case = format!("{width}x{height} 16-bit {sixteen}, bands of {band_rows}");
                    let during = streamed_with(
                        &image,
                        band_rows,
                        depth,
                        Some(&metadata),
                        Some((&plan, &identity)),
                    )
                    .unwrap();
                    assert_eq!(manifest_range(&during), (at, len), "{case}");
                    assert_eq!(during.len(), at + len, "{case}: the store last");
                    assert!(during[..at] == after[..at], "{case}");
                    let bound = ring::digest::digest(&ring::digest::SHA256, &during[..at]);
                    assert!(
                        during[at..].windows(32).any(|w| w == bound.as_ref()),
                        "{case}: the binding"
                    );
                    let decoded = image::load_from_memory(&during).unwrap();
                    assert!(decoded.to_rgb16() == image.to_rgb16(), "{case}: pixels");
                }
            }
        }
        // The render stops after four of ten rows.
        let image = rgba(20, 10, true);
        let samples = image.as_rgba16().unwrap().as_raw();
        let mut file = Cursor::new(Vec::new());
        let error = write_tiff_rows(
            &mut file,
            (20, 10),
            TiffBitDepth::Sixteen,
            OutputColorSpace::Srgb,
            None,
            |stream| {
                stream(RowBand {
                    first_row: 0,
                    width: 20,
                    rows: 4,
                    pixels: BandPixels::U16(&samples[..20 * 4 * 4]),
                })
            },
            Some((&plan, &identity)),
        )
        .unwrap_err();
        assert!(error.contains("ended before its last row"), "{error}");
    }

    /// Strips of the `tiff` crate's height (several per image here), rows
    /// in bands that cross strip boundaries or hold the whole image: the
    /// bytes of the `image` crate's encoder.
    #[test]
    fn tiffs_written_from_rows_are_the_image_crate_s_tiffs() {
        for (sixteen, depth) in [(true, TiffBitDepth::Sixteen), (false, TiffBitDepth::Eight)] {
            for (width, height) in [(1, 1), (37, 5), (613, 700)] {
                let image = rgba(width, height, sixteen);
                let expected = image_crate_tiff(&image, OutputColorSpace::AdobeRgb);
                for band_rows in [1, 7, 256, height] {
                    assert!(
                        streamed(&image, band_rows, depth).unwrap() == expected,
                        "{width}x{height} 16-bit {sixteen}, bands of {band_rows} rows"
                    );
                }
                let mut file = Cursor::new(Vec::new());
                write_tiff(
                    &image,
                    depth,
                    OutputColorSpace::AdobeRgb,
                    None,
                    &mut file,
                    None,
                )
                .unwrap();
                assert!(
                    file.into_inner() == expected,
                    "{width}x{height} 16-bit {sixteen}, whole"
                );
                // An RGB render (no alpha) too.
                let rgb = DynamicImage::ImageRgb16(image.to_rgb16());
                let mut file = Cursor::new(Vec::new());
                write_tiff(
                    &rgb,
                    depth,
                    OutputColorSpace::AdobeRgb,
                    None,
                    &mut file,
                    None,
                )
                .unwrap();
                assert!(
                    file.into_inner() == expected,
                    "{width}x{height} 16-bit {sixteen}, RGB"
                );
            }
        }
    }

    #[test]
    fn rows_that_do_not_fit_the_tiff_fail_its_write() {
        let image = rgba(20, 10, true);
        let (width, height) = image.dimensions();
        let samples = image.as_rgba16().unwrap().as_raw();
        let write = |bands: &[(u32, u32)], depth| {
            let mut file = Cursor::new(Vec::new());
            write_tiff_rows(
                &mut file,
                (width, height),
                depth,
                OutputColorSpace::Srgb,
                None,
                |stream| {
                    for &(first_row, rows) in bands {
                        let range = (first_row * width * 4) as usize
                            ..((first_row + rows) * width * 4) as usize;
                        stream(RowBand {
                            first_row,
                            width,
                            rows,
                            pixels: BandPixels::U16(&samples[range]),
                        })?;
                    }
                    Ok(())
                },
                None,
            )
        };
        assert!(write(&[(0, 10)], TiffBitDepth::Sixteen).is_ok());
        assert!(
            write(&[(0, 4)], TiffBitDepth::Sixteen).is_err(),
            "rows missing"
        );
        assert!(
            write(&[(4, 6), (0, 4)], TiffBitDepth::Sixteen).is_err(),
            "out of order"
        );
        assert!(
            write(&[(0, 10)], TiffBitDepth::Eight).is_err(),
            "other precision"
        );
    }
    fn image(value: u8) -> DynamicImage {
        DynamicImage::ImageRgba8(ImageBuffer::from_pixel(2, 1, image::Rgba([value; 4])))
    }

    fn kinds(renders: &[GroupRender]) -> Vec<String> {
        renders
            .iter()
            .map(|render| match render {
                GroupRender::Image(image) => format!("image {}", image.as_bytes()[0]),
                GroupRender::Saved => "saved".to_string(),
                GroupRender::Failed(e) => format!("failed {e}"),
            })
            .collect()
    }

    /// The member that streamed (not always the group's first: earlier ones
    /// may have been skipped) is marked saved or failed in its own place;
    /// a failed write never takes the other recipes' renders with it.
    #[test]
    fn a_streamed_member_of_a_group_fails_alone() {
        let rendered = || Some(vec![image(1), DynamicImage::new_rgba8(0, 0), image(3)]);
        let never = || -> Result<Vec<DynamicImage>, String> { panic!("rendered again") };
        let again = || Ok(vec![image(1), image(2), image(3)]);

        let saved = group_renders_after_write(1, rendered(), Ok(()), never).unwrap();
        assert_eq!(kinds(&saved), ["image 1", "saved", "image 3"]);

        // The file failed after the render (disk full): the others keep it.
        let failed = group_renders_after_write(1, rendered(), Err("full".into()), never).unwrap();
        assert_eq!(kinds(&failed), ["image 1", "failed full", "image 3"]);

        // The file could not be created, or the render stopped part-way:
        // the others are rendered again.
        let failed = group_renders_after_write(1, None, Err("read-only".into()), again).unwrap();
        assert_eq!(kinds(&failed), ["image 1", "failed read-only", "image 3"]);

        let lost = group_renders_after_write(0, None, Err("gpu".into()), || Err("gpu".into()));
        assert!(lost.is_err(), "a render that fails again fails the group");
    }
}

#[cfg(test)]
mod size_limit_tests {
    use super::*;

    /// A photo-like test image: a gradient with deterministic noise.
    fn image() -> DynamicImage {
        let mut state = 0x2545_f491_u32;
        let rgb = image::RgbImage::from_fn(1200, 800, |x, y| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (state >> 28) as u8;
            image::Rgb([
                (x / 5) as u8 ^ noise,
                (y / 4) as u8 ^ noise,
                ((x + y) / 9) as u8 ^ noise,
            ])
        });
        DynamicImage::ImageRgb8(rgb)
    }

    fn with_limit(kb: Option<u32>) -> ExportSettings {
        let mut settings = export_settings(None);
        settings.max_file_kb = kb;
        settings
    }

    fn encode(
        settings: &ExportSettings,
        metadata: Option<&crate::exif_processing::ExportMetadata>,
    ) -> (Vec<u8>, Option<crate::size_limit::SizeLimitMiss>) {
        encode_limited(image(), "jpg", settings, metadata, None).unwrap()
    }

    #[test]
    fn a_limit_is_met_with_the_highest_quality_that_fits() {
        let settings = with_limit(Some(300));
        let (bytes, miss) = encode(&settings, None);
        assert!(miss.is_none());
        assert!(bytes.len() <= 300_000, "{} bytes", bytes.len());
        // One quality step higher would not fit: the file is the highest.
        let quality_of = |q: u8| {
            let mut s = export_settings(None);
            s.jpeg_quality = q;
            encode_with_metadata(image(), "jpg", &s, None)
                .unwrap()
                .len()
        };
        let fitting = (1..=100u8)
            .rev()
            .find(|&q| quality_of(q) <= 300_000)
            .unwrap();
        assert!(fitting < 100);
        assert_eq!(bytes.len(), quality_of(fitting));
        assert!(quality_of(fitting + 1) > 300_000);
    }

    #[test]
    fn an_impossible_limit_writes_the_smallest_file_and_reports_it() {
        let (bytes, miss) = encode(&with_limit(Some(1)), None);
        let mut lowest = export_settings(None);
        lowest.jpeg_quality = 1;
        let smallest = encode_with_metadata(image(), "jpg", &lowest, None).unwrap();
        assert_eq!(bytes, smallest);
        let miss = miss.expect("the limit is missed");
        assert_eq!(miss.limit_bytes, 1000);
        assert_eq!(miss.bytes, smallest.len() as u64);
        // The picture keeps its size: nothing is resized silently.
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!(decoded.dimensions(), (1200, 800));
    }

    #[test]
    fn the_metadata_counts_towards_the_limit() {
        let note = "x".repeat(20_000);
        let metadata = crate::exif_processing::ExportMetadata::software_note_only(&note).unwrap();
        let settings = with_limit(Some(300));
        let (without, _) = encode(&settings, None);
        let (with, miss) = encode(&settings, Some(&metadata));
        assert!(miss.is_none());
        assert!(with.len() <= 300_000, "{} bytes", with.len());
        assert!(
            with.windows(note.len()).any(|w| w == note.as_bytes()),
            "the note is in the file"
        );
        // 20 kB of note leaves less room for the picture.
        assert!(with.len() <= 300_000 && without.len() <= 300_000);
        let (plain, _) = encode(&with_limit(Some(300)), None);
        assert_eq!(plain, without);
    }

    #[test]
    fn no_limit_and_other_formats_are_unchanged() {
        let settings = with_limit(None);
        let (bytes, miss) = encode(&settings, None);
        assert!(miss.is_none());
        assert_eq!(
            bytes,
            encode_with_metadata(image(), "jpg", &settings, None).unwrap()
        );
        // 0 is off; a PNG ignores the limit.
        let zero = with_limit(Some(0));
        assert_eq!(encode(&zero, None).0, bytes);
        let png = |s: &ExportSettings| encode_limited(image(), "png", s, None, None).unwrap();
        assert_eq!(png(&with_limit(Some(10))), png(&with_limit(None)));
    }

    #[test]
    fn the_limit_is_stored_only_when_set() {
        let mut settings = export_settings(None);
        assert!(
            serde_json::to_value(&settings)
                .unwrap()
                .get("maxFileKb")
                .is_none()
        );
        settings.max_file_kb = Some(500);
        assert_eq!(serde_json::to_value(&settings).unwrap()["maxFileKb"], 500);
        let old: ExportSettings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 90, "keepMetadata": true, "stripGps": false
        }))
        .unwrap();
        assert_eq!(old.max_file_kb, None);
    }
}
