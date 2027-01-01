//! The open photograph in Develop: its decoded source and warped/patched
//! variants, the interactive preview pipeline (workers, jobs, native
//! presentation) and the commands that drive it. Moved out of `lib.rs`.
mod drag;
pub(crate) use drag::DragSource;

use crate::adjustment_utils::apply_all_transformations;
use crate::adjustment_utils::normalize_editor_recipe;
use crate::app_state::AnalyticsJob;
use crate::app_state::AppState;
use crate::cache_utils::calculate_full_job_hash;
use crate::cache_utils::calculate_geometry_hash;
use crate::cache_utils::calculate_transform_hash;
use crate::cache_utils::calculate_visual_hash;
use crate::file_management::parse_virtual_path;
use crate::file_management::read_file_mapped;
use crate::formats::is_raw_file;
use crate::gpu_processing;
use crate::image_loader::composite_patches_on_image;
use crate::image_processing;
use crate::image_processing::RenderRequest;
use crate::image_processing::apply_coarse_rotation;
use crate::image_processing::apply_flip;
use crate::image_processing::apply_geometry_warp;
use crate::image_processing::get_or_init_gpu_context;
use crate::image_processing::process_and_get_dynamic_image;
use crate::image_processing::resolve_tonemapper_override;
use crate::image_processing::resolve_tonemapper_override_from_handle;
use crate::image_processing::warp_image_geometry;
use crate::image_processing::{downscale_f32_image_signed, resample_f32_image};
use crate::image_processing::{
    get_all_adjustments_from_json, get_all_adjustments_with_masks, mask_definitions_from_json,
};
use crate::ipc::{CommandError, ErrorCode};
use crate::lut_processing;
use crate::mask_generation::MaskDefinition;
use crate::mask_generation::get_cached_or_generate_mask;
use crate::mask_generation::prepare_parametric_mask_source;
use crate::mask_generation::resolve_warped_image_for_masks;
use crate::mask_generation::{MaskBitmap, PhotoGeometry, generate_layer_mask};
use crate::preview_cache;
use crate::state::develop::CachedPreview;
use crate::state::develop::{DevelopSession, Scope};
use crate::state::lock::lock_recover;
use crate::state::preview::PreviewJob;
use crate::state::source::LoadedImage;
use crate::state::thumbnails::ThumbnailState;
use base64::Engine as _;
use base64::engine::general_purpose;
use image::DynamicImage;
use image::GenericImageView;
#[cfg(not(target_os = "linux"))]
use imgref::ImgRef;
use mozjpeg_rs::Encoder;
use mozjpeg_rs::Preset;
use rawtonic_engine::formats;
use rawtonic_engine::moved_frame::{DevelopedFrame, FrameGeometry};
use rawtonic_engine::scopes;
use rawtonic_recipe::effects;
use rawtonic_recipe::geometry;
use rawtonic_recipe::lens;
use rawtonic_recipe::masks;
#[cfg(not(target_os = "linux"))]
use rgb::FromSlice;
#[cfg(not(target_os = "linux"))]
use rgb::RGBA8;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use tauri::ipc::Response;
use tauri::{Emitter, Manager};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WgpuTransformPayload {
    pub window_width: f32,
    pub window_height: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub clip_x: f32,
    pub clip_y: f32,
    pub clip_width: f32,
    pub clip_height: f32,
    pub bg_primary: [f32; 4],
    pub bg_secondary: [f32; 4],
    pub pixelated: bool,
    /// Placement of the uncropped crop-editing frame (x, y, w, h) and its
    /// clockwise straighten angle in degrees.
    #[serde(default)]
    pub crop_rect: Option<[f32; 4]>,
    #[serde(default)]
    pub crop_rotation: f32,
    /// While cropping: the crop selection on screen (x, y, w, h), where the
    /// cropped photograph shows (a stand-in after a lost device, G74 DVL6).
    #[serde(default)]
    pub crop_selection: Option<[f32; 4]>,
    /// Only `crop_selection` changed (a crop drag): kept, nothing presented.
    #[serde(default)]
    pub selection_only: bool,
    /// Keep showing the current frame where it is; this placement applies
    /// with the next frame bound (the next photograph's first frame).
    #[serde(default)]
    pub hold: bool,
    /// The photograph a held placement is for: only its frames take it.
    #[serde(default)]
    pub path: Option<String>,
    /// The viewer's area while the photograph is shown to fit (see
    /// `WgpuDisplay::viewport`).
    #[serde(default)]
    pub viewport: Option<[f32; 4]>,
    /// The viewer's area at any zoom (see `WgpuDisplay::viewer_area`).
    #[serde(default)]
    pub viewer_area: Option<[f32; 4]>,
    /// The before/after split's divider, screen coordinate in device pixels (the unit
    /// of `x`); `None` while the split view is off.
    #[serde(default)]
    pub split: Option<f32>,
    #[serde(default)]
    pub split_vertical: bool,
    /// Side by side: device pixels from the before pane to the after pane
    /// (`split` is then the after pane's left edge); `None` = overlaid split.
    #[serde(default)]
    pub split_offset: Option<f32>,
    /// The display moves the photograph there itself (`zoom_motion`); None:
    /// it is there at once.
    #[serde(default)]
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            dead_code,
            reason = "only the macOS display moves the photograph itself; Editor.tsx sends it there alone"
        )
    )]
    pub zoom: Option<ZoomPayload>,
}

/// A zoom animation to the placement it comes with.
#[derive(serde::Deserialize, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct ZoomPayload {
    pub duration_ms: f64,
    /// The photograph's width on screen from which its pixels are drawn
    /// sharp-edged.
    pub sharp_width: f32,
    /// A point of the window on its display (points).
    pub screen_point: [f64; 2],
}

/// Recipe keys that place the photograph in the frame. The split's before
/// keeps them from the edit (`originalPreviewAdjustments` in
/// src/utils/beforeAfter.ts), so both sides show the same framing.
const SPLIT_FRAMING_KEYS: &[&str] = &[
    geometry::CROP.name(),
    geometry::ROTATION.name(),
    geometry::FLIP_HORIZONTAL.name(),
    geometry::FLIP_VERTICAL.name(),
    geometry::ORIENTATION_STEPS.name(),
    geometry::ASPECT_RATIO.name(),
    "sourceFrameVersion",
];

/// The photograph and framing of a frame: a split before is drawn only
/// beside frames with its key, never beside another crop or photograph.
/// What a rendered split before shows: its frame key, source, load,
/// size, recipe and whether the source was interim (its base then has no
/// measured lateral CA, `interim_source`).
fn split_render_key(
    frame_key: u64,
    source: &Arc<DynamicImage>,
    load_generation: usize,
    preview_dim: u32,
    adjustments: &serde_json::Value,
    interim: bool,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    frame_key.hash(&mut hasher);
    (Arc::as_ptr(source) as usize).hash(&mut hasher);
    load_generation.hash(&mut hasher);
    preview_dim.hash(&mut hasher);
    crate::cache_utils::hash_render_value(adjustments, &mut hasher);
    interim.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn split_frame_key(path: &str, adjustments: &serde_json::Value) -> u64 {
    framing_key(path, adjustments, &[])
}

/// Framing keys that change only the brightness of the photograph's
/// pixels, not where they sit (lens and manual vignetting). The split's
/// before keeps them from the edit; a frame's placement leaves them out.
/// Mirrored by `BRIGHTNESS_ONLY_FRAMING_KEYS` in src/utils/beforeAfter.ts.
const BRIGHTNESS_ONLY_FRAMING_KEYS: &[&str] = &[
    lens::VIGNETTE_AMOUNT.name(),
    lens::VIGNETTE_ENABLED.name(),
    lens::MANUAL_VIGNETTE_AMOUNT.name(),
    lens::MANUAL_VIGNETTE_MIDPOINT.name(),
];

/// Where a frame places the photograph's pixels ([`split_frame_key`]
/// without [`BRIGHTNESS_ONLY_FRAMING_KEYS`]): a whole frame is drawn
/// beneath a region frame only with the same, so a flip, rotation, crop or
/// warp never pairs two framings, while a vignetting change (a brightness
/// change, as an exposure edit) keeps the whole frame beneath.
pub(crate) fn placement_key(path: &str, adjustments: &serde_json::Value) -> u64 {
    framing_key(path, adjustments, BRIGHTNESS_ONLY_FRAMING_KEYS)
}

fn framing_key(path: &str, adjustments: &serde_json::Value, skip: &[&str]) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    for key in SPLIT_FRAMING_KEYS
        .iter()
        .chain(crate::cache_utils::GEOMETRY_KEYS)
        .filter(|key| !skip.contains(key))
    {
        key.hash(&mut hasher);
        adjustments
            .get(*key)
            .map(|value| value.to_string())
            .unwrap_or_default()
            .hash(&mut hasher);
    }
    hasher.finish()
}

pub fn generate_transformed_preview(
    develop: &DevelopSession,
    loaded_image: &LoadedImage,
    adjustments: &serde_json::Value,
    preview_dim: u32,
) -> Result<(DynamicImage, f32, (f32, f32)), String> {
    let preview = generate_shared_transformed_preview(
        develop,
        loaded_image,
        adjustments,
        preview_dim,
        preview_cache::preparation_key(adjustments),
    )?;
    let image = Arc::try_unwrap(preview.image).unwrap_or_else(|image| (*image).clone());
    Ok((image, preview.scale, preview.unscaled_crop_offset))
}

pub(crate) fn source_transform_hash(source: &Arc<DynamicImage>, transform_hash: u64) -> u64 {
    let mut hash = DefaultHasher::new();
    Arc::as_ptr(source).hash(&mut hash);
    transform_hash.hash(&mut hash);
    hash.finish()
}

/// Fit-size previews need far fewer pixels than the source: below this share
/// of the source's linear size the preview is warped and transformed from a
/// reduced copy (geometry is resolution-independent), above it from the
/// full-resolution source as before.
pub(crate) const REDUCED_PREVIEW_MAX_SCALE: f32 = 0.7;

/// Resolution kept above the preview size before the last downscale, so the
/// warp's bilinear sampling does not soften the fit view.
pub(crate) const REDUCED_PREVIEW_HEADROOM: f32 = 1.25;

/// The scale (preview source px per full-resolution px) at which the cropped
/// frame still covers `preview_dim`, or None when the preview needs (nearly)
/// full resolution or has full-resolution-only steps (AI patches, spots, lens
/// blur; face retouch scales).
pub(crate) fn reduced_preview_scale(
    full_width: u32,
    full_height: u32,
    adjustments: &serde_json::Value,
    preview_dim: u32,
) -> Option<f32> {
    let has_patches = crate::image_loader::retouch_needs_full_resolution(adjustments);
    if has_patches
        || adjustments[effects::LENS_BLUR_ENABLED.name()]
            .as_bool()
            .unwrap_or(false)
    {
        return None;
    }
    let crop: Option<image_processing::Crop> =
        serde_json::from_value(adjustments[geometry::CROP.name()].clone()).ok();
    let longest = match crop {
        Some(c) if c.width > 0.0 && c.height > 0.0 => c.width.max(c.height) as f32,
        _ => full_width.max(full_height) as f32,
    };
    let scale = preview_dim as f32 * REDUCED_PREVIEW_HEADROOM / longest.max(1.0);
    (scale <= REDUCED_PREVIEW_MAX_SCALE).then_some(scale)
}

/// A reduced preview's automatic lateral CA is the one measured on the
/// full-resolution image, as its export renders it
/// (`lateral_ca::share_estimate`).
fn share_lateral_ca(full: &DynamicImage, reduced: &DynamicImage, adjustments: &serde_json::Value) {
    let params = crate::image_processing::get_geometry_params_from_json(adjustments);
    if !params.auto_ca
        || !rawtonic_engine::recipe_versions::AutoCaVersion::from_raw(params.auto_ca_version)
            .refined()
    {
        return;
    }
    if let (Some(full), Some(reduced)) = (full.as_rgb32f(), reduced.as_rgb32f())
        && full.dimensions() != reduced.dimensions()
    {
        rawtonic_engine::lateral_ca::share_estimate(
            full,
            reduced,
            params.auto_ca_version,
            params
                .auto_ca_versus_own
                .then(|| crate::image_processing::own_tca_model(&params)),
        );
    }
}

/// The first frame's preview base of the photograph whose decode `full` is
/// kept ahead for the next step (`proxy_worker`), built before it is
/// stepped onto: with the recipe that frame is rendered with
/// (`activation_recipe`) at the fit view's size (`last_preview_dim`), into
/// the reusable bases (`preview_base` finds it by the decode, recipe and
/// size). That frame then only renders on the GPU instead of also building
/// its base (downscale, lateral CA, warp: 25-60 ms on an M5 Pro, up to
/// 150 ms while the next photograph decodes beside it). Built by the same
/// function from the same decode and recipe, so frames are what they were:
/// measured in two 80-step culling runs, every reused base was
/// byte-identical to one built fresh when the frame asked for it (156/156,
/// 17 of them of photographs with saved edits incl. rotation; notes:
/// benchmark-results/fs2-culling-c1-2026-11-01/REPORT.md). Only where the
/// fit view's base is built reduced (no full-resolution retouching or lens
/// blur); none before the first frame.
pub(crate) fn prepare_base_ahead(
    state: &AppState,
    develop: &DevelopSession,
    source: &str,
    full: &Arc<DynamicImage>,
) {
    let preview_dim = state.preview.last_preview_dim.load(Ordering::Relaxed);
    if preview_dim == 0 {
        return;
    }
    // Profiling builds forcing the full-resolution path for paired runs
    // (`generate_shared_transformed_preview`) get no reduced base ahead.
    #[cfg(feature = "performance-profiling")]
    if std::env::var_os("RAWTONIC_FULL_RES_PREVIEW").is_some() {
        return;
    }
    let (source_path, sidecar_path) = parse_virtual_path(source);
    let recipe = activation_recipe(None, &source_path, &sidecar_path);
    let (full_width, full_height) = full.dimensions();
    let Some(scale) = reduced_preview_scale(full_width, full_height, &recipe, preview_dim) else {
        return;
    };
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("preview_base_ahead");
    match reduced_preview_base(
        full,
        1.0,
        full_width,
        full_height,
        &recipe,
        true,
        preview_dim,
        scale,
    ) {
        Ok(base) => develop
            .reusable_previews
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                full,
                preview_cache::preparation_key(&recipe),
                preview_dim,
                base,
            ),
        Err(e) => log::warn!("Preview base ahead for {source}: {e}"),
    }
}

/// Whether `reduced`, a reduced copy of a `full_dims` image, can be warped
/// without measuring its automatic lateral CA itself: the shared estimate
/// for this recipe's version and lens model is still cached, or the copy is
/// not reduced. A cached preview base whose estimate is missing (Remove CA
/// switched on, the lens model changed, or the estimate evicted) is rebuilt
/// from the full-resolution image instead.
fn lateral_ca_is_shared(
    reduced: &DynamicImage,
    full_dims: (u32, u32),
    adjustments: &serde_json::Value,
) -> bool {
    let params = crate::image_processing::get_geometry_params_from_json(adjustments);
    if !params.auto_ca || reduced.dimensions() == full_dims {
        return true;
    }
    reduced.as_rgb32f().is_none_or(|reduced| {
        rawtonic_engine::lateral_ca::is_shared(
            reduced,
            params.auto_ca_version,
            params
                .auto_ca_versus_own
                .then(|| crate::image_processing::own_tca_model(&params)),
        )
    })
}

/// The preview base from `source`, a copy of the full-resolution image at
/// `source_scale`: resampled to `scale` (if smaller), warped, cropped and
/// rotated with the crop scaled accordingly. The returned GPU scale and crop
/// offset refer to full-resolution pixels, as for a full-resolution preview.
/// Retouching (patches, spots) and lens blur are applied at this resolution:
/// recipes with them reach this only for an offline photograph's Standard
/// preview (online they use the full decode).
/// Cached positive-base `DecodeMeasures` for an active film negative on the
/// full-resolution unretouched, pre-fringe converted + warped + spatially-
/// transformed frame, shared across fit view, 100 % zoom and crop view so
/// Face Retouch / Edge Fringe edits reuse it and every view matches export.
fn cached_negative_positive_measures(
    develop: &DevelopSession,
    raw_source: &Arc<DynamicImage>,
    converted_full: Option<&DynamicImage>,
    adjustments: &serde_json::Value,
    is_raw: bool,
) -> crate::image_loader::DecodeMeasures {
    let key = rawtonic_engine::negative::positive_measures_key(adjustments);
    let source_weak = Arc::downgrade(raw_source);
    if let Some((weak, cached_key, measures)) = develop
        .negative_measures_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        && *cached_key == key
        && weak.ptr_eq(&source_weak)
    {
        return *measures;
    }
    let measures = match converted_full {
        Some(positive_full) => {
            rawtonic_engine::negative::positive_measures(positive_full, adjustments, is_raw)
        }
        None => {
            let positive_full = rawtonic_engine::negative::apply_for_recipe(
                Cow::Borrowed(raw_source.as_ref()),
                adjustments,
                is_raw,
            );
            rawtonic_engine::negative::positive_measures(&positive_full, adjustments, is_raw)
        }
    };
    *develop
        .negative_measures_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some((source_weak, key, measures));
    measures
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn reduced_preview_base(
    source: &DynamicImage,
    source_scale: f32,
    full_width: u32,
    full_height: u32,
    adjustments: &serde_json::Value,
    is_raw: bool,
    preview_dim: u32,
    scale: f32,
) -> Result<preview_cache::PreviewBase, String> {
    build_reduced_preview_base(
        source,
        source_scale,
        (full_width, full_height),
        adjustments,
        is_raw,
        preview_dim,
        scale,
        false,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn reduced_preview_base_cached(
    develop: &DevelopSession,
    source: &Arc<DynamicImage>,
    full_width: u32,
    full_height: u32,
    adjustments: &serde_json::Value,
    is_raw: bool,
    preview_dim: u32,
    scale: f32,
) -> Result<preview_cache::PreviewBase, String> {
    build_reduced_preview_base(
        source,
        1.0,
        (full_width, full_height),
        adjustments,
        is_raw,
        preview_dim,
        scale,
        false,
        None,
        Some((develop, source)),
    )
}

/// `reduced_preview_base` of a reduced `source` that stands in only until
/// the photograph at full resolution is in (`build_reduced_preview_base`
/// with `interim`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn interim_preview_base(
    source: &DynamicImage,
    source_scale: f32,
    full_width: u32,
    full_height: u32,
    adjustments: &serde_json::Value,
    is_raw: bool,
    preview_dim: u32,
    scale: f32,
) -> Result<preview_cache::PreviewBase, String> {
    build_reduced_preview_base(
        source,
        source_scale,
        (full_width, full_height),
        adjustments,
        is_raw,
        preview_dim,
        scale,
        true,
        None,
        None,
    )
}

/// The size `build_reduced_preview_base` reduces `full` to at `scale` (of a
/// source at `source_scale`) before it warps it.
fn reduced_base_dims((full_width, full_height): (u32, u32), scale: f32) -> (u32, u32) {
    (
        ((full_width as f32 * scale).round() as u32).max(1),
        ((full_height as f32 * scale).round() as u32).max(1),
    )
}

/// Both sizes together, three f32 channels per pixel.
const REDUCTION_PIXELS: u64 = (128 << 20) / 12;

fn reduction_pixels(dims: (u32, u32)) -> u64 {
    u64::from(dims.0) * u64::from(dims.1)
}

fn reductions_fit_together(first: (u32, u32), second: (u32, u32)) -> bool {
    reduction_pixels(first).saturating_add(reduction_pixels(second)) <= REDUCTION_PIXELS
}

/// Leave the existing negative draft path available even on small machines.
/// For ordinary previews, keep at most another preview cache's budget.
fn keep_reduction(dims: (u32, u32), memory: u64) -> bool {
    memory > (8 << 30) && reduction_pixels(dims) <= REDUCTION_PIXELS
}

/// The open decode reduced to `dims`, before retouching, CA and geometry.
fn reduced_source(
    develop: &DevelopSession,
    source: &Arc<DynamicImage>,
    dims: (u32, u32),
    keep_pair: bool,
) -> Arc<DynamicImage> {
    let mut kept = develop
        .reduced_source
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let weak = Arc::downgrade(source);
    kept.retain(|(from, _, _)| from.ptr_eq(&weak));
    if let Some(index) = kept.iter().position(|(_, size, _)| *size == dims) {
        kept.swap(0, index);
        if !keep_pair {
            kept.truncate(1);
        }
        return Arc::clone(&kept[0].2);
    }
    // Evict before allocating. The last size is normally the one we'll
    // need again at release or on the first move of the next drag.
    kept.truncate(1);
    kept.retain(|(_, size, _)| keep_pair && reductions_fit_together(*size, dims));
    let image = Arc::new(resample_f32_image(source, dims.0, dims.1));
    kept.insert(0, (weak, dims, Arc::clone(&image)));
    image
}

/// `reduced_preview_base` with `interim`: `source` (a reduced copy) stands
/// in only until the photograph's decode is in, so its warp does not
/// measure the automatic lateral CA on it (`warp_image_geometry_interim`).
/// `render_input`: the export's render input reduced to this base's
/// pre-crop size (`color_noise_view`: warp, edge-fringe pass and colour
/// noise reduction at full resolution), which stands in for the base's own
/// reduction, retouching, warp and edge-fringe pass.
#[allow(clippy::too_many_arguments)]
fn build_reduced_preview_base(
    source: &DynamicImage,
    source_scale: f32,
    (full_width, full_height): (u32, u32),
    adjustments: &serde_json::Value,
    is_raw: bool,
    preview_dim: u32,
    scale: f32,
    interim: bool,
    render_input: Option<&image::Rgb32FImage>,
    cached_source: Option<(&DevelopSession, &Arc<DynamicImage>)>,
) -> Result<preview_cache::PreviewBase, String> {
    let scale = scale.min(source_scale);
    let (width, height) = reduced_base_dims((full_width, full_height), scale);
    // A film negative is converted first at source resolution before reduction
    // and retouching, as exports convert the decode before retouching
    // (`prepare_render_base`): the conversion is nonlinear, so converting
    // averages would differ from the export's averages of converted pixels.
    // A drag's draft (`negative::DRAFT_KEY`) converts the reduced scan
    // instead; the frame after the drag builds the base as above.
    let negative_draft = render_input.is_none() && rawtonic_engine::negative::is_draft(adjustments);
    let source = if render_input.is_none() && !negative_draft {
        rawtonic_engine::negative::apply_for_recipe(Cow::Borrowed(source), adjustments, is_raw)
    } else {
        Cow::Borrowed(source)
    };
    let dims = (width, height);
    let kept;
    let reduced = match render_input {
        Some(input) => Cow::Owned(DynamicImage::ImageRgb32F(
            if input.dimensions() == (width, height) {
                input.clone()
            } else {
                // As `resample_f32_image`: ringing cut at 0, colours
                // beyond sRGB kept.
                rawtonic_engine::lanczos::resize_wide_gamut(input, width, height)
            },
        )),
        None if width < source.width() || height < source.height() => match cached_source {
            // A settled negative owns its converted pixels. A draft still
            // borrows the scan here and converts a private copy below.
            Some((develop, raw_source))
                if matches!(source, Cow::Borrowed(_))
                    && (negative_draft
                        || keep_reduction(dims, crate::memory_pressure::total_memory())
                            && !crate::memory_pressure::under_pressure()) =>
            {
                // Linux has no native Crop panel. Negative drafts can bypass
                // the memory gate above, so never add a second size there.
                let keep_pair = !cfg!(target_os = "linux") && !negative_draft;
                kept = reduced_source(develop, raw_source, dims, keep_pair);
                Cow::Borrowed(kept.as_ref())
            }
            _ => Cow::Owned(resample_f32_image(&source, width, height)),
        },
        None => source.clone(),
    };
    let reduced = if negative_draft {
        rawtonic_engine::negative::apply_for_recipe(reduced, adjustments, is_raw)
    } else {
        reduced
    };
    // The actual scale after rounding to whole pixels.
    let scale = reduced.width() as f32 / full_width as f32;
    let mut scaled = rawtonic_engine::negative::converted_base_recipe(adjustments).into_owned();
    if let Some(crop) = scaled
        .get_mut(geometry::CROP.name())
        .filter(|c| c.is_object())
    {
        for key in ["x", "y", "width", "height"] {
            if let Some(value) = crop[key].as_f64() {
                crop[key] = serde_json::json!(value * scale as f64);
            }
        }
    }
    let face_active = rawtonic_engine::face_retouch::is_active(adjustments);
    let retouched = if render_input.is_none()
        && crate::image_loader::retouch_needs_full_resolution(adjustments)
    {
        let mut other_retouch = adjustments.clone();
        other_retouch.as_object_mut().unwrap().remove("faceRetouch");
        Cow::Owned(
            crate::image_loader::composite_patches_on_scaled_image(&reduced, &other_retouch, scale)
                .map_err(|e| format!("Failed to composite retouching: {e}"))?,
        )
    } else {
        reduced
    };
    let warped = if render_input.is_some() {
        // Warped and fringe-treated already, at full resolution.
        retouched
    } else {
        // A draft's source is the unconverted scan: its lateral CA is not
        // the positive's, so the draft warps as an interim base does.
        if source_scale >= 1.0 && !negative_draft {
            #[cfg(feature = "performance-profiling")]
            let _stage = crate::performance::PerformanceStage::new("preview_base_ca_share");
            share_lateral_ca(&source, &retouched, adjustments);
        }
        let warped = {
            #[cfg(feature = "performance-profiling")]
            let _stage = crate::performance::PerformanceStage::new("preview_base_warp");
            if interim || negative_draft {
                crate::image_processing::apply_geometry_warp_interim(retouched, &scaled, is_raw)?
            } else {
                apply_geometry_warp(retouched, &scaled, is_raw)?
            }
        };
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("preview_base_fringe");
        rawtonic_engine::edge_fringe::apply_for_recipe(warped, adjustments, scale)?
    };
    // Both Fit inputs have the same stage order. The face pass samples the
    // displayed geometry and never changes the frame-wide fringe or noise
    // calculation. Apply it before the viewport's orientation and crop.
    let warped = if face_active {
        let mut pixels = warped.into_owned().into_rgb32f();
        let faces = rawtonic_engine::face_retouch::scaled_recipe(adjustments, f64::from(scale));
        rawtonic_engine::face_retouch::apply_face_retouch_on_warped(&mut pixels, &faces, is_raw);
        Cow::Owned(DynamicImage::ImageRgb32F(pixels))
    } else {
        warped
    };
    let blurred = crate::lens_blur::apply_lens_blur(warped, adjustments);
    let (transformed, _) = crate::adjustment_utils::apply_spatial_transformations(blurred, &scaled);
    let measures = (render_input.is_none() && rawtonic_engine::negative::is_active(adjustments))
        .then(|| {
            // Measure on the full-resolution unretouched, pre-fringe converted +
            // warped + spatially-transformed positive whenever the full source is
            // available on a settled frame, matching 100 % zoom and export while
            // keeping fit view's fast reduced path for Face Retouch and Edge Fringe.
            if source_scale >= 1.0 && !interim && !negative_draft {
                match cached_source {
                    Some((develop, raw_source)) => cached_negative_positive_measures(
                        develop,
                        raw_source,
                        Some(&source),
                        adjustments,
                        is_raw,
                    ),
                    None => {
                        rawtonic_engine::negative::positive_measures(&source, adjustments, is_raw)
                    }
                }
            } else {
                rawtonic_engine::negative::positive_measures_of_frame(&transformed, is_raw)
            }
        });
    let unscaled_crop_offset = serde_json::from_value::<image_processing::Crop>(
        adjustments[geometry::CROP.name()].clone(),
    )
    .map_or((0.0, 0.0), |c| (c.x as f32, c.y as f32));
    let reduced_width = transformed.width().max(1);
    // An identity warp can still borrow the reduction. Resize it directly
    // instead of copying the whole buffer just to resize the copy.
    let image = Arc::new(
        if transformed.width().max(transformed.height()) > preview_dim {
            resample_f32_image(&transformed, preview_dim, preview_dim)
        } else {
            transformed.into_owned()
        },
    );
    Ok(preview_cache::PreviewBase {
        scale: image.width() as f32 * scale / reduced_width as f32,
        image,
        unscaled_crop_offset,
        measures,
    })
}

pub(crate) fn generate_shared_transformed_preview(
    develop: &DevelopSession,
    loaded_image: &LoadedImage,
    adjustments: &serde_json::Value,
    preview_dim: u32,
    preparation_key: u64,
) -> Result<preview_cache::PreviewBase, String> {
    let (full_width, full_height) = loaded_image.image.dimensions();
    // Profiling builds can force the full-resolution path for paired runs.
    #[cfg(feature = "performance-profiling")]
    let reduced_allowed = std::env::var_os("RAWTONIC_FULL_RES_PREVIEW").is_none();
    #[cfg(not(feature = "performance-profiling"))]
    let reduced_allowed = true;
    if let Some(scale) = reduced_preview_scale(full_width, full_height, adjustments, preview_dim)
        .filter(|_| reduced_allowed)
    {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("preview_reduced_base");
        return reduced_preview_base_cached(
            develop,
            &loaded_image.image,
            full_width,
            full_height,
            adjustments,
            loaded_image.is_raw,
            preview_dim,
            scale,
        );
    }
    let source_hash = source_transform_hash(&loaded_image.image, preparation_key);

    let (transformed_full_res, unscaled_crop_offset) = {
        let mut cache_lock = develop
            .full_transformed_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((hash, img, offset)) = cache_lock.as_ref() {
            if *hash == source_hash {
                (Arc::clone(img), *offset)
            } else {
                let (arc_img, offset) =
                    compute_full_transformed_res(develop, loaded_image, adjustments)?;
                *cache_lock = Some((source_hash, Arc::clone(&arc_img), offset));
                (arc_img, offset)
            }
        } else {
            let (arc_img, offset) =
                compute_full_transformed_res(develop, loaded_image, adjustments)?;
            *cache_lock = Some((source_hash, Arc::clone(&arc_img), offset));
            (arc_img, offset)
        }
    };

    let full_res_w = transformed_full_res.width();

    let final_preview_base = shared_preview_at_resolution(&transformed_full_res, preview_dim);

    let scale_for_gpu = if full_res_w > 0 {
        final_preview_base.width() as f32 / full_res_w as f32
    } else {
        1.0
    };

    let measures = rawtonic_engine::negative::is_active(adjustments).then(|| {
        // Share the exact same unretouched, pre-fringe full-resolution positive
        // measurement basis as fit view and export. When retouching, edge-fringe
        // and lens blur are all off, `transformed_full_res` already equals that
        // frame; otherwise compute/cache from `loaded_image.image`.
        let post_stages = crate::image_loader::has_base_retouch(adjustments)
            || rawtonic_engine::recipe_versions::FringeVersion::of(adjustments).enabled()
            || adjustments[effects::LENS_BLUR_ENABLED.name()]
                .as_bool()
                .unwrap_or(false);
        if post_stages {
            cached_negative_positive_measures(
                develop,
                &loaded_image.image,
                None,
                adjustments,
                loaded_image.is_raw,
            )
        } else {
            rawtonic_engine::negative::positive_measures_of_frame(
                &transformed_full_res,
                loaded_image.is_raw,
            )
        }
    });
    Ok(preview_cache::PreviewBase {
        image: final_preview_base,
        scale: scale_for_gpu,
        unscaled_crop_offset,
        measures,
    })
}

/// The longest side a Develop preview is built at: the requested size within
/// the GPU's texture limit. Display frames render from one texture, so a
/// photo larger than the limit (a wide panorama at 100 %) is shown
/// downsampled to it instead of failing.
pub(crate) fn preview_dim_within_limit(requested: u32, max_texture_dimension: u32) -> u32 {
    requested.min(max_texture_dimension)
}

pub(crate) fn shared_preview_at_resolution(
    source: &Arc<DynamicImage>,
    preview_dim: u32,
) -> Arc<DynamicImage> {
    if source.width() > preview_dim || source.height() > preview_dim {
        Arc::new(resample_f32_image(source, preview_dim, preview_dim))
    } else {
        Arc::clone(source)
    }
}

pub(crate) fn prepare_interactive_preview(
    final_preview: &Arc<DynamicImage>,
    preview_dim: u32,
    divisor: f32,
    is_interactive: bool,
    cached: Option<&Arc<DynamicImage>>,
) -> Option<Arc<DynamicImage>> {
    if let Some(cached) = cached {
        return Some(Arc::clone(cached));
    }
    // A 100% zoom/final frame never uses the reduced interactive input.
    // Defer that potentially full-RAW-sized resampling until a drag needs it.
    if !is_interactive {
        return None;
    }
    if divisor <= 1.0 {
        return Some(Arc::clone(final_preview));
    }
    let target_size = (preview_dim as f32 / divisor) as u32;
    let (width, height) = final_preview.dimensions();
    let (small_width, small_height) = if width > height {
        let ratio = height as f32 / width as f32;
        (target_size, (target_size as f32 * ratio) as u32)
    } else {
        let ratio = width as f32 / height as f32;
        ((target_size as f32 * ratio) as u32, target_size)
    };
    // Signed: colours beyond sRGB keep their negative channels during a
    // drag as in the final frame (`resample_f32_image`) and the export.
    Some(Arc::new(downscale_f32_image_signed(
        final_preview,
        small_width,
        small_height,
    )))
}

/// The key of the patched and warped full-resolution image of
/// `adjustments`: a fringe draft's (`edge_fringe::DRAFT_KEY`, built while a
/// control is dragged) never the key of the finished image.
fn patched_warped_key(adjustments: &serde_json::Value) -> u64 {
    let key = crate::cache_utils::calculate_patched_warped_hash(adjustments);
    if rawtonic_engine::edge_fringe::is_draft(adjustments) {
        preview_cache::fringe_draft_key(key)
    } else {
        key
    }
}

pub(crate) fn compute_full_transformed_res(
    develop: &DevelopSession,
    loaded_image: &LoadedImage,
    adjustments: &serde_json::Value,
) -> Result<(Arc<DynamicImage>, (f32, f32)), String> {
    let geo_hash = source_transform_hash(&loaded_image.image, patched_warped_key(adjustments));

    let warped_arc = {
        let mut cache_lock = develop
            .patched_warped_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        if let Some((hash, img)) = cache_lock.as_ref() {
            if *hash == geo_hash {
                Arc::clone(img)
            } else {
                let new_img = compute_patched_and_warped(loaded_image, adjustments)?;
                *cache_lock = Some((geo_hash, Arc::clone(&new_img)));
                new_img
            }
        } else {
            let new_img = compute_patched_and_warped(loaded_image, adjustments)?;
            *cache_lock = Some((geo_hash, Arc::clone(&new_img)));
            new_img
        }
    };

    let (transformed_img, offset) = crate::adjustment_utils::apply_spatial_transformations(
        Cow::Borrowed(warped_arc.as_ref()),
        adjustments,
    );

    let image = match transformed_img {
        Cow::Borrowed(_) => Arc::clone(&warped_arc),
        Cow::Owned(image) => Arc::new(image),
    };
    Ok((image, offset))
}

pub(crate) fn compute_patched_and_warped(
    loaded_image: &LoadedImage,
    adjustments: &serde_json::Value,
) -> Result<Arc<DynamicImage>, String> {
    let has_patches = crate::image_loader::has_base_retouch(adjustments);

    // A film negative converted before its retouching (`prepare_render_base`).
    let patched_image = if has_patches {
        Cow::Owned(
            rawtonic_engine::image_loader::composite_patches_on_source(
                &loaded_image.image,
                adjustments,
                loaded_image.is_raw,
            )
            .map_err(|e| format!("Failed to composite AI patches: {}", e))?,
        )
    } else {
        rawtonic_engine::negative::apply_for_recipe(
            Cow::Borrowed(loaded_image.image.as_ref()),
            adjustments,
            loaded_image.is_raw,
        )
    };

    let warped = apply_geometry_warp(
        patched_image,
        &rawtonic_engine::negative::converted_base_recipe(adjustments),
        loaded_image.is_raw,
    )?;
    let warped = rawtonic_engine::edge_fringe::apply_for_recipe(warped, adjustments, 1.0)?;
    let blurred = crate::lens_blur::apply_lens_blur(warped, adjustments);

    // No-op geometry/blur/fringe pass returns the input borrow. Retain the shared buffer
    // instead of duplicating hundreds of MB solely to populate another cache.
    Ok(match blurred {
        Cow::Borrowed(_) => Arc::clone(&loaded_image.image),
        Cow::Owned(image) => Arc::new(image),
    })
}

#[tauri::command]
pub(crate) fn cancel_thumbnail_generation(
    thumbnails: tauri::State<ThumbnailState>,
    app_handle: tauri::AppHandle,
) -> Result<(), String> {
    thumbnails.cancelled.store(true, Ordering::SeqCst);
    lock_recover(&thumbnails.manager.queue).clear();
    thumbnails.reset_progress();

    let _ = app_handle.emit(
        "thumbnail-progress",
        serde_json::json!({ "current": 0, "total": 0 }),
    );
    Ok(())
}

/// The warped image masks are computed on (`prepare_shared_warped_mask_image`),
/// cached for the editor photo. Fails only where the warp runs on the GPU
/// and the GPU fails.
pub fn get_cached_full_warped_image(
    state: &AppState,
    develop: &DevelopSession,
    source: &Arc<DynamicImage>,
    is_raw: bool,
    js_adjustments: &serde_json::Value,
) -> Result<Arc<DynamicImage>, String> {
    full_warped_image(state, develop, source, is_raw, js_adjustments, false)
        .expect("only a prewarm skips the build")
}

/// `get_cached_full_warped_image` on a blocking worker, for async commands
/// (a full-resolution warp must not hold an async runtime thread).
pub async fn cached_full_warped_image(
    app_handle: &tauri::AppHandle,
    source: Arc<DynamicImage>,
    is_raw: bool,
    js_adjustments: serde_json::Value,
) -> Result<Arc<DynamicImage>, String> {
    let app_handle = app_handle.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.state::<AppState>();
        let develop = app_handle.state::<DevelopSession>();
        get_cached_full_warped_image(&state, &develop, &source, is_raw, &js_adjustments)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `get_cached_full_warped_image`; a `prewarm` builds nothing for a photo that
/// is not (or no longer) the editor photo and returns `None` then.
fn full_warped_image(
    state: &AppState,
    develop: &DevelopSession,
    source: &Arc<DynamicImage>,
    is_raw: bool,
    js_adjustments: &serde_json::Value,
    prewarm: bool,
) -> Option<Result<Arc<DynamicImage>, String>> {
    let geo_hash = calculate_geometry_hash(js_adjustments);
    // Whether `source` is the editor photo, and its cached warp if so.
    let lookup = || {
        // Only the current editor source may use its full-resolution warp cache.
        // Keep this guard until the cache lookup so a source switch cannot route
        // an old job through the new editor image's cache.
        let original = state
            .source
            .original_image
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !original
            .as_ref()
            .is_some_and(|loaded| Arc::ptr_eq(&loaded.image, source))
        {
            return (false, None);
        }
        let cache = develop
            .full_warped_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        (
            true,
            cache
                .as_ref()
                .and_then(|cache| cache.get(source, is_raw, geo_hash))
                .map(Ok),
        )
    };
    let key = (Arc::as_ptr(source) as usize, is_raw, geo_hash);
    cached_or_built(&develop.full_warped_build, key, lookup, prewarm, |ticket| {
        let warped = crate::mask_generation::prepare_shared_warped_mask_image(
            source,
            is_raw,
            js_adjustments,
        )?;

        let original = state
            .source
            .original_image
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if original
            .as_ref()
            .is_some_and(|loaded| Arc::ptr_eq(&loaded.image, source))
        {
            let mut cache = develop
                .full_warped_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // Another preview may have prepared the same source concurrently. Reuse
            // its identity to keep downstream immutable mask caches effective.
            if let Some(image) = cache
                .as_ref()
                .and_then(|cache| cache.get(source, is_raw, geo_hash))
            {
                return Ok(image);
            }
            // A build for an older geometry that ends last keeps its result
            // to itself instead of replacing the newer one.
            if develop.full_warped_build.may_publish(ticket) {
                *cache = Some(crate::mask_generation::FullWarpedMaskCache::new(
                    source,
                    is_raw,
                    geo_hash,
                    Arc::clone(&warped),
                ));
            }
        }
        Ok(warped)
    })
}

/// The key of a full-resolution warp build: source image, raw curve, geometry.
pub(crate) type WarpBuildKey = (usize, bool, u64);

/// The editor photo's warp builds in progress, by key, so a caller waits only
/// for a build that will serve it.
#[derive(Default)]
pub(crate) struct BuildSlot<K> {
    building: std::sync::Mutex<Vec<K>>,
    done: std::sync::Condvar,
    /// Builds are numbered as they start; the latest started one published.
    started: std::sync::atomic::AtomicU64,
    published: std::sync::atomic::AtomicU64,
}

impl<K: PartialEq> BuildSlot<K> {
    fn is_building(&self, key: &K) -> bool {
        self.building
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(key)
    }

    /// What `lookup` finds, after the build of `key` in progress (if any)
    /// ended; never builds.
    fn after_build<T>(&self, key: &K, lookup: impl Fn() -> Option<T>) -> Option<T> {
        let mut building = self.building.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(found) = lookup() {
                return Some(found);
            }
            if !building.contains(key) {
                return None;
            }
            building = self.done.wait(building).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Whether build `ticket` may publish its result: no build that started
    /// after it (a newer geometry) has. Call it under the lock the result is
    /// stored with, so the decision and the store are one step.
    fn may_publish(&self, ticket: u64) -> bool {
        self.published.fetch_max(ticket, Ordering::SeqCst) <= ticket
    }
}

/// Ends a build in a `BuildSlot` (also on unwind) and wakes its waiters.
struct BuildingGuard<'a, K: PartialEq> {
    slot: &'a BuildSlot<K>,
    key: K,
}

impl<K: PartialEq> Drop for BuildingGuard<'_, K> {
    fn drop(&mut self) {
        let mut building = self.slot.building.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = building.iter().position(|k| *k == self.key) {
            building.swap_remove(i);
        }
        self.slot.done.notify_all();
    }
}

/// The cached value `lookup` finds (it also tells whether the photo is still
/// the editor's), else `build`'s. For the editor photo, a caller whose `key`
/// is being built waits for that build and reuses it (a stroke during a
/// prewarm); any other key builds at once, so a build for a photo or
/// geometry the user already left never holds up the current one. A photo
/// that is not (or no longer) the editor's is built without caching, or not
/// at all for a `prewarm`. `build` gets the build's ticket (`may_publish`;
/// 0 when it must not publish).
fn cached_or_built<K: PartialEq + Clone, T>(
    slot: &BuildSlot<K>,
    key: K,
    lookup: impl Fn() -> (bool, Option<T>),
    prewarm: bool,
    build: impl FnOnce(u64) -> T,
) -> Option<T> {
    let mut building = slot.building.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let (current, cached) = lookup();
        if cached.is_some() {
            return cached;
        }
        if !current {
            drop(building);
            return (!prewarm).then(|| build(0));
        }
        if !building.contains(&key) {
            break;
        }
        building = slot.done.wait(building).unwrap_or_else(|e| e.into_inner());
    }
    building.push(key.clone());
    let ticket = slot.started.fetch_add(1, Ordering::SeqCst) + 1;
    drop(building);
    let _guard = BuildingGuard { slot, key };
    Some(build(ticket))
}

/// The editor wants the Auto Mask source of `path` built ahead of the first
/// stroke (the layers panel is open with Auto Mask on; `None`: no longer).
/// Builds it now from the photo's last final preview recipe; later final
/// previews build it again when the source or its geometry changed
/// (`rewarm_mask_source`).
#[tauri::command]
pub(crate) async fn prewarm_mask_source(
    path: Option<String>,
    app_handle: tauri::AppHandle,
) -> Result<(), String> {
    let develop = app_handle.state::<DevelopSession>();
    *develop
        .mask_source_wanted
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = path.clone();
    let recipe = develop
        .mask_source_recipe
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .filter(|(recipe_path, _)| Some(recipe_path) == path.as_ref());
    let Some((path, recipe)) = recipe else {
        return Ok(());
    };
    tauri::async_runtime::spawn_blocking(move || prewarm_now(&app_handle, &path, &recipe))
        .await
        .map_err(|e| format!("Mask source prewarm failed: {e}"))
}

/// Builds the editor photo's full-resolution mask source (see
/// `get_cached_full_warped_image`) so the first Auto Mask dab does not wait
/// for it (~0.4 s at 40 MP), from a final preview's hydrated `recipe`: the
/// same image and key the stroke would build.
fn prewarm_now(app_handle: &tauri::AppHandle, path: &str, recipe: &serde_json::Value) {
    let state = app_handle.state::<AppState>();
    let develop = app_handle.state::<DevelopSession>();
    let Some(loaded) = state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .filter(|loaded| loaded.path == path)
    else {
        return;
    };
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("mask_source_prewarm");
    full_warped_image(&state, &develop, &loaded.image, loaded.is_raw, recipe, true);
}

/// Whether the editor photo `loaded`'s full-resolution warped image with
/// `js_adjustments`' geometry is cached or being built: an AI mask run then
/// shares it and adds no warp of its own (G74/BRK2 estimates).
pub(crate) fn full_warped_image_shared(
    develop: &DevelopSession,
    loaded: &LoadedImage,
    js_adjustments: &serde_json::Value,
) -> bool {
    let geo_hash = calculate_geometry_hash(js_adjustments);
    let cached = develop
        .full_warped_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|cache| cache.get(&loaded.image, loaded.is_raw, geo_hash).is_some());
    let key = (Arc::as_ptr(&loaded.image) as usize, loaded.is_raw, geo_hash);
    cached || develop.full_warped_build.is_building(&key)
}

/// The decoded photo `loaded`'s full-resolution warped image with
/// `js_adjustments`' geometry when it is shared (`full_warped_image_shared`):
/// the cached one, or the one being built once that build ends. Builds
/// nothing; `None` when nothing holds it (G74 OBJW2: a click holds what it
/// was granted on).
pub(crate) async fn shared_full_warped_image(
    app_handle: &tauri::AppHandle,
    loaded: &LoadedImage,
    js_adjustments: &serde_json::Value,
) -> Option<Arc<DynamicImage>> {
    let (app_handle, image, is_raw) = (app_handle.clone(), loaded.image.clone(), loaded.is_raw);
    let geo_hash = calculate_geometry_hash(js_adjustments);
    tauri::async_runtime::spawn_blocking(move || {
        let develop = app_handle.state::<DevelopSession>();
        let key = (Arc::as_ptr(&image) as usize, is_raw, geo_hash);
        develop.full_warped_build.after_build(&key, || {
            develop
                .full_warped_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(|cache| cache.get(&image, is_raw, geo_hash))
        })
    })
    .await
    .ok()
    .flatten()
}

/// After a final preview: keeps its recipe for `prewarm_mask_source`, and
/// when the editor wants this photo's Auto Mask source and it no longer
/// matches (AI Denoise replaced the source, a lens or geometry edit), builds
/// it again in the background.
fn rewarm_mask_source(
    app_handle: &tauri::AppHandle,
    state: &AppState,
    develop: &DevelopSession,
    loaded: &LoadedImage,
    recipe: Arc<serde_json::Value>,
) {
    *develop
        .mask_source_recipe
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some((loaded.path.clone(), Arc::clone(&recipe)));
    let wanted = develop
        .mask_source_wanted
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_deref()
        == Some(loaded.path.as_str());
    let editor_photo = state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|original| Arc::ptr_eq(&original.image, &loaded.image));
    if !wanted || !editor_photo {
        return;
    }
    let geo_hash = calculate_geometry_hash(&recipe);
    let cached = develop
        .full_warped_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|cache| cache.get(&loaded.image, loaded.is_raw, geo_hash).is_some());
    // The same build already running (a prewarm or a stroke) serves it.
    let key = (Arc::as_ptr(&loaded.image) as usize, loaded.is_raw, geo_hash);
    if cached || develop.full_warped_build.is_building(&key) {
        return;
    }
    let (app_handle, path) = (app_handle.clone(), loaded.path.clone());
    rawtonic_runtime::spawn_render_thread("mask-source-prewarm", move || {
        prewarm_now(&app_handle, &path, &recipe)
    });
}

#[tauri::command]
pub(crate) async fn update_wgpu_transform(
    payload: WgpuTransformPayload,
    gpu: tauri::State<'_, crate::state::gpu::GpuState>,
) -> Result<(), String> {
    let context = match gpu.context_lock().as_ref() {
        Some(c) => c.clone(),
        None => return Ok(()),
    };

    tokio::task::spawn_blocking(move || {
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({
                "stage": "display_transform_update",
                "epoch_ms": crate::performance::epoch_ms(),
                "rect": [payload.x, payload.y, payload.width, payload.height],
                "clip": [payload.clip_x, payload.clip_y, payload.clip_width, payload.clip_height],
                "window": [payload.window_width, payload.window_height],
            })
        );
        let mut display_lock = context.display.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(display) = display_lock.as_mut()
            && payload.selection_only
        {
            let geometry = display.pending_geometry.as_mut();
            geometry.unwrap_or(&mut display.geometry).crop_selection = payload.crop_selection;
            // A stand-in after a lost device stays in the moving selection.
            if display.follow_primary_stand_in() {
                display.render(&context.device, &context.queue);
            }
        } else if let Some(display) = display_lock.as_mut() {
            let rect = [payload.x, payload.y, payload.width, payload.height];
            let geometry = gpu_processing::DisplayGeometry {
                rect,
                crop_rect: payload.crop_rect.unwrap_or(rect),
                crop_rotation: payload.crop_rotation.to_radians(),
                crop_selection: payload.crop_selection,
            };
            display.stop_zoom();
            #[cfg(target_os = "macos")]
            let zoom = payload.zoom.filter(|_| !payload.hold).and_then(|zoom| {
                let duration =
                    std::time::Duration::from_secs_f64((zoom.duration_ms / 1000.0).clamp(0.0, 1.0));
                let serial =
                    display.start_zoom(geometry, duration, payload.viewport, zoom.sharp_width)?;
                Some((serial, zoom.screen_point))
            });
            #[cfg(not(target_os = "macos"))]
            let zoom: Option<()> = None;
            if zoom.is_none() {
                display.viewport = payload.viewport;
            }
            display.viewer_area = payload.viewer_area.or(display.viewer_area);
            display.split_x = payload.split;
            display.split_vertical = payload.split_vertical;
            display.split_offset = payload.split_offset.filter(|o| *o > 0.0).unwrap_or(0.0);
            if payload.split.is_none() {
                display.clear_split_before();
            }
            if payload.hold {
                display.pending_geometry = Some(geometry);
                display.pending_for = payload.path;
            } else {
                display.pending_geometry = None;
                display.pending_for = None;
                if zoom.is_none() {
                    if display.geometry.rect != geometry.rect {
                        rawtonic_rawdecode::gpu_submit::display_moved();
                    }
                    display.geometry = geometry;
                }
                display.apply_geometry();
            }
            display.latest_transform.clip = [
                payload.clip_x,
                payload.clip_y,
                payload.clip_width,
                payload.clip_height,
            ];
            display.latest_transform.window = [payload.window_width, payload.window_height];
            if !payload.hold {
                display.follow_primary_stand_in();
            }
            display.latest_transform.bg_primary = payload.bg_primary;
            display.latest_transform.bg_secondary = payload.bg_secondary;
            #[cfg(target_os = "macos")]
            if let Some((serial, screen_point)) = zoom {
                drop(display_lock);
                crate::zoom_motion::run(context, serial, screen_point);
                return;
            }
            display.latest_transform.pixelated = if payload.pixelated { 1.0 } else { 0.0 };

            context.queue.write_buffer(
                &display.transform_buffer,
                0,
                bytemuck::bytes_of(&display.latest_transform),
            );
            display.render(&context.device, &context.queue);
        }
    })
    .await
    .map_err(|e| format!("Task panicked: {}", e))?;

    Ok(())
}

/// The pixels of a `width` × `height` frame that the normalised region
/// `(x, y, w, h)` covers: its edges rounded and kept inside the frame (the
/// size is taken from the rounded edges, so the region never ends past the
/// frame's last pixel). None when nothing is left.
pub(crate) fn pixel_region(
    (nx, ny, nw, nh): (f32, f32, f32, f32),
    width: u32,
    height: u32,
) -> Option<crate::gpu_processing::Roi> {
    let edge = |v: f32, size: u32| ((v * size as f32).round().max(0.0) as u32).min(size);
    let (x0, y0) = (edge(nx, width), edge(ny, height));
    let (x1, y1) = (edge(nx + nw, width), edge(ny + nh, height));
    (x1 > x0 && y1 > y0).then(|| crate::gpu_processing::Roi {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

/// Prefix of preview errors where rendering itself failed (for example an
/// invalid GPU shader), as opposed to a superseded or not-yet-loaded job.
/// The webview matches it to tell the user instead of keeping a stale frame.
pub(crate) const PREVIEW_RENDER_FAILED: &str = "Preview rendering failed";

/// The error of a preview the renderer could not make at all. Once the
/// graphics device is lost every failure is the loss's, whatever the render
/// met first.
fn render_failed(error: impl std::fmt::Display) -> CommandError {
    let error = error.to_string();
    let lost = error.contains(rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST)
        || rawtonic_gpu::device_start::device_lost();
    CommandError::new(
        if lost {
            ErrorCode::DeviceLost
        } else {
            ErrorCode::RenderFailed
        },
        format!("{PREVIEW_RENDER_FAILED}: {error}"),
    )
}

/// The error of a preview render that ended without a frame: a frame a
/// newer request replaced while it waited for graphics
/// (`gpu_processing::supersedable`) is answered as a superseded job, which
/// the editor never reports; anything else failed (`render_failed`).
fn preview_render_error(error: String) -> CommandError {
    if gpu_processing::is_superseded(&error) {
        CommandError::cancelled(error)
    } else {
        render_failed(error)
    }
}

/// The image Develop renders from: the full decode, or until it is in the
/// photograph's preview proxy (preview_proxy.rs), with `source_scale` proxy
/// pixels per full-resolution pixel and the full-resolution size.
pub(crate) fn preview_source(state: &AppState) -> Result<(LoadedImage, f32, (u32, u32)), String> {
    let full_source = state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    Ok(match full_source {
        Some(loaded) => {
            let dims = loaded.image.dimensions();
            (loaded, 1.0_f32, dims)
        }
        None => {
            let current = state
                .source
                .current_source
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let proxy = state
                .source
                .proxy_image
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .filter(|proxy| proxy.path == current)
                .ok_or("No original image loaded")?;
            let scale = proxy.image.width() as f32 / proxy.full_width.max(1) as f32;
            (
                LoadedImage {
                    path: proxy.path,
                    image: proxy.image,
                    is_raw: proxy.is_raw,
                    decode: None,
                    preview_decode: proxy.made_for,
                    ai_denoise: None,
                    decoder: None,
                    measures: proxy.measures,
                },
                scale,
                (proxy.full_width, proxy.full_height),
            )
        }
    })
}

/// A stored preview (in memory, else on disk) of `open_loaded`'s photo
/// decoded as `variant`, at its full size `full_dims`: what a comparison
/// shows when the RAW cannot be read (`preview_source_for_recipe`).
fn stored_comparison_source(
    state: &AppState,
    open_loaded: &LoadedImage,
    variant: crate::image_loader::DecodeVariant,
    settings: &crate::app_settings::AppSettings,
    recipe: &serde_json::Value,
    source_scale: f32,
    full_dims: (u32, u32),
) -> Option<(LoadedImage, f32, (u32, u32))> {
    let (source_path, _) = parse_virtual_path(&open_loaded.path);
    let want_transmission = variant.raw_transmission;
    if let Some(proxy) = state
        .source
        .proxy_memory
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&open_loaded.path, variant)
        .filter(|p| (p.full_width, p.full_height) == full_dims)
    {
        let scale = proxy.image.width() as f32 / proxy.full_width.max(1) as f32;
        return Some((
            LoadedImage {
                path: open_loaded.path.clone(),
                image: proxy.image,
                is_raw: true,
                decode: None,
                preview_decode: proxy.made_for,
                ai_denoise: None,
                decoder: None,
                measures: proxy.measures,
            },
            scale,
            (proxy.full_width, proxy.full_height),
        ));
    }
    let kinds = if source_scale >= 1.0 {
        [
            crate::preview_proxy::ProxyKind::Full,
            crate::preview_proxy::ProxyKind::Standard,
        ]
    } else {
        [
            crate::preview_proxy::ProxyKind::Standard,
            crate::preview_proxy::ProxyKind::Full,
        ]
    };
    for kind in kinds {
        if let Some(proxy) =
            crate::preview_proxy::read_kind(&source_path, kind, settings, Some(recipe))
        {
            let proxy_variant = crate::preview_proxy::variant_of_key(&proxy.key.decoder);
            if proxy_variant.raw_transmission == want_transmission
                && (proxy.full_width, proxy.full_height) == full_dims
            {
                let scale = proxy.image.width() as f32 / proxy.full_width.max(1) as f32;
                return Some((
                    LoadedImage {
                        path: open_loaded.path.clone(),
                        image: Arc::new(proxy.image),
                        is_raw: true,
                        decode: None,
                        preview_decode: Some(proxy_variant),
                        ai_denoise: None,
                        decoder: None,
                        measures: proxy.measures,
                    },
                    scale,
                    (proxy.full_width, proxy.full_height),
                ));
            }
        }
    }
    None
}

/// `preview_source` matched to `recipe`'s RAW decode mode.
///
/// When the open RAW was decoded in camera-RGB transmission for an active
/// Negative edit (or vice versa), a comparison recipe with the opposite
/// Negative state (Before/After split or held `\` Before peek) needs the
/// matching RAW decode so the original RAW is not shown un-white-balanced
/// and a Negative recipe is not inverted from a white-balanced decode.
/// When the RAW is offline, uses a matching stored preview proxy if available
/// or returns `Err` rather than showing a wrong-mode preview as Before.
fn preview_source_for_recipe(
    state: &AppState,
    develop: &DevelopSession,
    settings: &crate::app_settings::AppSettings,
    recipe: &serde_json::Value,
    open: (LoadedImage, f32, (u32, u32)),
) -> Result<(LoadedImage, f32, (u32, u32)), String> {
    let (open_loaded, source_scale, full_dims) = open;
    if !open_loaded.is_raw {
        return Ok((open_loaded, source_scale, full_dims));
    }
    let want_transmission = rawtonic_engine::negative::is_active(recipe);
    let Some(mut variant) = open_loaded
        .decode
        .or(open_loaded.preview_decode)
        .filter(|v| v.raw_transmission != want_transmission)
    else {
        return Ok((open_loaded, source_scale, full_dims));
    };
    variant.raw_transmission = want_transmission;
    let (source_path, _) = parse_virtual_path(&open_loaded.path);
    // Offline, or gone since it opened (a drive disconnected): a matching
    // stored preview, else an error, never the open decode of the other mode.
    let stored = |open_loaded: &LoadedImage| {
        stored_comparison_source(
            state,
            open_loaded,
            variant,
            settings,
            recipe,
            source_scale,
            full_dims,
        )
        .ok_or_else(|| {
            "Before comparison is unavailable while this RAW file is offline".to_string()
        })
    };
    if is_offline(state, &open_loaded) {
        return stored(&open_loaded);
    }
    let source_str = source_path.to_string_lossy().to_string();
    let decoder = open_loaded
        .decoder
        .clone()
        .unwrap_or_else(|| crate::image_loader::decode_preferences(settings));
    let key = crate::image_loader::decoded_cache_key_for(&source_str, None, variant, &decoder);
    let cached = develop
        .decoded_image_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_measured(&key);
    let (image, measures) = if let Some((image, _, measures)) = cached {
        (image, measures)
    } else {
        let Ok(bytes) = read_file_mapped(&source_path) else {
            return stored(&open_loaded);
        };
        let Ok((image, measures)) = crate::image_loader::load_base_image_measured_for(
            &bytes,
            &source_str,
            false,
            settings,
            None,
            None,
            None,
            Some(variant),
        ) else {
            return stored(&open_loaded);
        };
        let exif = crate::exif_processing::read_exif_data(&source_str, &bytes);
        let image = Arc::new(image);
        develop
            .decoded_image_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, Arc::clone(&image), exif, measures);
        (image, measures)
    };
    if image.dimensions() != open_loaded.image.dimensions() {
        return Ok((open_loaded, source_scale, full_dims));
    }
    let dims = image.dimensions();
    Ok((
        LoadedImage {
            path: open_loaded.path,
            image,
            is_raw: true,
            decode: Some(variant),
            preview_decode: None,
            ai_denoise: None,
            decoder: Some(decoder),
            measures,
        },
        1.0,
        dims,
    ))
}

/// `geometry` with the photo's size for a render from `preview_source`:
/// the full decode's own when `loaded` is it (which also places imported
/// Lightroom masks, `PhotoGeometry::with_decoded_size`), else the size a
/// preview proxy records.
pub(crate) fn source_size(
    geometry: PhotoGeometry,
    loaded: &LoadedImage,
    full_dims: (u32, u32),
) -> PhotoGeometry {
    if loaded.image.dimensions() == full_dims {
        geometry.with_decoded_size(full_dims.0, full_dims.1)
    } else {
        geometry.with_photo_size(full_dims.0 as f64, full_dims.1 as f64)
    }
}

fn is_offline(state: &AppState, loaded_image: &LoadedImage) -> bool {
    state
        .source
        .offline_source
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_deref()
        == Some(loaded_image.path.as_str())
}

/// Whether `loaded_image` at `source_scale` is shown only until the decode
/// is in: online, a reduced source (the decode's draft or a stored proxy).
/// Its base does not measure the automatic lateral CA
/// (`build_reduced_preview_base`) and is cached apart.
pub(crate) fn interim_source(
    state: &AppState,
    loaded_image: &LoadedImage,
    source_scale: f32,
) -> bool {
    source_scale < 1.0 && !is_offline(state, loaded_image)
}

/// The preview base (warped, cropped, retouched source at `build_dim`) for
/// `adjustments`, from the reusable previews or built and kept there.
/// `base_adjustments` may differ by a draft flag only.
#[allow(clippy::too_many_arguments)]
fn preview_base(
    state: &AppState,
    develop: &DevelopSession,
    loaded_image: &LoadedImage,
    source_scale: f32,
    full_dims: (u32, u32),
    adjustments: &serde_json::Value,
    base_adjustments: &serde_json::Value,
    build_dim: u32,
    keep_drag: bool,
    preparation_key: u64,
) -> Result<preview_cache::PreviewBase, String> {
    let offline = is_offline(state, loaded_image);
    // Its base is kept apart: the same proxy may turn out to be an offline
    // photograph's lasting source.
    let interim = source_scale < 1.0 && !offline;
    let cache_key = if interim {
        preview_cache::interim_key(preparation_key)
    } else {
        preparation_key
    };
    // Read before the lookup: a base found or built across a release is
    // not taken for one after it (review r1).
    let releases = crate::memory_broker::frame_cache_releases();
    let reusable = develop
        .reusable_previews
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&loaded_image.image, cache_key, build_dim);
    if let Some(preview) = reusable {
        // Every release empties the reusable bases: this one is there
        // (G74/BRK4).
        if !interim {
            crate::memory_broker::note_frame_base_built(releases);
        }
        return Ok(preview);
    }
    let preview = if source_scale < 1.0 {
        // Steps that need the full image wait for it (the frontend
        // renders again when the decode is in). An offline
        // photograph gets no decode: its Standard preview is
        // retouched and blurred at its own resolution.
        let (full_width, full_height) = full_dims;
        let needs_full = crate::image_loader::has_base_retouch(adjustments)
            || rawtonic_engine::negative::is_active(adjustments)
            || adjustments[effects::LENS_BLUR_ENABLED.name()]
                .as_bool()
                .unwrap_or(false);
        if needs_full && !offline {
            return Err("The photograph is still loading".to_string());
        }
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("preview_proxy_base");
        let scale = reduced_preview_scale(full_width, full_height, adjustments, build_dim)
            .unwrap_or(source_scale);
        build_reduced_preview_base(
            &loaded_image.image,
            source_scale,
            full_dims,
            base_adjustments,
            loaded_image.is_raw,
            build_dim,
            scale,
            interim,
            None,
            None,
        )?
    } else if keep_drag
        && let Some(base) = drag::preview(develop, loaded_image, base_adjustments, build_dim)?
    {
        base
    } else {
        if keep_drag {
            *lock_recover(&develop.drag_source) = None;
        }
        generate_shared_transformed_preview(
            develop,
            loaded_image,
            base_adjustments,
            build_dim,
            preparation_key,
        )?
    };
    // A base built from the full decode, not served from a cache: the frame
    // builds the caches a release let go (G74/BRK4).
    if !interim {
        crate::memory_broker::note_frame_base_built(releases);
    }
    develop
        .reusable_previews
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(&loaded_image.image, cache_key, build_dim, preview.clone());
    Ok(preview)
}

/// Tone targets' sample: the colours (linear sRGB, signed: the working gamut
/// reaches beyond sRGB) the photo's region and point curves receive in the
/// pixels around a point of the shown preview (`preview_sample_roi`), each
/// on its own so the frontend averages them in the curve's input space,
/// rendered from the preview base with those curves and everything after
/// them left out
/// (`point_curve::curve_input_probe`), so layer curves, LUTs and view states
/// do not hide it. Rendered in ProPhoto, whose cube holds the working gamut,
/// so nothing beyond sRGB is clipped. `adjustments` is the recipe (without
/// view states). None while no preview base of the current recipe's
/// geometry is cached.
#[tauri::command]
pub async fn sample_curve_input(
    path: String,
    normalized_x: f64,
    normalized_y: f64,
    adjustments: serde_json::Value,
    app_handle: tauri::AppHandle,
) -> Result<Option<Vec<[f64; 3]>>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let recipe = rawtonic_engine::point_curve::curve_input_probe(&adjustments);
        let image = render_probe(
            &app_handle,
            &path,
            recipe,
            ProbeArea::Point(normalized_x, normalized_y),
            ProbeOutput::Space(rawtonic_engine::output_color_space::OutputColorSpace::ProPhoto),
            "sample_curve_input",
        )?;
        Ok(image.map(|image| prophoto_pixels(image.to_rgba8().as_raw())))
    })
    .await
    .map_err(|error| format!("Curve input sampling task failed: {error}"))?
}

/// What Levels receive around a point (sRGB display values clipped to the
/// cube, before Levels): 0–255 per channel with the fractions of 16-bit
/// codes rounded half up, for the black and white point pickers. Two
/// renders of the shown preview's display path (`levels_precise_probe`),
/// whose shader is warm and whose retained blurs and masks it reuses; a
/// variant without the probe (the general shader standing in) gives its
/// 8-bit values. `adjustments` is the recipe (without view states); its
/// levels do not matter. None while no preview base of the recipe's
/// geometry is cached.
#[tauri::command]
pub async fn sample_levels_input(
    path: String,
    normalized_x: f64,
    normalized_y: f64,
    adjustments: serde_json::Value,
    app_handle: tauri::AppHandle,
) -> Result<Option<Vec<[f64; 3]>>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("sample_levels_input");
        let recipe = levels_input_probe(&adjustments);
        // One marker for the whole pass (`ColorNoiseView::with_shown_mark`); a
        // frame nobody sees writes none.
        let develop = app_handle.state::<DevelopSession>();
        let view = &develop.color_noise_view;
        sample_levels_with(|outputs| {
            view.with_shown_mark(|shown| {
                render_probes(
                    &app_handle,
                    &path,
                    recipe.clone(),
                    ProbeArea::Point(normalized_x, normalized_y),
                    outputs,
                    "sample_levels_input",
                    shown,
                )
            })
            .unwrap_or_else(|| {
                log::warn!("Levels picker: the shown frame changed; sampled again");
                Err(gpu_processing::PREVIEW_PROCESSOR_CHANGED.to_string())
            })
        })
    })
    .await
    .map_err(|error| format!("Levels input sampling task failed: {error}"))?
}

fn sample_levels_with(
    mut render: impl FnMut(&[ProbeOutput]) -> Result<Option<Vec<image::DynamicImage>>, String>,
) -> Result<Option<Vec<[f64; 3]>>, String> {
    for _ in 0..3 {
        let images = match render(&[
            ProbeOutput::LevelsPrecise { low: false },
            ProbeOutput::LevelsPrecise { low: true },
        ]) {
            Ok(Some(images)) => images,
            Ok(None) => return Ok(None),
            Err(error) if error == gpu_processing::PREVIEW_PROCESSOR_CHANGED => {
                log::warn!("Levels picker: preview processor changed; sampled again");
                continue;
            }
            Err(error) => return Err(error),
        };
        let [first, low] =
            <[_; 2]>::try_from(images).map_err(|_| "Expected two Levels picker renders")?;
        let first = first.to_rgba8();
        let Some(marked) = levels_probe_marked(first.as_raw()) else {
            break;
        };
        if let Some(values) = levels_input_codes(marked, low.to_rgba8().as_raw()) {
            return Ok(Some(values));
        }
        log::warn!("Levels picker: the two renders do not pair; sampled again");
    }
    // No consistent 16-bit pair: use the histogram's 8-bit probe.
    log::warn!("Levels picker: no 16-bit probe pair; 8-bit sample");
    let Some(image) =
        render(&[ProbeOutput::LevelsInput])?.and_then(|images| images.into_iter().next())
    else {
        return Ok(None);
    };
    Ok(Some(
        image
            .to_rgba8()
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [0, 1, 2].map(|c| f64::from(p[c])))
            .collect(),
    ))
}

/// The high bytes of the Levels pickers' probe, when every pixel carries
/// its mark (alpha 0; shader `levels_precise_probe_pixel`).
fn levels_probe_marked(high: &[u8]) -> Option<&[[u8; 4]]> {
    let high = high.as_chunks::<4>().0;
    (!high.is_empty() && high.iter().all(|p| p[3] == 0)).then_some(high)
}

/// The check byte the low render's alpha carries for the high bytes `h`
/// (shader `levels_precise_probe_pixel`).
fn levels_probe_check(h: &[u8; 4]) -> u8 {
    ((u32::from(h[0]) + 7 * u32::from(h[1]) + 31 * u32::from(h[2])) & 255) as u8
}

/// The probe's two renders as display values (0–255 with the 16-bit
/// codes' fractions); None unless every low pixel carries its high
/// pixel's check byte (both from one render).
fn levels_input_codes(high: &[[u8; 4]], low: &[u8]) -> Option<Vec<[f64; 3]>> {
    let low = low.as_chunks::<4>().0;
    (high.len() == low.len()
        && high
            .iter()
            .zip(low)
            .all(|(h, l)| l[3] == levels_probe_check(h)))
    .then(|| {
        high.iter()
            .zip(low)
            .map(|(h, l)| {
                [0, 1, 2].map(|c| {
                    f64::from(u16::from(h[c]) << 8 | u16::from(l[c])) * 255.0 / f64::from(u16::MAX)
                })
            })
            .collect()
    })
}

/// The mixer whose input a colour target of the targeted adjustment samples
/// (`mixer` of [`sample_mixer_input`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MixerProbe {
    /// The colour mixer (Hue, Saturation, Luminance targets).
    ColorMixer,
    /// The B&W mix.
    BlackAndWhite,
}

/// The colour a mixer receives around a point: its Oklab hue in degrees
/// (0–360, the hue the shader's band weights use) and chroma.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct MixerSample {
    pub hue: f64,
    pub chroma: f64,
}

/// Colour targets' sample: the colour the colour mixer (`apply_hsl_panel`)
/// or the B&W mix receives in the pixels around a point of the shown
/// preview (`preview_sample_roi`), so white balance, tone, calibration and
/// everything else before the mixer count (the preview base alone is the
/// colour before them). `adjustments` is the recipe (without view states).
/// None while no preview base of the recipe's geometry is cached, or when the
/// render had no display variant with the probe (the frontend then samples
/// the preview base).
#[tauri::command]
pub async fn sample_mixer_input(
    path: String,
    normalized_x: f64,
    normalized_y: f64,
    adjustments: serde_json::Value,
    mixer: MixerProbe,
    app_handle: tauri::AppHandle,
) -> Result<Option<MixerSample>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let image = render_probe(
            &app_handle,
            &path,
            adjustments,
            ProbeArea::Point(normalized_x, normalized_y),
            ProbeOutput::Mixer(mixer),
            "sample_mixer_input",
        )?;
        Ok(image.and_then(|image| mixer_sample(image.to_rgba8().as_raw())))
    })
    .await
    .map_err(|error| format!("Mixer input sampling task failed: {error}"))?
}

/// The colour editor's input around a point (`sample_color_range_input`):
/// per pixel of the picker's block, the colour entering the edited ranges
/// as signed linear sRGB (unclipped in the working gamut: before the
/// photo's ranges, or for a mask layer after the photo's ranges and the
/// layers below it), and the layer's mask influence (1 for the photo's
/// ranges).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ColorRangeInput {
    pub pixels: Vec<[f64; 3]>,
    pub influence: Vec<f64>,
    /// Columns and rows of `pixels` (row-major) when they were developed at
    /// full resolution; None for the preview's 11 × 11 block.
    pub size: Option<[u32; 2]>,
}

/// The target colour solve's sample: what the colour editor of the photo
/// (`layer` None) or of mask layer `layer` receives in the picker's block
/// around a point (`block`: the block the eyedropper read, normalised to the
/// shown photograph; else the eyedropper's block on the cached preview
/// base), in two probe passes (shader `color_range_probe_pixel`: 16 bits per
/// channel over two 8-bit renders, the second with the influence).
/// Developed at full resolution as the export develops it
/// ([`target_block`]); for a recipe whose export pixels a region cannot
/// show (AI Denoise) from the cached preview base instead, as the picker
/// reads it. `adjustments` is the recipe (without view states). None while
/// no preview base is cached, for a layer that draws no mask, or when the
/// render had no variant with the probe.
#[tauri::command]
pub async fn sample_color_range_input(
    path: String,
    normalized_x: f64,
    normalized_y: f64,
    block: Option<[f32; 4]>,
    adjustments: serde_json::Value,
    layer: Option<String>,
    app_handle: tauri::AppHandle,
) -> Result<Option<ColorRangeInput>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut recipe = adjustments;
        normalize_editor_recipe(&app_handle.state::<DevelopSession>(), &mut recipe);
        let Some(slot) = color_range_slot(&recipe, layer.as_deref()) else {
            return Ok(None);
        };
        let point = (normalized_x, normalized_y);
        let full = |low: bool| match target_block(
            &app_handle,
            &path,
            point,
            block,
            recipe.clone(),
            Some(image_processing::color_range_input_probe(slot, low)),
        )? {
            Measured::Pixels(pixels, size) => Ok::<_, String>(Some((pixels, size))),
            Measured::NotTheExport | Measured::Unavailable => Ok(None),
        };
        if let (Some((high, size)), Some((low, _))) = (full(false)?, full(true)?) {
            return Ok(
                color_range_input(high.as_flattened(), low.as_flattened()).map(|input| {
                    ColorRangeInput {
                        size: Some(size),
                        ..input
                    }
                }),
            );
        }
        // The preview's own block, as the picker reads it.
        let preview = |low: bool| {
            render_probe(
                &app_handle,
                &path,
                recipe.clone(),
                ProbeArea::Point(normalized_x, normalized_y),
                ProbeOutput::ColorRanges { slot, low },
                "sample_color_range_input",
            )
        };
        let Some(high) = preview(false)? else {
            return Ok(None);
        };
        let Some(low) = preview(true)? else {
            return Ok(None);
        };
        Ok(color_range_input(
            high.to_rgba8().as_raw(),
            low.to_rgba8().as_raw(),
        ))
    })
    .await
    .map_err(|error| format!("Colour editor input sampling task failed: {error}"))?
}

/// The renderer's slot of the colour editor of the photo (`layer` None: 0)
/// or of mask layer `layer` (its index among the layers that draw a mask,
/// + 1); None for a layer that draws none.
fn color_range_slot(recipe: &serde_json::Value, layer: Option<&str>) -> Option<u32> {
    let Some(id) = layer else { return Some(0) };
    mask_definitions_from_json(recipe)
        .iter()
        .filter(|mask| mask.produces_bitmap())
        .take(image_processing::MAX_MASKS)
        .position(|mask| mask.id == id)
        .map(|index| index as u32 + 1)
}

/// The picker's block around a normalised point: the 11 × 11 preview pixels
/// `preview_sample_roi` reads on a `base`-sized preview base, snapped to its
/// grid as the eyedropper is, normalised to the photograph (x, y, w, h).
fn pick_block((x, y): (f64, f64), base: (u32, u32)) -> Option<[f32; 4]> {
    let roi = gpu_processing::preview_sample_roi(base.0, base.1, x, y)?;
    let (w, h) = (base.0 as f32, base.1 as f32);
    Some([
        roi.x as f32 / w,
        roi.y as f32 / h,
        roi.width as f32 / w,
        roi.height as f32 / h,
    ])
}

/// What a target block's development gave.
enum Measured {
    /// RGBA8 pixels (row-major) and their columns and rows.
    Pixels(Vec<[u8; 4]>, [u32; 2]),
    /// A region cannot show the export's pixels for this recipe (AI
    /// Denoise: a region's source is the decode without it).
    NotTheExport,
    /// No preview base, another photograph loaded, a block outside it.
    Unavailable,
}

/// The pixels of `recipe` (normalised, without view states) in a block of
/// the shown photograph, developed at full resolution as the export
/// develops it (`multi_view::develop_target_block`: a zoomed region at 100 %
/// with the render's reach) in sRGB, or the shader's `probe` there. `block`
/// (normalised x, y, w, h) is the block the eyedropper read; without it, the
/// eyedropper's block around `point` on the cached preview base.
fn target_block(
    app_handle: &tauri::AppHandle,
    path: &str,
    point: (f64, f64),
    block: Option<[f32; 4]>,
    recipe: serde_json::Value,
    probe: Option<u32>,
) -> Result<Measured, String> {
    let state = app_handle.state::<AppState>();
    let develop = app_handle.state::<DevelopSession>();
    let (loaded_image, _, (full_w, full_h)) = preview_source(&state)?;
    if loaded_image.path != path {
        return Ok(Measured::Unavailable);
    }
    let block = match block {
        Some(block) => Some(block),
        None => develop
            .cached_preview
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|c| c.source.ptr_eq(&Arc::downgrade(&loaded_image.image)))
            .and_then(|c| pick_block(point, c.image.dimensions())),
    };
    let Some([bx, by, bw, bh]) =
        block.filter(|b| b.iter().all(|v| v.is_finite()) && b[2] > 0.0 && b[3] > 0.0)
    else {
        return Ok(Measured::Unavailable);
    };
    let (shown_w, shown_h) = crate::multi_view::shown_size_of(&recipe, full_w, full_h);
    let shown_block = [bx * shown_w, by * shown_h, bw * shown_w, bh * shown_h];
    Ok(
        match crate::multi_view::develop_target_block(
            app_handle,
            path,
            shown_block,
            (shown_w, shown_h),
            recipe,
            rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
            probe,
        )? {
            None => Measured::NotTheExport,
            Some((pixels, _)) if pixels.is_empty() => Measured::Unavailable,
            Some((pixels, size)) => Measured::Pixels(pixels, size),
        },
    )
}

/// The target colour's measurement (`sample_color_range_result`): sRGB
/// display values 0–255 per pixel, or why there are none.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ColorRangeResult {
    pub pixels: Vec<[f64; 3]>,
    /// "notTheExport" when a region cannot show the export's pixels for this
    /// recipe (AI Denoise); None with pixels.
    pub unmeasured: Option<&'static str>,
}

/// The target colour's measurement: `adjustments` (the recipe as it would
/// be applied, without view states) developed in the eyedropper's `block`
/// as the export develops it ([`target_block`]), with every tool and mask
/// layer, as sRGB display values. The target solve corrects its sliders on
/// it and its readout states it. None when nothing could be developed.
#[tauri::command]
pub async fn sample_color_range_result(
    path: String,
    normalized_x: f64,
    normalized_y: f64,
    block: Option<[f32; 4]>,
    adjustments: serde_json::Value,
    app_handle: tauri::AppHandle,
) -> Result<Option<ColorRangeResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut recipe = adjustments;
        normalize_editor_recipe(&app_handle.state::<DevelopSession>(), &mut recipe);
        Ok(
            match target_block(
                &app_handle,
                &path,
                (normalized_x, normalized_y),
                block,
                recipe,
                None,
            )? {
                Measured::Pixels(pixels, _) => Some(ColorRangeResult {
                    pixels: pixels
                        .iter()
                        .map(|p| [p[0], p[1], p[2]].map(f64::from))
                        .collect(),
                    unmeasured: None,
                }),
                Measured::NotTheExport => Some(ColorRangeResult {
                    pixels: Vec::new(),
                    unmeasured: Some("notTheExport"),
                }),
                Measured::Unavailable => None,
            },
        )
    })
    .await
    .map_err(|error| format!("Colour editor result sampling task failed: {error}"))?
}

/// The colour editor probe's two renders as colours and influences (shader
/// `color_range_probe_pixel`): 16-bit codes of sqrt(linear ProPhoto), high
/// bytes in `high` (alpha 0 marks the probe), low bytes and the influence in
/// `low`. None without pixels, for renders of different sizes or when a
/// pixel of `high` is no probe pixel.
fn color_range_input(high: &[u8], low: &[u8]) -> Option<ColorRangeInput> {
    let high = high.as_chunks::<4>().0;
    let low = low.as_chunks::<4>().0;
    if high.is_empty() || high.len() != low.len() || high.iter().any(|p| p[3] != 0) {
        return None;
    }
    // The shader's `prophoto_to_srgb`, the inverse of the matrix it encoded with.
    const TO_SRGB: [[f64; 3]; 3] = [
        [2.0340763, -0.7273343, -0.3067417],
        [-0.2288135, 1.2317302, -0.0029169],
        [-0.0085698, -0.1532866, 1.1618565],
    ];
    let pixels = high
        .iter()
        .zip(low)
        .map(|(h, l)| {
            let pro: [f64; 3] = std::array::from_fn(|c| {
                let code = f64::from(u16::from(h[c]) << 8 | u16::from(l[c])) / 65535.0;
                code * code
            });
            std::array::from_fn(|r| (0..3).map(|c| TO_SRGB[r][c] * pro[c]).sum())
        })
        .collect();
    let influence = low.iter().map(|p| f64::from(p[3]) / 255.0).collect();
    Some(ColorRangeInput {
        pixels,
        influence,
        size: None,
    })
}

/// The mean of a mixer probe's pixels (shader `mixer_probe_pixel`: r chroma
/// × 4, g/b the hue direction, alpha 0): hue directions weighted by chroma,
/// as the mean Oklab a/b. None without pixels or when a pixel is not a probe
/// pixel (a pipeline without the probe rendered the photo).
fn mixer_sample(rgba: &[u8]) -> Option<MixerSample> {
    let pixels = rgba.as_chunks::<4>().0;
    if pixels.is_empty() || pixels.iter().any(|p| p[3] != 0) {
        return None;
    }
    let (a, b) = pixels.iter().fold((0.0, 0.0), |(a, b), p| {
        let chroma = f64::from(p[0]) / 255.0 / 4.0;
        let direction = |v: u8| (f64::from(v) / 255.0 - 0.5) * 2.0;
        (a + chroma * direction(p[1]), b + chroma * direction(p[2]))
    });
    let n = pixels.len() as f64;
    let (a, b) = (a / n, b / n);
    Some(MixerSample {
        hue: b.atan2(a).to_degrees().rem_euclid(360.0),
        chroma: a.hypot(b),
    })
}

/// Levels' histogram (Capture One shows the tool's input): counts per 8-bit
/// display level of red, green and blue (every pixel, as the main histogram
/// counts; the panel smooths them as the main one) of the shown
/// preview base rendered up to Levels (the curves' probe,
/// `point_curve::curve_input_probe`, without the levels, stopped where
/// Levels act: `LEVELS_INPUT_PROBE`), the display values Levels receive. `adjustments` is the
/// recipe (without view states); its levels do not matter, so the frontend
/// asks again only when another adjustment changes. None while no preview
/// base of the recipe's geometry is cached.
#[tauri::command]
pub async fn levels_input_histogram(
    path: String,
    adjustments: serde_json::Value,
    app_handle: tauri::AppHandle,
) -> Result<Option<[Vec<u32>; 3]>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("levels_input_histogram");
        let Some(image) = render_probe(
            &app_handle,
            &path,
            levels_input_probe(&adjustments),
            ProbeArea::Whole,
            ProbeOutput::LevelsInput,
            "levels_input_histogram",
        )?
        else {
            return Ok(None);
        };
        Ok(Some(level_counts(&image)))
    })
    .await
    .map_err(|error| format!("Levels histogram task failed: {error}"))?
}

/// The recipe Levels' input renders from: the curves' probe (curves,
/// region curve, display LUT, grain and view states left out) without the
/// levels.
fn levels_input_probe(adjustments: &serde_json::Value) -> serde_json::Value {
    let mut recipe = rawtonic_engine::point_curve::curve_input_probe(adjustments);
    if let Some(recipe) = recipe.as_object_mut() {
        recipe.remove("levels");
    }
    recipe
}

/// Per-channel counts of 8-bit levels over every pixel (as the main
/// histogram counts them).
fn level_counts(image: &image::DynamicImage) -> [Vec<u32>; 3] {
    let counts = scopes::histogram_counts(
        image,
        scopes::ScopeSpace::of(rawtonic_engine::output_color_space::OutputColorSpace::Srgb),
    );
    [
        counts.red.to_vec(),
        counts.green.to_vec(),
        counts.blue.to_vec(),
    ]
}

/// What a probe render covers: the pixels around a point of the shown
/// preview (`preview_sample_roi`) or the whole preview base.
enum ProbeArea {
    Point(f64, f64),
    Whole,
}

/// What a probe render stores: the finished colour in an output space, or
/// Levels' input (sRGB display values clipped to the cube, before any
/// output mapping: `LEVELS_INPUT_PROBE`).
enum ProbeOutput {
    Space(rawtonic_engine::output_color_space::OutputColorSpace),
    LevelsInput,
    /// Levels' input as 16-bit codes, one of the pickers' two renders
    /// (`levels_precise_probe`).
    LevelsPrecise {
        low: bool,
    },
    /// A mixer's input (`MIXER_INPUT_PROBE`, `BW_INPUT_PROBE`).
    Mixer(MixerProbe),
    /// The colour editor's input of renderer slot `slot` (0: the photo's
    /// ranges, else a mask layer's), one of its two renders
    /// (`COLOR_RANGE_INPUT_PROBE`).
    ColorRanges {
        slot: u32,
        low: bool,
    },
}

/// Renders `recipe` (a probe of the current recipe, without view states)
/// from the cached preview base the shown frame was built from, with the
/// layers' masks as the preview draws them, as `output` says. None when `path` is
/// not the loaded photo or no preview base of the recipe's geometry is
/// cached.
fn render_probe(
    app_handle: &tauri::AppHandle,
    path: &str,
    recipe: serde_json::Value,
    area: ProbeArea,
    output: ProbeOutput,
    caller_id: &str,
) -> Result<Option<image::DynamicImage>, String> {
    Ok(
        render_probes(app_handle, path, recipe, area, &[output], caller_id, None)?
            .and_then(|images| images.into_iter().next()),
    )
}

/// [`render_probe`] for each of `outputs`, all from the same preview base
/// and masks. Paired renders also pin their first preview pipeline. The pickers'
/// renders (`sample_levels_input`) take the base the last preview frame
/// rendered from when that was one with its colour noise reduction
/// applied at full resolution (`color_noise_view::shown_corrected_base`),
/// at Color 0, as that frame renders; `picker` is their marker.
fn render_probes(
    app_handle: &tauri::AppHandle,
    path: &str,
    mut recipe: serde_json::Value,
    area: ProbeArea,
    outputs: &[ProbeOutput],
    caller_id: &str,
    picker: Option<Weak<image::DynamicImage>>,
) -> Result<Option<Vec<image::DynamicImage>>, String> {
    let state = app_handle.state::<AppState>();
    let develop = app_handle.state::<DevelopSession>();
    let gpu = app_handle.state::<crate::state::gpu::GpuState>();
    let context = get_or_init_gpu_context(&gpu, app_handle)?;
    normalize_editor_recipe(&develop, &mut recipe);
    let (open_loaded, open_scale, open_dims) = preview_source(&state)?;
    if open_loaded.path != path {
        return Ok(None);
    }
    let settings = crate::state::settings::current(app_handle);
    let Ok((loaded_image, source_scale, full_dims)) = preview_source_for_recipe(
        &state,
        &develop,
        &settings,
        &recipe,
        (open_loaded, open_scale, open_dims),
    ) else {
        return Ok(None);
    };
    let transform_hash = calculate_transform_hash(&recipe);
    let Some((base, scale, unscaled_crop_offset, preview_measures)) = develop
        .cached_preview
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|c| c.source.ptr_eq(&Arc::downgrade(&loaded_image.image)))
        .filter(|c| c.transform_hash == transform_hash)
        .map(|c| {
            (
                Arc::clone(&c.image),
                c.scale,
                c.unscaled_crop_offset,
                c.measures,
            )
        })
    else {
        return Ok(None);
    };
    let (width, height) = base.dimensions();
    let roi = match area {
        ProbeArea::Point(x, y) => {
            let Some(roi) = gpu_processing::preview_sample_roi(width, height, x, y) else {
                return Ok(None);
            };
            Some(roi)
        }
        ProbeArea::Whole => None,
    };
    // The layers' masks as the preview frame draws them.
    let mask_definitions = mask_definitions_from_json(&recipe);
    let mask_bitmaps = preview_mask_bitmaps(
        &state,
        &develop,
        &recipe,
        &mask_definitions,
        (&loaded_image, source_scale, full_dims),
        (width, height),
        scale,
        unscaled_crop_offset,
    )?;
    let tm_override = resolve_tonemapper_override_from_handle(app_handle, loaded_image.is_raw);
    let mut probe = get_all_adjustments_with_masks(
        &recipe,
        loaded_image.is_raw,
        tm_override,
        &mask_definitions,
        &rawtonic_engine::recipe_versions::RecipeVersions::of(&recipe, loaded_image.is_raw),
    );
    crate::baseline_exposure::apply_base_look(
        &mut probe.global,
        &loaded_image.path,
        preview_measures.as_ref().or(loaded_image.measures.as_ref()),
        crate::photo_library::library_of_str(&loaded_image.path).as_deref(),
    );
    probe.global.detail_scale = scale;
    let lut = recipe[effects::LUT_PATH.into_name()]
        .as_str()
        .and_then(|p| {
            lut_processing::get_or_load_lut(&app_handle.state::<crate::state::luts::LutState>(), p)
                .ok()
        });
    // The pickers sample what the settled fit frame shows: `picker` is its
    // marker, taken before the pass (`ColorNoiseView::with_shown_mark`).
    let mut base = base;
    let mut transform_hash = transform_hash;
    if let Some(shown) = &picker
        && let Some(corrected) = crate::color_noise_view::shown_corrected_base(
            &develop.color_noise_view,
            &probe,
            &recipe,
            &loaded_image.image,
            loaded_image.is_raw,
            &base,
            shown,
        )
    {
        probe.global.color_noise_reduction = 0.0;
        // The frame's own source key (`render_preview_job`), so the
        // render reuses its upload.
        let mut hasher = DefaultHasher::new();
        transform_hash.hash(&mut hasher);
        (Arc::as_ptr(&corrected) as usize).hash(&mut hasher);
        transform_hash = hasher.finish();
        base = corrected;
    }
    let pipeline_pin = gpu_processing::PreviewPipelinePin::default();
    let pipeline_pin = (outputs.len() > 1).then_some(&pipeline_pin);
    outputs
        .iter()
        .map(|output| {
            let mut probe = probe.clone();
            set_probe_output(&mut probe, output);
            gpu_processing::process_and_get_dynamic_image_with_preview_shader(
                &context,
                &gpu,
                &develop,
                &base,
                transform_hash,
                RenderRequest {
                    adjustments: probe,
                    mask_bitmaps: &mask_bitmaps,
                    lut: lut.clone(),
                    roi,
                },
                caller_id,
                pipeline_pin,
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Sets what a probe render stores (`ProbeOutput`).
fn set_probe_output(
    probe: &mut rawtonic_engine::image_processing::PreparedAdjustments,
    output: &ProbeOutput,
) {
    match *output {
        ProbeOutput::Space(space) => {
            probe.global.output_space[0] = space.shader_code();
            probe.global.output_matrix =
                image_processing::gpu_mat3_from_rows(space.from_linear_srgb_f32());
        }
        ProbeOutput::LevelsInput => {
            probe.global.output_space[3] = image_processing::LEVELS_INPUT_PROBE;
        }
        ProbeOutput::LevelsPrecise { low } => {
            probe.global.output_space[3] = image_processing::levels_precise_probe(low);
        }
        ProbeOutput::Mixer(mixer) => {
            probe.global.output_space[3] = match mixer {
                MixerProbe::ColorMixer => image_processing::MIXER_INPUT_PROBE,
                MixerProbe::BlackAndWhite => image_processing::BW_INPUT_PROBE,
            };
        }
        ProbeOutput::ColorRanges { slot, low } => {
            probe.global.output_space[3] = image_processing::color_range_input_probe(slot, low);
        }
    }
}

/// The bitmaps of `masks` (`recipe`'s) on a preview base of `size` at
/// `scale` whose crop starts at `unscaled_crop_offset`, from the photograph
/// (`source`: image, proxy pixels per full-resolution pixel, full size), as
/// the preview frame draws them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn preview_mask_bitmaps(
    state: &AppState,
    develop: &DevelopSession,
    recipe: &serde_json::Value,
    masks: &[MaskDefinition],
    source: (&LoadedImage, f32, (u32, u32)),
    size: (u32, u32),
    scale: f32,
    unscaled_crop_offset: (f32, f32),
) -> Result<Vec<Arc<MaskBitmap>>, String> {
    Ok(preview_layer_mask_bitmaps(
        state,
        develop,
        recipe,
        masks,
        source,
        size,
        scale,
        unscaled_crop_offset,
        |_| true,
    )?
    .into_iter()
    .flatten()
    .collect())
}

/// [`preview_mask_bitmaps`] per layer of `masks`: None for a layer without
/// a bitmap and for one `draw` leaves out (not drawn).
#[allow(clippy::too_many_arguments)]
pub(crate) fn preview_layer_mask_bitmaps(
    state: &AppState,
    develop: &DevelopSession,
    recipe: &serde_json::Value,
    masks: &[MaskDefinition],
    (loaded_image, source_scale, full_dims): (&LoadedImage, f32, (u32, u32)),
    (width, height): (u32, u32),
    scale: f32,
    unscaled_crop_offset: (f32, f32),
    draw: impl Fn(usize) -> bool,
) -> Result<Vec<Option<Arc<MaskBitmap>>>, String> {
    let drawn: Vec<MaskDefinition> = masks
        .iter()
        .enumerate()
        .filter(|(i, _)| draw(*i))
        .map(|(_, def)| def.clone())
        .collect();
    let warped_image = resolve_warped_image_for_masks(
        state,
        develop,
        &loaded_image.image,
        loaded_image.is_raw,
        source_scale,
        recipe,
        &drawn,
    )?;
    let mask_geometry = source_size(
        PhotoGeometry::from_adjustments(recipe),
        loaded_image,
        full_dims,
    );
    let crop_offset = (
        unscaled_crop_offset.0 * scale,
        unscaled_crop_offset.1 * scale,
    );
    masks
        .iter()
        .enumerate()
        .map(|(i, def)| {
            if !draw(i) {
                return Ok(None);
            }
            get_cached_or_generate_mask(
                develop,
                def,
                width,
                height,
                scale,
                crop_offset,
                &mask_geometry,
                warped_image.as_ref(),
            )
        })
        .collect()
}

/// RGBA8 ProPhoto pixels as signed linear sRGB, one colour per pixel.
fn prophoto_pixels(rgba: &[u8]) -> Vec<[f64; 3]> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|p| prophoto_to_linear_srgb([p[0], p[1], p[2]].map(f64::from)))
        .collect()
}

/// An 8-bit ProPhoto colour (0–255) as signed linear sRGB.
fn prophoto_to_linear_srgb(rgb: [f64; 3]) -> [f64; 3] {
    let space = rawtonic_engine::output_color_space::OutputColorSpace::ProPhoto;
    let linear = rgb.map(|v| space.transfer().to_linear(v / 255.0));
    let m = space.to_linear_srgb();
    std::array::from_fn(|r| (0..3).map(|c| m[r][c] * linear[c]).sum())
}

/// A final fit frame's inputs for `fit_color_noise_base`; `eligible`: a
/// final, whole, natively presented frame of the full decode's lasting
/// base (no drag draft).
struct FitColorNoise<'a> {
    adjustments: &'a serde_json::Value,
    base: &'a Arc<DynamicImage>,
    base_dim: u32,
    full_dims: (u32, u32),
    eligible: bool,
    /// The preview frame's number (`ColorNoiseView::note_frame`); None for
    /// the split view's before.
    number: Option<u64>,
}

/// The base a final fit frame renders from at Color 0: the export's render
/// input reduced (warp, edge-fringe pass and colour noise reduction at full
/// resolution, `color_noise_view::corrected_base`), when its base is a
/// reduced copy of the full decode and the recipe is one that input stands
/// for (`color_noise_view::applies`); None renders the frame as before.
fn fit_color_noise_base(
    develop: &DevelopSession,
    loaded_image: &LoadedImage,
    adjustments: &rawtonic_engine::image_processing::PreparedAdjustments,
    frame: FitColorNoise<'_>,
    refresh: impl FnOnce() -> crate::color_noise_view::Refresh,
) -> Option<Arc<DynamicImage>> {
    if !frame.eligible
        || !crate::color_noise_view::enabled()
        || !crate::color_noise_view::applies(adjustments, frame.adjustments, loaded_image.is_raw)
    {
        return None;
    }
    #[cfg(feature = "performance-profiling")]
    if std::env::var_os("RAWTONIC_FULL_RES_PREVIEW").is_some() {
        return None;
    }
    let (full_width, full_height) = frame.full_dims;
    if loaded_image.image.dimensions() != frame.full_dims {
        return None;
    }
    let scale = reduced_preview_scale(full_width, full_height, frame.adjustments, frame.base_dim)?;
    crate::color_noise_view::corrected_base(
        &develop.color_noise_view,
        &adjustments.global,
        crate::color_noise_view::FitFrame {
            number: frame.number,
            source: &loaded_image.image,
            path: &loaded_image.path,
            recipe: frame.adjustments,
            is_raw: loaded_image.is_raw,
            base: frame.base,
            reduced_dims: reduced_base_dims(frame.full_dims, scale.min(1.0)),
        },
        |input| {
            build_reduced_preview_base(
                &loaded_image.image,
                1.0,
                frame.full_dims,
                frame.adjustments,
                loaded_image.is_raw,
                frame.base_dim,
                scale,
                false,
                Some(input),
                None,
            )
            .map(|base| base.image)
        },
        refresh,
    )
}

/// A settled native region of the full decode: the Fit view's colour noise
/// render input is built behind it (`color_noise_view::want_ahead_of_fit`).
fn want_fit_input_ahead(
    develop: &DevelopSession,
    loaded_image: &LoadedImage,
    adjustments: &rawtonic_engine::image_processing::PreparedAdjustments,
    recipe: &serde_json::Value,
    full_dims: (u32, u32),
    number: u64,
) {
    if !crate::color_noise_view::enabled()
        || !crate::color_noise_view::applies(adjustments, recipe, loaded_image.is_raw)
        || loaded_image.image.dimensions() != full_dims
    {
        return;
    }
    crate::color_noise_view::want_ahead_of_fit(
        &develop.color_noise_view,
        &adjustments.global,
        recipe,
        loaded_image.is_raw,
        &loaded_image.image,
        &loaded_image.path,
        number,
        // As `fit_color_noise_base` sizes it, from the full decode's size.
        |preview_dim| {
            reduced_preview_scale(full_dims.0, full_dims.1, recipe, preview_dim)
                .map(|scale| reduced_base_dims(full_dims, scale.min(1.0)))
        },
    );
}

struct PreviewJobContext<'a> {
    /// Window services are absent for a headless preview render.
    app_handle: Option<&'a tauri::AppHandle>,
    gpu: &'a crate::state::gpu::GpuState,
    context: &'a gpu_processing::GpuContext,
    settings: &'a crate::app_settings::AppSettings,
    /// `PreviewJob::visible_roi`.
    visible_roi: Option<(f32, f32, f32, f32)>,
}

#[allow(clippy::too_many_arguments)]
fn process_editor_preview_job(
    app_handle: &tauri::AppHandle,
    state: tauri::State<AppState>,
    develop: tauri::State<DevelopSession>,
    adjustments_json: serde_json::Value,
    is_interactive: bool,
    grain_drag: bool,
    target_resolution: Option<u32>,
    roi: Option<(f32, f32, f32, f32)>,
    request_analytics: bool,
    compute_waveform: bool,
    active_waveform_channel: Option<&str>,
    mask_overlay: Option<&crate::app_state::MaskOverlayRequest>,
    crop_edit: bool,
    browser_full_zoom: bool,
    render_generation: usize,
    pass: FramePass,
    visible_roi: Option<(f32, f32, f32, f32)>,
) -> Result<Vec<u8>, CommandError> {
    let gpu = app_handle.state::<crate::state::gpu::GpuState>();
    let context = get_or_init_gpu_context(&gpu, app_handle)?;
    let settings = crate::state::settings::current(app_handle);
    process_preview_job(
        PreviewJobContext {
            app_handle: Some(app_handle),
            gpu: &gpu,
            context: &context,
            settings: &settings,
            visible_roi,
        },
        &state,
        &develop,
        adjustments_json,
        is_interactive,
        grain_drag,
        target_resolution,
        roi,
        request_analytics,
        compute_waveform,
        active_waveform_channel,
        mask_overlay,
        crop_edit,
        browser_full_zoom,
        render_generation,
        pass,
    )
}

/// The whole base determines the thresholds, even when the viewport
/// contains only sky or fine detail. Keep just the numbers, never the
/// measurement upload. A pan or exposure change reuses the same base.
pub(crate) struct RegionNoise {
    base: std::sync::Weak<DynamicImage>,
    version: u64,
    measured: rawtonic_engine::color_noise::NoiseMeasurement,
}

/// Whether the recipe changes nothing between `loaded_image.image` and the
/// export's render input (no retouching or AI patches, negative
/// conversion, edge-fringe pass, lens blur, lens or perspective warp,
/// rotation, flip or crop): that image is then the export's source itself.
fn recipe_has_no_base_image_transform(adjustments: &serde_json::Value, is_raw: bool) -> bool {
    if crate::image_loader::has_base_retouch(adjustments)
        || rawtonic_engine::negative::is_active(adjustments)
        || rawtonic_engine::recipe_versions::FringeVersion::of(adjustments).enabled()
        || rawtonic_engine::lens_blur::may_apply(adjustments)
    {
        return false;
    }
    let geo_params = rawtonic_engine::image_processing::geometry_params_for(adjustments, is_raw);
    if !rawtonic_engine::image_processing::is_geometry_identity(&geo_params) {
        return false;
    }
    let spatial = rawtonic_recipe::geometry::resolve(rawtonic_recipe::StoredRef::new(adjustments));
    let has_crop = spatial
        .crop
        .is_some_and(|c| c.width > 0.0 && c.height > 0.0);
    let has_rotation = (spatial.rotation.get() as f32) % 360.0 != 0.0;
    let has_reorient = matches!(spatial.orientation_steps.get(), 1..=3)
        || spatial.flip_horizontal
        || spatial.flip_vertical;
    !has_crop && !has_rotation && !has_reorient
}

/// The shader adjustments of a frame of `loaded_image` with `recipe` and its
/// layers `masks`, its file's base look included. `base_measures`: the
/// preview base's own (`PreviewBase::measures`).
fn frame_adjustments(
    settings: &crate::app_settings::AppSettings,
    loaded_image: &LoadedImage,
    recipe: &serde_json::Value,
    masks: &[MaskDefinition],
    base_measures: Option<&crate::image_loader::DecodeMeasures>,
) -> rawtonic_engine::image_processing::PreparedAdjustments {
    let is_raw = loaded_image.is_raw;
    let mut adjustments = get_all_adjustments_with_masks(
        recipe,
        is_raw,
        resolve_tonemapper_override(settings, is_raw),
        masks,
        &rawtonic_engine::recipe_versions::RecipeVersions::of(recipe, is_raw),
    );
    crate::baseline_exposure::apply_base_look(
        &mut adjustments.global,
        &loaded_image.path,
        base_measures.or(loaded_image.measures.as_ref()),
        crate::photo_library::library_of_str(&loaded_image.path).as_deref(),
    );
    adjustments
}

/// The recipe the first frame of `path` is rendered with when it is stepped
/// onto (`activation_recipe`), as stored now.
pub(crate) fn stored_activation_recipe(path: &str) -> serde_json::Value {
    let (source_path, sidecar_path) = parse_virtual_path(path);
    activation_recipe(None, &source_path, &sidecar_path)
}

/// What the first settled frame of `loaded` (a full decode) with `recipe`
/// measures its tone proxy on: the image, its preparation key
/// (`preview_tone_proxy_source`) with the size its base is made for (0: the
/// plain decode) and the frame's adjustments. The preview
/// base is the reusable one, built here where it is missing. None when the
/// frame needs no measures or its base is not built ahead
/// (`prepare_base_ahead`).
pub(crate) fn first_frame_tone_source(
    state: &AppState,
    develop: &DevelopSession,
    settings: &crate::app_settings::AppSettings,
    loaded: &LoadedImage,
    recipe: &serde_json::Value,
) -> Option<(
    Arc<DynamicImage>,
    (u64, u32),
    rawtonic_engine::image_processing::PreparedAdjustments,
)> {
    let masks = mask_definitions_from_json(recipe);
    let adjustments = |measures| frame_adjustments(settings, loaded, recipe, &masks, measures);
    if !rawtonic_gpu::tone_proxy::needs_proxy(&adjustments(None).uniforms) {
        return None;
    }
    if recipe_has_no_base_image_transform(recipe, loaded.is_raw) {
        return Some((Arc::clone(&loaded.image), (0, 0), adjustments(None)));
    }
    let preview_dim = state.preview.last_preview_dim.load(Ordering::Relaxed);
    let preparation_key = preview_cache::preparation_key(recipe);
    let kept = || {
        develop
            .reusable_previews
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&loaded.image, preparation_key, preview_dim)
    };
    let base = kept().or_else(|| {
        prepare_base_ahead(state, develop, &loaded.path, &loaded.image);
        kept()
    })?;
    let adjustments = adjustments(base.measures.as_ref());
    Some((base.image, (preparation_key, preview_dim), adjustments))
}

/// The image whose downsampled copy gives tone version 29's Whites/Blacks
/// anchors in the preview, closest to the export's source first: the
/// full-resolution transformed source when built for this preparation,
/// the full decode when the recipe does not transform it, else the preview
/// base (while decoding, a draft, or a transform not yet built in full).
/// With its preparation key (0 for the plain decode).
fn preview_tone_proxy_source(
    develop: &DevelopSession,
    loaded_image: &LoadedImage,
    source_scale: f32,
    base_preparation_key: u64,
    base_draft: bool,
    adjustments: &serde_json::Value,
    final_preview_base: &Arc<DynamicImage>,
) -> (Arc<DynamicImage>, u64) {
    if source_scale >= 1.0 && !base_draft {
        let source_hash = source_transform_hash(&loaded_image.image, base_preparation_key);
        if let Some((hash, img, _)) = develop
            .full_transformed_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            && *hash == source_hash
        {
            return (Arc::clone(img), base_preparation_key);
        }
        if recipe_has_no_base_image_transform(adjustments, loaded_image.is_raw) {
            return (Arc::clone(&loaded_image.image), 0);
        }
    }
    (Arc::clone(final_preview_base), base_preparation_key)
}

/// The open photograph's tone proxy source, downsampled
/// (`rawtonic_gpu::tone_proxy::ProxyImages`), and the measures (tone
/// version 29's anchors, tone version 30's guard step) of its recent recipe
/// states.
pub(crate) struct ToneProxySessionCache {
    photo: ToneProxyPhoto,
    base: std::sync::Weak<DynamicImage>,
    preparation_key: u64,
    /// `base` downsampled; None until the measurement of a new base made it.
    proxy_images: Option<rawtonic_gpu::tone_proxy::ProxyImages>,
    /// Measured on `base`.
    entries: Vec<(u64, rawtonic_engine::image_processing::ToneProxyMeasures)>,
    /// The latest measures of the photo's base before this one, with their
    /// recipe state: a stand-in only, never a state's own.
    carried: Option<(u64, rawtonic_engine::image_processing::ToneProxyMeasures)>,
    /// The recipe state and [`FrameIdentity`] last shown again with
    /// background measures, and how often.
    shown_again: Option<(u64, FrameIdentity, u8)>,
    /// The measurement running in the background for settled frames.
    pending: Option<PendingMeasure>,
}

/// How often one settled frame is shown again with background measures. Its
/// base can change in between (the full-resolution source is ready, or a
/// memory release dropped the base and it was built anew); after that many
/// it measures itself, so it always ends with its own measures.
const MAX_SHOWN_AGAIN: u8 = 3;

/// Whose tone proxy measures may stand in for whose: one load of one
/// photograph, one decode of it, and the scan as it is or converted from a
/// negative. Geometry, lens corrections and retouching make a new base of
/// the same photograph, whose tones they hardly move.
#[derive(Clone)]
struct ToneProxyPhoto {
    path: String,
    load: usize,
    source: std::sync::Weak<DynamicImage>,
    negative: bool,
}

impl ToneProxyPhoto {
    fn is(&self, other: &Self) -> bool {
        self.load == other.load
            && self.negative == other.negative
            && self.source.ptr_eq(&other.source)
            && self.path == other.path
    }
}

/// The recipe state measured in the background for settled frames
/// ([`SettledMeasure`]) and how each of them is shown again once its
/// measures are in; its other frames start no second measurement.
struct PendingMeasure {
    key: u64,
    /// The photo load (`load_image_generation`) of its frames: the photo
    /// opened again waits for no measurement of the load before, which ends.
    load: usize,
    /// Its latest frame.
    identity: FrameIdentity,
    /// The measurement itself: a later one of the same state is another.
    token: Arc<()>,
    frames: Vec<Resubmit>,
}

impl ToneProxySessionCache {
    fn of(
        photo: ToneProxyPhoto,
        base: std::sync::Weak<DynamicImage>,
        preparation_key: u64,
    ) -> Self {
        Self {
            photo,
            base,
            preparation_key,
            proxy_images: None,
            entries: Vec::new(),
            carried: None,
            shown_again: None,
            pending: None,
        }
    }

    /// Stores the measures of `key` on `base` in `cache`, that of another
    /// photo replaced.
    fn store(
        cache: &mut Option<Self>,
        photo: ToneProxyPhoto,
        base: std::sync::Weak<DynamicImage>,
        preparation_key: u64,
        (key, measures): (u64, rawtonic_engine::image_processing::ToneProxyMeasures),
    ) -> &mut Self {
        if cache.as_ref().is_some_and(|cache| !cache.photo.is(&photo)) {
            *cache = None;
        }
        let cache = cache.get_or_insert_with(|| Self::of(photo, base.clone(), preparation_key));
        if !cache.is_of_base(&base, preparation_key) {
            cache.rebase(base, preparation_key);
        }
        rawtonic_gpu::tone_proxy::insert_entry(&mut cache.entries, key, measures);
        cache
    }

    fn is_of_base(&self, base: &std::sync::Weak<DynamicImage>, preparation_key: u64) -> bool {
        self.preparation_key == preparation_key && self.base.ptr_eq(base)
    }

    /// The measures a drag frame takes ([`drag_measures`]).
    fn latest(&self) -> Option<rawtonic_engine::image_processing::ToneProxyMeasures> {
        drag_measures(&self.entries, self.carried.map(|(_, m)| m))
    }

    /// The measures of the recipe state `key` of `photo`, on whichever of
    /// its bases: they stand in for the uncropped photo of the Crop panel
    /// while a geometry control renders it anew on every step
    /// ([`UncroppedPreview`]).
    fn of_state(
        &self,
        photo: &ToneProxyPhoto,
        key: u64,
    ) -> Option<rawtonic_engine::image_processing::ToneProxyMeasures> {
        self.entries
            .iter()
            .chain(&self.carried)
            .find(|(of, _)| *of == key && self.photo.is(photo))
            .map(|&(_, measures)| measures)
    }

    /// The measures the settled frame `identity` shows until its own
    /// arrive ([`settled_stand_in`]). None: it measures itself.
    fn stand_in(
        &self,
        same_base: bool,
        identity: FrameIdentity,
        state: &ToneProxyState<'_>,
    ) -> Option<rawtonic_engine::image_processing::ToneProxyMeasures> {
        if !same_base && self.shown_again == Some((state.key, identity, MAX_SHOWN_AGAIN)) {
            return None;
        }
        settled_stand_in(self.latest(), state.wants_anchors)
    }

    /// Goes on with a new base of the same photo: its measures so far only
    /// stand in, and a measurement of the base before ends.
    fn rebase(&mut self, base: std::sync::Weak<DynamicImage>, preparation_key: u64) {
        // Under the photo's own state, which `of_state` looks for, not the
        // entry a frame without a guard step put before it.
        let mut keys = self.entries.iter().chain(&self.carried).map(|(k, _)| *k);
        let key = keys.find(|k| *k != FULL_STEP_KEY).unwrap_or(FULL_STEP_KEY);
        self.carried = self.latest().map(|measures| (key, measures));
        self.base = base;
        self.preparation_key = preparation_key;
        self.proxy_images = None;
        self.entries.clear();
        self.pending = None;
    }

    /// Has a settled frame wait for the measures of `key`; the token of the
    /// measurement to start when none of this state and photo load runs. It
    /// replaces one of another state, which then ends.
    fn wait_for(&mut self, key: u64, frame: WaitingFrame) -> Option<Arc<()>> {
        let WaitingFrame {
            load,
            identity,
            resubmit,
        } = frame;
        if let Some(pending) = &mut self.pending
            && pending.key == key
            && pending.load == load
        {
            pending.frames.push(resubmit);
            pending.identity = identity;
            return None;
        }
        let token = Arc::new(());
        self.pending = Some(PendingMeasure {
            key,
            load,
            identity,
            token: Arc::clone(&token),
            frames: vec![resubmit],
        });
        Some(token)
    }

    /// A newer frame of the state `key` (None: it needs no measures) ends
    /// the measurement it needs no more, rather than leave it to hold the
    /// processor: a drag any, since the settled frames before it are never
    /// shown again and its release starts one of its own; a settled frame,
    /// if it is the one on display (`shown`), that of another state.
    fn show(&mut self, key: Option<u64>, is_interactive: bool, shown: impl FnOnce() -> bool) {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| is_interactive || (Some(pending.key) != key && shown()))
        {
            self.pending = None;
        }
    }

    /// Whether settled frames still wait for the measurement `token`.
    fn waits_for(&self, token: &Arc<()>) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(&pending.token, token))
    }

    /// Stores the measures of `key`, or notes that the measurement `token`
    /// failed (None); the frames to show again.
    fn finish(
        &mut self,
        key: u64,
        token: &Arc<()>,
        measures: Option<rawtonic_engine::image_processing::ToneProxyMeasures>,
    ) -> Vec<Resubmit> {
        let Some(measures) = measures else {
            // The frames keep the drag's measures; the next settled frame
            // of this state measures again.
            if self.waits_for(token) {
                self.pending = None;
            }
            return Vec::new();
        };
        rawtonic_gpu::tone_proxy::insert_entry(&mut self.entries, key, measures);
        // Also the frames of a later measurement of the same state.
        let Some(pending) = self.pending.take_if(|pending| pending.key == key) else {
            return Vec::new();
        };
        let times = match self.shown_again {
            Some((of, identity, times)) if (of, identity) == (key, pending.identity) => times,
            _ => 0,
        };
        self.shown_again = Some((key, pending.identity, (times + 1).min(MAX_SHOWN_AGAIN)));
        pending.frames
    }
}

/// Asks for a settled frame again: the native display's is submitted once
/// more, if its request is still the latest; a webview's is reported to the
/// editor, which asks for it ([`MEASURES_READY_EVENT`]).
type Resubmit = Box<dyn FnOnce() + Send + 'static>;

/// Reported to the editor when the tone proxy measures of the settled frame
/// it shows are in (Linux, "Direct WGPU Render" off): previews in the
/// webview are answers to its requests, so it asks for the frame again
/// (`src/utils/settledFrameReady.ts`).
const MEASURES_READY_EVENT: &str = "settled-frame-measures-ready";

/// How a settled frame that shows the drag's measures gets its own (see
/// [`ensure_preview_tone_proxy`]).
pub(crate) enum SettledRefresh {
    /// Shown again once they are in the cache.
    Again(tauri::AppHandle, WaitingFrame),
    /// Not by itself: the visible region, whose whole frame follows at once
    /// and has them measured, or a pass for a region frame's analytics,
    /// which comes again with that frame ([`FramePass::RegionFirst`],
    /// [`FramePass::AnalyticsOnly`]).
    WithAnother,
}

/// How a frame gets the tone proxy measures it is shown without at first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MeasuresLater {
    /// The app submits the native display's frame again.
    Native,
    /// The editor asks for the webview's again.
    Webview,
    /// [`SettledRefresh::WithAnother`].
    WithAnother,
}

/// None: a drag's frame, which never measures its own (nor does the
/// warm-up, rendered as one).
fn measures_later(
    is_interactive: bool,
    pass: FramePass,
    native_display: bool,
) -> Option<MeasuresLater> {
    match pass {
        _ if is_interactive => None,
        FramePass::Requested if native_display => Some(MeasuresLater::Native),
        FramePass::Requested => Some(MeasuresLater::Webview),
        FramePass::RegionFirst | FramePass::AnalyticsOnly => Some(MeasuresLater::WithAnother),
        FramePass::DraftWarmup => None,
    }
}

/// Which frame it is when it is shown again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FrameIdentity {
    /// The native display's: the same request, its render generation.
    Generation(usize),
    /// A webview's: a new request, of the same geometry and retouching
    /// (`calculate_transform_hash`).
    Transform(u64),
}

/// A settled frame of the photo load `load`.
pub(crate) struct WaitingFrame {
    load: usize,
    identity: FrameIdentity,
    resubmit: Resubmit,
}

/// How a frame looks until its own measures are in ([`cached_tone_proxy`]).
enum Meanwhile {
    /// With the drag's, and this frame waits for its own.
    Again(WaitingFrame),
    /// With the drag's; another frame has its own measured.
    WithAnother,
}

/// What the measures a recipe state needs depend on.
struct ToneProxyState<'a> {
    photo: &'a ToneProxyPhoto,
    base: &'a std::sync::Weak<DynamicImage>,
    preparation_key: u64,
    key: u64,
    wants_anchors: bool,
}

/// Where a frame's tone proxy measures come from ([`cached_tone_proxy`]).
enum CachedToneProxy {
    /// Measured for this state, or a drag frame's.
    Take(rawtonic_engine::image_processing::ToneProxyMeasures),
    /// A settled frame's until its own are in: the measurement to start for
    /// them, with the base's downsampled copies as far as they exist, unless
    /// one runs already or another frame starts it.
    StandIn(
        rawtonic_engine::image_processing::ToneProxyMeasures,
        Option<(Arc<()>, Option<rawtonic_gpu::tone_proxy::ProxyImages>)>,
    ),
    /// The frame measures itself.
    Measure(Option<rawtonic_gpu::tone_proxy::ProxyImages>),
}

/// The measures `cache` holds for a frame of `state`, those of an earlier
/// base of the same photo included ([`ToneProxyPhoto`]). `refresh`: how a
/// settled frame is shown again, None where it cannot be.
fn cached_tone_proxy(
    session: &mut Option<ToneProxySessionCache>,
    state: &ToneProxyState<'_>,
    is_interactive: bool,
    refresh: impl FnOnce() -> Option<Meanwhile>,
) -> CachedToneProxy {
    let Some(cache) = session.as_mut().filter(|cache| cache.photo.is(state.photo)) else {
        // Nothing measured on this photo yet.
        let stand_in = (!is_interactive)
            .then(|| settled_stand_in(None, state.wants_anchors))
            .flatten();
        return match stand_in.and_then(|stand_in| Some((stand_in, refresh()?))) {
            Some((stand_in, Meanwhile::Again(frame))) => {
                let cache = session.insert(ToneProxySessionCache::of(
                    state.photo.clone(),
                    state.base.clone(),
                    state.preparation_key,
                ));
                let start = cache.wait_for(state.key, frame).map(|token| (token, None));
                CachedToneProxy::StandIn(stand_in, start)
            }
            Some((stand_in, Meanwhile::WithAnother)) => CachedToneProxy::StandIn(stand_in, None),
            None => CachedToneProxy::Measure(None),
        };
    };
    let same_base = cache.is_of_base(state.base, state.preparation_key);
    if same_base
        && let Some(measures) = rawtonic_gpu::tone_proxy::get_entry(&mut cache.entries, state.key)
    {
        return CachedToneProxy::Take(measures);
    }
    if is_interactive {
        // Only a guard step so far: the drag measures the anchors once, as on
        // a photo without measures, rather than jump to them at its release.
        if let Some(measures) = cache
            .latest()
            .filter(|m| !state.wants_anchors || m.anchors.is_some())
        {
            return CachedToneProxy::Take(measures);
        }
    } else {
        match refresh() {
            Some(Meanwhile::Again(frame)) => {
                if let Some(stand_in) = cache.stand_in(same_base, frame.identity, state) {
                    if !same_base {
                        cache.rebase(state.base.clone(), state.preparation_key);
                    }
                    let start = cache
                        .wait_for(state.key, frame)
                        .map(|token| (token, cache.proxy_images.clone()));
                    return CachedToneProxy::StandIn(stand_in, start);
                }
            }
            Some(Meanwhile::WithAnother) => {
                if let Some(stand_in) = settled_stand_in(cache.latest(), state.wants_anchors) {
                    return CachedToneProxy::StandIn(stand_in, None);
                }
            }
            None => {}
        }
    }
    CachedToneProxy::Measure(cache.proxy_images.clone().filter(|_| same_base))
}

/// The measures a settled frame shows until its own arrive: the drag's
/// ([`drag_measures`]), so it looks as the last drag frame did. Without a
/// guard step yet (nothing of the photo's Highlights or Shadows measured) it
/// takes the whole correction, as the drag does. None without the
/// Whites/Blacks anchors it needs: they have no neutral stand-in, so it
/// measures.
fn settled_stand_in(
    latest: Option<rawtonic_engine::image_processing::ToneProxyMeasures>,
    wants_anchors: bool,
) -> Option<rawtonic_engine::image_processing::ToneProxyMeasures> {
    Some(latest.unwrap_or_default()).filter(|m| !wants_anchors || m.anchors.is_some())
}

/// Sets `measures` on a frame shown without its own: with no guard step
/// among them it takes the whole correction, rather than the renderer
/// measuring one now.
fn set_stand_in(
    uniforms: &mut rawtonic_engine::image_processing::AllAdjustments,
    wants_guard: bool,
    measures: rawtonic_engine::image_processing::ToneProxyMeasures,
) {
    uniforms.set_tone_proxy(measures);
    if wants_guard && measures.guard_step.is_none() {
        uniforms.highlights_shadows = [1.0, 1.0, 0.0, 0.0];
    }
}

/// A settled frame's tone proxy measurement, started off the preview worker
/// when this is dropped: after the frame that shows the drag's measures
/// meanwhile, so that frame does not wait for its probe renders on the
/// processor. Its thread stores the measures and shows the settled frames
/// waiting for them again (`ToneProxySessionCache::pending`). It ends early
/// once none does: a drag began, a later settled state took its place or
/// another photo loads. The photo left has it finished later
/// (`tone_measures::finish_later`).
pub(crate) struct SettledMeasure(Option<SettledMeasureJob>);

struct SettledMeasureJob {
    app: tauri::AppHandle,
    context: gpu_processing::GpuContext,
    base: Arc<DynamicImage>,
    preparation_key: u64,
    key: u64,
    /// The photo's path (a virtual copy's own) and load.
    path: String,
    /// `tone_measures::next_order`.
    order: u64,
    load: usize,
    token: Arc<()>,
    /// The base downsampled, None for a new base: its thread does it.
    images: Option<rawtonic_gpu::tone_proxy::ProxyImages>,
    adjustments: rawtonic_engine::image_processing::PreparedAdjustments,
    /// Whose measures they are for the photo opened again later.
    remember: Option<RememberedPhoto>,
}

/// Whose measures a settled frame may take from those kept of several
/// photographs (`tone_measures`), and leaves there.
#[derive(Clone)]
struct RememberedPhoto {
    photo: crate::tone_measures::PhotoIdentity,
    /// Its source is the full decode.
    of_decode: bool,
    /// Its source is shown only until the decode is in (`interim_source`).
    interim: bool,
    /// `tone_measures::MeasuredImage::base_dim` of its source.
    base_dim: Option<u32>,
}

impl RememberedPhoto {
    fn image(
        &self,
        base: &DynamicImage,
        preparation_key: u64,
    ) -> crate::tone_measures::MeasuredImage {
        crate::tone_measures::MeasuredImage {
            preparation_key,
            pixels: crate::tone_measures::pixel_sample(base),
            of_decode: self.of_decode,
            base_dim: self.base_dim,
        }
    }

    /// The measures of recipe state `key` on `base`. `decode_key`: the
    /// preparation key and base size the decode's frame would measure with.
    fn find(
        &self,
        develop: &DevelopSession,
        base: &DynamicImage,
        preparation_key: u64,
        decode_key: (u64, u32),
        key: u64,
    ) -> Option<rawtonic_engine::image_processing::ToneProxyMeasures> {
        let image = self.image(base, preparation_key);
        let mut kept = develop
            .tone_measures
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.interim
            .then(|| kept.of_decode(&self.photo, decode_key, key))
            .flatten()
            .or_else(|| kept.exact(&self.photo, &image, key))
    }
}

impl Drop for SettledMeasure {
    fn drop(&mut self) {
        if let Some(job) = self.0.take() {
            job.start();
        }
    }
}

impl SettledMeasureJob {
    /// `work` on the cache of the measured photo and preparation, if it is
    /// still the open one.
    fn with_cache<T>(
        develop: &DevelopSession,
        base: &std::sync::Weak<DynamicImage>,
        preparation_key: u64,
        work: impl FnOnce(&mut ToneProxySessionCache) -> T,
    ) -> Option<T> {
        let mut guard = develop
            .tone_proxy_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .as_mut()
            .filter(|cache| cache.is_of_base(base, preparation_key))
            .map(work)
    }

    fn start(self) {
        let (app, base, preparation_key, key, token) = (
            self.app.clone(),
            Arc::downgrade(&self.base),
            self.preparation_key,
            self.key,
            Arc::clone(&self.token),
        );
        let spawned = std::thread::Builder::new()
            .name("tone-proxy-measure".into())
            .spawn(move || self.run());
        if let Err(e) = spawned {
            // No refresh will come: the next settled frame of this state
            // measures instead of waiting for it.
            log::warn!("Tone proxy measures of a settled frame could not start: {e}");
            let develop = app.state::<DevelopSession>();
            Self::with_cache(&develop, &base, preparation_key, |cache| {
                cache.finish(key, &token, None)
            });
        }
    }

    fn run(self) {
        let Self {
            app,
            context,
            base,
            preparation_key,
            key,
            path,
            order,
            load,
            token,
            images,
            adjustments,
            remember,
        } = self;
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("tone_proxy_settled_measure");
        let gpu = app.state::<crate::state::gpu::GpuState>();
        let develop = app.state::<DevelopSession>();
        let loads = Arc::clone(&app.state::<AppState>().source.load_image_generation);
        let source = base;
        let base = Arc::downgrade(&source);
        let wanted = || {
            loads.load(Ordering::SeqCst) == load
                && Self::with_cache(&develop, &base, preparation_key, |cache| {
                    cache.waits_for(&token)
                }) == Some(true)
        };
        // The copies come first, wanted or not: a photo left at once has its
        // measurement finished from them.
        let wants_guard = rawtonic_gpu::tone_proxy::needs_guard(&adjustments.uniforms);
        let images = proxy_images(images, &source, wants_guard);
        let remember = remember.map(|by| (by.image(&source, preparation_key), by.photo));
        // The measurement needs only its small copies: a photo opened
        // meanwhile gets the base's memory.
        drop(source);
        Self::with_cache(&develop, &base, preparation_key, |cache| {
            cache.proxy_images = Some(images.clone());
        });
        let measured = gpu_processing::measure_tone_proxy_while(
            &context,
            &gpu.processor,
            &images,
            &adjustments,
            "apply_adjustments",
            &wanted,
        );
        let measures = match measured {
            Ok(measures) => Some(measures),
            // Nobody waits for it: the later state's own measurement shows
            // its frames. The next photo's first frame can end it before
            // that photo counts as loading: the worker tells, once the app
            // is quiet, whether this one was left.
            Err(e) if gpu_processing::is_superseded(&e) => {
                if let Some((image, photo)) = remember {
                    let left = crate::tone_measures::LeftMeasure {
                        path,
                        order,
                        photo,
                        image,
                        state: key,
                        images,
                        adjustments,
                    };
                    crate::tone_measures::finish_later(&app, left);
                }
                return;
            }
            Err(e) => {
                log::warn!("Tone proxy measures of a settled frame failed: {e}");
                None
            }
        };
        if let (Some((image, photo)), Some(measures)) = (remember, measures) {
            crate::tone_measures::settled(&path, order);
            crate::tone_measures::remember(&develop, photo, image, key, measures);
        }
        // Another photo or preparation: nothing to store or show again.
        let waiting = Self::with_cache(&develop, &base, preparation_key, |cache| {
            cache.finish(key, &token, measures)
        });
        for resubmit in waiting.into_iter().flatten() {
            resubmit();
        }
    }
}

/// The downsampled copies of `base` a measurement reads: `images` as far as
/// they exist, the guard's only `with_guard`.
fn proxy_images(
    images: Option<rawtonic_gpu::tone_proxy::ProxyImages>,
    base: &DynamicImage,
    with_guard: bool,
) -> rawtonic_gpu::tone_proxy::ProxyImages {
    let mut images =
        images.unwrap_or_else(|| rawtonic_gpu::tone_proxy::ProxyImages::of(base, with_guard));
    if with_guard && images.guard.is_none() {
        images.guard = Some(Arc::new(rawtonic_gpu::tone_proxy::area_downsample_cpu_to(
            base,
            rawtonic_gpu::tone_proxy::GUARD_LONG_EDGE,
        )));
    }
    images
}

/// A drag frame's measures from those of earlier recipe states, then those
/// `carried` over from the photo's base before: the latest anchors and the
/// latest guard step (any state's), so a drag never measures and the
/// correction keeps its strength until the settled frame has its own.
fn drag_measures(
    entries: &[(u64, rawtonic_engine::image_processing::ToneProxyMeasures)],
    carried: Option<rawtonic_engine::image_processing::ToneProxyMeasures>,
) -> Option<rawtonic_engine::image_processing::ToneProxyMeasures> {
    if entries.is_empty() {
        return carried;
    }
    Some(rawtonic_engine::image_processing::ToneProxyMeasures {
        anchors: entries
            .iter()
            .find_map(|(_, m)| m.anchors)
            .or(carried.and_then(|m| m.anchors)),
        guard_step: entries
            .iter()
            .find_map(|(_, m)| m.guard_step)
            .or(carried.and_then(|m| m.guard_step)),
    })
}

/// The entry of a settled frame that needs no guard measurement: the whole
/// correction, on any base. Never a state's own key.
const FULL_STEP_KEY: u64 = u64::MAX;

/// The guard step of a frame that needs no measurement of it
/// (`AllAdjustments::skips_highlights_shadows_guard`). A settled frame takes
/// the whole correction, and the next drag starts from it. A drag frame
/// keeps the latest step until its release, as every other one does: a
/// slider dragged past the point where the guard can act changes nothing at
/// once. The settled frame's entry also stands in for the first measurement
/// after such a drag back, whose released frame then need not wait for it.
fn step_without_guard(
    cache: &mut Option<ToneProxySessionCache>,
    photo: &ToneProxyPhoto,
    base: &std::sync::Weak<DynamicImage>,
    preparation_key: u64,
    is_interactive: bool,
    uniforms: &mut rawtonic_engine::image_processing::AllAdjustments,
) {
    if !uniforms.skips_highlights_shadows_guard() {
        return;
    }
    let own = cache.as_mut().filter(|cache| cache.photo.is(photo));
    if !is_interactive {
        let cache = match own {
            // On any base: the entries measured on the one before stay.
            Some(own) => own,
            None => cache.insert(ToneProxySessionCache::of(
                photo.clone(),
                base.clone(),
                preparation_key,
            )),
        };
        rawtonic_gpu::tone_proxy::insert_entry(
            &mut cache.entries,
            FULL_STEP_KEY,
            rawtonic_engine::image_processing::ToneProxyMeasures {
                anchors: None,
                guard_step: Some(1.0),
            },
        );
    } else if let Some(step) = own.and_then(|own| own.latest()?.guard_step) {
        uniforms.highlights_shadows = [1.0, step, 0.0, 0.0];
    }
}

/// What the measures kept of several photographs give a frame
/// ([`take_remembered`]).
enum Remembered {
    /// Its own measures, now the open photo's too.
    Take(rawtonic_engine::image_processing::ToneProxyMeasures),
    /// Whose they are once a settled frame measured them (None: a drag
    /// frame's, those of a state the open photo holds already, or a source
    /// they cannot be kept for).
    Measure(Option<RememberedPhoto>),
}

/// The measures kept of several photographs (`tone_measures`) for a settled
/// frame of recipe state `key` on `base`, unless the open photo's own cache
/// holds them. `remembered`: whose they are and the preparation key and
/// base size of the decode's frame.
fn take_remembered(
    develop: &DevelopSession,
    photo: &ToneProxyPhoto,
    base: &Arc<DynamicImage>,
    preparation_key: u64,
    key: u64,
    is_interactive: bool,
    remembered: &dyn Fn() -> Option<(RememberedPhoto, (u64, u32))>,
) -> Remembered {
    let weak = Arc::downgrade(base);
    let measured_here = || {
        develop
            .tone_proxy_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|cache| {
                cache.photo.is(photo)
                    && cache.is_of_base(&weak, preparation_key)
                    && cache.entries.iter().any(|(k, _)| *k == key)
            })
    };
    if is_interactive || measured_here() {
        return Remembered::Measure(None);
    }
    let Some((by, decode_key)) = remembered() else {
        return Remembered::Measure(None);
    };
    let Some(measures) = by.find(develop, base, preparation_key, decode_key, key) else {
        return Remembered::Measure(Some(by));
    };
    ToneProxySessionCache::store(
        &mut develop
            .tone_proxy_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()),
        photo.clone(),
        weak,
        preparation_key,
        (key, measures),
    );
    Remembered::Take(measures)
}

/// Builds tone version 29's Whites/Blacks tables (and tone version 30's
/// guard step) of `adjustments` from the tone proxy measures of
/// `base_image` (the whole photograph), measured once per recipe state they
/// depend on: dragging a later control, panning or zooming to 100 % reuses
/// them. A drag frame (`is_interactive`) of another state takes the latest
/// ones instead of measuring ([`drag_measures`]). A settled frame with a
/// `refresh` does too unless it lacks Whites/Blacks anchors ([`settled_stand_in`]):
/// it shows at once, as the drag's last frame looked (without any guard step
/// yet: the whole correction), while its own
/// measures (tone version 30's guard search alone takes 150 to 190 ms on an
/// M4 Pro, HLSH9) run off the preview worker and the frame is shown again
/// with them (a webview's by the editor's new request,
/// [`MEASURES_READY_EVENT`]). Without a refresh (or a stand-in) the settled
/// frame measures.
/// A geometry or lens control makes a new base on every frame: the measures
/// of the base before stand in the same way, as long as it is the same
/// `photo` ([`ToneProxyPhoto`]), never another's. A photo opened again, and
/// one measured ahead, takes its own exact measures from those kept of
/// several photographs (`remembered`, with the preparation key and base size
/// of the decode's frame; `tone_measures`).
#[allow(clippy::too_many_arguments)]
fn ensure_preview_tone_proxy(
    context: &gpu_processing::GpuContext,
    gpu: &crate::state::gpu::GpuState,
    develop: &DevelopSession,
    photo: ToneProxyPhoto,
    base_image: &Arc<DynamicImage>,
    preparation_key: u64,
    is_interactive: bool,
    pass: FramePass,
    adjustments: &mut rawtonic_engine::image_processing::PreparedAdjustments,
    refresh: &dyn Fn() -> Option<SettledRefresh>,
    remembered: &dyn Fn() -> Option<(RememberedPhoto, (u64, u32))>,
) -> Result<Option<SettledMeasure>, CommandError> {
    let key = rawtonic_gpu::tone_proxy::needs_proxy(&adjustments.uniforms)
        .then(|| rawtonic_gpu::tone_proxy::measures_key(adjustments));
    // The drag-draft warm-up is no drag: it runs while the settled frame
    // before it may still wait for its measures.
    if pass != FramePass::DraftWarmup
        && let Some(cache) = develop
            .tone_proxy_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
    {
        cache.show(key, is_interactive, || {
            matches!(refresh(), Some(SettledRefresh::Again(..)))
        });
    }
    step_without_guard(
        &mut develop
            .tone_proxy_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()),
        &photo,
        &Arc::downgrade(base_image),
        preparation_key,
        is_interactive,
        &mut adjustments.uniforms,
    );
    let Some(key) = key else {
        return Ok(None);
    };
    let wants_guard = rawtonic_gpu::tone_proxy::needs_guard(&adjustments.uniforms);
    let base_weak = Arc::downgrade(base_image);
    let remember = match take_remembered(
        develop,
        &photo,
        base_image,
        preparation_key,
        key,
        is_interactive,
        remembered,
    ) {
        Remembered::Take(measures) => {
            adjustments.uniforms.set_tone_proxy(measures);
            return Ok(None);
        }
        Remembered::Measure(by) => by,
    };
    let mut refresh_app = None;
    let cached = cached_tone_proxy(
        &mut develop
            .tone_proxy_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()),
        &ToneProxyState {
            photo: &photo,
            base: &base_weak,
            preparation_key,
            key,
            wants_anchors: adjustments.uniforms.needs_whites_blacks_anchors(),
        },
        is_interactive,
        || {
            refresh().map(|refresh| match refresh {
                SettledRefresh::Again(app, frame) => {
                    refresh_app = Some(app);
                    Meanwhile::Again(frame)
                }
                SettledRefresh::WithAnother => Meanwhile::WithAnother,
            })
        },
    );
    let existing_images = match cached {
        CachedToneProxy::Take(measures) => {
            set_stand_in(&mut adjustments.uniforms, wants_guard, measures);
            return Ok(None);
        }
        CachedToneProxy::StandIn(measures, start) => {
            let measure = refresh_app.zip(start).map(|(app, (token, images))| {
                SettledMeasure(Some(SettledMeasureJob {
                    app,
                    context: context.clone(),
                    base: Arc::clone(base_image),
                    preparation_key,
                    key,
                    path: photo.path.clone(),
                    order: crate::tone_measures::next_order(),
                    load: photo.load,
                    token,
                    images,
                    adjustments: adjustments.clone(),
                    remember,
                }))
            });
            set_stand_in(&mut adjustments.uniforms, wants_guard, measures);
            return Ok(measure);
        }
        CachedToneProxy::Measure(images) => images,
    };
    // A drag frame here takes the latest guard step (none yet, the first drag
    // on the photo: the whole correction) and leaves the guard search
    // (a larger proxy, two probe renders and the CPU guards) to the settled
    // frame, so the drag starts at once.
    let defer_guard = is_interactive && wants_guard;
    let (key, wants_guard) = if defer_guard {
        let step = develop
            .tone_proxy_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|cache| cache.photo.is(&photo))
            .and_then(|cache| cache.latest()?.guard_step)
            .unwrap_or(1.0);
        adjustments.uniforms.highlights_shadows = [1.0, step, 0.0, 0.0];
        (rawtonic_gpu::tone_proxy::measures_key(adjustments), false)
    } else {
        (key, wants_guard)
    };
    if !rawtonic_gpu::tone_proxy::needs_proxy(&adjustments.uniforms) {
        return Ok(None);
    }
    let images = proxy_images(existing_images, base_image, wants_guard);
    let measures = gpu_processing::measure_tone_proxy_for_image(
        context,
        &gpu.processor,
        &images,
        adjustments,
        "apply_adjustments",
    )
    .map_err(preview_render_error)?;
    let mut guard = develop
        .tone_proxy_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    ToneProxySessionCache::store(
        &mut guard,
        photo,
        base_weak,
        preparation_key,
        (key, measures),
    )
    .proxy_images = Some(images);
    drop(guard);
    if let Some(by) = remember {
        let image = by.image(base_image, preparation_key);
        crate::tone_measures::remember(develop, by.photo, image, key, measures);
    }
    adjustments.uniforms.set_tone_proxy(measures);
    Ok(None)
}

fn prepare_native_region(
    context: &gpu_processing::GpuContext,
    gpu: &crate::state::gpu::GpuState,
    develop: &DevelopSession,
    image: &Arc<DynamicImage>,
    adjustments: &mut rawtonic_engine::image_processing::PreparedAdjustments,
    reduced_drag: bool,
) -> Result<(), CommandError> {
    let (photo_width, photo_height) = image.dimensions();
    // A reduced drag already uses approximate noise statistics. Measure
    // them on its window, avoiding a whole draft upload on the first move.
    if !reduced_drag && gpu_processing::measures_noise(&adjustments.global) {
        let version = gpu_processing::color_noise_tuning(&adjustments.global).0;
        let base = Arc::downgrade(image);
        let cached = develop
            .region_noise
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|n| n.version == version && n.base.ptr_eq(&base))
            .map(|n| n.measured);
        let measured = if cached.is_some() {
            cached
        } else {
            let measured = gpu_processing::measure_color_noise(
                context,
                &gpu.processor,
                image,
                adjustments,
                "apply_adjustments",
            )
            .map_err(preview_render_error)?;
            *develop
                .region_noise
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = measured.map(|measured| RegionNoise {
                base,
                version,
                measured,
            });
            measured
        };
        adjustments.color_noise_measurement = measured.map(Box::new);
    }
    if adjustments.global.flare_amount > 0.0 {
        adjustments.flare_samples = Some(Arc::new(gpu_processing::whole_flare_samples(
            image,
            (photo_width, photo_height),
        )));
    }
    adjustments.photo_placement = Some(rawtonic_engine::image_processing::PhotoPlacement {
        photo_width,
        photo_height,
        x: 0,
        y: 0,
    });
    Ok(())
}

/// The most pixels a side of a piece of a pan margin: a drag that begins
/// while the margin is drawn waits for one, and its textures (12 MiB with
/// their overlap) fit beside all a 24 MP photo keeps on a 24 GB Mac.
const REGION_MARGIN_PIECE: u32 = 256;

/// The pan margin of the settled region on screen, still to be drawn
/// (`draw_region_margin`).
pub(crate) struct RegionMarginJob {
    image: Arc<DynamicImage>,
    transform_hash: u64,
    adjustments: rawtonic_engine::image_processing::PreparedAdjustments,
    masks: Vec<Arc<MaskBitmap>>,
    lut: Option<Arc<lut_processing::Lut>>,
    path: String,
    check: Option<gpu_processing::PreviewCheck>,
    pieces: Vec<gpu_processing::Roi>,
}

/// Draws `pieces` one after another while no newer request waits; whether all
/// of them are drawn. A margin with a piece missing is never shown.
fn draw_margin_pieces<E>(
    pieces: Vec<gpu_processing::Roi>,
    newer: &dyn Fn() -> bool,
    mut draw: impl FnMut(gpu_processing::Roi) -> Result<(), E>,
) -> Result<bool, E> {
    for piece in pieces {
        if newer() {
            return Ok(false);
        }
        draw(piece)?;
    }
    Ok(!newer())
}

/// Draws the pan margin around the settled region on screen, piece by piece
/// while no newer request waits, and shows it once it is whole. A pan within
/// it is then sharp at once.
fn draw_region_margin(app: &tauri::AppHandle, newer: &dyn Fn() -> bool) {
    let develop = app.state::<DevelopSession>();
    let Some(job) = develop
        .region_margin
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    let gpu = app.state::<crate::state::gpu::GpuState>();
    let Ok(context) = get_or_init_gpu_context(&gpu, app) else {
        return;
    };
    let frames = app
        .state::<AppState>()
        .inner()
        .preview
        .frame_completions
        .get_or_init(Default::default);
    frames.wait_until_finished();
    let drawn = draw_margin_pieces::<String>(job.pieces, newer, |piece| {
        crate::image_processing::process_and_get_dynamic_image_with_analytics(
            &context,
            &gpu,
            &develop,
            &job.image,
            job.transform_hash,
            RenderRequest {
                adjustments: job.adjustments.clone(),
                mask_bitmaps: &job.masks,
                lut: job.lut.clone(),
                roi: Some(piece),
            },
            "apply_adjustments",
            true,
            None,
            None,
            job.check.as_ref(),
        )?;
        // One piece on the GPU at a time: a drag never waits for more.
        frames.after_submission(&context, || {});
        frames.wait_until_finished();
        Ok(())
    });
    match drawn {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            if !gpu_processing::is_superseded(&error) {
                log::warn!("The pan margin was not drawn: {error}");
            }
            return;
        }
    }
    let shown =
        gpu_processing::show_region_margin(&context, &gpu.processor, &job.path, job.check.as_ref());
    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({
            "stage": "region_margin", "epoch_ms": crate::performance::epoch_ms(),
            "shown": matches!(shown, Ok(true))
        })
    );
    if let Err(error) = shown {
        log::warn!("The pan margin was not shown: {error}");
    }
}

#[allow(clippy::too_many_arguments)]
fn process_preview_job(
    runtime: PreviewJobContext<'_>,
    state: &AppState,
    develop: &DevelopSession,
    mut adjustments_json: serde_json::Value,
    is_interactive: bool,
    grain_drag: bool,
    target_resolution: Option<u32>,
    roi: Option<(f32, f32, f32, f32)>,
    request_analytics: bool,
    compute_waveform: bool,
    active_waveform_channel: Option<&str>,
    mask_overlay: Option<&crate::app_state::MaskOverlayRequest>,
    crop_edit: bool,
    browser_full_zoom: bool,
    render_generation: usize,
    pass: FramePass,
) -> Result<Vec<u8>, CommandError> {
    let dragging = is_interactive && crop_edit && roi.is_none() && !browser_full_zoom;
    let keep_drag = drag::enabled(
        develop,
        dragging,
        if dragging {
            crate::memory_pressure::total_memory()
        } else {
            0
        },
        dragging && crate::memory_pressure::under_pressure(),
    );
    let region_only = pass == FramePass::RegionFirst;
    let fn_start = std::time::Instant::now();
    #[cfg(feature = "performance-profiling")]
    let setup_stage = crate::performance::PerformanceStage::new("preview_setup");
    let PreviewJobContext {
        app_handle,
        gpu,
        context,
        settings,
        visible_roi,
    } = runtime;
    // As `apply_adjustments` read it, so that both compare equal.
    let frame_geometry = crop_edit.then(|| FrameGeometry::of(&adjustments_json));
    normalize_editor_recipe(develop, &mut adjustments_json);
    let adjustments_clone = adjustments_json;

    let (open_loaded, open_scale, open_dims) = preview_source(state)?;
    let display_identity = gpu_processing::DisplayFrameIdentity {
        path: open_loaded.path.clone(),
        source: Arc::downgrade(&open_loaded.image),
        load_generation: state.source.load_image_generation.load(Ordering::SeqCst),
        render_generation,
    };
    let (loaded_image, source_scale, full_dims) = preview_source_for_recipe(
        state,
        develop,
        settings,
        &adjustments_clone,
        (open_loaded, open_scale, open_dims),
    )
    .map_err(render_failed)?;

    let new_transform_hash = calculate_transform_hash(&adjustments_clone);
    let live_quality = settings.live_preview_quality.as_deref().unwrap_or("high");

    let default_preview_dim = settings.editor_preview_resolution.unwrap_or(1920);
    let preview_dim = preview_dim_within_limit(
        target_resolution.unwrap_or(default_preview_dim),
        context.limits.max_texture_dimension_2d,
    );
    if roi.is_none() && !is_interactive {
        // The fit view's size decides the size of new preview proxies.
        state
            .preview
            .last_preview_dim
            .store(preview_dim, Ordering::Relaxed);
    }
    #[cfg(not(target_os = "linux"))]
    let use_wgpu_renderer = app_handle.is_some() && settings.use_wgpu_renderer.unwrap_or(true);
    #[cfg(target_os = "linux")]
    let use_wgpu_renderer = false;

    let has_roi = roi.is_some();
    let (interactive_divisor, interactive_quality) = match live_quality {
        "full" => (1.0_f32, 85_u8),
        "performance" => (if has_roi { 1.8_f32 } else { 1.5_f32 }, 65_u8),
        _ => (if has_roi { 1.4_f32 } else { 1.0_f32 }, 75_u8),
    };
    #[cfg(target_os = "linux")]
    let interactive_divisor =
        browser_interactive_divisor(preview_dim, live_quality, interactive_divisor);

    let mut cached_preview_lock = develop
        .cached_preview
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    // Face retouch is the slow step of a preview base (about 70 ms for a
    // face filling a fit view): while a control is dragged the base is
    // built at half the size, as Capture One shows a quick preview until
    // the drag ends; the release renders it at full size.
    let face_draft_dim = (is_interactive
        && rawtonic_engine::face_retouch::is_active(&adjustments_clone))
    .then(|| (preview_dim / 2).max(256));
    let adaptive_fit = use_wgpu_renderer
        && live_quality == "high"
        && pass == FramePass::Requested
        && !has_roi
        && !browser_full_zoom
        && (!is_interactive || crate::drag_size::may_reduce(grain_drag, &adjustments_clone));
    // In the native Crop panel the display places the uncropped frame.
    // Perspective and lens edits change that frame's base on every move.
    // Size the base before the warp, never downsample its output again.
    let size_geometry = adaptive_fit && crop_edit && face_draft_dim.is_none();
    let draft_dim = if size_geometry {
        state
            .preview
            .geometry_drag_size
            .geometry_draft(is_interactive, preview_dim)
    } else {
        face_draft_dim
    };
    let build_dim = draft_dim.unwrap_or(preview_dim);
    // The edge-fringe pass's chromatic-aberration stage (20–110 ms at
    // preview sizes) waits for the drag's end too: a base rebuilt during a
    // drag (a geometry control) is built without it, and the frame after
    // the drag builds it again with it.
    let fringe_draft =
        is_interactive && rawtonic_engine::edge_fringe::has_draft(&adjustments_clone);
    // A film negative's base converts the whole scan and measures the
    // positive at full resolution (about 200 ms for 24 MP on an M4 Pro,
    // NG2B): a drag's base converts the reduced scan and measures that frame
    // (`negative::DRAFT_KEY`); the frame after the drag builds it in full.
    let negative_draft = is_interactive && rawtonic_engine::negative::is_active(&adjustments_clone);
    let interim = interim_source(state, &loaded_image, source_scale);
    // A lasting frame checks the whole preparation too (`serves_frame`): a
    // recipe shown in place of the edit (a snapshot in the held peek, undo)
    // can differ from the base's in inputs the transform hash takes by size.
    let base_valid = cached_preview_lock.as_ref().is_some_and(|c| {
        c.serves_frame(
            &loaded_image.image,
            new_transform_hash,
            interim,
            is_interactive,
            || preview_cache::preparation_key(&adjustments_clone),
        ) && (c.preview_dim == preview_dim
            || Some(c.preview_dim) == draft_dim
            || reduced_drag_divisor(is_interactive, c.preview_dim, preview_dim).is_some())
    });
    // Outside the Crop panel, size the input rendered from a kept base.
    let whole_base = base_valid
        && cached_preview_lock
            .as_ref()
            .is_some_and(|c| c.preview_dim >= preview_dim);
    let sizes_drag = adaptive_fit && !crop_edit && (!is_interactive || whole_base);
    let interactive_divisor = if sizes_drag {
        state.preview.drag_size.begin(is_interactive, preview_dim)
    } else {
        interactive_divisor
    };
    // Before the reduction of a base larger than the requested size below.
    let reduced_drag = sizes_drag && is_interactive && interactive_divisor > 1.0;
    state
        .preview
        .drag_keeps_base
        .store(base_valid, Ordering::Relaxed);
    // The live quality's divisor applies to the requested size, the
    // reduction on top of it to the larger base.
    let interactive_divisor = match cached_preview_lock.as_ref() {
        Some(c) if base_valid => reduced_drag_divisor(is_interactive, c.preview_dim, preview_dim)
            .map_or(interactive_divisor, |reduced| interactive_divisor * reduced),
        _ => interactive_divisor,
    };
    let small_valid = base_valid
        && cached_preview_lock.as_ref().is_some_and(|c| {
            c.interactive_divisor == interactive_divisor && c.small_image.is_some()
        });

    let (
        final_preview_base,
        scale_for_gpu,
        unscaled_crop_offset,
        base_dim,
        base_draft,
        base_preparation_key,
        base_measures,
    ) = if base_valid {
        let cached = cached_preview_lock.as_ref().unwrap();
        (
            Arc::clone(&cached.image),
            cached.scale,
            cached.unscaled_crop_offset,
            cached.preview_dim,
            cached.draft,
            cached.preparation_key,
            cached.measures,
        )
    } else {
        develop.invalidate(Scope::PreviewUpload);

        let preparation_key = preview_cache::preparation_key(&adjustments_clone);
        let preparation_key = if fringe_draft {
            preview_cache::fringe_draft_key(preparation_key)
        } else {
            preparation_key
        };
        let preparation_key = if negative_draft {
            preview_cache::negative_draft_key(preparation_key)
        } else {
            preparation_key
        };
        // The quick preview heals crowded blemishes once (draft), leaves
        // out the fringe pass's chromatic-aberration stage and converts a
        // negative at the preview's size.
        let draft_adjustments;
        let base_adjustments = if face_draft_dim.is_some() || fringe_draft || negative_draft {
            let mut draft = adjustments_clone.clone();
            if face_draft_dim.is_some() {
                draft["faceRetouch"]["draft"] = serde_json::json!(true);
            }
            if fringe_draft {
                draft[rawtonic_engine::edge_fringe::DRAFT_KEY] = serde_json::json!(true);
            }
            if negative_draft {
                draft[rawtonic_engine::negative::DRAFT_KEY] = serde_json::json!(true);
            }
            draft_adjustments = draft;
            &draft_adjustments
        } else {
            &adjustments_clone
        };
        // A thumbnail saved just before measures between this base's steps
        // otherwise, on the same GPU.
        let _preparation = gpu_processing::prepare_foreground_frame();
        let preview = preview_base(
            state,
            develop,
            &loaded_image,
            source_scale,
            full_dims,
            &adjustments_clone,
            base_adjustments,
            build_dim,
            keep_drag,
            preparation_key,
        )?;
        (
            preview.image,
            preview.scale,
            preview.unscaled_crop_offset,
            build_dim,
            fringe_draft || negative_draft,
            preparation_key,
            preview.measures,
        )
    };

    let small_preview_base = prepare_interactive_preview(
        &final_preview_base,
        base_dim,
        interactive_divisor,
        is_interactive,
        if small_valid {
            cached_preview_lock.as_ref().unwrap().small_image.as_ref()
        } else {
            None
        },
    );
    *cached_preview_lock = Some(CachedPreview {
        source: Arc::downgrade(&loaded_image.image),
        image: Arc::clone(&final_preview_base),
        small_image: small_preview_base.clone(),
        transform_hash: new_transform_hash,
        scale: scale_for_gpu,
        unscaled_crop_offset,
        preview_dim: base_dim,
        interactive_divisor,
        interim,
        draft: base_draft,
        preparation_key: base_preparation_key,
        measures: base_measures,
    });

    drop(cached_preview_lock);

    let (processing_image, effective_scale, jpeg_quality) = if is_interactive {
        let small_preview_base = small_preview_base.expect("interactive input was prepared");
        let orig_w = final_preview_base.width() as f32;
        let small_w = small_preview_base.width() as f32;
        let scale_factor = if orig_w > 0.0 { small_w / orig_w } else { 1.0 };
        let new_scale = scale_for_gpu * scale_factor;
        (small_preview_base, new_scale, interactive_quality)
    } else {
        (
            Arc::clone(&final_preview_base),
            scale_for_gpu,
            crate::preview_jpeg::settled_quality(scale_for_gpu),
        )
    };

    let (preview_width, preview_height) = processing_image.dimensions();

    // Linux at 100 % and closer: the settled frame covers the visible region
    // only and goes lossless ([`browser_region_frame`]).
    #[cfg(target_os = "linux")]
    let browser_region = pass == FramePass::Requested
        && browser_region_frame(is_interactive, browser_full_zoom, crop_edit, roi.is_some());
    #[cfg(not(target_os = "linux"))]
    let browser_region = false;
    // The webview reports actual pixels on every platform. On a native
    // display the requested frame is a single placed region at that zoom.
    let native_region = use_wgpu_renderer
        && pass == FramePass::Requested
        && browser_full_zoom
        && !crop_edit
        && roi.is_some();
    let pixel_roi = if is_interactive || region_only || browser_region || native_region {
        roi.and_then(|roi| pixel_region(roi, preview_width, preview_height))
    } else {
        None
    };

    // What of a settled region is on screen: rendered first, its pan margin
    // afterwards (`draw_region_margin`).
    let visible = visible_roi
        .filter(|_| native_region && !is_interactive && gpu_processing::regions_kept())
        .and_then(|roi| pixel_region(roi, preview_width, preview_height))
        .zip(pixel_roi)
        .map(|(visible, frame)| {
            let x = visible.x.clamp(frame.x, frame.x + frame.width - 1);
            let y = visible.y.clamp(frame.y, frame.y + frame.height - 1);
            gpu_processing::Roi {
                x,
                y,
                width: visible.width.min(frame.x + frame.width - x),
                height: visible.height.min(frame.y + frame.height - y),
            }
        });

    #[cfg(feature = "performance-profiling")]
    drop(setup_stage);
    #[cfg(feature = "performance-profiling")]
    let mask_stage = crate::performance::PerformanceStage::new("preview_mask_bitmaps");
    let mut mask_definitions = mask_definitions_from_json(&adjustments_clone);

    let scaled_crop_offset = (
        unscaled_crop_offset.0 * effective_scale,
        unscaled_crop_offset.1 * effective_scale,
    );

    let warped_image = resolve_warped_image_for_masks(
        state,
        develop,
        &loaded_image.image,
        loaded_image.is_raw,
        source_scale,
        &adjustments_clone,
        &mask_definitions,
    )?;
    let mask_geometry = source_size(
        PhotoGeometry::from_adjustments(&adjustments_clone),
        &loaded_image,
        full_dims,
    );
    // The native display draws the edited layer's mask over this frame. Like
    // Capture One, it shows the mask itself: layer opacity scales the
    // adjustment, not the overlay. Taken first: below 100% the layer's own
    // bitmap is then derived from it instead of rasterized a second time.
    let display_overlay = match mask_overlay.filter(|_| use_wgpu_renderer) {
        Some(request) => match mask_definitions
            .iter_mut()
            .find(|def| def.id == request.mask_id && def.produces_bitmap())
        {
            // The layer at full opacity, set in place: a copy would copy
            // every stroke of a painted layer for each frame.
            Some(def) => {
                let opacity = std::mem::replace(&mut def.opacity, 100.0);
                let overlay = get_cached_or_generate_mask(
                    develop,
                    def,
                    preview_width,
                    preview_height,
                    effective_scale,
                    scaled_crop_offset,
                    &mask_geometry,
                    warped_image.as_ref(),
                );
                def.opacity = opacity;
                overlay?.map(|mask| gpu_processing::DisplayMaskOverlay {
                    mask,
                    style: if request.grayscale {
                        crate::mask_generation::OverlayStyle::Grayscale
                    } else {
                        crate::mask_generation::OverlayStyle::Colored {
                            rgb: request.color,
                            opacity: request.opacity.min(100),
                        }
                    },
                })
            }
            None => None,
        },
        None => None,
    };
    if use_wgpu_renderer
        && let Some(display) = context
            .display
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
    {
        display.overlay = display_overlay;
        display.next_frame_uncropped = crop_edit;
        display.next_frame = frame_geometry.map(|geometry| DevelopedFrame {
            path: loaded_image.path.clone(),
            geometry,
            size: full_dims,
            outside: image_processing::outside_photo(
                &adjustments_clone,
                loaded_image.image.as_rgb32f(),
            ),
            settled: !is_interactive,
        });
        display.next_frame_split_key = split_frame_key(&loaded_image.path, &adjustments_clone);
    }
    // Each layer's mask with its layer's id: the scopes can count one
    // layer's pixels (scope_view.rs).
    let layer_bitmaps: Vec<(String, Arc<MaskBitmap>)> = mask_definitions
        .iter()
        .filter_map(|def| {
            get_cached_or_generate_mask(
                develop,
                def,
                preview_width,
                preview_height,
                effective_scale,
                scaled_crop_offset,
                &mask_geometry,
                warped_image.as_ref(),
            )
            .map(|mask| mask.map(|mask| (def.id.clone(), mask)))
            .transpose()
        })
        .collect::<Result<_, _>>()?;
    let mask_bitmaps: Vec<Arc<MaskBitmap>> = layer_bitmaps
        .iter()
        .map(|(_, mask)| Arc::clone(mask))
        .collect();
    #[cfg(feature = "performance-profiling")]
    drop(mask_stage);
    #[cfg(feature = "performance-profiling")]
    let adjustments_stage = crate::performance::PerformanceStage::new("preview_adjustments");

    let mut final_adjustments = frame_adjustments(
        settings,
        &loaded_image,
        &adjustments_clone,
        &mask_definitions,
        base_measures.as_ref(),
    );
    final_adjustments.global.detail_scale = effective_scale;
    // Tone version 29's Whites/Blacks anchors come from the whole photo, as
    // the export's: every frame, region and scope render below carries them.
    let (tone_proxy_source, tone_proxy_key) = preview_tone_proxy_source(
        develop,
        &loaded_image,
        source_scale,
        base_preparation_key,
        base_draft,
        &adjustments_clone,
        &final_preview_base,
    );
    // A settled frame shows at once with the drag's tone proxy measures and
    // again with its own (`ensure_preview_tone_proxy`); built only when it
    // does.
    let refresh_app = app_handle.zip(measures_later(is_interactive, pass, use_wgpu_renderer));
    let settled_refresh = || {
        let (app, later) = refresh_app?;
        if later == MeasuresLater::WithAnother {
            return Some(SettledRefresh::WithAnother);
        }
        let retry_app = app.clone();
        let load = display_identity.load_generation;
        if later == MeasuresLater::Webview {
            let path = display_identity.path.clone();
            return Some(SettledRefresh::Again(
                app.clone(),
                WaitingFrame {
                    load,
                    identity: FrameIdentity::Transform(new_transform_hash),
                    resubmit: Box::new(move || {
                        use tauri::Emitter as _;
                        // Not the request generation, which an older drag
                        // request that arrives late raises too: a newer
                        // frame shown ends this wait itself, and the editor
                        // asks with its newest edit.
                        let state = retry_app.state::<AppState>();
                        if state.source.load_image_generation.load(Ordering::SeqCst) == load {
                            let _ = retry_app
                                .emit(MEASURES_READY_EVENT, serde_json::json!({ "path": path }));
                        }
                    }),
                },
            ));
        }
        let recipe = adjustments_clone.clone();
        let mask_overlay = mask_overlay.cloned();
        let channel = active_waveform_channel.map(str::to_owned);
        Some(SettledRefresh::Again(
            app.clone(),
            WaitingFrame {
                load,
                identity: FrameIdentity::Generation(render_generation),
                resubmit: Box::new(move || {
                    let state = retry_app.state::<AppState>();
                    // Never an old edit over a newer edit or a new photo.
                    if state.source.load_image_generation.load(Ordering::SeqCst) != load
                        || state.preview.preview_generation.load(Ordering::SeqCst)
                            != render_generation
                    {
                        return;
                    }
                    let (responder, _) = tokio::sync::oneshot::channel();
                    state.preview.preview_jobs.submit_if_empty(PreviewJob {
                        generation: render_generation,
                        sequence: None,
                        adjustments: recipe,
                        is_interactive: false,
                        grain_drag,
                        browser_full_zoom,
                        target_resolution,
                        roi,
                        request_analytics,
                        compute_waveform,
                        active_waveform_channel: channel,
                        mask_overlay,
                        crop_edit,
                        region_first: false,
                        visible_roi,
                        responder,
                    });
                }),
            },
        ))
    };
    // Started once this frame is rendered (or the job ends early).
    let settled_measure = ensure_preview_tone_proxy(
        context,
        gpu,
        develop,
        ToneProxyPhoto {
            path: display_identity.path.clone(),
            load: display_identity.load_generation,
            source: Arc::downgrade(&loaded_image.image),
            negative: rawtonic_engine::negative::is_active(&adjustments_clone),
        },
        &tone_proxy_source,
        tone_proxy_key,
        is_interactive,
        pass,
        &mut final_adjustments,
        &settled_refresh,
        &|| {
            let maker = || crate::tone_measures::maker(context);
            let photo = crate::tone_measures::identity(develop, settings, &loaded_image, &maker)?;
            let decode_key =
                if recipe_has_no_base_image_transform(&adjustments_clone, loaded_image.is_raw) {
                    (0, 0)
                } else {
                    (base_preparation_key, base_dim)
                };
            let base_dim = if Arc::ptr_eq(&tone_proxy_source, &loaded_image.image) {
                Some(0)
            } else {
                Arc::ptr_eq(&tone_proxy_source, &final_preview_base).then_some(base_dim)
            };
            Some((
                RememberedPhoto {
                    photo,
                    of_decode: source_scale >= 1.0,
                    interim,
                    base_dim,
                },
                decode_key,
            ))
        },
    )?;
    // A final fit frame of the full decode shows the export's render input
    // reduced (warp, edge-fringe pass and colour noise reduction at full
    // resolution), rendered at Color 0 (`color_noise_view`).
    let frame_number = develop.color_noise_view.note_frame();
    if !is_interactive && roi.is_none() && !crop_edit && draft_dim.is_none() && !base_draft {
        // Also a proxy's frame: a zoom to 100 % can come before the full
        // decode, and the full decode's first frame is then a region.
        develop
            .color_noise_view
            .note_fit_view(&loaded_image.path, base_dim);
    }
    if native_region && pixel_roi.is_some() && !is_interactive {
        develop.color_noise_view.note_native_region(frame_number);
        if !crop_edit && source_scale >= 1.0 && !interim && draft_dim.is_none() && !base_draft {
            want_fit_input_ahead(
                develop,
                &loaded_image,
                &final_adjustments,
                &adjustments_clone,
                full_dims,
                frame_number,
            );
        }
    }
    let corrected_base = fit_color_noise_base(
        develop,
        &loaded_image,
        &final_adjustments,
        FitColorNoise {
            adjustments: &adjustments_clone,
            base: &final_preview_base,
            base_dim,
            full_dims,
            number: Some(frame_number),
            eligible: !is_interactive
                && roi.is_none()
                && !crop_edit
                && source_scale >= 1.0
                && !interim
                && draft_dim.is_none()
                && !base_draft,
        },
        || crate::color_noise_view::Refresh {
            adjustments: adjustments_clone.clone(),
            target_resolution,
            request_analytics,
            compute_waveform,
            active_waveform_channel: active_waveform_channel.map(str::to_string),
            mask_overlay: mask_overlay.cloned(),
            generation: render_generation,
            native: use_wgpu_renderer,
        },
    );
    // A drag at the whole size renders from the settled frame's input while
    // that holds for its recipe: a change of input at the press and at the
    // release would build every blur field and the detail stage again.
    let corrected_base = corrected_base.or_else(|| {
        (is_interactive
            && roi.is_none()
            && !crop_edit
            && source_scale >= 1.0
            && !interim
            && draft_dim.is_none()
            && !base_draft
            && Arc::ptr_eq(&processing_image, &final_preview_base)
            && crate::color_noise_view::applies(
                &final_adjustments,
                &adjustments_clone,
                loaded_image.is_raw,
            ))
        .then(|| {
            crate::color_noise_view::kept_corrected_base(
                &develop.color_noise_view,
                &final_adjustments.global,
                &adjustments_clone,
                loaded_image.is_raw,
                &loaded_image.image,
                &final_preview_base,
            )
        })
        .flatten()
    });
    // The Levels pickers sample what this frame renders from.
    develop.color_noise_view.note_shown(corrected_base.as_ref());
    let (processing_image, render_transform_hash) = match corrected_base {
        Some(corrected) => {
            final_adjustments.global.color_noise_reduction = 0.0;
            let mut hasher = DefaultHasher::new();
            new_transform_hash.hash(&mut hasher);
            (Arc::as_ptr(&corrected) as usize).hash(&mut hasher);
            (corrected, hasher.finish())
        }
        None => (processing_image, new_transform_hash),
    };
    let lut_path = adjustments_clone[effects::LUT_PATH.into_name()].as_str();
    let lut = lut_path.zip(app_handle).and_then(|(p, app)| {
        lut_processing::get_or_load_lut(&app.state::<crate::state::luts::LutState>(), p).ok()
    });

    // A zoomed drag's frame covers only the visible region: the whole
    // frame's analytics come from a scope render beside it (scope_analytics.rs).
    let region_frame = pixel_roi.is_some();
    let wants_analytics = !region_frame && request_analytics;
    let channel_filter = if is_interactive {
        active_waveform_channel.map(|s| s.to_string())
    } else {
        None
    };

    let analytics_config = if request_analytics {
        state
            .preview
            .analytics_worker_tx
            .lock()
            .unwrap()
            .clone()
            .map(|tx| {
                let generation = crate::scope_analytics::next_generation(&state.preview);
                if wants_analytics {
                    state
                        .preview
                        .full_frame_analytics_generation
                        .fetch_max(generation, Ordering::SeqCst);
                }
                crate::app_state::AnalyticsConfig {
                    path: loaded_image.path.clone(),
                    compute_waveform,
                    active_waveform_channel: channel_filter,
                    interactive: is_interactive,
                    sender: tx.into(),
                    generation,
                    also_clipped: Default::default(),
                    layer_masks: layer_bitmaps.into(),
                    also_clipped_layers: Default::default(),
                    crop_edit,
                }
            })
    } else {
        None
    };
    // Keep the request's generation before routing a native region's
    // scopes to the separate whole-photo render. Its own compact display
    // texture gets a recovery histogram at the same cadence.
    let check_generation = analytics_config
        .as_ref()
        .filter(|_| !region_frame || native_region)
        .map(|config| config.generation);
    let recipe = Arc::new(adjustments_clone);
    let (analytics_config, scope_analytics) = if region_frame {
        let scope_job = analytics_config.and_then(|analytics| {
            crate::scope_analytics::sender(&state.preview).map(|sender| {
                (
                    sender,
                    crate::scope_analytics::ScopeAnalyticsJob {
                        // The release frame's input, not the drag's reduced
                        // one: a clipped pixel the reduction averaged away
                        // still clips in the release (scope_analytics.rs).
                        source: Arc::clone(&final_preview_base),
                        scale: scale_for_gpu,
                        unscaled_crop_offset,
                        recipe: Arc::clone(&recipe),
                        masks: Vec::new(),
                        adjustments: final_adjustments.clone(),
                        lut: lut.clone(),
                        photo: (loaded_image.clone(), source_scale, full_dims),
                        display_space: use_wgpu_renderer,
                        analytics,
                    },
                )
            })
        });
        (None, scope_job)
    } else {
        (analytics_config, None)
    };

    #[cfg(feature = "performance-profiling")]
    drop(adjustments_stage);
    // The second window shows this frame too (second_window.rs; on Linux
    // from the JPEG below).
    let tool_view = final_adjustments.global.show_clipping != 0;
    if pass != FramePass::DraftWarmup
        && app_handle.is_some()
        && (use_wgpu_renderer || cfg!(target_os = "linux"))
    {
        crate::second_window::note_live(&loaded_image.path, &recipe, is_interactive, full_dims);
    }
    if native_region && region_frame {
        // Fit can arrive during CPU base preparation or the whole-photo
        // noise measurement. Give way before the next GPU submission.
        let check_region = || {
            if !is_interactive && gpu_processing::frame_superseded() {
                return Err(CommandError::cancelled("Superseded native region"));
            }
            Ok(())
        };
        check_region()?;
        prepare_native_region(
            context,
            gpu,
            develop,
            &processing_image,
            &mut final_adjustments,
            is_interactive && effective_scale < 1.0,
        )?;
        check_region()?;
    }
    final_adjustments.drag_effects = drag_effects(is_interactive, live_quality, grain_drag);
    let check = app_handle.filter(|_| use_wgpu_renderer).map(|app| {
        let app = app.clone();
        let load = display_identity.load_generation;
        let retry_recipe = Arc::clone(&recipe);
        let mask_overlay = mask_overlay.cloned();
        let channel = active_waveform_channel.map(str::to_owned);
        gpu.preview_recovery.display(
            &loaded_image.path,
            Arc::clone(&recipe),
            &final_adjustments,
            check_generation,
            move || {
                let state = app.state::<AppState>();
                // Never replay an old edit over a newer edit or a new photo.
                if state.source.load_image_generation.load(Ordering::SeqCst) != load
                    || state.preview.preview_generation.load(Ordering::SeqCst) != render_generation
                {
                    return;
                }
                let (responder, _) = tokio::sync::oneshot::channel();
                state.preview.preview_jobs.submit_if_empty(PreviewJob {
                    generation: render_generation,
                    sequence: None,
                    adjustments: Arc::unwrap_or_clone(retry_recipe),
                    is_interactive,
                    grain_drag,
                    browser_full_zoom,
                    target_resolution,
                    roi,
                    request_analytics: true,
                    compute_waveform,
                    active_waveform_channel: channel,
                    mask_overlay,
                    crop_edit,
                    region_first: false,
                    visible_roi,
                    responder,
                });
            },
        )
    });
    // An early edit's region takes the way it always took.
    let visible = visible.filter(|_| gpu_processing::region_drawn_in_parts(&final_adjustments));
    let margin_adjustments = visible.zip(pixel_roi).map(|(visible, frame)| {
        final_adjustments.region_frame = Some(rawtonic_engine::image_processing::RegionFrame {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
            margin: false,
        });
        (final_adjustments.clone(), visible, frame)
    });
    let margin_lut = lut.clone();
    let final_processed_image_result =
        crate::image_processing::process_and_get_dynamic_image_with_analytics(
            context,
            gpu,
            develop,
            &processing_image,
            render_transform_hash,
            RenderRequest {
                adjustments: final_adjustments,
                mask_bitmaps: &mask_bitmaps,
                lut,
                roi: visible.or(pixel_roi),
            },
            "apply_adjustments",
            use_wgpu_renderer,
            analytics_config,
            Some(display_identity),
            check.as_ref(),
        );

    let final_processed_image = match final_processed_image_result {
        Ok(image) => image,
        // A frame that gave way to a newer request: not logged as a failure.
        Err(error) if gpu_processing::is_superseded(&error) => {
            return Err(preview_render_error(error));
        }
        Err(error) => {
            log::error!(
                "[process_preview_job] processing failed after {:.2?}: {}",
                fn_start.elapsed(),
                error
            );
            return Err(preview_render_error(error));
        }
    };
    if let Some((mut adjustments, visible, frame)) = margin_adjustments {
        if let Some(region) = &mut adjustments.region_frame {
            region.margin = true;
        }
        *develop
            .region_margin
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(RegionMarginJob {
            image: Arc::clone(&processing_image),
            transform_hash: render_transform_hash,
            adjustments,
            masks: mask_bitmaps.clone(),
            lut: margin_lut,
            path: loaded_image.path.clone(),
            check,
            pieces: gpu_processing::region_margin_pieces(frame, visible, REGION_MARGIN_PIECE),
        });
    }
    // The frame is out: its own tone proxy measures may take the processor.
    drop(settled_measure);
    state.source.rendered_source.mark(&loaded_image.image);
    if let Some((sender, mut job)) = scope_analytics {
        job.masks = mask_definitions;
        sender.send(job);
    } else if !is_interactive
        && !region_only
        && let Some(app) = app_handle
    {
        rewarm_mask_source(app, state, develop, &loaded_image, recipe);
    }
    if use_wgpu_renderer && let Some(app) = app_handle {
        if native_region && region_frame && !is_interactive {
            crate::second_window::on_region(app, context, &loaded_image.path, tool_view);
        }
        let app = app.clone();
        let path = loaded_image.path.clone();
        // The next warp overlaps the previous frame on the GPU. Count
        // one job, including the warp's readback wait, and skip redraws
        // with an unchanged base (especially the second settled frame).
        if size_geometry && !base_valid {
            state.preview.geometry_drag_size.finished(
                crate::drag_size::Frame {
                    interactive: is_interactive,
                    reduced: draft_dim.is_some(),
                    preview_dim,
                },
                fn_start.elapsed(),
            );
        }
        let measured = (sizes_drag && whole_base).then(|| {
            let frame = crate::drag_size::Frame {
                interactive: is_interactive,
                reduced: reduced_drag,
                preview_dim,
            };
            (Arc::clone(&state.preview.drag_size), frame)
        });
        state
            .preview
            .frame_completions
            .get_or_init(Default::default)
            .after_submission(context, move || {
                if let Some((size, frame)) = measured {
                    size.finished(frame, fn_start.elapsed());
                }
                let _ = app.emit("wgpu-frame-ready", serde_json::json!({ "path": path }));
            });
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({
                "stage": "wgpu_preview", "ms": fn_start.elapsed().as_secs_f64() * 1000.0,
                "interactive": is_interactive, "width": preview_width, "height": preview_height
            })
        );
        return Ok(b"WGPU_RENDER".to_vec());
    }

    // Nothing leaves a frame nobody sees: the render warmed the draft source.
    if matches!(pass, FramePass::AnalyticsOnly | FramePass::DraftWarmup) {
        return Ok(Vec::new());
    }

    let final_processed_image = Arc::new(final_processed_image);
    let final_rgba_image = match &*final_processed_image {
        DynamicImage::ImageRgba8(img) => img,
        _ => return Err("Expected Rgba8 image from GPU for encoding".into()),
    };

    let step_start = std::time::Instant::now();

    // Linux presents previews through WebKit rather than a native surface.
    // Read RGBA directly with libjpeg-turbo, avoiding a full RGB copy and the
    // Rust encoder's extra latency on every slider/zoom frame.
    // A settled reduced frame goes lossless (preview_jpeg::settled_lossless):
    // the JPEG dropped or added the fine chroma a photographer judges noise
    // reduction by. At 100 % the settled frame is the visible region,
    // lossless too ([`browser_region_frame`]); drags stay JPEG.
    #[cfg(target_os = "linux")]
    let browser_region = browser_region && pixel_roi.is_some();
    #[cfg(target_os = "linux")]
    let lossless = !is_interactive
        && (browser_region
            || (!browser_full_zoom && crate::preview_jpeg::settled_lossless(effective_scale)));
    #[cfg(target_os = "linux")]
    let encode_result = if is_interactive {
        encode_browser_preview(final_rgba_image, jpeg_quality)
    } else if browser_region {
        crate::preview_jpeg::encode_settled_like(final_rgba_image, 1.0, Some(true))
    } else if browser_full_zoom {
        crate::preview_jpeg::encode_settled_like(final_rgba_image, effective_scale, Some(false))
    } else {
        crate::preview_jpeg::encode_settled(final_rgba_image, effective_scale)
    };

    #[cfg(not(target_os = "linux"))]
    let encode_result = {
        let raw_bytes: &[u8] = final_rgba_image.as_raw();
        let rgba8_pixels: &[RGBA8] = raw_bytes.as_rgba();

        let img_ref = ImgRef::new(
            rgba8_pixels,
            final_rgba_image.width() as usize,
            final_rgba_image.height() as usize,
        );

        Encoder::new(Preset::BaselineFastest)
            .quality(jpeg_quality)
            .fast_color(true)
            .encode_imgref(img_ref)
    };

    match encode_result {
        Ok(jpeg_bytes) => {
            // The second window shows the whole frame (not a zoomed drag's
            // region nor the crop tool's uncropped one) as it is.
            #[cfg(target_os = "linux")]
            if pixel_roi.is_none()
                && !crop_edit
                && let Some(app) = app_handle
                && crate::second_window::takes_live_frames()
            {
                // On a display with another profile it gets the frame
                // converted into that one, encoded as the main one was (a
                // PNG, or a JPEG of the same quality).
                let own = (!crate::browser_colour::second_matches_main()).then(|| {
                    let converted = crate::browser_colour::second_frame(final_rgba_image);
                    if jpeg_bytes.starts_with(b"\x89PNG") {
                        crate::preview_jpeg::encode_settled_like_as_is(&converted, 1.0, Some(true))
                    } else if is_interactive {
                        crate::preview_jpeg::encode_rgbx_444_as_is(&converted, jpeg_quality)
                    } else {
                        // As the main encode chose (a full zoom: 100 % quality).
                        let quality = if browser_full_zoom {
                            crate::preview_jpeg::ONE_TO_ONE_QUALITY
                        } else {
                            crate::preview_jpeg::settled_quality(effective_scale)
                        };
                        crate::preview_jpeg::encode_rgbx_444_as_is(&converted, quality)
                    }
                });
                match own {
                    Some(Ok(bytes)) => crate::second_window::on_browser_frame(
                        app,
                        context,
                        &loaded_image.path,
                        &bytes,
                        final_rgba_image.dimensions(),
                        tool_view,
                    ),
                    Some(Err(error)) => log::warn!("Second window frame not encoded: {error}"),
                    None => crate::second_window::on_browser_frame(
                        app,
                        context,
                        &loaded_image.path,
                        &jpeg_bytes,
                        final_rgba_image.dimensions(),
                        tool_view,
                    ),
                }
            }
            // A settled region at 100 %: the second window develops its own
            // frames of the new recipe.
            #[cfg(target_os = "linux")]
            if browser_region
                && let Some(app) = app_handle
                && crate::second_window::is_open()
            {
                crate::second_window::on_region(app, context, &loaded_image.path, tool_view);
            }
            if is_interactive || browser_region {
                let (roi_w, roi_h) = final_rgba_image.dimensions();
                let (rx, ry) = if let Some(r) = pixel_roi {
                    (r.x, r.y)
                } else {
                    (0, 0)
                };

                let mut response = Vec::with_capacity(35 + jpeg_bytes.len());
                if browser_region {
                    response.extend_from_slice(BROWSER_REGION_MAGIC);
                }
                response.extend_from_slice(&rx.to_le_bytes());
                response.extend_from_slice(&ry.to_le_bytes());
                response.extend_from_slice(&roi_w.to_le_bytes());
                response.extend_from_slice(&roi_h.to_le_bytes());
                response.extend_from_slice(&preview_width.to_le_bytes());
                response.extend_from_slice(&preview_height.to_le_bytes());
                response.extend_from_slice(&jpeg_bytes);

                log::info!(
                    "[process_preview_job] {} ROI {}x{} encode in {:.2?}, {} bytes, total {:.2?}",
                    if browser_region {
                        "settled png"
                    } else {
                        "interactive"
                    },
                    roi_w,
                    roi_h,
                    step_start.elapsed(),
                    jpeg_bytes.len(),
                    fn_start.elapsed()
                );
                Ok(response)
            } else {
                let (width, height) = final_rgba_image.dimensions();
                #[cfg(target_os = "linux")]
                let format = if lossless {
                    "png".to_string()
                } else {
                    format!("q={jpeg_quality}")
                };
                #[cfg(not(target_os = "linux"))]
                let format = format!("q={jpeg_quality}");
                log::info!(
                    "[process_preview_job] full {}x{} {} encode in {:.2?}, {} bytes, total {:.2?}",
                    width,
                    height,
                    format,
                    step_start.elapsed(),
                    jpeg_bytes.len(),
                    fn_start.elapsed()
                );
                Ok(jpeg_bytes)
            }
        }
        Err(e) => Err(format!("Failed to encode preview: {}", e).into()),
    }
}

/// What a preview job's render is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FramePass {
    /// The frame the request asked for.
    Requested,
    /// A held preview's first pass: its visible region only
    /// (`PreviewJob::region_first`).
    RegionFirst,
    /// Linux, after a settled region frame at 100 % went out: the whole
    /// frame rendered once more for its analytics only (not encoded or
    /// sent; [`analytics_pass_of`]).
    AnalyticsOnly,
    /// Linux's drag-draft warm-up: nobody sees the frame
    /// (`warm_draft_source`), so it writes none of what a shown frame does
    /// (`color_noise_view::ColorNoiseView::render_unseen`, which also
    /// covers the frame's own render).
    DraftWarmup,
}

/// Leads a Linux settled region frame's reply (then the drag frames' six
/// little-endian dimensions and a PNG; `src/utils/interactivePreview.ts`).
const BROWSER_REGION_MAGIC: &[u8; 11] = b"REGION_____";

/// Whether a Linux settled frame at 100 % and closer covers the visible
/// region only (lossless) instead of the whole photograph. At 100 % the q99
/// JPEG of the whole photograph moved fine chroma out of the ±15 % bar in
/// 45 of 80 cells against the export; the lossless region frame left 11/80,
/// the same cells as the export's own 8-bit rounding, while a lossless whole
/// 24 MP frame costs ~28 MB and ~200 ms to decode (docs/benchmark-results/
/// vpr1-linux-region-frames-2026-11-19/REPORT.md). Also while the second
/// window is open: it develops its own lossless frames then
/// (second_window.rs `on_region`); showing the main window's whole
/// JPEG there kept 45/80 cells out in both windows and settled in ~800 ms
/// (docs/benchmark-results/swc2-second-window-regions-2026-11-20/REPORT.md).
#[cfg(any(target_os = "linux", test))]
fn browser_region_frame(
    interactive: bool,
    full_zoom: bool,
    crop_edit: bool,
    has_roi: bool,
) -> bool {
    !interactive && full_zoom && !crop_edit && has_roi
}

/// A drag's frame computes Glow's and Halation's terms once per block of
/// pixels, as Lightroom's and Capture One's drag frames are coarser
/// (G76/GRN3); the settled frame (and the scopes' release input) computes
/// them per pixel. The Full Resolution live quality renders every pixel
/// exactly while dragging. Film grain likewise (4 x 4 blocks below a short
/// side of 1080 px, G76/GRN6), but in a drag of a grain control
/// (`grain_drag`, from the press on), which shows the grain being set as it
/// settles: every pixel's grain, as the settled frame.
fn drag_effects(
    is_interactive: bool,
    live_quality: &str,
    grain_drag: bool,
) -> rawtonic_engine::image_processing::DragEffects {
    let coarser_drag = is_interactive && live_quality != "full";
    rawtonic_engine::image_processing::DragEffects {
        half_terms: coarser_drag,
        half_grain: coarser_drag && !grain_drag,
    }
}

/// A drag asking for fewer pixels than the cached base has (with grain,
/// drags of other controls render at the size without grain,
/// `dragTargetResolution` in src/utils/previews.ts) renders that base
/// reduced by this divisor, as the interactive input of a coarser live
/// quality: the base is built again neither for the drag nor after it.
fn reduced_drag_divisor(is_interactive: bool, base_dim: u32, preview_dim: u32) -> Option<f32> {
    (is_interactive && preview_dim > 0 && preview_dim < base_dim)
        .then(|| base_dim as f32 / preview_dim as f32)
}

#[cfg(any(target_os = "linux", test))]
fn browser_interactive_divisor(preview_dim: u32, quality: &str, divisor: f32) -> f32 {
    // A zoomed or HiDPI frame can otherwise encode millions of pixels on
    // every pointer move. Refine at the requested resolution on release;
    // the explicit Full quality mode still renders every pixel while dragging.
    let limit = match quality {
        "full" => return divisor,
        "performance" => 1024.0,
        _ => 1536.0,
    };
    divisor.max(preview_dim as f32 / limit)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn encode_browser_preview(
    image: &image::RgbaImage,
    quality: u8,
) -> Result<Vec<u8>, String> {
    crate::preview_jpeg::encode_rgbx_444(image, quality)
}

/// Threads of a drag's scope updates (`start_analytics_worker`): a drag
/// frame's histogram and one scope took 5–23 ms on two (Ryzen 5 3600X),
/// well inside the ~100 ms between updates.
const DRAG_SCOPE_THREADS: usize = 2;

/// A drag frame's waveform, parade or vectorscope samples every this many
/// rows (each sampled value weighs as many; the clipped ends still count
/// from every row, `scopes::scope_counts_of_rows`): less work beside the
/// drag's next frames. With a scope open, the Radeon 680M's input -> preview p95 rose
/// +1.2…+2.9 ms (the invoke's own round trip +2.8…+4.3 ms) while a scope
/// update took up to 20 ms on its threads (notes:
/// benchmark-results/scp4-2026-11-20).
/// A settled frame's scopes count every row.
const DRAG_SCOPE_ROW_STEP: usize = 2;

/// Puts a drag-scope thread below the editor's threads, so a busy scope
/// waits for the drag's frame rather than the frame for the scope, as the
/// export threads (`below_editor_priority`; on Windows it was left at
/// normal before). The Mac met the scope budget without it (G23, SCP2).
fn lower_drag_scope_priority() {
    crate::export_processing::below_editor_priority();
}

/// Rows a scope update counts: every one once the frame has settled.
fn drag_scope_row_step(interactive: bool) -> usize {
    if interactive { DRAG_SCOPE_ROW_STEP } else { 1 }
}

pub(crate) fn start_analytics_worker(app_handle: tauri::AppHandle) {
    let state = app_handle.state::<AppState>();
    let worker_app = app_handle.clone();
    let mut order = crate::scope_analytics::AnalyticsOrder::default();
    let mut layer_weights = crate::scope_view::LayerWeights::default();
    // A drag's scopes (about ten a second) on a few threads below the
    // editor's priority: on every core they took what the drag's next frames
    // need (shared caches, memory bandwidth, the webview's thread): with
    // the base64 RGBA scope images, input -> preview rose 2–5 ms at p50 on
    // a 6-core PC (notes: parity-gaps/G23-analysis.md, WFT). A settled
    // frame's scopes keep every core, so they follow a release at once.
    let drag_pool = rayon::ThreadPoolBuilder::new()
        .num_threads(DRAG_SCOPE_THREADS)
        .thread_name(|i| format!("drag-scopes-{i}"))
        .start_handler(|_| lower_drag_scope_priority())
        .build()
        .ok();
    let sender = gpu_processing::start_latest_job_worker(move |job: AnalyticsJob| {
        if !order.admits(job.generation) {
            return;
        }
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("analytics_compute");
        let preview = &worker_app.state::<AppState>().preview;
        // The scopes of the layer the webview limits them to count its
        // pixels as much as its mask covers them (and its clipping marks);
        // without its mask at the frame's size, the whole photo.
        let compute = |options: &crate::scope_view::ScopeOptions,
                       layer_weights: &mut crate::scope_view::LayerWeights| {
            let reduced = job.image.counts.as_ref().filter(|(_, counts)| {
                options.mask_layer.is_none()
                    && (counts.vectorscope.is_empty() || options.view().zoom() == 1)
            });
            let image = if reduced.is_none() {
                match job.image.pixels() {
                    Ok(image) => Some(image.as_ref()),
                    Err(error) => {
                        log::warn!("Scope frame readback failed: {error}");
                        return None;
                    }
                }
            } else {
                None
            };
            let weights = image.and_then(|image| {
                layer_weights.of(&job.layer_masks, options.mask_layer.as_deref(), image)
            });
            let weights = weights.as_deref();
            // A mask over the whole frame keeps every mark (with a zoomed
            // drag's block extremes, `also_clipped`). A partial mask reads
            // the marks of the frame's pixels it covers, and during a zoomed
            // drag the block extremes found under that layer's mask
            // (`also_clipped_layers`, scope_analytics.rs), so a clipped
            // detail smaller than a block still lights its triangle.
            let clipped = match weights {
                Some(w) if !w.full() => {
                    let extremes = job
                        .also_clipped_layers
                        .iter()
                        .find(|(id, _)| Some(id.as_str()) == options.mask_layer.as_deref())
                        .map(|(_, marks)| *marks)
                        .unwrap_or_default();
                    image
                        .and_then(|image| scopes::clipped_within(image, w))
                        .unwrap_or(job.clipped)
                        .union(extremes)
                }
                _ => job.clipped,
            };
            let histogram = if let Some((counts, _)) = reduced {
                Some(scopes::histogram_from_counts(counts, clipped))
            } else {
                scopes::calculate_histogram_within(
                    image?,
                    scopes::ScopeSpace::of(job.space),
                    clipped,
                    weights,
                )
                .ok()
            };
            let (waveform, ref_revision) = if job.compute_waveform {
                let reference = crate::scope_view::current_reference_counts(
                    preview,
                    job.space,
                    job.proof_space,
                    job.proof_warning,
                    options.view(),
                );
                if let Some(rerender) = reference.rerender {
                    crate::scope_view::spawn_reference_rerender(&worker_app, rerender);
                }
                let waveform = if let Some((_, counts)) = reduced {
                    scopes::waveform_from_counts(
                        counts,
                        job.space,
                        options.view(),
                        reference.counts.as_deref(),
                        job.image.pixel_count(),
                    )
                } else {
                    scopes::calculate_waveform_with_reference(
                        image?,
                        job.space,
                        job.active_waveform_channel.as_deref(),
                        drag_scope_row_step(job.interactive),
                        options.view(),
                        weights,
                        reference.counts.as_deref(),
                    )
                }
                .ok();
                (waveform, reference.revision)
            } else {
                (None, 0)
            };
            let layer = weights.and(options.mask_layer.clone());
            Some((histogram, waveform, layer, ref_revision))
        };
        // Counted again when the options or pinned reference changed meanwhile:
        // their own recount of the frame kept before this one is dropped as
        // older, so this frame must carry the new ones.
        let mut options = crate::scope_view::current_options(preview);
        let (histogram_data, waveform_data, layer) = loop {
            let Some((histogram, waveform, layer, ref_revision)) = (match &drag_pool {
                Some(pool) if job.interactive => {
                    pool.install(|| compute(&options, &mut layer_weights))
                }
                _ => compute(&options, &mut layer_weights),
            }) else {
                return;
            };
            // The frame stays for the samples and for counting again at
            // another view (scope_view.rs); kept only now, as its scopes go
            // out, so a sample does not read a frame whose scopes are not
            // yet shown, and only if the options did not change meanwhile.
            match crate::scope_view::keep_if_options_are(preview, &job, &options, ref_revision) {
                Ok(()) => break (histogram, waveform, layer),
                Err(now) => options = now,
            }
        };
        if histogram_data.is_some() || waveform_data.is_some() {
            // The scope images go by URL, not inside the event (scope_images).
            let _ = worker_app.emit(
                "analytics-update",
                crate::scope_images::update(
                    &job.path,
                    job.generation,
                    crate::scope_images::Layers {
                        counted: layer.as_deref(),
                        asked: options.mask_layer.as_deref(),
                    },
                    histogram_data,
                    waveform_data,
                ),
            );
        }
    });
    *state.preview.analytics_worker_tx.lock().unwrap() = Some(sender);
}

/// Webview requests may arrive out of order. Native Fit corrections
/// (color_noise_view) instead retain the generation of the frame that
/// requested them. A correction can pass its last check while the worker
/// is already preparing a zoom. It must neither interrupt that render
/// after its region pass nor replace the whole frame afterwards.
#[derive(Clone, Copy, Default)]
struct PreviewOrder {
    sequence: Option<u64>,
    generation: usize,
}

impl PreviewOrder {
    fn stale(self, job: &PreviewJob) -> bool {
        if job.sequence.is_none() {
            job.generation < self.generation
        } else {
            crate::state::preview::preview_job_is_stale(job.sequence, self.sequence)
        }
    }

    fn started(&mut self, job: &PreviewJob) {
        self.sequence = job.sequence.or(self.sequence);
        self.generation = job.generation;
    }
}

pub(crate) fn start_preview_worker(app_handle: tauri::AppHandle) {
    // Named for thread lists and profiles.
    let spawned = rawtonic_runtime::render_thread("preview-worker").spawn(move || {
        let jobs = &app_handle.state::<AppState>().inner().preview.preview_jobs;
        let mut newest = PreviewOrder::default();
        let mut waiting: Option<PreviewJob> = None;
        let mut live = crate::preview_slot::LiveCells::default();
        let live_step = || crate::multi_view::live_step(&app_handle);
        loop {
            // A request arriving meanwhile has already replaced (and
            // rejected) the one waiting: the job taken is the newest received.
            let job = match waiting.take() {
                Some(job) => job,
                None => live.next_job(jobs, crate::multi_view::live_pending, &live_step),
            };
            // Dropping the responder rejects the superseded invoke.
            if newest.stale(&job) {
                #[cfg(feature = "performance-profiling")]
                log::info!(
                    "[PERF] {}",
                    serde_json::json!({ "stage": "preview_job_stale" })
                );
                continue;
            }
            newest.started(&job);
            rawtonic_rawdecode::gpu_submit::develops_perspective_drag(
                job.is_interactive && job.crop_edit,
            );
            // Of the frame before: never drawn beside another one.
            *app_handle
                .state::<DevelopSession>()
                .region_margin
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;

            let state = app_handle.state::<AppState>();
            let develop = app_handle.state::<DevelopSession>();
            let warm = draft_warmup_of(&job);
            let analytics_pass = analytics_pass_of(
                &job,
                state.source.load_image_generation.load(Ordering::SeqCst),
            );
            let interactive = job.is_interactive;
            let region_first = region_first_pass(&app_handle, &job);
            let responder = job.responder;
            let frame = crate::multi_view_prefetch::PreviewFrame::start(job.is_interactive);
            // A settled frame of the full decode holds what it may add in the
            // memory budget while it runs (G74/BRK2: a Subject click's new
            // layer frame, +1.9 GB for 51 MP on a 14 GB laptop).
            let mut visible = (!interactive)
                .then(|| {
                    state
                        .source
                        .original_image
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .map(|loaded| {
                            u64::from(loaded.image.width()) * u64::from(loaded.image.height())
                        })
                })
                .flatten()
                .map(crate::memory_broker::hold_visible_frame);
            crate::proxy_worker::note_preview(job.is_interactive);
            // Profiling builds: the memory at a settled frame's start and end
            // (G74/BRK1 harness: what a click's new layer frame adds).
            #[cfg(feature = "performance-profiling")]
            let _memory = (!interactive).then(|| {
                crate::memory_broker::Stage::new(format!("preview job {:?}", job.sequence))
            });
            #[cfg(feature = "performance-profiling")]
            let (job_start_epoch, job_interactive, job_sequence, job_full_source) = (
                crate::performance::epoch_ms(),
                job.is_interactive,
                job.sequence,
                // Rendered from the full decode (else a proxy or draft).
                state
                    .source
                    .original_image
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some(),
            );
            #[cfg(feature = "performance-profiling")]
            if let Some(delay) = crate::preview_slot::debug_render_delay() {
                std::thread::sleep(delay);
            }
            // A newer request (one the worker will render, not a late older
            // one) replaces this frame while it waits for its graphics: the
            // first Halation frame on a cold Radeon 680M waited ~53 s, and
            // turning it off again or another photo showed only afterwards
            // (G76/SUPS).
            // A final frame zoomed in: its visible region first (27 of the
            // whole 3840 px frame's 277 ms GPU time at 100 % on a Radeon
            // 680M, notes: benchmark-results/mwd1-2026-11-25), then the
            // whole frame, unless a newer request waits by then.
            // One baseline for both passes: a load begun during the region
            // pass supersedes the whole frame too.
            let newer = Arc::new(newer_request_waits(&app_handle, newest));
            let turns = gpu_processing::PreviewJobTurns::default();
            if region_first {
                let check = Arc::clone(&newer);
                let region = gpu_processing::supersedable(
                    move || check(),
                    || {
                        turns.run(|| {
                            process_editor_preview_job(
                                &app_handle,
                                app_handle.state::<AppState>(),
                                app_handle.state::<DevelopSession>(),
                                job.adjustments.clone(),
                                false,
                                false,
                                job.target_resolution,
                                job.roi,
                                false,
                                false,
                                None,
                                job.mask_overlay.as_ref(),
                                false,
                                job.browser_full_zoom,
                                job.generation,
                                FramePass::RegionFirst,
                                None,
                            )
                        })
                    },
                );
                // Edit all selected: the other cells' live frames go before
                // the whole frame beneath the visible region, but never wait
                // for a shader there (a pan reveals that frame, and a pan
                // asks for no new one): such a cell gives way at once and
                // follows after the whole frame (`multi_view::defer_live_cell`).
                if region.is_ok() {
                    gpu_processing::supersedable(
                        || true,
                        || {
                            crate::preview_slot::LiveCells::before_whole_frame(
                                || newer(),
                                crate::multi_view::live_pending,
                                &live_step,
                            )
                        },
                    );
                }
            }
            // A newer request (the release of a held before) waiting after
            // the region pass takes the worker before this whole frame.
            let result = if region_first && newer() {
                Err(CommandError::cancelled(
                    "Superseded after the visible region".to_string(),
                ))
            } else {
                gpu_processing::supersedable(
                    move || newer(),
                    || {
                        turns.run(|| {
                            process_editor_preview_job(
                                &app_handle,
                                state,
                                develop,
                                job.adjustments,
                                job.is_interactive,
                                job.grain_drag,
                                job.target_resolution,
                                job.roi,
                                job.request_analytics,
                                job.compute_waveform,
                                job.active_waveform_channel.as_deref(),
                                job.mask_overlay.as_ref(),
                                job.crop_edit,
                                job.browser_full_zoom,
                                job.generation,
                                FramePass::Requested,
                                job.visible_roi,
                            )
                        })
                    },
                )
            };
            #[cfg(feature = "performance-profiling")]
            log::info!(
                "[PERF] {}",
                serde_json::json!({
                    "stage": "preview_job", "start_epoch_ms": job_start_epoch,
                    "end_epoch_ms": crate::performance::epoch_ms(), "interactive": job_interactive,
                    "sequence": job_sequence, "full_source": job_full_source,
                    "ok": result.is_ok()
                })
            );
            match &result {
                Err(e) if e.code == ErrorCode::Cancelled => {
                    log::info!("Preview frame skipped: {}", e.message);
                }
                Err(e) => log::error!("Preview worker error: {}", e),
                Ok(_) => {}
            }
            let rendered = result.is_ok();
            if rendered && let Some(visible) = visible.as_mut() {
                visible.rendered();
            }
            let region_sent = result
                .as_ref()
                .is_ok_and(|bytes| bytes.starts_with(BROWSER_REGION_MAGIC));
            let _ = responder.send(result);
            // A drag keeps one frame on the GPU: the request taken next is
            // the newest once that frame is done, never one queued behind it.
            // Not a control that makes a new base for every frame (geometry,
            // retouching): the CPU works on the next one meanwhile, and the
            // wait cost a sixth of its frames (BIGDRAG1).
            let preview = &app_handle.state::<AppState>().inner().preview;
            if interactive
                && preview.drag_keeps_base.load(Ordering::Relaxed)
                && let Some(frames) = preview.frame_completions.get()
            {
                frames.wait_until_finished();
            }
            drop(frame);
            if rendered && !interactive {
                let newer = Arc::new(newer_request_waits(&app_handle, newest));
                let check = Arc::clone(&newer);
                // The sharp picture is on screen: nobody waits for a shader
                // compile of the margin.
                gpu_processing::asked_for(false, || {
                    gpu_processing::supersedable(
                        move || check(),
                        || draw_region_margin(&app_handle, &*newer),
                    );
                });
            }
            if let Some(pass) = analytics_pass.filter(|_| region_sent) {
                // Once the worker stays idle a moment: a change following
                // right after (values typed or stepped one after another, the
                // next drag) goes first, and its own frame asks for a pass.
                // Started, the pass gives way to a newer request only while
                // it waits for a shader (`supersedable`).
                // A late request older than this frame is dropped (as the
                // loop would), and the pass stays.
                match jobs.take_timeout(ANALYTICS_PASS_IDLE) {
                    Some(next) if !newest.stale(&next) => {
                        waiting = Some(next);
                        continue;
                    }
                    _ => run_analytics_pass(&app_handle, pass, newest),
                }
            }
            if let Some(warm) = warm.filter(|_| rendered && !crate::multi_view::live_pending()) {
                // A request within the pause goes first; the warm-up waits
                // for the next final frame then.
                match jobs.take_timeout(DRAFT_WARMUP_IDLE) {
                    Some(next) => {
                        waiting = Some(next);
                        continue;
                    }
                    // The colour noise correction below follows it.
                    None => warm_draft_source(&app_handle, warm),
                }
            }
            // A final frame shown without its full-resolution colour noise
            // correction: built once the worker stays idle, then shown.
            if rendered
                && !interactive
                && !crate::multi_view::live_pending()
                && let Some(next) = crate::color_noise_view::after_final_frame(&app_handle, jobs)
            {
                waiting = Some(next);
                continue;
            }
            waiting = live.after_frame(
                jobs,
                interactive,
                crate::multi_view::live_pending,
                &live_step,
            );
        }
    });
    if let Err(e) = spawned {
        log::error!("Failed to start the preview worker: {}", e);
    }
}

/// Whether the frame the preview worker renders now is replaced: a request
/// waits that the worker will render after it (`newest`: the newest
/// frame it started, this frame's included; a late older one it drops
/// does not count, so the waiting frame never gives way to nothing), or
/// another photo started loading since (`load_image_generation`): a step to
/// the next photo sends its frame only once its decode is in, and until
/// then the frame of the photo left behind kept waiting for the planned
/// variant, 27 s on a cold Radeon 680M (G76/WSUPS run B).
fn newer_request_waits(
    app_handle: &tauri::AppHandle,
    newest: PreviewOrder,
) -> impl Fn() -> bool + 'static {
    let app_handle = app_handle.clone();
    let loads = Arc::clone(&app_handle.state::<AppState>().source.load_image_generation);
    let load = loads.load(Ordering::SeqCst);
    move || {
        loads.load(Ordering::SeqCst) != load
            || app_handle
                .state::<AppState>()
                .preview
                .preview_jobs
                .waiting_one(|job| !newest.stale(job))
    }
}

/// A settled Linux frame at 100 %'s request, kept to render the whole frame
/// for its analytics once its region frame went out ([`FramePass::AnalyticsOnly`]).
struct AnalyticsPass {
    adjustments: serde_json::Value,
    target_resolution: Option<u32>,
    roi: Option<(f32, f32, f32, f32)>,
    compute_waveform: bool,
    active_waveform_channel: Option<String>,
    mask_overlay: Option<crate::app_state::MaskOverlayRequest>,
    generation: usize,
    /// The photograph load the frame was rendered for: another photo loading
    /// since drops the pass.
    load_generation: usize,
}

/// The analytics pass of a settled frame that may go out as a Linux region
/// frame: the histogram, scopes and clipping marks then come from the whole
/// frame at full resolution, as before region frames, rather than from the
/// drag's sampled scope render (`scope_analytics`, a 512 px average and
/// block extremes). It also re-warms the masks' source as a whole frame does.
fn analytics_pass_of(job: &PreviewJob, load_generation: usize) -> Option<AnalyticsPass> {
    (cfg!(target_os = "linux")
        && job.request_analytics
        && job.browser_full_zoom
        && !job.is_interactive
        && !job.crop_edit
        && job.roi.is_some())
    .then(|| AnalyticsPass {
        adjustments: job.adjustments.clone(),
        target_resolution: job.target_resolution,
        roi: job.roi,
        compute_waveform: job.compute_waveform,
        active_waveform_channel: job.active_waveform_channel.clone(),
        mask_overlay: job.mask_overlay.clone(),
        generation: job.generation,
        load_generation,
    })
}

/// Renders `pass` unless a newer request waits (once started, it gives way
/// to one only while it waits for a shader).
fn run_analytics_pass(app_handle: &tauri::AppHandle, pass: AnalyticsPass, newest: PreviewOrder) {
    let loads = Arc::clone(&app_handle.state::<AppState>().source.load_image_generation);
    let load = pass.load_generation;
    let newer = newer_request_waits(app_handle, newest);
    let superseded = move || loads.load(Ordering::SeqCst) != load || newer();
    if superseded() {
        return;
    }
    let started = std::time::Instant::now();
    let result = gpu_processing::supersedable(superseded, || {
        process_editor_preview_job(
            app_handle,
            app_handle.state::<AppState>(),
            app_handle.state::<DevelopSession>(),
            pass.adjustments,
            false,
            false,
            pass.target_resolution,
            pass.roi,
            true,
            pass.compute_waveform,
            pass.active_waveform_channel.as_deref(),
            pass.mask_overlay.as_ref(),
            false,
            true,
            pass.generation,
            FramePass::AnalyticsOnly,
            None,
        )
    });
    match &result {
        Err(e) if e.code == ErrorCode::Cancelled => {}
        Err(e) => log::warn!("Analytics of the 100 % frame failed: {}", e),
        Ok(_) => {}
    }
    log::info!(
        "[process_preview_job] analytics pass {} in {:.2?}",
        if result.is_ok() { "done" } else { "skipped" },
        started.elapsed()
    );
}

/// Quiet time after a Linux region frame at 100 % before the whole frame is
/// rendered for its analytics ([`run_analytics_pass`]).
const ANALYTICS_PASS_IDLE: std::time::Duration = std::time::Duration::from_millis(150);

/// A fit view's final frame, to render once more as a drag draft.
struct DraftWarmup {
    adjustments: serde_json::Value,
    target_resolution: Option<u32>,
    generation: usize,
}

/// Quiet time after a final frame before the drag-draft source is prepared.
const DRAFT_WARMUP_IDLE: std::time::Duration = std::time::Duration::from_millis(300);

/// Linux (browser drafts): a drag's first draft built its smaller source —
/// downscale, upload and chroma pyramid, 64–90 ms on the Linux PC — so the
/// first move after opening a photograph lagged. Once a fit view's final
/// frame is done and the worker stays idle, a discarded draft render builds
/// that source ahead (the final one stays as the GPU cache's spare). Only
/// while none is prepared, so drags and their release frames do not repeat
/// it (notes: parity-gaps/G55-performance.md).
fn draft_warmup_of(job: &PreviewJob) -> Option<DraftWarmup> {
    (cfg!(target_os = "linux")
        && !job.is_interactive
        && job.roi.is_none()
        && job.mask_overlay.is_none()
        && !job.crop_edit)
        .then(|| DraftWarmup {
            adjustments: job.adjustments.clone(),
            target_resolution: job.target_resolution,
            generation: job.generation,
        })
}

/// Whether `job` renders its visible region first (`PreviewJob::region_first`):
/// a final frame zoomed in, on the native display (the browser renderer
/// shows each reply as the whole frame).
fn region_first_pass(app_handle: &tauri::AppHandle, job: &PreviewJob) -> bool {
    region_first_eligible(job) && native_display(app_handle)
}

fn region_first_eligible(job: &PreviewJob) -> bool {
    // At actual pixels the requested frame itself is the region. A second
    // full-size pass would allocate the entire photo for panning.
    job.region_first
        && !job.browser_full_zoom
        && !job.is_interactive
        && job.roi.is_some()
        && !job.crop_edit
}

#[cfg(not(target_os = "linux"))]
fn native_display(app_handle: &tauri::AppHandle) -> bool {
    crate::state::settings::current(app_handle)
        .use_wgpu_renderer
        .unwrap_or(true)
}

#[cfg(target_os = "linux")]
fn native_display(_app_handle: &tauri::AppHandle) -> bool {
    false
}

fn warm_draft_source(app_handle: &tauri::AppHandle, warm: DraftWarmup) {
    let prepared = app_handle
        .state::<DevelopSession>()
        .cached_preview
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_none_or(|cached| cached.small_image.is_some());
    if prepared {
        return;
    }
    let started = std::time::Instant::now();
    let develop = app_handle.state::<DevelopSession>();
    // Not shown: the frame renders on a thread that ends as one nobody sees
    // (`ColorNoiseView::render_unseen`) — the worker's polled closure runs
    // there too — so it never writes the base the Levels pickers sample, and
    // a pick during the warm-up reads the final frame's, before and after it
    // (G08: the marker was put back only after a pick had seen it).
    let result = develop.color_noise_view.render_unseen(|| {
        let state = app_handle.state::<AppState>();
        let develop = app_handle.state::<DevelopSession>();
        let newer = newer_request_waits(app_handle, PreviewOrder::default());
        // Nor does anyone wait for a shader compile of it.
        gpu_processing::asked_for(false, || {
            gpu_processing::supersedable(newer, || {
                process_editor_preview_job(
                    app_handle,
                    state,
                    develop,
                    warm.adjustments,
                    true,
                    false,
                    warm.target_resolution,
                    None,
                    false,
                    false,
                    None,
                    None,
                    false,
                    false,
                    warm.generation,
                    FramePass::DraftWarmup,
                    None,
                )
            })
        })
    });
    match result {
        Ok(_) => log::info!("Drag draft source prepared in {:.1?}", started.elapsed()),
        Err(e) if e.code == ErrorCode::Cancelled => {
            log::info!("Preparing the drag draft source gave way: {}", e.message);
        }
        Err(e) => log::warn!("Preparing the drag draft source failed: {}", e),
    }
}

/// What `activate_photo` put on screen.
#[derive(serde::Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Activation {
    /// Nothing (not a RAW, the viewer not at fit, no proxy or thumbnail).
    None,
    /// A frame developed from the photograph's preview proxy is on its way.
    Developed,
    /// Its cached thumbnail, until its first developed frame (a preview).
    Still,
}

/// Shows the photograph at `path` at once, natively (Capture One swaps its
/// preview files the same way): its preview proxy (in memory or on disk) is
/// developed with its recipe (`adjustments` from the editor's cache, else
/// the stored one, else the defaults) and presented in the fit placement,
/// before the webview has updated its state. The editor then loads the
/// photograph as usual and renders the same frame again. Without a proxy
/// (never opened, previews not built) its cached thumbnail is shown instead
/// (`show_still`), so a step never keeps the previous photograph on screen
/// while the RAW decodes. Returns what was put on screen.
#[tauri::command]
pub(crate) async fn activate_photo(
    path: String,
    adjustments: Option<serde_json::Value>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<Activation, String> {
    let develop = tauri::Manager::state::<DevelopSession>(&app_handle);
    #[cfg(feature = "performance-profiling")]
    let received = crate::performance::epoch_ms();
    let (source_path, sidecar_path) = parse_virtual_path(&path);
    if !formats::is_raw_file(&source_path) {
        return Ok(Activation::None);
    }
    let Some(viewport) = app_handle
        .state::<crate::state::gpu::GpuState>()
        .context_lock()
        .as_ref()
        .and_then(|c| {
            let display = c.display.lock().unwrap_or_else(|e| e.into_inner());
            let display = display.as_ref()?;
            // Multi view: the next primary is shown in its own cell.
            match display.multi_view().cell(&path) {
                Some(cell) => Some(cell.area),
                None => display.viewport,
            }
        })
    else {
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({ "stage": "activate_photo_skipped", "reason": "no viewport" })
        );
        return Ok(Activation::None);
    };
    // Only previews that stand for the recipe's decode variant and frame
    // stand in.
    let proxy_recipe = adjustments
        .clone()
        .filter(|a| a.is_object())
        .unwrap_or_else(|| crate::exif_processing::load_sidecar(&sidecar_path).adjustments);
    let wanted = crate::image_loader::decode_variant(&proxy_recipe, &source_path.to_string_lossy());
    if !crate::preview_proxy::may_stand_for_variant(&source_path, wanted) {
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({ "stage": "activate_photo_skipped", "reason": "other decode variant" })
        );
        return Ok(Activation::None);
    }
    crate::image_loader::open_source(&state.source, &develop, &path);
    release_still_for(
        &app_handle.state::<crate::state::gpu::GpuState>(),
        &state.source.current_source,
    );
    // Its decode kept ahead: developed from it at once (not its proxy).
    if let Some(shown) =
        develop_kept_decode(&app_handle, &path, wanted, viewport, adjustments.clone()).await
    {
        return Ok(shown);
    }
    let remembered = state
        .source
        .proxy_memory
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&path, wanted);
    let proxy = match remembered {
        Some(proxy) => proxy,
        None => {
            let settings = crate::state::settings::current(&app_handle);
            let read_source = source_path.clone();
            let never_edited = crate::embedded_still::never_edited(&proxy_recipe);
            let Some(proxy) = tokio::task::spawn_blocking(move || {
                crate::preview_proxy::read_kind(
                    &read_source,
                    crate::preview_proxy::ProxyKind::Standard,
                    &settings,
                    Some(&proxy_recipe),
                )
            })
            .await
            .map_err(|e| e.to_string())?
            else {
                #[cfg(feature = "performance-profiling")]
                log::info!(
                    "[PERF] {}",
                    serde_json::json!({ "stage": "activate_photo_skipped", "reason": "no proxy" })
                );
                return Ok(show_still(&app_handle, &path, viewport, never_edited).await);
            };
            state
                .source
                .proxy_memory
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remember(&path, proxy)
        }
    };
    // Asked for another photograph meanwhile.
    if *state
        .source
        .current_source
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        != path
    {
        return Ok(Activation::None);
    }
    let recipe = activation_recipe(adjustments, &source_path, &sidecar_path);
    // The preview job renders the proxy, not the previous photograph's decode.
    {
        let mut original = state
            .source
            .original_image
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if original.as_ref().is_some_and(|o| o.path != path) {
            *original = None;
        }
    }
    let full_size = (proxy.full_width, proxy.full_height);
    *state
        .source
        .proxy_image
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(proxy);
    submit_activation_frame(
        &state,
        &app_handle.state::<crate::state::gpu::GpuState>(),
        recipe,
        full_size,
        viewport,
        &path,
    );
    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({ "stage": "activate_photo", "received_epoch_ms": received,
            "queued_epoch_ms": crate::performance::epoch_ms() })
    );
    Ok(Activation::Developed)
}

/// The recipe a step renders the photograph's first frame with natively:
/// `adjustments` (the webview's, when it has them), else its sidecar's, with
/// the lens data and tool responses a never-edited RAW starts with (as its
/// export, `normalize`), so the frame is the one the editor's own request
/// renders next, not one that changes when it arrives.
fn activation_recipe(
    adjustments: Option<serde_json::Value>,
    source_path: &std::path::Path,
    sidecar_path: &std::path::Path,
) -> serde_json::Value {
    let mut recipe = adjustments
        .filter(|a| a.is_object())
        .unwrap_or_else(|| crate::exif_processing::load_sidecar(sidecar_path).adjustments);
    if recipe.is_null() {
        recipe = serde_json::json!({});
    }
    let _ = rawtonic_export::normalize::normalize(
        &mut recipe,
        &rawtonic_export::normalize::RecipeSource::file(source_path),
        rawtonic_export::normalize::Bitmaps::None,
        rawtonic_export::normalize::Defaults::Render,
    );
    recipe
}

/// Renders the first frame of the photograph just asked for from the
/// source `preview_source` gives (its kept decode or its preview proxy, of
/// full size `full_size`) with `recipe`, presented natively in the fit
/// placement of `viewport`.
fn submit_activation_frame(
    state: &AppState,
    gpu: &crate::state::gpu::GpuState,
    recipe: serde_json::Value,
    (full_width, full_height): (u32, u32),
    viewport: [f32; 4],
    path: &str,
) {
    // Shown size: the crop, else the photograph turned by its orientation.
    let crop: Option<image_processing::Crop> =
        serde_json::from_value(recipe[geometry::CROP.name()].clone()).ok();
    let steps = recipe[geometry::ORIENTATION_STEPS.name()]
        .as_u64()
        .unwrap_or(0);
    let (shown_w, shown_h) = match crop {
        Some(c) if c.width > 0.0 && c.height > 0.0 => (c.width as f32, c.height as f32),
        _ if steps % 2 == 1 => (full_height as f32, full_width as f32),
        _ => (full_width as f32, full_height as f32),
    };
    let rect = gpu_processing::fit_placement(viewport, shown_w, shown_h);
    if let Some(context) = gpu.context_lock().as_ref()
        && let Some(display) = context
            .display
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
    {
        display.pending_geometry = Some(gpu_processing::DisplayGeometry {
            rect,
            crop_rect: rect,
            crop_rotation: 0.0,
            crop_selection: None,
        });
        display.pending_for = Some(path.to_string());
    }
    let preview_dim = match state.preview.last_preview_dim.load(Ordering::Relaxed) {
        0 => None,
        dim => Some(dim),
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    state.preview.preview_jobs.submit(PreviewJob {
        generation: state
            .preview
            .preview_generation
            .fetch_add(1, Ordering::SeqCst)
            + 1,
        sequence: None,
        adjustments: recipe,
        is_interactive: false,
        grain_drag: false,
        browser_full_zoom: false,
        target_resolution: preview_dim,
        roi: None,
        request_analytics: false,
        compute_waveform: false,
        active_waveform_channel: None,
        mask_overlay: None,
        crop_edit: false,
        region_first: false,
        visible_roi: None,
        responder: tx,
    });
    // The job presents natively; its answer only matters for errors.
    tokio::spawn(async move {
        let _ = rx.await;
    });
}

/// Stepping onto a photograph whose decode the step prefetch keeps ahead
/// (`proxy_worker::kept_decode`): its camera JPEG at once when one was
/// prepared for it (a never-edited RAW), then its developed frame rendered
/// here from the decode, in the same placement, instead of after the
/// webview's load round trip and never a stored preview first (which the
/// decode's frame would replace a moment later). The still is the first
/// pixels; the developed frame replaces it. None when no decode is kept for
/// it or its recipe asks for AI Denoise (the kept decode has none).
async fn develop_kept_decode(
    app_handle: &tauri::AppHandle,
    path: &str,
    variant: crate::image_loader::DecodeVariant,
    viewport: [f32; 4],
    adjustments: Option<serde_json::Value>,
) -> Option<Activation> {
    let state = app_handle.state::<AppState>();
    let develop = app_handle.state::<DevelopSession>();
    let (source_path, sidecar_path) = parse_virtual_path(path);
    let source = source_path.to_string_lossy().to_string();
    let saved = adjustments
        .clone()
        .filter(|a| a.is_object())
        .unwrap_or_else(|| crate::exif_processing::load_sidecar(&sidecar_path).adjustments);
    if rawtonic_engine::image_loader::ai_denoise_amount(&saved) > 0.0 {
        return None;
    }
    let settings = crate::state::settings::current(app_handle);
    let key = crate::image_loader::decoded_cache_key(&source, None, variant);
    let now = crate::preview_proxy::current_key(&source_path, &settings, variant);
    let never_edited = crate::embedded_still::never_edited(&saved);
    let still = if crate::proxy_worker::keeps_decode_of(&key, &now) {
        never_edited && present_kept_still(app_handle, path, viewport)
    } else {
        // Its decode is being finished ahead: its camera JPEG at once, then
        // its developed frame when the decode is in (rather than a stored
        // preview's frame first, which that would replace a moment later).
        // An edited photograph, or one without a prepared camera JPEG,
        // shows its stored preview meanwhile instead.
        if !never_edited
            || !crate::proxy_worker::decoding_ahead(&key)
            || !present_kept_still(app_handle, path, viewport)
        {
            return None;
        }
        let waited = key.clone();
        let _ = tokio::task::spawn_blocking(move || {
            crate::proxy_worker::wait_under_way(&waited, UNDER_WAY_WAIT);
        })
        .await;
        if !crate::proxy_worker::keeps_decode_of(&key, &now) {
            // Not kept for it (its load took it, or it is not in yet): the
            // load's frame replaces the still.
            return Some(Activation::Still);
        }
        true
    };
    let Some(opened) = crate::image_loader::open_kept_decode(
        &state,
        &develop,
        &app_handle.state::<crate::state::merge::MergeState>(),
        path,
        variant,
        &settings,
    ) else {
        // Let go meanwhile, or another photograph was asked for: its load
        // decodes it; a still shown stays until that frame.
        return Some(if still {
            Activation::Still
        } else {
            Activation::None
        });
    };
    let recipe = activation_recipe(Some(saved), &source_path, &sidecar_path);
    submit_activation_frame(
        &state,
        &app_handle.state::<crate::state::gpu::GpuState>(),
        recipe,
        opened.size(),
        viewport,
        path,
    );
    let (app, opened_path) = (app_handle.clone(), path.to_string());
    tokio::task::spawn_blocking(move || {
        opened.remember(&app.state::<DevelopSession>(), &opened_path);
    });
    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({ "stage": "activate_photo_decode", "still": still,
            "queued_epoch_ms": crate::performance::epoch_ms() })
    );
    Some(if still {
        Activation::Still
    } else {
        Activation::Developed
    })
}

/// How long a step onto a photograph whose decode is being finished ahead
/// waits for it, its camera JPEG on screen meanwhile (a 36-46 MP decode
/// takes 0.26-0.5 s on an M5 Pro; one under way at the step was mostly
/// within 0.1-0.2 s of its end at 0.6 s per photograph).
const UNDER_WAY_WAIT: std::time::Duration = std::time::Duration::from_millis(400);

/// The camera JPEG prepared for `path` at the size shown
/// (`embedded_still::kept`), presented natively in the fit placement of
/// `viewport`; whether it was. Never waits for a decode of it.
fn present_kept_still(app_handle: &tauri::AppHandle, path: &str, viewport: [f32; 4]) -> bool {
    let Some(context) = app_handle.state::<crate::state::gpu::GpuState>().context() else {
        return false;
    };
    let (source, _) = parse_virtual_path(path);
    let view = (viewport[2].max(1.0) as u32, viewport[3].max(1.0) as u32);
    crate::embedded_still::kept(&source, view, context.display_space).is_some_and(|still| {
        present_still_of(
            app_handle, &context, path, viewport, &still, "embedded", false,
        )
    })
}

/// A real image of the photograph presented natively in the fit placement
/// of `viewport` until its first developed frame: instead of the previous
/// photograph at once, then refined in the same place. A never-edited RAW
/// (`never_edited`) shows its camera's embedded JPEG at the size shown
/// (`embedded_still`): at once when it was prepared ahead, else after its
/// cached medium thumbnail (the same camera JPEG, smaller), which it then
/// replaces in the same placement; an edited one, and a RAW without an
/// embedded JPEG, its cached thumbnail (developed with its stored recipe,
/// already turned and cropped as it is shown). Nothing when there is
/// neither, another photograph was asked for meanwhile, or a developed
/// frame of it is already shown.
async fn show_still(
    app_handle: &tauri::AppHandle,
    path: &str,
    viewport: [f32; 4],
    never_edited: bool,
) -> Activation {
    let Some(context) = app_handle.state::<crate::state::gpu::GpuState>().context() else {
        return Activation::None;
    };
    let (source, _) = parse_virtual_path(path);
    let view = (viewport[2].max(1.0) as u32, viewport[3].max(1.0) as u32);
    let space = context.display_space;
    let embedded = never_edited
        .then(|| crate::embedded_still::kept(&source, view, space))
        .flatten();
    if let Some(still) = embedded {
        return match present_still_of(
            app_handle, &context, path, viewport, &still, "embedded", false,
        ) {
            true => Activation::Still,
            false => Activation::None,
        };
    }
    let (app, wanted) = (app_handle.clone(), path.to_string());
    let thumbnail = tokio::task::spawn_blocking(move || {
        thumbnail_still(&app, &wanted, space, never_edited, None)
    })
    .await
    .ok()
    .flatten();
    let shown = thumbnail.is_some_and(|still| {
        present_still_of(
            app_handle,
            &context,
            path,
            viewport,
            &still,
            "thumbnail",
            false,
        )
    });
    if never_edited {
        // The camera's JPEG at the size shown replaces the thumbnail (or
        // stands in for a missing one) while no developed frame is in.
        let (app, wanted) = (app_handle.clone(), path.to_string());
        let upgrade = async move {
            let decoded = tokio::task::spawn_blocking(move || {
                crate::embedded_still::still_for(&source, view, space)
            })
            .await
            .ok()
            .flatten()?;
            Some(present_still_of(
                &app, &context, &wanted, viewport, &decoded, "embedded", true,
            ))
        };
        if !shown {
            return match upgrade.await {
                Some(true) => Activation::Still,
                _ => Activation::None,
            };
        }
        tokio::spawn(upgrade);
    }
    if shown {
        Activation::Still
    } else {
        Activation::None
    }
}

/// `path`'s cached medium thumbnail as it is stored now (developed with its
/// stored recipe, turned and cropped as shown; nothing is generated),
/// display-encoded in `space`. A never-edited RAW's thumbnail is its camera
/// JPEG: with `frame_camera_jpeg` it is framed like the development (header
/// tags of the memory-mapped file only, up to ~0.1 s; never a cloud file not
/// downloaded yet), else it keeps its own shape (within 3 % of the
/// development's, `embedded_still::framed`). Decoded at the smallest scale
/// that covers `area` (device px; None: at full size). Blocking: a file
/// read and a JPEG decode.
pub(crate) fn thumbnail_still(
    app_handle: &tauri::AppHandle,
    path: &str,
    space: rawtonic_engine::output_color_space::OutputColorSpace,
    frame_camera_jpeg: bool,
    area: Option<(u32, u32)>,
) -> Option<crate::embedded_still::Still> {
    let start = std::time::Instant::now();
    let file = crate::file_management::cached_medium_thumbnail(app_handle, path)?;
    thumbnail_file_still(&file, path, space, frame_camera_jpeg, area, start)
}

/// The still of `path` from its medium thumbnail `file` (see
/// [`thumbnail_still`]).
pub(crate) fn thumbnail_file_still(
    file: &std::path::Path,
    path: &str,
    space: rawtonic_engine::output_color_space::OutputColorSpace,
    frame_camera_jpeg: bool,
    area: Option<(u32, u32)>,
    start: std::time::Instant,
) -> Option<crate::embedded_still::Still> {
    #[cfg(not(feature = "performance-profiling"))]
    let _ = start;
    let bytes = std::fs::read(file).ok()?;
    #[cfg(feature = "performance-profiling")]
    let read = start.elapsed();
    let mut image = crate::embedded_still::decode_jpeg_for(&bytes, area)?;
    gpu_processing::srgb_to_display(space, &mut image);
    #[cfg(feature = "performance-profiling")]
    let decoded = start.elapsed();
    let (raw, _) = parse_virtual_path(path);
    let developed = (frame_camera_jpeg && crate::preview_proxy::source_available(&raw))
        .then(|| crate::embedded_still::frame_of(&raw))
        .flatten()
        .and_then(|frame| frame.size);
    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({
            "stage": "thumbnail_still", "read_ms": read.as_secs_f64() * 1e3,
            "decode_ms": (decoded - read).as_secs_f64() * 1e3,
            "frame_ms": (start.elapsed() - decoded).as_secs_f64() * 1e3,
            "width": image.width(), "height": image.height(),
        })
    );
    Some(crate::embedded_still::framed(image, developed))
}

/// Presents `still` as the frame of `path` (`present_if_current`; with
/// `replace_still` also over a still of it already shown). Whether it was.
fn present_still_of(
    app_handle: &tauri::AppHandle,
    context: &image_processing::GpuContext,
    path: &str,
    viewport: [f32; 4],
    still: &crate::embedded_still::Still,
    _source: &str,
    replace_still: bool,
) -> bool {
    let state = app_handle.state::<AppState>();
    let rect = gpu_processing::fit_placement(viewport, still.shown.0 as f32, still.shown.1 as f32);
    let shown = present_if_current(
        &context.display,
        &state.source.current_source,
        path,
        viewport,
        replace_still,
        |display| display.present_still(&context.device, &context.queue, &still.image, path, rect),
    );
    #[cfg(feature = "performance-profiling")]
    if shown {
        let (width, height) = still.image.dimensions();
        log::info!(
            "[PERF] {}",
            serde_json::json!({ "stage": "still_preview_presented", "source": _source,
                "width": width, "height": height, "rect": rect,
                "epoch_ms": crate::performance::epoch_ms() })
        );
    }
    shown
}

/// A photograph was asked for (`open_source` set `current`): a still of
/// another one no longer holds back developed frames, and only frames of it
/// are bound (`WgpuDisplay::release_still_for`). `current` is read while the
/// display is locked (the order `present_if_current` takes them in), so of
/// two photographs opened at once the display ends with the one that is
/// open, whichever call comes last (ASPF2).
pub(crate) fn release_still_for(
    gpu: &crate::state::gpu::GpuState,
    current: &std::sync::Mutex<String>,
) {
    if let Some(context) = gpu.context_lock().as_ref()
        && let Some(display) = context
            .display
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
    {
        let path = current.lock().unwrap_or_else(|e| e.into_inner()).clone();
        display.release_still_for(&path);
    }
}

/// What a still is presented on: the display, or a test's.
trait StillDisplay {
    fn frame_path(&self) -> Option<&str>;
    fn shows_still_of(&self, path: &str) -> bool;
    fn viewport(&self) -> Option<[f32; 4]>;
}

impl StillDisplay for gpu_processing::WgpuDisplay {
    fn frame_path(&self) -> Option<&str> {
        gpu_processing::WgpuDisplay::frame_path(self)
    }
    fn shows_still_of(&self, path: &str) -> bool {
        gpu_processing::WgpuDisplay::shows_still_of(self, path)
    }
    fn viewport(&self) -> Option<[f32; 4]> {
        self.viewport
    }
}

/// Presents a still of `path` (`present`) unless another photograph was
/// asked for meanwhile (`current`), a developed frame of it is shown
/// already, or the viewer left the fit `viewport`. Checked while the
/// display is locked, so no developed frame of a photograph asked for later
/// can be presented between the check and the still (it follows the still
/// and replaces it). Whether it was presented.
fn present_if_current<D: StillDisplay>(
    display: &std::sync::Mutex<Option<D>>,
    current: &std::sync::Mutex<String>,
    path: &str,
    viewport: [f32; 4],
    replace_still: bool,
    present: impl FnOnce(&mut D) -> bool,
) -> bool {
    let mut display = display.lock().unwrap_or_else(|e| e.into_inner());
    let Some(display) = display.as_mut() else {
        return false;
    };
    let asked_for = *current.lock().unwrap_or_else(|e| e.into_inner()) == path;
    asked_for
        && (display.frame_path() != Some(path) || (replace_still && display.shows_still_of(path)))
        && display.viewport() == Some(viewport)
        && present(display)
}

/// Renders the split view's before side (`js_adjustments`: the unedited
/// recipe with the edit's framing, or a snapshot compared with, framed and
/// developed as the edit; view states included) for the photograph at `path`
/// and keeps it on the GPU beside the edited frames, as Capture One's
/// before/after split shows both renders. Pixels stay native: the
/// display-shader readback (exactly the display frame's pixels) is uploaded
/// to the display's before texture. Returns whether a before is in place;
/// an unchanged request renders nothing.
#[tauri::command]
pub(crate) async fn render_split_before(
    path: String,
    js_adjustments: serde_json::Value,
    target_resolution: Option<u32>,
    app_handle: tauri::AppHandle,
) -> Result<bool, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        render_split_before_blocking(&app_handle, &path, js_adjustments, target_resolution, false)
    })
    .await
    .map_err(|e| format!("Split before task failed: {e}"))?
}

/// The split view's before again for `request` once a colour noise
/// correction came in (`color_noise_view`), when a before is shown.
pub(crate) fn render_split_before_again(
    app_handle: &tauri::AppHandle,
    request: crate::color_noise_view::SplitBeforeRequest,
) {
    if let Err(e) = render_split_before_blocking(
        app_handle,
        &request.path,
        request.adjustments,
        request.target_resolution,
        true,
    ) {
        log::warn!("Split view before again: {e}");
    }
}

/// `only_if_shown`: nothing unless the display shows a before.
fn render_split_before_blocking(
    app_handle: &tauri::AppHandle,
    path: &str,
    mut adjustments: serde_json::Value,
    target_resolution: Option<u32>,
    only_if_shown: bool,
) -> Result<bool, CommandError> {
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("split_before");
    let state = app_handle.state::<AppState>();
    let develop = app_handle.state::<DevelopSession>();
    let settings = crate::state::settings::current(app_handle);
    #[cfg(not(target_os = "linux"))]
    let use_wgpu_renderer = settings.use_wgpu_renderer.unwrap_or(true);
    #[cfg(target_os = "linux")]
    let use_wgpu_renderer = false;
    if !use_wgpu_renderer {
        return Ok(false);
    }
    let gpu = app_handle.state::<crate::state::gpu::GpuState>();
    let context = get_or_init_gpu_context(&gpu, app_handle)?;
    let display_key = |context: &gpu_processing::GpuContext| {
        context
            .display
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|display| display.split_before_key())
    };
    let Some(current_key) = display_key(&context) else {
        return Ok(false);
    };
    if only_if_shown && current_key.is_none() {
        return Ok(false);
    }
    develop
        .color_noise_view
        .note_split_before(crate::color_noise_view::SplitBeforeRequest {
            path: path.to_string(),
            adjustments: adjustments.clone(),
            target_resolution,
        });
    normalize_editor_recipe(&develop, &mut adjustments);
    let load_generation = state.source.load_image_generation.load(Ordering::SeqCst);
    let (open_loaded, open_scale, open_dims) = preview_source(&state)?;
    if open_loaded.path != path {
        return Ok(false);
    }
    let open_image = Arc::clone(&open_loaded.image);
    let (loaded_image, source_scale, full_dims) = match preview_source_for_recipe(
        &state,
        &develop,
        &settings,
        &adjustments,
        (open_loaded, open_scale, open_dims),
    ) {
        Ok(source) => source,
        Err(msg) => {
            if let Some(display) = context
                .display
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
            {
                display.clear_split_before();
                display.render(&context.device, &context.queue);
            }
            return Err(render_failed(msg));
        }
    };
    let preview_dim = preview_dim_within_limit(
        target_resolution.unwrap_or(settings.editor_preview_resolution.unwrap_or(1920)),
        context.limits.max_texture_dimension_2d,
    );
    let frame_key = split_frame_key(path, &adjustments);
    let interim = interim_source(&state, &loaded_image, source_scale);
    // A before rendered before a colour noise correction came in is stale.
    let render_key = split_render_key(
        frame_key,
        &loaded_image.image,
        load_generation,
        preview_dim,
        &adjustments,
        interim,
    ) ^ develop.color_noise_view.revision().rotate_left(17);
    if current_key == Some(render_key) {
        return Ok(true);
    }

    let tm_override = resolve_tonemapper_override(&settings, loaded_image.is_raw);
    let rendered = develop_split_before(
        &state,
        &gpu,
        &app_handle.state::<crate::state::luts::LutState>(),
        &develop,
        &context,
        (&loaded_image, source_scale, full_dims),
        &adjustments,
        preview_dim,
        interim,
        tm_override,
    )?;

    // Another photograph or decode meanwhile: this before is not wanted.
    let still_current = state.source.load_image_generation.load(Ordering::SeqCst)
        == load_generation
        && preview_source(&state)
            .is_ok_and(|(now, _, _)| now.path == path && Arc::ptr_eq(&now.image, &open_image));
    if !still_current {
        return Ok(false);
    }
    let mut display_lock = context.display.lock().unwrap_or_else(|e| e.into_inner());
    let Some(display) = display_lock.as_mut() else {
        return Ok(false);
    };
    // Kept even if the divider is not set yet (the webview sends it with its
    // next placement); the display draws the before only beside a divider.
    display.set_split_before(
        &context.device,
        &context.queue,
        &rendered,
        render_key,
        frame_key,
    );
    display.render(&context.device, &context.queue);
    drop(display_lock);
    crate::color_noise_view::after_split_before(app_handle);
    Ok(true)
}

/// The split's before of `adjustments` (hydrated, with the edit's framing)
/// from `source` (image, proxy pixels per full-resolution pixel, full size;
/// `interim`: shown only until the decode is in) at `preview_dim`: the
/// display shader's readback, encoded for the window layer as display frames
/// are, local adjustments included.
#[allow(clippy::too_many_arguments)]
fn develop_split_before(
    state: &AppState,
    gpu: &crate::state::gpu::GpuState,
    luts: &crate::state::luts::LutState,
    develop: &DevelopSession,
    context: &gpu_processing::GpuContext,
    (loaded_image, source_scale, full_dims): (&LoadedImage, f32, (u32, u32)),
    adjustments: &serde_json::Value,
    preview_dim: u32,
    interim: bool,
    tm_override: Option<u32>,
) -> Result<image::RgbaImage, CommandError> {
    // The edit's preview base when the before shares it (same framing and
    // retouch); else its own, without touching the edit's caches.
    let transform_hash = calculate_transform_hash(adjustments);
    let preparation_key = preview_cache::preparation_key(adjustments);
    let cached = develop
        .cached_preview
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|c| {
            c.serves_recipe(
                &loaded_image.image,
                (transform_hash, preparation_key),
                interim,
            ) && c.preview_dim == preview_dim
        })
        .map(|c| {
            (
                Arc::clone(&c.image),
                c.scale,
                c.unscaled_crop_offset,
                c.measures,
            )
        });
    let (base, scale, unscaled_crop_offset, preview_measures) = match cached {
        Some(cached) => cached,
        None => {
            // Its own base counts in the memory budget while it is built
            // from the decode (visible work: it never waits).
            let (width, height) = loaded_image.image.dimensions();
            let _memory =
                crate::memory_broker::hold_split_before(u64::from(width) * u64::from(height));
            let preview = preview_base(
                state,
                develop,
                loaded_image,
                source_scale,
                full_dims,
                adjustments,
                adjustments,
                preview_dim,
                false,
                preparation_key,
            )?;
            (
                preview.image,
                preview.scale,
                preview.unscaled_crop_offset,
                preview.measures,
            )
        }
    };
    // A snapshot's local adjustments, as the preview frame draws them.
    let mask_definitions = mask_definitions_from_json(adjustments);
    let mask_bitmaps = preview_mask_bitmaps(
        state,
        develop,
        adjustments,
        &mask_definitions,
        (loaded_image, source_scale, full_dims),
        base.dimensions(),
        scale,
        unscaled_crop_offset,
    )?;

    let is_raw = loaded_image.is_raw;
    let mut all_adjustments = get_all_adjustments_with_masks(
        adjustments,
        is_raw,
        tm_override,
        &mask_definitions,
        &rawtonic_engine::recipe_versions::RecipeVersions::of(adjustments, is_raw),
    );
    crate::baseline_exposure::apply_base_look(
        &mut all_adjustments.global,
        &loaded_image.path,
        preview_measures.as_ref().or(loaded_image.measures.as_ref()),
        crate::photo_library::library_of_str(&loaded_image.path).as_deref(),
    );
    all_adjustments.global.detail_scale = scale;
    // The colour noise correction, as the edit's final frame takes it.
    let (base, render_hash) = match fit_color_noise_base(
        develop,
        loaded_image,
        &all_adjustments,
        FitColorNoise {
            adjustments,
            base: &base,
            base_dim: preview_dim,
            full_dims,
            eligible: source_scale >= 1.0 && !interim,
            number: None,
        },
        || unreachable!("the split view's before renders no frame of its own"),
    ) {
        Some(corrected) => {
            all_adjustments.global.color_noise_reduction = 0.0;
            let mut hasher = DefaultHasher::new();
            transform_hash.hash(&mut hasher);
            (Arc::as_ptr(&corrected) as usize).hash(&mut hasher);
            (corrected, hasher.finish())
        }
        None => (base, transform_hash),
    };
    // Encoded for the window layer, as display frames are.
    let space = context.display_space;
    all_adjustments.global.output_space[0] = space.shader_code();
    all_adjustments.global.output_matrix =
        image_processing::gpu_mat3_from_rows(space.from_linear_srgb_f32());
    let lut = adjustments[effects::LUT_PATH.into_name()]
        .as_str()
        .and_then(|p| lut_processing::get_or_load_lut(luts, p).ok());
    let rendered = gpu_processing::process_and_get_dynamic_image_with_display_shader(
        context,
        gpu,
        develop,
        &base,
        render_hash,
        RenderRequest {
            adjustments: all_adjustments,
            mask_bitmaps: &mask_bitmaps,
            lut,
            roi: None,
        },
        "split_before",
        None,
    )
    .map_err(render_failed)?;
    Ok(rendered.into_rgba8())
}

/// Draws the Crop panel's last frame where the perspective sliders of this
/// request put it, while its exact frame is developed (moved_frame.rs).
fn follow_perspective(
    state: &AppState,
    gpu: &crate::state::gpu::GpuState,
    adjustments: &serde_json::Value,
    sequence: Option<u64>,
    dragging: bool,
) {
    let path = lock_recover(&state.source.current_source).clone();
    let moves = gpu_processing::following()
        .ask(&path, sequence, dragging, || FrameGeometry::of(adjustments));
    if moves && let Some(context) = gpu.context_lock().clone() {
        tokio::task::spawn_blocking(move || {
            if let Some(display) = lock_recover(&context.display).as_mut() {
                display.follow(&context.device, &context.queue);
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn apply_adjustments(
    preview_channel: Option<tauri::ipc::JavaScriptChannelId>,
    webview: tauri::Webview,
    js_adjustments: Option<serde_json::Value>,
    live_stroke: Option<crate::live_stroke::LiveStroke>,
    is_interactive: bool,
    target_resolution: Option<u32>,
    roi: Option<(f32, f32, f32, f32)>,
    request_analytics: bool,
    compute_waveform: bool,
    active_waveform_channel: Option<String>,
    sequence: Option<u64>,
    mask_overlay: Option<crate::app_state::MaskOverlayRequest>,
    crop_edit: Option<bool>,
    browser_preview_uri: Option<bool>,
    browser_full_zoom: Option<bool>,
    region_first: Option<bool>,
    visible_roi: Option<(f32, f32, f32, f32)>,
    grain_drag: Option<bool>,
    state: tauri::State<'_, AppState>,
    gpu: tauri::State<'_, crate::state::gpu::GpuState>,
) -> Result<Response, CommandError> {
    // An edit renders: a GPU check of an AI model gives way (rawtonic-onnx
    // `background`; it never times the GPU beside the render).
    rawtonic_onnx::note_activity();
    let preview_channel: Option<tauri::ipc::Channel<Response>> =
        preview_channel.map(|id| id.channel_on(webview));
    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({
            "stage": "preview_command_received", "epoch_ms": crate::performance::epoch_ms(),
            "interactive": is_interactive
        })
    );
    // A live brush frame may carry only the points its stroke gained.
    let mut js_adjustments = state
        .preview
        .live_stroke
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .resolve(js_adjustments, live_stroke, sequence)?;
    // On receipt: a later request may refer to these strokes even if this
    // job is superseded before it runs. Its only error: a reference to
    // strokes the store does not hold, which the editor sends again.
    rawtonic_engine::mask_parameters::hydrate(&mut js_adjustments)
        .map_err(|e| CommandError::new(ErrorCode::MaskParametersMissing, e))?;
    follow_perspective(
        &state,
        &gpu,
        &js_adjustments,
        sequence,
        is_interactive && crop_edit == Some(true),
    );
    let (tx, rx) = tokio::sync::oneshot::channel();

    let kept = state.preview.preview_jobs.submit(PreviewJob {
        generation: state
            .preview
            .preview_generation
            .fetch_add(1, Ordering::SeqCst)
            + 1,
        sequence,
        adjustments: js_adjustments,
        is_interactive,
        grain_drag: is_interactive && grain_drag.unwrap_or(false),
        browser_full_zoom: browser_full_zoom.unwrap_or(false),
        target_resolution,
        roi,
        request_analytics,
        compute_waveform,
        active_waveform_channel,
        mask_overlay,
        crop_edit: crop_edit.unwrap_or(false),
        region_first: region_first.unwrap_or(false),
        visible_roi,
        responder: tx,
    });
    #[cfg(feature = "performance-profiling")]
    if !kept {
        log::info!(
            "[PERF] {}",
            serde_json::json!({ "stage": "preview_job_stale", "sequence": sequence })
        );
    }
    #[cfg(not(feature = "performance-profiling"))]
    let _ = kept;

    match rx.await {
        Ok(Ok(bytes)) => {
            #[cfg(target_os = "linux")]
            let use_uri = is_interactive && browser_preview_uri.unwrap_or(false);
            #[cfg(all(target_os = "linux", feature = "performance-profiling"))]
            let use_uri =
                use_uri && std::env::var("RAWTONIC_PREVIEW_TRANSPORT").as_deref() != Ok("bytes");
            #[cfg(target_os = "linux")]
            let bytes = if use_uri {
                crate::browser_preview_transport::interactive_reply(bytes)
            } else {
                bytes
            };
            #[cfg(not(target_os = "linux"))]
            let _ = browser_preview_uri;
            #[cfg(feature = "performance-profiling")]
            log::info!(
                "[PERF] {}",
                serde_json::json!({
                    "stage": "preview_reply_ready", "epoch_ms": crate::performance::epoch_ms(),
                    "sequence": sequence, "bytes": bytes.len(), "interactive": is_interactive
                })
            );
            #[cfg(target_os = "linux")]
            {
                #[cfg(not(feature = "performance-profiling"))]
                let use_channel = true;
                #[cfg(feature = "performance-profiling")]
                let use_channel =
                    std::env::var("RAWTONIC_PREVIEW_TRANSPORT").as_deref() != Ok("uri-reply");
                // Only the tiny URI packet uses direct channel delivery.
                // Large binary channel messages would incur another fetch.
                if use_channel
                    && bytes.starts_with(b"JPEG_URI___")
                    && let Some(channel) = preview_channel
                    && channel.send(Response::new(bytes.clone())).is_ok()
                {
                    return Ok(Response::new(Vec::new()));
                }
            }
            #[cfg(not(target_os = "linux"))]
            let _ = preview_channel;
            Ok(Response::new(bytes))
        }
        Ok(Err(error)) => Err(error),
        // The worker dropped the job: a newer request replaced it.
        Err(_) => Err(CommandError::cancelled("Superseded or worker failed")),
    }
}

/// The Crop panel's uncropped photo in a webview.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UncroppedPreview {
    url: String,
    /// It took the tone measures of the photo's own frame, whose geometry
    /// or crop can differ: the editor asks for one with its own once the
    /// photo is at rest.
    borrowed_measures: bool,
}

/// `own_measures`: measure this picture's tones even where the photo's own
/// frame has measures of the same recipe state.
#[tauri::command]
pub(crate) async fn generate_uncropped_preview(
    js_adjustments: serde_json::Value,
    own_measures: Option<bool>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<UncroppedPreview, String> {
    let develop = tauri::Manager::state::<DevelopSession>(&app_handle);
    let context = get_or_init_gpu_context(
        &app_handle.state::<crate::state::gpu::GpuState>(),
        &app_handle,
    )?;
    let mut adjustments_clone = js_adjustments.clone();
    normalize_editor_recipe(&develop, &mut adjustments_clone);

    let loaded_image = crate::image_loader::original_image(&state.source).await?;

    tokio::task::spawn_blocking(move || {
        let state = app_handle.state::<AppState>();
        let develop = app_handle.state::<DevelopSession>();
        let gpu = app_handle.state::<crate::state::gpu::GpuState>();
        let path = loaded_image.path.clone();
        let is_raw = loaded_image.is_raw;
        let visual_hash = calculate_visual_hash(&path, &adjustments_clone);

        let mut positive_measures = None;
        let pre_geometry_base = {
            let mut cache = develop.geometry_cache.lock().unwrap();
            // The visual hash leaves the geometry out, so a hit may lack the
            // full-resolution lateral CA estimate the export uses.
            let full_dims = loaded_image.image.dimensions();
            if let Some(cached) = cache
                .get(&visual_hash)
                .filter(|cached| lateral_ca_is_shared(cached, full_dims, &adjustments_clone))
                .cloned()
            {
                if rawtonic_engine::negative::is_active(&adjustments_clone) {
                    positive_measures = develop
                        .cached_preview
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .and_then(|c| c.measures);
                }
                cached
            } else {
                let has_patches = crate::image_loader::has_base_retouch(&adjustments_clone);
                // A film negative converted at full resolution before its
                // retouching, as the export converts (`prepare_render_base`).
                let positive = rawtonic_engine::negative::apply_for_recipe(
                    Cow::Borrowed(loaded_image.image.as_ref()),
                    &adjustments_clone,
                    is_raw,
                );
                if rawtonic_engine::negative::is_active(&adjustments_clone) {
                    positive_measures = Some(cached_negative_positive_measures(
                        &develop,
                        &loaded_image.image,
                        Some(&positive),
                        &adjustments_clone,
                        is_raw,
                    ));
                }
                let patched_image = if has_patches {
                    Cow::Owned(
                        composite_patches_on_image(&positive, &adjustments_clone)
                            .unwrap_or_else(|_| positive.as_ref().clone()),
                    )
                } else {
                    positive
                };

                let blurred_image =
                    crate::lens_blur::apply_lens_blur(patched_image, &adjustments_clone);

                let settings = crate::state::settings::current(&app_handle);
                let target_dim = (settings.editor_preview_resolution.unwrap_or(1920) as f32) as u32;

                let downscaled = resample_f32_image(&blurred_image, target_dim, target_dim);
                share_lateral_ca(&blurred_image, &downscaled, &adjustments_clone);

                if cache.len() > 5 {
                    cache.clear();
                }
                cache.insert(visual_hash, downscaled.clone());
                downscaled
            }
        };

        let scale_for_gpu = if loaded_image.image.width() > 0 {
            pre_geometry_base.width() as f32 / loaded_image.image.width() as f32
        } else {
            1.0
        };

        let params = crate::image_processing::geometry_params_for(
            &rawtonic_engine::negative::converted_base_recipe(&adjustments_clone),
            is_raw,
        );
        let mut adjusted_params = params;
        adjusted_params.lens_vignette_amount *= if is_raw { 0.4 } else { 0.8 };

        let warped_image = rawtonic_engine::edge_fringe::apply_for_recipe(
            Cow::Owned(warp_image_geometry(&pre_geometry_base, adjusted_params)?),
            &adjustments_clone,
            scale_for_gpu,
        )?
        .into_owned();
        let orientation_steps = adjustments_clone[geometry::ORIENTATION_STEPS.name()]
            .as_u64()
            .unwrap_or(0) as u8;
        let flipped_image = apply_flip(
            apply_coarse_rotation(Cow::Owned(warped_image), orientation_steps),
            adjustments_clone[geometry::FLIP_HORIZONTAL.name()]
                .as_bool()
                .unwrap_or(false),
            adjustments_clone[geometry::FLIP_VERTICAL.name()]
                .as_bool()
                .unwrap_or(false),
        )
        .into_owned();

        let (preview_width, preview_height) = flipped_image.dimensions();

        let mask_definitions: Vec<MaskDefinition> = adjustments_clone
            .get(masks::MASKS.name())
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();

        let warped_mask_source = resolve_warped_image_for_masks(
            &state,
            &develop,
            &loaded_image.image,
            is_raw,
            1.0,
            &adjustments_clone,
            &mask_definitions,
        )?;
        // This frame is oriented and flipped but not straightened.
        let mask_geometry = PhotoGeometry::from_adjustments(&adjustments_clone)
            .unrotated()
            .with_decoded_size(loaded_image.image.width(), loaded_image.image.height());
        let mask_bitmaps: Vec<Arc<MaskBitmap>> = mask_definitions
            .iter()
            .filter_map(|def| {
                get_cached_or_generate_mask(
                    &develop,
                    def,
                    preview_width,
                    preview_height,
                    scale_for_gpu,
                    (0.0, 0.0),
                    &mask_geometry,
                    warped_mask_source.as_ref(),
                )
                .transpose()
            })
            .collect::<Result<_, _>>()?;

        let tm_override = resolve_tonemapper_override_from_handle(&app_handle, is_raw);
        let mut uncropped_adjustments =
            get_all_adjustments_from_json(&adjustments_clone, is_raw, tm_override);
        crate::baseline_exposure::apply_base_look(
            &mut uncropped_adjustments.global,
            &path,
            positive_measures
                .as_ref()
                .or(loaded_image.measures.as_ref()),
            crate::photo_library::library_of_str(&path).as_deref(),
        );
        uncropped_adjustments.global.detail_scale = scale_for_gpu;
        uncropped_adjustments.global.show_clipping = 0;
        let mut borrowed_measures = false;
        if own_measures != Some(true)
            && rawtonic_gpu::tone_proxy::needs_proxy(&uncropped_adjustments.uniforms)
        {
            let photo = ToneProxyPhoto {
                path: path.clone(),
                load: state.source.load_image_generation.load(Ordering::SeqCst),
                source: Arc::downgrade(&loaded_image.image),
                negative: rawtonic_engine::negative::is_active(&adjustments_clone),
            };
            let key = rawtonic_gpu::tone_proxy::measures_key(&uncropped_adjustments);
            let measures = develop
                .tone_proxy_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(|cache| cache.of_state(&photo, key));
            // Without them the renderer measures on every step of a drag
            // with the processor held, and the photo's own frames wait
            // (notes: benchmark-results/linrel1-2026-12-22).
            if let Some(measures) = measures {
                borrowed_measures = true;
                uncropped_adjustments.uniforms.set_tone_proxy(measures);
            }
        }
        let lut_path = adjustments_clone[effects::LUT_PATH.into_name()].as_str();
        let lut = lut_path.and_then(|p| {
            lut_processing::get_or_load_lut(&app_handle.state::<crate::state::luts::LutState>(), p)
                .ok()
        });

        let full_hash = calculate_full_job_hash(&path, &adjustments_clone);

        // A preview of the uncropped photo, not an export: the display
        // variants render it (a compiled superset serves a recipe whose own
        // variant is not ready). With the export arithmetic its own variant
        // compiled first, holding the processor — on a cold NVIDIA cache the
        // crop frame waited 43 s and every other frame with it
        // (notes: reference/ux-linux-review-2026-11-16, UXR4L-02).
        if let Ok(processed_image) =
            gpu_processing::process_and_get_dynamic_image_with_display_shader(
                &context,
                &gpu,
                &develop,
                &flipped_image,
                full_hash,
                RenderRequest {
                    adjustments: uncropped_adjustments,
                    mask_bitmaps: &mask_bitmaps,
                    lut,
                    roi: None,
                },
                gpu_processing::UNCROPPED_PREVIEW_CALLER,
                None,
            )
        {
            let (width, height) = processed_image.dimensions();
            let rgb_pixels = processed_image.to_rgb8().into_vec();

            if let Ok(bytes) = Encoder::new(Preset::BaselineFastest)
                .quality(80)
                .encode_rgb(&rgb_pixels, width, height)
            {
                let base64_str = general_purpose::STANDARD.encode(&bytes);
                return Ok(UncroppedPreview {
                    url: format!("data:image/jpeg;base64,{base64_str}"),
                    borrowed_measures,
                });
            }
        }

        Err("Failed to process uncropped preview".to_string())
    })
    .await
    .map_err(|e| format!("Task execution failed: {}", e))?
}

pub fn get_original_image(
    state: &tauri::State<AppState>,
) -> Result<(std::sync::Arc<image::DynamicImage>, bool), String> {
    let loaded_image = crate::image_loader::wait_for_original_image(&state.source)?;
    Ok((loaded_image.image, loaded_image.is_raw))
}

/// `get_original_image` for async commands (`image_loader::original_image`).
pub async fn original_source(
    state: &AppState,
) -> Result<(std::sync::Arc<image::DynamicImage>, bool), String> {
    let loaded_image = crate::image_loader::original_image(&state.source).await?;
    Ok((loaded_image.image, loaded_image.is_raw))
}

#[tauri::command]
pub(crate) async fn generate_preview_for_path(
    path: String,
    js_adjustments: Value,
    app_handle: tauri::AppHandle,
) -> Result<Response, String> {
    tokio::task::spawn_blocking(move || {
        let luts = app_handle.state::<crate::state::luts::LutState>();
        let develop = app_handle.state::<DevelopSession>();
        let gpu = app_handle.state::<crate::state::gpu::GpuState>();
        let context = get_or_init_gpu_context(&gpu, &app_handle)?;
        let (source_path, _) = parse_virtual_path(&path);
        let source_path_str = source_path.to_string_lossy().to_string();
        let is_raw = is_raw_file(&source_path_str);
        let settings = crate::state::settings::current(&app_handle);

        let (pristine_source, measures) = match read_file_mapped(&source_path) {
            Ok(mmap) => crate::image_loader::load_base_image_for_recipe_measured(
                &mmap,
                &source_path_str,
                false,
                &settings,
                None,
                None,
                &js_adjustments,
            )
            .map_err(|e| e.to_string())?,
            Err(e) => {
                log::warn!(
                    "Failed to memory-map file '{}': {}. Falling back to standard read.",
                    source_path_str,
                    e
                );
                let bytes = fs::read(&source_path).map_err(|io_err| io_err.to_string())?;
                crate::image_loader::load_base_image_for_recipe_measured(
                    &bytes,
                    &source_path_str,
                    false,
                    &settings,
                    None,
                    None,
                    &js_adjustments,
                )
                .map_err(|e| e.to_string())?
            }
        };

        let base_image = rawtonic_engine::image_loader::prepare_render_base(
            &pristine_source,
            &js_adjustments,
            is_raw,
        )
        .map_err(|e| e.to_string())?;
        let measures = if rawtonic_engine::negative::is_active(&js_adjustments) {
            Some(rawtonic_engine::negative::positive_measures(
                &base_image,
                &js_adjustments,
                is_raw,
            ))
        } else {
            measures
        };

        let (transformed_image, unscaled_crop_offset) = apply_all_transformations(
            base_image,
            &rawtonic_engine::negative::converted_base_recipe(&js_adjustments),
            is_raw,
        )?;
        let (img_w, img_h) = transformed_image.dimensions();
        let mask_definitions: Vec<MaskDefinition> = js_adjustments
            .get(masks::MASKS.name())
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();

        let warped_image = mask_definitions
            .iter()
            .any(MaskDefinition::requires_warped_image)
            .then(|| prepare_parametric_mask_source(&pristine_source, is_raw, 1.0, &js_adjustments))
            .transpose()?;
        let mask_geometry = PhotoGeometry::from_adjustments(&js_adjustments)
            .with_decoded_size(pristine_source.width(), pristine_source.height());
        let mask_bitmaps: Vec<Arc<MaskBitmap>> = mask_definitions
            .iter()
            .filter_map(|def| {
                generate_layer_mask(
                    def,
                    img_w,
                    img_h,
                    1.0,
                    unscaled_crop_offset,
                    &mask_geometry,
                    warped_image.as_ref(),
                )
                .map(Arc::new)
            })
            .collect();

        let tm_override = resolve_tonemapper_override(&settings, is_raw);
        let mut all_adjustments =
            get_all_adjustments_from_json(&js_adjustments, is_raw, tm_override);
        crate::baseline_exposure::apply_base_look(
            &mut all_adjustments.global,
            &source_path_str,
            measures.as_ref(),
            crate::photo_library::library_of_str(&source_path_str).as_deref(),
        );
        all_adjustments.global.show_clipping = 0;
        let lut_path = js_adjustments[effects::LUT_PATH.into_name()].as_str();
        let lut = lut_path.and_then(|p| lut_processing::get_or_load_lut(&luts, p).ok());
        let unique_hash = calculate_full_job_hash(&source_path_str, &js_adjustments);

        let final_image = process_and_get_dynamic_image(
            &context,
            &gpu,
            &develop,
            transformed_image.as_ref(),
            unique_hash,
            RenderRequest {
                adjustments: all_adjustments,
                mask_bitmaps: &mask_bitmaps,
                lut,
                roi: None,
            },
            "generate_preview_for_path",
        )?;

        let (width, height) = final_image.dimensions();
        let rgb_pixels = final_image.to_rgb8().into_vec();

        let bytes = Encoder::new(Preset::BaselineFastest)
            .quality(92)
            .encode_rgb(&rgb_pixels, width, height)
            .map_err(|e| format!("Failed to encode with mozjpeg-rs: {}", e))?;

        Ok(Response::new(bytes))
    })
    .await
    .map_err(|e| format!("Task execution failed: {}", e))?
}

#[cfg(test)]
mod preview_error_tests {
    use super::{ErrorCode, PREVIEW_RENDER_FAILED, gpu_processing, preview_render_error};

    #[test]
    fn a_frame_that_gave_way_is_a_superseded_job_not_a_failure() {
        let skipped = preview_render_error(gpu_processing::FRAME_SUPERSEDED.to_string());
        assert_eq!(skipped.code, ErrorCode::Cancelled);
        let failed = preview_render_error("out of memory".to_string());
        assert_eq!(failed.code, ErrorCode::RenderFailed);
        assert!(failed.message.starts_with(PREVIEW_RENDER_FAILED));
    }
}

#[cfg(test)]
mod tone_proxy_drag_tests {
    use super::{
        CachedToneProxy, FULL_STEP_KEY, FrameIdentity, FramePass, Meanwhile, MeasuresLater,
        ToneProxyPhoto, ToneProxySessionCache, ToneProxyState, WaitingFrame, cached_tone_proxy,
        drag_measures, measures_later, set_stand_in, settled_stand_in, step_without_guard,
    };
    use rawtonic_engine::image_processing::ToneProxyMeasures;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_drag_frame_takes_the_latest_anchors_and_guard_step() {
        assert_eq!(drag_measures(&[], None), None);
        let entries = [
            (
                1,
                ToneProxyMeasures {
                    anchors: Some((90.0, 1.0)),
                    guard_step: None,
                },
            ),
            (
                2,
                ToneProxyMeasures {
                    anchors: Some((80.0, 2.0)),
                    guard_step: Some(0.55),
                },
            ),
        ];
        assert_eq!(
            drag_measures(&entries, None),
            Some(ToneProxyMeasures {
                anchors: Some((90.0, 1.0)),
                guard_step: Some(0.55),
            })
        );
    }

    #[test]
    fn a_settled_frame_shows_the_drag_measures_unless_it_lacks_anchors() {
        let anchors_only = [(
            1,
            ToneProxyMeasures {
                anchors: Some((90.0, 1.0)),
                guard_step: None,
            },
        )];
        // No guard step measured yet: the whole correction, as the drag.
        for wants_anchors in [false, true] {
            assert_eq!(
                settled_stand_in(drag_measures(&anchors_only, None), wants_anchors),
                Some(anchors_only[0].1)
            );
        }
        let guard_only = [(
            2,
            ToneProxyMeasures {
                anchors: None,
                guard_step: Some(0.4),
            },
        )];
        // Whites/Blacks act now but no anchors were measured: measure.
        assert_eq!(
            settled_stand_in(drag_measures(&guard_only, None), true),
            None
        );
        assert_eq!(
            settled_stand_in(drag_measures(&guard_only, None), false),
            Some(guard_only[0].1)
        );
        // Nothing measured on the photo yet.
        assert_eq!(settled_stand_in(None, true), None);
        assert_eq!(
            settled_stand_in(None, false),
            Some(ToneProxyMeasures::default())
        );
    }

    const MEASURED: ToneProxyMeasures = ToneProxyMeasures {
        anchors: Some((90.0, 1.0)),
        guard_step: Some(0.5),
    };

    fn cache() -> ToneProxySessionCache {
        let image = image::DynamicImage::new_rgb32f(4, 4);
        ToneProxySessionCache {
            photo: photo(&Arc::new(image::DynamicImage::new_rgb32f(1, 1))),
            base: std::sync::Weak::new(),
            preparation_key: 0,
            proxy_images: Some(rawtonic_gpu::tone_proxy::ProxyImages::of(&image, false)),
            entries: Vec::new(),
            carried: None,
            shown_again: None,
            pending: None,
        }
    }

    /// A settled frame that notes its name in `shown` when shown again.
    fn frame(
        load: usize,
        shown: &Arc<Mutex<Vec<&'static str>>>,
        name: &'static str,
    ) -> WaitingFrame {
        let shown = Arc::clone(shown);
        WaitingFrame {
            load,
            identity: FrameIdentity::Generation(1),
            resubmit: Box::new(move || shown.lock().unwrap().push(name)),
        }
    }

    fn photo(source: &Arc<image::DynamicImage>) -> ToneProxyPhoto {
        ToneProxyPhoto {
            path: "a.nef".into(),
            load: 7,
            source: Arc::downgrade(source),
            negative: false,
        }
    }

    fn new_base() -> Arc<image::DynamicImage> {
        Arc::new(image::DynamicImage::new_rgb32f(4, 4))
    }

    /// A cache of `photo` with [`MEASURED`] for the state 1 on `base`.
    fn measured(photo: &ToneProxyPhoto, base: &Arc<image::DynamicImage>) -> ToneProxySessionCache {
        ToneProxySessionCache {
            photo: photo.clone(),
            base: Arc::downgrade(base),
            entries: vec![(1, MEASURED)],
            ..cache()
        }
    }

    fn state<'a>(
        photo: &'a ToneProxyPhoto,
        base: &'a std::sync::Weak<image::DynamicImage>,
        preparation_key: u64,
    ) -> ToneProxyState<'a> {
        ToneProxyState {
            photo,
            base,
            preparation_key,
            key: 1,
            wants_anchors: true,
        }
    }

    /// [`cached_tone_proxy`] on a cache that is there.
    fn look(
        held: &mut ToneProxySessionCache,
        state: &ToneProxyState<'_>,
        is_interactive: bool,
        refresh: impl FnOnce() -> Option<Meanwhile>,
    ) -> CachedToneProxy {
        let mut session = Some(std::mem::replace(held, cache()));
        let found = cached_tone_proxy(&mut session, state, is_interactive, refresh);
        *held = session.expect("the cache stays");
        found
    }

    /// WINAMD2: the first Highlights or Shadows of a photo, set without a
    /// drag or released after its first drag (whose frames take the whole
    /// correction and so measure no guard step).
    #[test]
    fn a_first_guard_step_is_measured_after_its_frame_shows() {
        let (source, base) = (new_base(), new_base());
        let photo = photo(&source);
        let weak = Arc::downgrade(&base);
        let anchors_only = ToneProxyMeasures {
            guard_step: None,
            ..MEASURED
        };
        let mut dragged = measured(&photo, &base);
        // Highlights dragged with Whites set: the drag measured the anchors.
        dragged.entries = vec![(2, anchors_only)];
        let other = ToneProxyPhoto {
            path: "b.nef".into(),
            ..photo.clone()
        };
        for (mut session, wants_anchors, stand_in) in [
            (None, false, ToneProxyMeasures::default()),
            (
                Some(measured(&other, &base)),
                false,
                ToneProxyMeasures::default(),
            ),
            (Some(dragged), true, anchors_only),
        ] {
            let shown = Arc::default();
            let own = ToneProxyState {
                wants_anchors,
                ..state(&photo, &weak, 0)
            };
            let again = |name| Some(Meanwhile::Again(frame(7, &shown, name)));
            let found = cached_tone_proxy(&mut session, &own, false, || again("first"));
            let CachedToneProxy::StandIn(first, Some((token, _))) = found else {
                panic!("the frame measures itself or starts no measurement");
            };
            assert_eq!(first, stand_in);
            // The same frame again meanwhile: no second measurement.
            let found = cached_tone_proxy(&mut session, &own, false, || again("second"));
            assert!(matches!(found, CachedToneProxy::StandIn(m, None) if m == stand_in));
            let cache = session.as_mut().unwrap();
            for resubmit in cache.finish(1, &token, Some(MEASURED)) {
                resubmit();
            }
            assert_eq!(*shown.lock().unwrap(), ["first", "second"]);
            // Shown again: its own measures, as if it had measured itself.
            let found = cached_tone_proxy(&mut session, &own, false, || again("third"));
            assert!(matches!(found, CachedToneProxy::Take(m) if m == MEASURED));
        }
    }

    /// Exports, thumbnails and headless renders have no second frame.
    #[test]
    fn a_first_guard_step_without_a_second_frame_is_measured_at_once() {
        let (source, base) = (new_base(), new_base());
        let photo = photo(&source);
        let weak = Arc::downgrade(&base);
        let own = ToneProxyState {
            wants_anchors: false,
            ..state(&photo, &weak, 0)
        };
        let mut session = None;
        let found = cached_tone_proxy(&mut session, &own, false, || None);
        assert!(matches!(found, CachedToneProxy::Measure(None)));
        assert!(session.is_none());
        // Whites/Blacks anchors have no neutral stand-in: measured at once.
        let own = state(&photo, &weak, 0);
        let found = cached_tone_proxy(&mut session, &own, false, || {
            Some(Meanwhile::Again(frame(7, &Arc::default(), "whites")))
        });
        assert!(matches!(found, CachedToneProxy::Measure(None)));
        assert!(session.is_none());
    }

    /// The stand-in without a guard step is the drag's look, and the state
    /// measured for it is still the edit's own.
    #[test]
    fn a_stand_in_without_a_guard_step_takes_the_whole_correction() {
        let mut uniforms = rawtonic_engine::image_processing::AllAdjustments::default();
        set_stand_in(&mut uniforms, true, ToneProxyMeasures::default());
        assert_eq!(uniforms.highlights_shadows, [1.0, 1.0, 0.0, 0.0]);
        set_stand_in(&mut uniforms, true, MEASURED);
        assert_eq!(uniforms.highlights_shadows, [1.0, 0.5, 0.0, 0.0]);
    }

    /// GUARDSKIP1: Exposure dragged from +2 past 0 with lowered Highlights
    /// keeps the step it began with; released there, the correction is whole
    /// and the next drag starts from that.
    #[test]
    fn a_drag_past_the_guards_reach_keeps_its_step_until_the_release() {
        let source = new_base();
        let (photo, base) = (photo(&source), new_base());
        let mut cache = Some(measured(&photo, &base));
        let base = Arc::downgrade(&base);
        let uniforms = |exposure: f32| {
            rawtonic_engine::image_processing::get_all_adjustments_from_json(
                &serde_json::json!({"toneVersion": 30, "exposure": exposure, "highlights": -100}),
                true,
                Some(rawtonic_engine::baseline_exposure::CAMERA_RAW_MODE),
            )
            .uniforms
        };
        let step = |cache: &mut Option<ToneProxySessionCache>, exposure, is_interactive| {
            let mut uniforms = uniforms(exposure);
            step_without_guard(cache, &photo, &base, 0, is_interactive, &mut uniforms);
            uniforms.highlights_shadows
        };
        let kept = [1.0, MEASURED.guard_step.unwrap(), 0.0, 0.0];
        assert_eq!(step(&mut cache, 0.0, true), kept);
        assert_eq!(step(&mut cache, -1.0, true), kept);
        // Where the guard can act, the drag takes the latest step as before.
        assert_eq!(step(&mut cache, 0.5, true), [0.0; 4]);
        let latest =
            |cache: &Option<ToneProxySessionCache>| cache.as_ref().and_then(|c| c.latest());
        assert_eq!(latest(&cache), Some(MEASURED));
        assert_eq!(step(&mut cache, 0.0, false), [0.0; 4]);
        assert_eq!(
            latest(&cache),
            Some(ToneProxyMeasures {
                guard_step: Some(1.0),
                ..MEASURED
            })
        );
        assert_eq!(step(&mut cache, 0.0, true), [1.0, 1.0, 0.0, 0.0]);

        // Nothing measured on the photo yet: a drag from here to where the
        // guard can act shows its released frame before the measurement.
        let mut cache = None;
        assert_eq!(step(&mut cache, -0.5, true), [0.0; 4]);
        assert!(cache.is_none());
        assert_eq!(step(&mut cache, -0.5, false), [0.0; 4]);
        let shown = Arc::default();
        let own = ToneProxyState {
            wants_anchors: false,
            ..state(&photo, &base, 0)
        };
        let found = cached_tone_proxy(&mut cache, &own, false, || {
            Some(Meanwhile::Again(frame(7, &shown, "release")))
        });
        assert!(matches!(
            found,
            CachedToneProxy::StandIn(ToneProxyMeasures { guard_step: Some(step), .. }, Some(_)) if step == 1.0
        ));
        // Whites dragged now: no anchors to take, so the drag measures them.
        let whites = state(&photo, &base, 0);
        let found = cached_tone_proxy(&mut cache, &whites, true, || None);
        assert!(matches!(found, CachedToneProxy::Measure(_)));
        let found = cached_tone_proxy(&mut cache, &own, true, || None);
        assert!(matches!(found, CachedToneProxy::Take(_)));
    }

    /// GEOM1: a geometry or lens control makes a new base on every frame.
    #[test]
    fn a_new_base_of_the_same_photo_never_measures_before_its_frame_shows() {
        let source = new_base();
        let (photo, first) = (photo(&source), new_base());
        let mut cache = measured(&photo, &first);
        let shown = Arc::default();
        for preparation in 1..4 {
            let base = Arc::downgrade(&new_base());
            let found = look(&mut cache, &state(&photo, &base, preparation), true, || {
                None
            });
            assert!(matches!(found, CachedToneProxy::Take(m) if m == MEASURED));
        }
        // Released: the same look at once, its own measures in the background.
        let released = new_base();
        let base = Arc::downgrade(&released);
        let own = state(&photo, &base, 4);
        let found = look(&mut cache, &own, false, || {
            Some(Meanwhile::Again(frame(7, &shown, "release")))
        });
        let CachedToneProxy::StandIn(stand_in, Some((token, images))) = found else {
            panic!("the released frame measures or starts no measurement");
        };
        assert_eq!(stand_in, MEASURED);
        assert!(
            images.is_none(),
            "the new base's copies are made off the worker"
        );
        // The next drag, before they are in: still no measurement.
        let found = look(&mut cache, &own, true, || None);
        assert!(matches!(found, CachedToneProxy::Take(m) if m == MEASURED));
        let exact = ToneProxyMeasures {
            guard_step: Some(0.7),
            ..MEASURED
        };
        for resubmit in cache.finish(1, &token, Some(exact)) {
            resubmit();
        }
        assert_eq!(*shown.lock().unwrap(), ["release"]);
        let found = look(&mut cache, &own, false, || None);
        assert!(matches!(found, CachedToneProxy::Take(m) if m == exact));
    }

    /// Lowered Highlights without a raised Exposure: no guard step to measure.
    fn without_guard() -> rawtonic_engine::image_processing::AllAdjustments {
        let uniforms = rawtonic_engine::image_processing::get_all_adjustments_from_json(
            &serde_json::json!({"toneVersion": 30, "highlights": -100}),
            true,
            Some(rawtonic_engine::baseline_exposure::CAMERA_RAW_MODE),
        )
        .uniforms;
        assert!(uniforms.skips_highlights_shadows_guard());
        *uniforms
    }

    /// LINREL1 with GUARDSKIP1 and SWITCH3, a webview's releases one after
    /// another: from a state without a guard step to two that need one, the
    /// second on a new base. Each shows at once; the first one's measurement
    /// comes in last and neither shows its frame nor counts for the photo.
    #[test]
    fn a_webviews_late_older_measurement_neither_shows_nor_counts() {
        let source = new_base();
        let (photo, first) = (photo(&source), new_base());
        let shown = Arc::default();
        let first = Arc::downgrade(&first);
        let mut session = None;
        step_without_guard(&mut session, &photo, &first, 0, false, &mut without_guard());
        let release = |session: &mut Option<ToneProxySessionCache>,
                       own: &ToneProxyState<'_>,
                       transform: u64,
                       name: &'static str| {
            cached_tone_proxy(session, own, false, || {
                Some(Meanwhile::Again(WaitingFrame {
                    identity: FrameIdentity::Transform(transform),
                    ..frame(7, &shown, name)
                }))
            })
        };
        let whole = ToneProxyMeasures {
            anchors: None,
            guard_step: Some(1.0),
        };
        let guarded = |key, base, preparation| ToneProxyState {
            key,
            wants_anchors: false,
            ..state(&photo, base, preparation)
        };
        let older = guarded(1, &first, 0);
        let CachedToneProxy::StandIn(look, Some((older_token, _))) =
            release(&mut session, &older, 1, "older")
        else {
            panic!("the first release measures or starts no measurement");
        };
        assert_eq!(look, whole);
        let second = Arc::downgrade(&new_base());
        let newer = guarded(2, &second, 1);
        let CachedToneProxy::StandIn(look, Some((newer_token, _))) =
            release(&mut session, &newer, 2, "newer")
        else {
            panic!("the second release measures or starts no measurement");
        };
        assert_eq!(look, whole);
        let cache = session.as_mut().unwrap();
        assert!(!cache.waits_for(&older_token), "the first one ends");
        for resubmit in cache.finish(2, &newer_token, Some(MEASURED)) {
            resubmit();
        }
        // `SettledMeasureJob::with_cache` drops it: measured on a base left.
        assert!(!cache.is_of_base(&first, 0));
        assert_eq!(*shown.lock().unwrap(), ["newer"]);
        // Asked again by the editor: its own measures, and the next drag's.
        let again = release(&mut session, &newer, 2, "again");
        assert!(matches!(again, CachedToneProxy::Take(m) if m == MEASURED));
        assert_eq!(session.unwrap().latest(), Some(MEASURED));
    }

    /// LINREL1: the Crop panel's uncropped photo is rendered on every step of
    /// a geometry control, whose recipe keeps its tones.
    #[test]
    fn the_uncropped_photo_takes_its_tone_states_measures_from_any_base() {
        let source = new_base();
        let photo = photo(&source);
        let mut cache = measured(&photo, &new_base());
        assert_eq!(cache.of_state(&photo, 1), Some(MEASURED));
        // Bases change with the geometry, their measures not in yet.
        for preparation in 1..3 {
            cache.rebase(Arc::downgrade(&new_base()), preparation);
            assert_eq!(cache.of_state(&photo, 1), Some(MEASURED));
        }
        // GUARDSKIP1: Whites set without a guard step. Each release puts the
        // whole correction before the state's own measures.
        let mut session = Some(cache);
        for preparation in 3..6 {
            let base = Arc::downgrade(&new_base());
            let mut uniforms = without_guard();
            step_without_guard(
                &mut session,
                &photo,
                &base,
                preparation,
                false,
                &mut uniforms,
            );
            let cache = session.as_mut().unwrap();
            assert_eq!(cache.entries[0].0, FULL_STEP_KEY);
            cache.rebase(base, preparation);
            let found = cache.of_state(&photo, 1).expect("measured before");
            assert_eq!(found.anchors, MEASURED.anchors);
        }
        let cache = session.unwrap();
        // Another tone state or photo measures itself.
        assert_eq!(cache.of_state(&photo, 2), None);
        let reopened = ToneProxyPhoto { load: 8, ..photo };
        assert_eq!(cache.of_state(&reopened, 1), None);
    }

    #[test]
    fn another_photos_measures_are_never_taken() {
        let (source, base) = (new_base(), new_base());
        let here = photo(&source);
        let mut cache = measured(&here, &base);
        let weak = Arc::downgrade(&base);
        let others = [
            ToneProxyPhoto {
                path: "b.nef".into(),
                ..here.clone()
            },
            ToneProxyPhoto {
                load: 8,
                ..here.clone()
            },
            ToneProxyPhoto {
                source: Arc::downgrade(&new_base()),
                ..here.clone()
            },
            ToneProxyPhoto {
                negative: true,
                ..here.clone()
            },
        ];
        // Even with the recipe, preparation and base of the cached state.
        for other in &others {
            for is_interactive in [true, false] {
                let found = look(&mut cache, &state(other, &weak, 0), is_interactive, || {
                    Some(Meanwhile::Again(frame(7, &Arc::default(), "other")))
                });
                assert!(matches!(found, CachedToneProxy::Measure(None)));
            }
        }
        assert!(cache.pending.is_none());
    }

    #[test]
    fn a_new_base_ends_the_measurement_of_the_one_before() {
        let source = new_base();
        let (photo, first) = (photo(&source), new_base());
        let mut cache = measured(&photo, &first);
        let shown = Arc::default();
        let left = cache.wait_for(2, frame(7, &shown, "left")).unwrap();
        let second = new_base();
        let base = Arc::downgrade(&second);
        let found = look(&mut cache, &state(&photo, &base, 5), false, || {
            Some(Meanwhile::Again(frame(7, &shown, "new")))
        });
        assert!(matches!(found, CachedToneProxy::StandIn(_, Some(_))));
        assert!(!cache.waits_for(&left));
        // The old base's own measures are no state's on the new one.
        assert!(cache.entries.is_empty());
        assert!(!cache.is_of_base(&Arc::downgrade(&first), 0));
    }

    /// A base built anew each time its frame is shown again: the frame ends
    /// with its own measures all the same.
    #[test]
    fn a_frame_whose_base_keeps_changing_measures_in_the_end() {
        let source = new_base();
        let (photo, first) = (photo(&source), new_base());
        let mut cache = measured(&photo, &first);
        let mut stood_in = 0;
        loop {
            let base = new_base();
            let base = Arc::downgrade(&base);
            let found = look(&mut cache, &state(&photo, &base, 5), false, || {
                Some(Meanwhile::Again(frame(7, &Arc::default(), "again")))
            });
            match found {
                CachedToneProxy::StandIn(_, Some((token, _))) => {
                    assert_eq!(cache.finish(1, &token, Some(MEASURED)).len(), 1);
                }
                CachedToneProxy::Measure(None) => break,
                _ => panic!("neither shown again nor measured"),
            }
            stood_in += 1;
            assert!(stood_in < 10);
        }
        assert_eq!(stood_in, super::MAX_SHOWN_AGAIN);
    }

    /// SWITCH1: the first frames of a photo opened again.
    #[test]
    fn a_photo_opened_again_takes_its_own_measures_and_no_other() {
        use super::{Remembered, RememberedPhoto, take_remembered};
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.nef");
        std::fs::write(&file, b"raw").unwrap();
        let develop = crate::state::develop::DevelopSession::default();
        let settings = crate::app_settings::AppSettings::default();
        let by = |source: &Arc<image::DynamicImage>, interim: bool| {
            let loaded = crate::state::source::LoadedImage {
                path: file.to_string_lossy().into_owned(),
                image: Arc::clone(source),
                is_raw: true,
                decode: (!interim).then(Default::default),
                preview_decode: interim.then(Default::default),
                ai_denoise: None,
                decoder: None,
                measures: None,
            };
            RememberedPhoto {
                photo: crate::tone_measures::identity(&develop, &settings, &loaded, &|| {
                    Some("build gpu".into())
                })
                .unwrap(),
                of_decode: !interim,
                interim,
                base_dim: Some(1920),
            }
        };
        let viewer = std::cell::Cell::new(1920);
        let decode = new_base();
        let first = photo(&decode);
        let take = |photo: &ToneProxyPhoto,
                    base: &Arc<image::DynamicImage>,
                    preparation,
                    key,
                    by: RememberedPhoto| {
            take_remembered(&develop, photo, base, preparation, key, false, &|| {
                Some((by.clone(), (5, viewer.get())))
            })
        };
        let base = new_base();
        // First visit: it measures, and leaves its measures.
        let Remembered::Measure(Some(whose)) = take(&first, &base, 5, 1, by(&decode, false)) else {
            panic!("nothing is kept yet");
        };
        develop.tone_measures.lock().unwrap().remember(
            &whose.photo,
            whose.image(&base, 5),
            1,
            MEASURED,
        );
        // Opened again: decoded anew, another load, its base built anew.
        let decoded_again = new_base();
        let again = ToneProxyPhoto {
            load: 9,
            ..photo(&decoded_again)
        };
        let found = take(&again, &new_base(), 5, 1, by(&decoded_again, false));
        assert!(matches!(found, Remembered::Take(m) if m == MEASURED));
        // The stored preview shown before the decode is in: the decode's.
        let preview = Arc::new(image::DynamicImage::new_rgb32f(2, 2));
        let found = take(&photo(&preview), &preview, 5, 1, by(&preview, true));
        assert!(matches!(found, Remembered::Take(m) if m == MEASURED));
        // Not once the viewer has another size: the decode's frame would
        // measure another base, and the tones would shift with it.
        viewer.set(2560);
        let found = take(&photo(&new_base()), &preview, 5, 1, by(&preview, true));
        assert!(matches!(found, Remembered::Measure(Some(_))));
        viewer.set(1920);
        // Not for another recipe state, preparation or other pixels.
        let other_pixels = Arc::new(image::DynamicImage::new_rgb32f(4, 5));
        for (base, preparation, key) in
            [(new_base(), 5, 2), (new_base(), 6, 1), (other_pixels, 5, 1)]
        {
            let found = take(&again, &base, preparation, key, by(&decoded_again, false));
            assert!(matches!(found, Remembered::Measure(Some(_))));
        }
        // Nor once the file is another one.
        std::fs::write(&file, b"another raw").unwrap();
        let replaced = new_base();
        let found = take(&photo(&replaced), &new_base(), 5, 1, by(&replaced, false));
        assert!(matches!(found, Remembered::Measure(Some(_))));
    }

    /// LINREL1: on Linux, with "Direct WGPU Render" off, and for the region
    /// shown first between Fit and 100 %, a release waited for its measures.
    #[test]
    fn every_settled_frame_shows_before_its_measures() {
        for (pass, native, later) in [
            (FramePass::Requested, true, MeasuresLater::Native),
            (FramePass::Requested, false, MeasuresLater::Webview),
            (FramePass::RegionFirst, true, MeasuresLater::WithAnother),
            (FramePass::AnalyticsOnly, false, MeasuresLater::WithAnother),
        ] {
            assert_eq!(measures_later(false, pass, native), Some(later));
            assert_eq!(measures_later(true, pass, native), None, "a drag");
        }
        assert_eq!(measures_later(true, FramePass::DraftWarmup, false), None);
    }

    #[test]
    fn a_region_first_frame_leaves_the_measurement_to_its_whole_frame() {
        let source = new_base();
        let (photo, first) = (photo(&source), new_base());
        // The state released (1) is not the one measured (2).
        let mut cache = measured(&photo, &first);
        cache.entries[0].0 = 2;
        let shown = Arc::default();
        let released = new_base();
        for base in [Arc::downgrade(&first), Arc::downgrade(&released)] {
            let own = state(&photo, &base, 0);
            let region = look(&mut cache, &own, false, || Some(Meanwhile::WithAnother));
            assert!(matches!(region, CachedToneProxy::StandIn(m, None) if m == MEASURED));
            assert!(cache.pending.is_none());
            let whole = look(&mut cache, &own, false, || {
                Some(Meanwhile::Again(frame(7, &shown, "whole")))
            });
            let CachedToneProxy::StandIn(_, Some((token, _))) = whole else {
                panic!("nothing measures the whole frame");
            };
            // An analytics pass meanwhile leaves the measurement running.
            cache.show(Some(1), false, || false);
            let analytics = look(&mut cache, &own, false, || Some(Meanwhile::WithAnother));
            assert!(matches!(analytics, CachedToneProxy::StandIn(_, None)));
            assert!(cache.waits_for(&token));
            cache.pending = None;
        }
    }

    /// A webview's frame comes again as a new request: its repeats count by
    /// geometry and recipe state, so many releases of a geometry control in
    /// a row all show at once.
    #[test]
    fn webview_frames_count_their_repeats_by_what_they_show() {
        let source = new_base();
        let (photo, first) = (photo(&source), new_base());
        let mut cache = measured(&photo, &first);
        let release = |cache: &mut ToneProxySessionCache, transform: u64| {
            let base = Arc::downgrade(&new_base());
            let found = look(cache, &state(&photo, &base, 5), false, || {
                Some(Meanwhile::Again(WaitingFrame {
                    identity: FrameIdentity::Transform(transform),
                    ..frame(7, &Arc::default(), "again")
                }))
            });
            match found {
                CachedToneProxy::StandIn(_, Some((token, _))) => {
                    assert_eq!(cache.finish(1, &token, Some(MEASURED)).len(), 1);
                    true
                }
                CachedToneProxy::Measure(None) => false,
                _ => panic!("neither shown again nor measured"),
            }
        };
        for transform in 0..10 {
            assert!(release(&mut cache, transform));
        }
        // The same frame on ever new bases measures itself in the end.
        let again = (0..10).take_while(|_| release(&mut cache, 9)).count();
        assert_eq!(again, 2);
    }

    #[test]
    fn a_later_settled_state_ends_the_measurement_before_it() {
        let shown = Arc::default();
        let mut cache = cache();
        let a = cache.wait_for(1, frame(7, &shown, "a")).unwrap();
        assert!(cache.waits_for(&a));
        // Another frame of the same state starts no second measurement.
        assert!(cache.wait_for(1, frame(7, &shown, "a2")).is_none());
        let b = cache.wait_for(2, frame(7, &shown, "b")).unwrap();
        assert!(!cache.waits_for(&a), "nobody waits for the first state");
        // It failed or was past its last check: the later state still waits.
        assert!(cache.finish(1, &a, None).is_empty());
        assert!(cache.finish(1, &a, Some(MEASURED)).is_empty());
        assert!(cache.waits_for(&b));
        for resubmit in cache.finish(2, &b, Some(MEASURED)) {
            resubmit();
        }
        assert_eq!(*shown.lock().unwrap(), ["b"]);
        assert!(cache.pending.is_none());
    }

    #[test]
    fn a_return_to_a_state_whose_measurement_ended_early_is_shown_again() {
        let shown = Arc::default();
        let mut cache = cache();
        let first = cache.wait_for(1, frame(7, &shown, "first")).unwrap();
        let _b = cache.wait_for(2, frame(7, &shown, "b")).unwrap();
        // Back at the first state: its measurement may have ended already.
        let again = cache.wait_for(1, frame(7, &shown, "again")).unwrap();
        assert!(!cache.waits_for(&first));
        assert!(cache.waits_for(&again));
        // The first one failing late takes no frame from the second.
        assert!(cache.finish(1, &first, None).is_empty());
        assert!(cache.waits_for(&again));
        for resubmit in cache.finish(1, &again, Some(MEASURED)) {
            resubmit();
        }
        assert_eq!(*shown.lock().unwrap(), ["again"]);
    }

    #[test]
    fn the_first_measurement_of_a_state_serves_a_return_to_it() {
        let shown = Arc::default();
        let mut cache = cache();
        let first = cache.wait_for(1, frame(7, &shown, "first")).unwrap();
        cache.wait_for(2, frame(7, &shown, "b")).unwrap();
        let again = cache.wait_for(1, frame(7, &shown, "again")).unwrap();
        for resubmit in cache.finish(1, &first, Some(MEASURED)) {
            resubmit();
        }
        assert_eq!(*shown.lock().unwrap(), ["again"]);
        assert!(!cache.waits_for(&again), "nothing left to measure");
    }

    #[test]
    fn a_drag_ends_the_measurement_and_its_release_starts_one() {
        let shown = Arc::default();
        let mut cache = cache();
        let before = cache.wait_for(1, frame(7, &shown, "before")).unwrap();
        // Also with the state's own key, or a state without measures.
        cache.show(Some(1), true, || false);
        assert!(!cache.waits_for(&before));
        // Released on the state the drag began at.
        let release = cache.wait_for(1, frame(7, &shown, "release")).unwrap();
        assert!(cache.waits_for(&release));
        for resubmit in cache.finish(1, &release, Some(MEASURED)) {
            resubmit();
        }
        assert_eq!(*shown.lock().unwrap(), ["release"]);
    }

    #[test]
    fn a_settled_frame_on_display_ends_the_measurement_of_another_state() {
        let shown = Arc::default();
        // At a state already measured, and at one that needs no measures.
        for key in [Some(2), None] {
            let mut cache = cache();
            let left = cache.wait_for(1, frame(7, &shown, "left")).unwrap();
            cache.show(Some(1), false, || true);
            assert!(cache.waits_for(&left), "its own state: still wanted");
            cache.show(key, false, || false);
            assert!(cache.waits_for(&left), "not the frame on display");
            cache.show(key, false, || true);
            assert!(!cache.waits_for(&left));
            // Back again: measured anew.
            assert!(cache.wait_for(1, frame(7, &shown, "back")).is_some());
        }
    }

    #[test]
    fn a_photo_opened_again_waits_for_no_measurement_of_its_last_load() {
        let shown = Arc::default();
        let mut cache = cache();
        // Its measurement ends once another photo loads and leaves the
        // entry behind.
        let left = cache.wait_for(1, frame(7, &shown, "left")).unwrap();
        let back = cache.wait_for(1, frame(9, &shown, "back"));
        assert!(back.is_some_and(|back| cache.waits_for(&back)));
        assert!(!cache.waits_for(&left));
    }
}

#[cfg(test)]
mod drag_scope_tests {
    use super::{DRAG_SCOPE_ROW_STEP, drag_scope_row_step};

    /// Only a drag's scopes skip rows: a settled frame's show every pixel.
    #[test]
    fn settled_scopes_count_every_row() {
        assert_eq!(drag_scope_row_step(false), 1);
        assert_eq!(drag_scope_row_step(true), DRAG_SCOPE_ROW_STEP);
    }

    /// The drag pool's threads run below the editor's (Linux: the export
    /// threads' idle class; Windows: `THREAD_PRIORITY_LOWEST`).
    #[test]
    fn drag_scope_threads_run_below_the_editor() {
        std::thread::spawn(|| {
            super::lower_drag_scope_priority();
            #[cfg(target_os = "linux")]
            // SAFETY: reads the calling thread's own policy.
            assert_eq!(unsafe { libc::sched_getscheduler(0) }, libc::SCHED_IDLE);
            #[cfg(windows)]
            {
                use windows::Win32::System::Threading::{
                    GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_LOWEST,
                };
                // SAFETY: reads the calling thread's own priority.
                let priority = unsafe { GetThreadPriority(GetCurrentThread()) };
                assert_eq!(priority, THREAD_PRIORITY_LOWEST.0);
            }
        })
        .join()
        .unwrap();
    }
}

#[cfg(test)]
mod split_view_tests {
    use super::{placement_key, split_frame_key, split_render_key};
    use serde_json::json;

    #[test]
    fn a_split_before_of_an_interim_source_is_rendered_again_once_it_lasts() {
        // The same proxy, load and recipe: only the photograph turned out
        // offline (its before then needs the measured lateral CA).
        let proxy = std::sync::Arc::new(image::DynamicImage::new_rgb32f(4, 4));
        let recipe = json!({"autoCaVersion": 3});
        let key = |interim| split_render_key(1, &proxy, 2, 3, &recipe, interim);
        assert_ne!(key(true), key(false));
        assert_eq!(key(false), key(false));
    }

    #[test]
    fn the_split_before_matches_frames_of_the_same_photograph_and_framing() {
        let edit = json!({"exposure": 1.5, "crop": {"x": 10, "y": 20}, "rotation": 2.0,
            "lensDistortionAmount": 80, "masks": [{"id": "a"}]});
        let before = json!({"exposure": 0, "crop": {"x": 10, "y": 20}, "rotation": 2.0,
            "lensDistortionAmount": 80, "masks": []});
        let key = split_frame_key("/a.NEF", &edit);
        assert_eq!(key, split_frame_key("/a.NEF", &before));
        assert_ne!(key, split_frame_key("/b.NEF", &before));
        let mut recropped = before.clone();
        recropped["crop"]["x"] = json!(11);
        assert_ne!(key, split_frame_key("/a.NEF", &recropped));
        let mut perspective = before.clone();
        perspective["transformVertical"] = json!(-10);
        assert_ne!(key, split_frame_key("/a.NEF", &perspective));
    }

    /// Where the photograph's pixels sit, not how bright they are: a
    /// vignetting change keeps a frame's placement (a whole frame stays
    /// beneath a region of the new vignetting), every framing key changes
    /// it, and the split's before still tells vignetting apart.
    #[test]
    fn the_placement_key_leaves_out_brightness_only_lens_keys() {
        let base = json!({"exposure": 0, "rotation": 2.0, "lensManualVignetteAmount": 0});
        let key = placement_key("/a.NEF", &base);
        for (name, value) in [
            ("lensManualVignetteAmount", json!(-40)),
            ("lensManualVignetteMidpoint", json!(20)),
            ("lensVignetteAmount", json!(60)),
            ("lensVignetteEnabled", json!(false)),
            ("exposure", json!(1.0)),
        ] {
            let mut changed = base.clone();
            changed[name] = value;
            assert_eq!(key, placement_key("/a.NEF", &changed), "{name}");
            if name != "exposure" {
                assert_ne!(
                    split_frame_key("/a.NEF", &base),
                    split_frame_key("/a.NEF", &changed),
                    "{name}"
                );
            }
        }
        for (name, value) in [
            ("flipHorizontal", json!(true)),
            ("orientationSteps", json!(1)),
            ("rotation", json!(3.0)),
            ("crop", json!({"x": 1, "y": 2, "width": 3, "height": 4})),
            ("transformVertical", json!(10)),
            ("lensDistortionAmount", json!(50)),
            ("lensTcaAmount", json!(50)),
        ] {
            let mut changed = base.clone();
            changed[name] = value;
            assert_ne!(key, placement_key("/a.NEF", &changed), "{name}");
        }
        assert_ne!(key, placement_key("/b.NEF", &base));
    }

    /// A snapshot compared with shows its local adjustments in the split's
    /// before: a radial layer brightens its part and leaves the rest (the
    /// before once rendered without mask bitmaps, as for the unedited one).
    #[test]
    #[ignore = "needs a GPU"]
    fn the_split_before_shows_a_snapshots_local_adjustments() {
        use crate::app_state::AppState;
        use crate::gpu_processing::GpuContext;
        use crate::state::source::LoadedImage;
        use image::{DynamicImage, Rgb32FImage};
        use std::sync::Arc;

        let context = GpuContext::headless().expect("a GPU");
        let state = AppState::default();
        let gpu = crate::state::gpu::GpuState::default();
        let develop = crate::state::develop::DevelopSession::default();
        let (width, height) = (384, 256);
        let loaded = LoadedImage {
            path: "/split-before.tif".into(),
            image: Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
                width,
                height,
                image::Rgb([0.18, 0.18, 0.18]),
            ))),
            is_raw: false,
            decode: None,
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        };
        let layer = json!({"id": "layer", "name": "Layer", "visible": true, "invert": false,
            "opacity": 100, "adjustments": {"exposure": 2.0},
            "subMasks": [{"id": "radial", "type": "radial", "visible": true, "mode": "additive",
                "parameters": {"centerX": 96.0, "centerY": 128.0, "radiusX": 60.0,
                    "radiusY": 60.0, "rotation": 0.0, "feather": 0.0}}]});
        let render = |recipe: &serde_json::Value| {
            super::develop_split_before(
                &state,
                &gpu,
                &crate::state::luts::LutState::default(),
                &develop,
                &context,
                (&loaded, 1.0, (width, height)),
                recipe,
                width,
                false,
                None,
            )
            .expect("a before")
        };
        let plain = render(&json!({}));
        let snapshot = render(&json!({"masks": [layer]}));
        assert_eq!(snapshot.dimensions(), plain.dimensions());
        let (inside, outside) = ((96, 128), (300, 128));
        let luma = |image: &image::RgbaImage, (x, y): (u32, u32)| image.get_pixel(x, y)[1];
        assert!(
            luma(&snapshot, inside) > luma(&plain, inside) + 40,
            "the layer brightens its part: {} vs {}",
            luma(&snapshot, inside),
            luma(&plain, inside)
        );
        assert_eq!(
            snapshot.get_pixel(outside.0, outside.1),
            plain.get_pixel(outside.0, outside.1)
        );
    }
}

#[cfg(test)]
mod activation_recipe_tests {
    use super::activation_recipe;
    use rawtonic_engine::image_processing::{LUMA_NOISE_VERSION, LUMA_NOISE_VERSION_KEY};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn a_never_edited_photographs_first_frame_reduces_luminance_noise_as_the_editor_does() {
        let tmp = tempfile::tempdir().unwrap();
        let raw = tmp.path().join("p.NEF");
        let sidecar = tmp.path().join("p.NEF.rrdata");
        // No sidecar, an empty recipe, the webview's empty one: new edits.
        for given in [None, Some(json!({})), Some(serde_json::Value::Null)] {
            let recipe = activation_recipe(given, &raw, &sidecar);
            assert_eq!(recipe[LUMA_NOISE_VERSION_KEY], json!(LUMA_NOISE_VERSION));
        }
        // A saved recipe keeps the version it was made with (none: 1).
        let saved = activation_recipe(Some(json!({"exposure": 0.5})), &raw, &sidecar);
        assert!(saved.get(LUMA_NOISE_VERSION_KEY).is_none());
        let saved = activation_recipe(
            Some(json!({"exposure": 0.5, LUMA_NOISE_VERSION_KEY: 1})),
            Path::new(&raw),
            &sidecar,
        );
        assert_eq!(saved[LUMA_NOISE_VERSION_KEY], json!(1));
    }
}

#[cfg(test)]
mod fringe_draft_tests {
    use super::patched_warped_key;
    use serde_json::json;

    #[test]
    fn a_fringe_draft_never_shares_the_finished_full_resolution_image() {
        // A geometry drag at full resolution builds the warped image without
        // the fringe pass's chromatic-aberration stage; the frame after the
        // drag must not take it from the cache.
        let settled = json!({"fringeVersion": 4, "rotation": 1.5});
        let mut draft = settled.clone();
        draft[rawtonic_engine::edge_fringe::DRAFT_KEY] = json!(true);
        assert_ne!(patched_warped_key(&draft), patched_warped_key(&settled));
        // Finished images keep the key they had.
        assert_eq!(
            patched_warped_key(&settled),
            crate::cache_utils::calculate_patched_warped_hash(&settled)
        );
    }
}

#[cfg(test)]
mod region_margin_tests {
    use super::*;

    fn pieces() -> Vec<gpu_processing::Roi> {
        let roi = |x, y, width, height| gpu_processing::Roi {
            x,
            y,
            width,
            height,
        };
        gpu_processing::region_margin_pieces(
            roi(100, 100, 1250, 1000),
            roi(225, 200, 1000, 800),
            REGION_MARGIN_PIECE,
        )
    }

    /// SCOPE100: a drag that begins while the pan margin is drawn waits for
    /// the piece being drawn, not for the rest, and the margin is not shown.
    #[test]
    fn a_newer_request_ends_the_margin_after_the_current_piece() {
        assert!(pieces().len() > 3);
        let drawn = std::cell::Cell::new(0);
        let whole = draw_margin_pieces::<()>(pieces(), &|| drawn.get() == 2, |_| {
            drawn.set(drawn.get() + 1);
            Ok(())
        });
        assert_eq!((whole, drawn.get()), (Ok(false), 2));
        // It comes with the last piece: that margin is out of date too.
        let all = pieces().len();
        drawn.set(0);
        let whole = draw_margin_pieces::<()>(pieces(), &|| drawn.get() == all, |_| {
            drawn.set(drawn.get() + 1);
            Ok(())
        });
        assert_eq!((whole, drawn.get()), (Ok(false), all));
        // Left alone it is drawn whole; a failed piece is no margin.
        assert_eq!(
            draw_margin_pieces::<()>(pieces(), &|| false, |_| Ok(())),
            Ok(true)
        );
        assert_eq!(
            draw_margin_pieces(pieces(), &|| false, |_| Err("lost")),
            Err("lost")
        );
    }
}

#[cfg(test)]
mod preview_memory_tests {
    use super::*;

    #[test]
    fn accepts_full_zoom_from_the_browser_preview_request() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Args {
            browser_full_zoom: Option<bool>,
        }

        let args: Args =
            serde_json::from_str(include_str!("../../src/contracts/browserFullZoom.json")).unwrap();
        assert_eq!(args.browser_full_zoom, Some(true));
        let default: Args = serde_json::from_str("{}").unwrap();
        assert_eq!(default.browser_full_zoom, None);
    }

    #[test]
    fn late_fit_correction_cannot_displace_a_zoom_or_slider_release() {
        let job = |sequence, generation, target| PreviewJob {
            generation,
            sequence,
            adjustments: serde_json::Value::Null,
            is_interactive: false,
            grain_drag: false,
            browser_full_zoom: false,
            target_resolution: Some(target),
            roi: None,
            request_analytics: false,
            compute_waveform: false,
            active_waveform_channel: None,
            mask_overlay: None,
            crop_edit: false,
            region_first: false,
            visible_roi: None,
            responder: tokio::sync::oneshot::channel().0,
        };
        let mut order = PreviewOrder::default();
        order.started(&job(Some(1), 1, 1536));
        let correction = job(None, 1, 1536);
        assert!(!order.stale(&correction));
        order.started(&job(Some(3), 2, 6000));
        assert!(order.stale(&correction));
        // The webview sequence wins over native arrival order. A fresh
        // activation or an explicit return to Fit may still be smaller.
        assert!(order.stale(&job(Some(2), 3, 3840)));
        assert!(!order.stale(&job(None, 4, 1536)));
        assert!(!order.stale(&job(Some(4), 4, 1536)));
    }

    #[test]
    fn only_final_fit_frames_warm_the_drag_draft_source() {
        let job =
            |is_interactive: bool, roi: Option<(f32, f32, f32, f32)>, crop_edit: bool| PreviewJob {
                generation: 3,
                sequence: None,
                adjustments: serde_json::json!({"exposure": 1.0}),
                is_interactive,
                grain_drag: false,
                browser_full_zoom: false,
                target_resolution: Some(1920),
                roi,
                request_analytics: true,
                compute_waveform: false,
                active_waveform_channel: None,
                mask_overlay: None,
                crop_edit,
                region_first: false,
                visible_roi: None,
                responder: tokio::sync::oneshot::channel().0,
            };
        let warm = draft_warmup_of(&job(false, None, false));
        assert_eq!(warm.is_some(), cfg!(target_os = "linux"));
        if let Some(warm) = warm {
            assert_eq!(warm.adjustments, serde_json::json!({"exposure": 1.0}));
            assert_eq!((warm.target_resolution, warm.generation), (Some(1920), 3));
        }
        assert!(draft_warmup_of(&job(true, None, false)).is_none());
        assert!(draft_warmup_of(&job(false, Some((0.0, 0.0, 0.5, 0.5)), false)).is_none());
        assert!(draft_warmup_of(&job(false, None, true)).is_none());
    }

    #[test]
    fn a_region_at_the_frames_edge_ends_inside_it() {
        // The padded region at the right edge of a 6000 px frame: rounding
        // its origin and size apart gave 2793 + 3208 = 6001.
        let (x, width) = (2792.5_f32 / 6000.0, 3207.5_f32 / 6000.0);
        assert_eq!(
            (x * 6000.0).round() as u32 + (width * 6000.0).round() as u32,
            6001
        );
        let roi = pixel_region((x, 0.1, width, 0.5), 6000, 4000).unwrap();
        assert_eq!(roi.x + roi.width, 6000);
        assert_eq!((roi.y, roi.height), (400, 2000));
        assert!(pixel_region((0.2, 0.2, 0.0, 0.5), 6000, 4000).is_none());
        let whole = pixel_region((-0.01, -0.01, 1.05, 1.05), 300, 200).unwrap();
        assert_eq!(
            (whole.x, whole.y, whole.width, whole.height),
            (0, 0, 300, 200)
        );
    }

    #[test]
    fn only_a_settled_full_zoom_browser_frame_is_a_region_frame() {
        assert!(browser_region_frame(false, true, false, true));
        // Drags keep their JPEG region, fit frames their whole lossless frame.
        assert!(!browser_region_frame(true, true, false, true));
        assert!(!browser_region_frame(false, false, false, true));
        // The crop tool's uncropped frame, a whole view.
        assert!(!browser_region_frame(false, true, true, true));
        assert!(!browser_region_frame(false, true, false, false));
    }

    #[test]
    fn only_a_zoomed_final_frame_can_show_its_region_first() {
        let job = |region_first: bool,
                   is_interactive: bool,
                   roi: Option<(f32, f32, f32, f32)>,
                   crop_edit: bool| PreviewJob {
            generation: 1,
            sequence: None,
            adjustments: serde_json::json!({}),
            is_interactive,
            grain_drag: false,
            browser_full_zoom: false,
            target_resolution: Some(4000),
            roi,
            request_analytics: true,
            compute_waveform: false,
            active_waveform_channel: None,
            mask_overlay: None,
            crop_edit,
            region_first,
            visible_roi: None,
            responder: tokio::sync::oneshot::channel().0,
        };
        let zoomed = Some((0.25, 0.25, 0.3, 0.3));
        assert!(region_first_eligible(&job(true, false, zoomed, false)));
        let mut actual = job(true, false, zoomed, false);
        actual.browser_full_zoom = true;
        assert!(!region_first_eligible(&actual));
        assert!(!region_first_eligible(&job(false, false, zoomed, false)));
        assert!(!region_first_eligible(&job(true, false, None, false)));
        assert!(!region_first_eligible(&job(true, true, zoomed, false)));
        assert!(!region_first_eligible(&job(true, false, zoomed, true)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_settled_full_zoom_frame_asking_for_analytics_gets_the_whole_frame_s() {
        let job = |is_interactive: bool,
                   browser_full_zoom: bool,
                   request_analytics: bool,
                   roi: Option<(f32, f32, f32, f32)>| PreviewJob {
            generation: 1,
            sequence: None,
            adjustments: serde_json::json!({"exposure": 1}),
            is_interactive,
            grain_drag: false,
            browser_full_zoom,
            target_resolution: Some(6000),
            roi,
            request_analytics,
            compute_waveform: true,
            active_waveform_channel: None,
            mask_overlay: None,
            crop_edit: false,
            region_first: false,
            visible_roi: None,
            responder: tokio::sync::oneshot::channel().0,
        };
        let pass_of = |job: &PreviewJob| analytics_pass_of(job, 7);
        let zoomed = Some((0.25, 0.25, 0.3, 0.3));
        let pass = pass_of(&job(false, true, true, zoomed)).expect("a pass");
        assert_eq!(pass.roi, zoomed);
        assert!(pass.compute_waveform);
        assert_eq!(pass.load_generation, 7);
        assert_eq!(pass.adjustments, serde_json::json!({"exposure": 1}));
        // Drags keep the sampled scopes; fit frames and frames without
        // analytics carry their own.
        assert!(pass_of(&job(true, true, true, zoomed)).is_none());
        assert!(pass_of(&job(false, false, true, zoomed)).is_none());
        assert!(pass_of(&job(false, true, false, zoomed)).is_none());
        assert!(pass_of(&job(false, true, true, None)).is_none());
    }

    #[test]
    fn only_drags_of_other_controls_take_coarser_grain() {
        // G76/GRN6: a drag of Grain Amount, Size or Roughness shows every
        // pixel's grain; a drag of any other control takes the grain per
        // block (4 x 4 below 1080 px, the GPU's `grain_block_shift`); the
        // settled frame and Full Resolution live quality are exact.
        let other = drag_effects(true, "high", false);
        assert!(other.half_grain && other.half_terms);
        let grain = drag_effects(true, "high", true);
        assert!(!grain.half_grain && grain.half_terms);
        assert_eq!(drag_effects(false, "high", false), Default::default());
        assert_eq!(drag_effects(true, "full", false), Default::default());
    }

    #[test]
    fn a_smaller_drag_frame_renders_the_base_reduced() {
        assert_eq!(
            reduced_drag_divisor(true, 1608, 1024),
            Some(1608.0 / 1024.0)
        );
        // Settled frames and drags at the base's size or larger keep the
        // base's rules.
        assert_eq!(reduced_drag_divisor(false, 1608, 1024), None);
        assert_eq!(reduced_drag_divisor(true, 1608, 1608), None);
        assert_eq!(reduced_drag_divisor(true, 1024, 1608), None);
    }

    #[test]
    #[ignore = "requires a native GPU; renders headlessly"]
    fn preview_job_reduces_the_cached_base_at_the_requested_live_quality() {
        let gpu = crate::state::gpu::GpuState::default();
        let started =
            rawtonic_gpu::device_start::start_device(|_| None, wgpu::Backends::empty(), |_| {})
                .unwrap();
        let context = gpu_processing::GpuContext {
            device: Arc::new(started.device),
            queue: Arc::new(started.queue),
            limits: started.adapter.limits(),
            display: Default::default(),
            display_space: Default::default(),
        };
        let state = AppState::default();
        *state.source.original_image.lock().unwrap() = Some(LoadedImage {
            path: "preview-test.png".to_string(),
            image: Arc::new(DynamicImage::new_rgb32f(2400, 1200)),
            is_raw: false,
            decode: None,
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        });
        let develop = DevelopSession::default();
        let render = |quality: &str, is_interactive, size, exposure| {
            process_preview_job(
                PreviewJobContext {
                    app_handle: None,
                    gpu: &gpu,
                    context: &context,
                    settings: &crate::app_settings::AppSettings {
                        live_preview_quality: Some(quality.to_owned()),
                        ..Default::default()
                    },
                    visible_roi: None,
                },
                &state,
                &develop,
                serde_json::json!({ "grainAmount": 40, "exposure": exposure }),
                is_interactive,
                false,
                Some(size),
                None,
                false,
                false,
                None,
                None,
                false,
                false,
                0,
                FramePass::Requested,
            )
            .unwrap()
        };
        render("high", false, 2400, 0.0);
        let cached = || {
            develop
                .cached_preview
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .clone()
        };
        let settled = cached().image;

        // Exercise the real job and its encoded output. High and Performance
        // both apply to the requested 1920 px, even when reusing a 2400 px base.
        let (high, performance) = if cfg!(target_os = "linux") {
            (1536, 1024)
        } else {
            (1920, 1280)
        };
        for (quality, expected) in [("high", high), ("performance", performance)] {
            let frame = render(quality, true, 1920, 0.25);
            let jpeg = image::load_from_memory(&frame[24..]).unwrap();
            assert_eq!(jpeg.dimensions(), (expected, expected / 2), "{quality}");
            assert!(Arc::ptr_eq(&cached().image, &settled));
        }
        render("performance", false, 2400, 0.25);
        assert!(Arc::ptr_eq(&cached().image, &settled));
    }

    #[test]
    fn browser_drag_limits_work_without_reducing_explicit_full_quality() {
        assert_eq!(browser_interactive_divisor(6000, "full", 1.0), 1.0);
        assert_eq!(
            browser_interactive_divisor(6000, "high", 1.4),
            6000.0 / 1536.0
        );
        assert_eq!(browser_interactive_divisor(4096, "performance", 1.8), 4.0);
        assert_eq!(browser_interactive_divisor(1024, "high", 1.0), 1.0);
        assert_eq!(browser_interactive_divisor(1024, "high", 1.4), 1.4);
    }

    #[test]
    fn browser_preview_keeps_odd_dimensions_rgb_order_and_ignores_alpha() {
        let image = image::RgbaImage::from_fn(17, 9, |x, _| {
            image::Rgba(if x < 8 {
                [220, 30, 60, 0]
            } else {
                [25, 70, 210, 255]
            })
        });
        for quality in [65, 75, 85, 94] {
            let bytes = encode_browser_preview(&image, quality).unwrap();
            assert_eq!(
                turbojpeg::read_header(&bytes).unwrap().subsamp,
                turbojpeg::Subsamp::None
            );
            let decoded = image::load_from_memory(&bytes).unwrap().to_rgb8();
            assert_eq!(decoded.dimensions(), (17, 9));
            for (x, expected) in [(2, [220u8, 30, 60]), (14, [25, 70, 210])] {
                for (actual, expected) in decoded.get_pixel(x, 4).0.into_iter().zip(expected) {
                    assert!(
                        actual.abs_diff(expected) <= 8,
                        "RGB channel changed: {actual} vs {expected}"
                    );
                }
            }
        }
    }

    /// The full-resolution path: warp and transform the source, then
    /// downscale (what fit-size previews did before the reduced path).
    fn full_resolution_preview(
        source: &DynamicImage,
        adjustments: &serde_json::Value,
        preview_dim: u32,
    ) -> preview_cache::PreviewBase {
        let source =
            rawtonic_engine::image_loader::prepare_render_base(source, adjustments, true).unwrap();
        let warped = apply_geometry_warp(
            source,
            &rawtonic_engine::negative::converted_base_recipe(adjustments),
            true,
        )
        .unwrap();
        let warped =
            rawtonic_engine::edge_fringe::apply_for_recipe(warped, adjustments, 1.0).unwrap();
        let (transformed, offset) =
            crate::adjustment_utils::apply_spatial_transformations(warped, adjustments);
        let full_width = transformed.width();
        let image = shared_preview_at_resolution(&Arc::new(transformed.into_owned()), preview_dim);
        preview_cache::PreviewBase {
            scale: image.width() as f32 / full_width as f32,
            image,
            unscaled_crop_offset: offset,
            measures: None,
        }
    }

    #[test]
    fn an_offline_standard_preview_is_retouched_at_its_resolution() {
        // A 600 x 400 Standard preview of a 3000 x 2000 photograph with a
        // dark dot at full-resolution (1500, 1000).
        let proxy = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(600, 400, |x, y| {
            let d = ((x as f32 - 300.0).powi(2) + (y as f32 - 200.0).powi(2)).sqrt();
            let v = if d < 4.0 {
                0.02
            } else {
                0.3 + x as f32 / 6000.0
            };
            image::Rgb([v, v, v])
        }));
        let healed = serde_json::json!({"spots": [
            {"x": 1500.0, "y": 1000.0, "radius": 40.0, "sourceX": 1200.0, "sourceY": 1000.0}
        ]});
        for (adjustments, dot) in [(serde_json::json!({}), true), (healed, false)] {
            let base = reduced_preview_base(&proxy, 0.2, 3000, 2000, &adjustments, true, 640, 0.2)
                .unwrap()
                .image
                .to_rgb32f();
            assert_eq!(base.dimensions(), (600, 400));
            assert_eq!(base.get_pixel(300, 200)[0] < 0.1, dot);
        }
    }

    #[test]
    fn reduction_reuses_only_the_same_decode_and_size_and_can_be_reclaimed() {
        use crate::state::develop::Scope;

        let develop = DevelopSession::default();
        let source = Arc::new(DynamicImage::new_rgb32f(240, 160));
        let same_size = Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            240,
            160,
            image::Rgb([0.25, 0.4, 0.8]),
        )));
        let get = |photo, size| reduced_source(&develop, photo, size, true);
        let first = get(&source, (120, 80));
        assert!(Arc::ptr_eq(&first, &get(&source, (120, 80))));
        assert_eq!(Arc::strong_count(&source), 1);
        assert_eq!(develop.releasable_reduction_bytes(), 0);
        let bytes = first.as_bytes().len() as u64;
        drop(first);
        assert_eq!(develop.releasable_reduction_bytes(), bytes);
        // Another photo or another decode of the same file.
        let other = get(&same_size, (120, 80));
        assert!(other.as_bytes() == resample_f32_image(&same_size, 120, 80).as_bytes());
        let drag = get(&same_size, (60, 40));
        assert_eq!(drag.dimensions(), (60, 40));
        for _ in 0..3 {
            assert!(Arc::ptr_eq(&other, &get(&same_size, (120, 80))));
            assert!(Arc::ptr_eq(&drag, &get(&same_size, (60, 40))));
        }
        drop(drag);
        assert_eq!(develop.releasable_reduction_bytes(), bytes / 4);
        drop(other);
        assert_eq!(develop.releasable_reduction_bytes(), bytes + bytes / 4);
        // A third size replaces the less recently used one.
        let _ = get(&same_size, (30, 20));
        assert_eq!(develop.releasable_reduction_bytes(), bytes / 4 + bytes / 16);
        // A negative draft retains just its own size, even on a hit.
        let _ = reduced_source(&develop, &same_size, (60, 40), false);
        assert_eq!(develop.releasable_reduction_bytes(), bytes / 4);
        for scope in [Scope::Source, Scope::Decoder] {
            let _ = get(&source, (120, 80));
            develop.invalidate(scope);
            assert!(develop.reduced_source.lock().unwrap().is_empty());
        }
        let _ = get(&source, (120, 80));
        develop.release_rebuildable(false);
        assert!(develop.reduced_source.lock().unwrap().is_empty());
        assert!(!keep_reduction((2880, 1920), 8 << 30));
        assert!(keep_reduction((2880, 1920), 16 << 30));
        assert!(!keep_reduction((8000, 6000), 16 << 30));
        assert!(reductions_fit_together((2880, 1920), (2056, 1371)));
        assert!(!reductions_fit_together((3200, 3200), (2286, 2286)));
    }

    #[test]
    fn a_reused_reduction_matches_fresh_pixels_across_edits_and_undo() {
        use serde_json::json;

        let develop = DevelopSession::default();
        let source = Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(
            480,
            320,
            |x, y| {
                image::Rgb([
                    x as f32 / 480.0,
                    y as f32 / 320.0,
                    ((x + y) % 7) as f32 / 8.0,
                ])
            },
        )));
        let kept = reduced_source(&develop, &source, (240, 160), true);
        let geometry = json!({"transformVertical": 14, "transformScale": 108});
        let mut lens = geometry.clone();
        lens["lensDistortionEnabled"] = json!(true);
        lens["lensDistortionParams"] = json!({"k1": -0.04, "k2": 0.01, "k3": 0.0, "model": 0});
        lens["lensDistortionAmount"] = json!(100);
        let mut negative = geometry.clone();
        negative["negative"] = json!({"version": 1, "enabled": true, "type": "color",
            "base": [0.7, 0.42, 0.25], "highlight": [0.05, 0.03, 0.017], "exposure": 0.4});
        // A virtual copy can share the decode but has its own recipe.
        for recipe in [
            json!({}),
            geometry.clone(),
            lens,
            negative,
            json!({"orientationSteps": 1, "crop": {"x": 20, "y": 30, "width": 240, "height": 380}}),
            json!({"spots": [{"x": 120, "y": 130, "radius": 20, "sourceX": 210, "sourceY": 160}]}),
            geometry,
        ] {
            let fresh =
                reduced_preview_base(&source, 1.0, 480, 320, &recipe, true, 192, 0.5).unwrap();
            let reused =
                reduced_preview_base_cached(&develop, &source, 480, 320, &recipe, true, 192, 0.5)
                    .unwrap();
            assert_eq!(reused.image.dimensions(), fresh.image.dimensions());
            assert!(
                reused.image.as_bytes() == fresh.image.as_bytes(),
                "{recipe}"
            );
            assert_eq!(reused.unscaled_crop_offset, fresh.unscaled_crop_offset);
            assert_eq!(reused.scale, fresh.scale);
        }
        assert!(Arc::ptr_eq(
            &kept,
            &reduced_source(&develop, &source, (240, 160), true)
        ));
    }

    #[test]
    fn reduced_previews_match_full_resolution_previews() {
        // Smooth detail with a sharp edge, 3000 × 2000.
        let source = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(3000, 2000, |x, y| {
            let fx = x as f32 / 3000.0;
            let fy = y as f32 / 2000.0;
            let edge = if x > 1500 { 0.8 } else { 0.2 };
            image::Rgb([fx, fy, edge * (0.5 + 0.5 * (fx * 9.0).sin())])
        }));
        let lens = serde_json::json!({
            "lensDistortionEnabled": true,
            "lensVignetteEnabled": true,
            "lensDistortionParams": {"k1": -0.04, "k2": 0.01, "k3": 0.0, "model": 0,
                "vig_k1": -0.3, "vig_k2": 0.05, "vig_k3": 0.0},
            "lensDistortionAmount": 100,
            "lensVignetteAmount": 100,
        });
        let mut cropped = lens.clone();
        cropped["crop"] =
            serde_json::json!({"x": 300.5, "y": 210.0, "width": 2100.0, "height": 1400.0});
        cropped["rotation"] = serde_json::json!(2.5);
        for adjustments in [serde_json::json!({}), lens, cropped] {
            let scale = reduced_preview_scale(3000, 2000, &adjustments, 640).expect("reduced");
            let reduced =
                reduced_preview_base(&source, 1.0, 3000, 2000, &adjustments, true, 640, scale)
                    .unwrap();
            let full = full_resolution_preview(&source, &adjustments, 640);
            // Sizes may differ by a rounding pixel (resampled twice).
            let (rw, rh) = reduced.image.dimensions();
            let (fw, fh) = full.image.dimensions();
            assert!(
                rw.abs_diff(fw) <= 1 && rh.abs_diff(fh) <= 1,
                "{rw}×{rh} vs {fw}×{fh}"
            );
            assert!(
                (reduced.scale - full.scale).abs() / full.scale < 0.01,
                "{} vs {}",
                reduced.scale,
                full.scale
            );
            assert_eq!(reduced.unscaled_crop_offset, full.unscaled_crop_offset);
            let (a, b) = (reduced.image.to_rgb32f(), full.image.to_rgb32f());
            let (w, h) = (rw.min(fw), rh.min(fh));
            let mut sum = 0.0;
            for y in 0..h {
                for x in 0..w {
                    let (p, q) = (a.get_pixel(x, y).0, b.get_pixel(x, y).0);
                    sum += (0..3).map(|c| (p[c] - q[c]).abs()).sum::<f32>() / 3.0;
                }
            }
            let mean = sum / (w * h) as f32;
            assert!(mean < 0.01, "mean difference {mean} for {adjustments}");
        }
    }

    /// A film negative's reduced preview converts before reducing (and
    /// corrects vignetting on the scan once), recomputes positive
    /// `DecodeMeasures`, and matches what the full-resolution path shows,
    /// grain included, also retouched (converted, then retouched, as exports).
    #[test]
    fn reduced_negative_previews_match_full_resolution_previews() {
        // A negative with pixel-sized grain (±30 % transmittance) over a
        // density ramp, 3000 × 2000.
        let source = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(3000, 2000, |x, y| {
            let grain = if (x + y) % 2 == 0 { 1.3 } else { 0.7 };
            let t = 0.05 + 0.6 * (x as f32 / 3000.0);
            image::Rgb([t * grain, 0.6 * t * grain, 0.35 * t * grain])
        }));
        let negative = serde_json::json!({"version": 1, "enabled": true, "type": "color",
            "base": [0.7, 0.42, 0.25], "highlight": [0.05, 0.03, 0.017]});
        let mut plain = serde_json::json!({ "negative": negative.clone() });
        let mut lens = serde_json::json!({
            "lensVignetteEnabled": true,
            "lensDistortionParams": {"vig_k1": -0.3, "vig_k2": 0.05, "vig_k3": 0.0},
            "lensVignetteAmount": 100,
            "crop": {"x": 300.0, "y": 200.0, "width": 2100.0, "height": 1400.0},
        });
        lens["negative"] = negative;
        // Retouched too: the reduced preview converts, then retouches, as
        // the export (`prepare_render_base`).
        let mut spotted = lens.clone();
        spotted["spots"] = serde_json::json!([{"x": 900.0, "y": 700.0, "radius": 40.0,
            "sourceX": 1300.0, "sourceY": 700.0, "mode": "heal"}]);
        assert!(rawtonic_engine::spot_removal::has_spots(&spotted));
        for adjustments in [&mut plain, &mut lens, &mut spotted] {
            // (The editor builds healed spots at full resolution; the
            // reduced path, for proxies and cells, retouches at its scale.)
            let mut unspotted = adjustments.clone();
            unspotted.as_object_mut().unwrap().remove("spots");
            let scale = reduced_preview_scale(3000, 2000, &unspotted, 640).expect("reduced");
            let reduced =
                reduced_preview_base(&source, 1.0, 3000, 2000, adjustments, true, 640, scale)
                    .unwrap();
            assert!(
                reduced.measures.is_some(),
                "positive DecodeMeasures must be recomputed for active negative"
            );
            let full = full_resolution_preview(&source, adjustments, 640);
            let (a, b) = (reduced.image.to_rgb32f(), full.image.to_rgb32f());
            let (w, h) = (a.width().min(b.width()), a.height().min(b.height()));
            let mut sum = 0.0f64;
            for y in 0..h {
                for x in 0..w {
                    let (p, q) = (a.get_pixel(x, y).0, b.get_pixel(x, y).0);
                    sum += (0..3).map(|c| (p[c] / q[c]).ln().abs() as f64).sum::<f64>() / 3.0;
                }
            }
            let mean = sum / (w * h) as f64;
            assert!(mean < 0.02, "mean log difference {mean} for {adjustments}");
        }
    }

    /// A drag's draft of a film negative (`negative::DRAFT_KEY`) converts
    /// the reduced scan and measures that frame: same size, placement and
    /// scale as the finished base, close to it in pixels and measures, and
    /// never cached as the finished base.
    #[test]
    fn a_negative_drag_draft_converts_the_reduced_scan_close_to_the_finished_base() {
        let source = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(3000, 2000, |x, y| {
            let t = 0.05 + 0.6 * (x as f32 / 3000.0) * (0.8 + 0.2 * (y as f32 / 2000.0));
            image::Rgb([t, 0.6 * t, 0.35 * t])
        }));
        let mut recipe = serde_json::json!({
            "lensVignetteEnabled": true,
            "lensDistortionParams": {"vig_k1": -0.3, "vig_k2": 0.05, "vig_k3": 0.0},
            "lensVignetteAmount": 100,
            "crop": {"x": 300.0, "y": 200.0, "width": 2100.0, "height": 1400.0},
            "rotation": 1.5,
        });
        recipe["negative"] = serde_json::json!({"version": 1, "enabled": true, "type": "color",
            "base": [0.7, 0.42, 0.25], "highlight": [0.05, 0.03, 0.017], "exposure": 0.4});
        let mut draft_recipe = recipe.clone();
        draft_recipe[rawtonic_engine::negative::DRAFT_KEY] = serde_json::json!(true);
        assert!(rawtonic_engine::negative::is_draft(&draft_recipe));
        assert!(!rawtonic_engine::negative::is_draft(&recipe));
        let scale = reduced_preview_scale(3000, 2000, &recipe, 640).expect("reduced");
        let base = |adjustments: &serde_json::Value| {
            reduced_preview_base(&source, 1.0, 3000, 2000, adjustments, true, 640, scale).unwrap()
        };
        let (finished, draft) = (base(&recipe), base(&draft_recipe));
        assert_eq!(draft.image.dimensions(), finished.image.dimensions());
        assert_eq!(draft.unscaled_crop_offset, finished.unscaled_crop_offset);
        assert!((draft.scale - finished.scale).abs() / finished.scale < 1e-6);
        let (a, b) = (draft.image.to_rgb32f(), finished.image.to_rgb32f());
        let mut sum = 0.0f64;
        for (p, q) in a.pixels().zip(b.pixels()) {
            sum += (0..3)
                .map(|c| (p.0[c].max(1e-6) / q.0[c].max(1e-6)).ln().abs() as f64)
                .sum::<f64>()
                / 3.0;
        }
        let mean = sum / (a.width() * a.height()) as f64;
        assert!(mean < 0.02, "mean log difference {mean}");
        // The draft's measures are its frame's, the finished base's the
        // full-resolution positive's (as exports measure).
        let (dm, fm) = (
            draft.measures.expect("draft"),
            finished.measures.expect("finished"),
        );
        let positive =
            rawtonic_engine::negative::apply_for_recipe(Cow::Borrowed(&source), &recipe, true);
        assert_eq!(
            fm,
            rawtonic_engine::negative::positive_measures(&positive, &recipe, true)
        );
        assert_eq!(dm.airlight.is_some(), fm.airlight.is_some());
        assert_eq!(dm.noise_level.is_some(), fm.noise_level.is_some());
        // The editor's path reduces the scan once per drag and builds the
        // same draft from it.
        let develop = DevelopSession::default();
        let shared = Arc::new(source.clone());
        let cached = |adjustments: &serde_json::Value| {
            reduced_preview_base_cached(
                &develop,
                &shared,
                3000,
                2000,
                adjustments,
                true,
                640,
                scale,
            )
            .unwrap()
        };
        let first = cached(&draft_recipe);
        assert_eq!(first.image.to_rgb32f(), a);
        let kept = Arc::clone(&develop.reduced_source.lock().unwrap()[0].2);
        let mut brighter = draft_recipe.clone();
        brighter["negative"]["exposure"] = serde_json::json!(0.8);
        let next = cached(&brighter);
        assert_ne!(next.image.to_rgb32f(), a);
        assert!(Arc::ptr_eq(
            &kept,
            &develop.reduced_source.lock().unwrap()[0].2
        ));
        // Kept apart from the finished base and from a fringe draft.
        let key = preview_cache::preparation_key(&recipe);
        assert_ne!(preview_cache::negative_draft_key(key), key);
        assert_ne!(
            preview_cache::negative_draft_key(key),
            preview_cache::fringe_draft_key(key)
        );
    }

    /// Timing of a fit-view preview with face retouch on a 51 MP source:
    /// `FACE_RECIPE` = a render harness JSON (ai_faces'
    /// renders_face_retouch_of_real_photos) of a 4000 px wide photo,
    /// `FACE_SETTINGS` the sliders. Prints each step's time.
    #[test]
    #[ignore]
    fn times_face_retouch_previews() {
        let Some(path) = std::env::var_os("FACE_RECIPE") else {
            eprintln!("SKIP: FACE_RECIPE is needed");
            return;
        };
        let data: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (w, h) = (8256u32, 6192u32);
        let mut adjustments = serde_json::json!({"faceRetouch": data["faceRetouch"].clone()});
        adjustments["faceRetouch"]["settings"] = std::env::var("FACE_SETTINGS")
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(serde_json::json!({"blemishes": 60, "evenSkin": 60}));
        let adjustments =
            rawtonic_engine::face_retouch::scaled_recipe(&adjustments, 8256.0 / 4000.0);
        let source = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(w, h, |x, y| {
            let t = (((x * 7 + y * 13) % 5) as f32 - 2.0) * 0.004;
            image::Rgb([0.24 + t, 0.18 + t, 0.15 + t])
        }));
        let dim: u32 = std::env::var("PREVIEW_DIM")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1024);
        let scale = reduced_preview_scale(w, h, &adjustments, dim).expect("reduced");
        for round in 0..3 {
            let start = std::time::Instant::now();
            let reduced = crate::image_processing::downscale_f32_image(
                &source,
                (w as f32 * scale).round() as u32,
                (h as f32 * scale).round() as u32,
            );
            let downscale = start.elapsed();
            let start = std::time::Instant::now();
            let s = reduced.width() as f32 / w as f32;
            let _ =
                crate::image_loader::composite_patches_on_scaled_image(&reduced, &adjustments, s)
                    .unwrap();
            let retouch = start.elapsed();
            let start = std::time::Instant::now();
            let _ =
                reduced_preview_base(&source, 1.0, w, h, &adjustments, true, dim, scale).unwrap();
            let whole = start.elapsed();
            println!(
                "round {round}: preview {}×{}: downscale {:.0} ms, face retouch {:.0} ms, whole reduced base {:.0} ms",
                reduced.width(),
                reduced.height(),
                downscale.as_secs_f64() * 1e3,
                retouch.as_secs_f64() * 1e3,
                whole.as_secs_f64() * 1e3
            );
        }
    }

    #[test]
    fn previews_close_to_full_resolution_keep_the_full_path() {
        assert!(reduced_preview_scale(3000, 2000, &serde_json::json!({}), 2560).is_none());
        let tight = serde_json::json!({"crop": {"x": 0, "y": 0, "width": 900, "height": 600}});
        assert!(reduced_preview_scale(3000, 2000, &tight, 640).is_none());
        let patched = serde_json::json!({"aiPatches": [{"id": "p"}]});
        assert!(reduced_preview_scale(3000, 2000, &patched, 640).is_none());
        // Face retouch scales with the preview.
        let faces = serde_json::json!({"faceRetouch": {"settings": {"evenSkin": 50},
            "faces": [{"crop": [1, 0, 0, 0, 1, 0], "size": 8, "eyeDistance": 100,
                "skin": ""}]}});
        assert!(reduced_preview_scale(3000, 2000, &faces, 640).is_some());
    }

    #[test]
    fn no_op_geometry_reuses_the_original_pixel_buffer() {
        let loaded = LoadedImage {
            path: "memory-fixture".into(),
            image: Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::new(12, 8))),
            is_raw: true,
            decode: None,
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        };
        let result = compute_patched_and_warped(&loaded, &serde_json::json!({})).unwrap();
        assert!(Arc::ptr_eq(&loaded.image, &result));
    }

    #[test]
    fn previews_of_photos_over_the_texture_limit_are_downsampled_to_it() {
        // A 100 % view of a 40 000 px panorama asks for its full size.
        let limit = 64;
        let dim = preview_dim_within_limit(400, limit);
        assert_eq!(dim, limit);
        assert_eq!(preview_dim_within_limit(48, limit), 48);
        let panorama = Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::new(400, 90)));
        let preview = shared_preview_at_resolution(&panorama, dim);
        assert!(preview.width() <= limit && preview.height() <= limit);
        assert_eq!(preview.width(), limit);
        let reduced = reduced_preview_scale(400, 90, &serde_json::json!({}), dim).unwrap();
        let base = reduced_preview_base(
            &panorama,
            1.0,
            400,
            90,
            &serde_json::json!({}),
            true,
            dim,
            reduced,
        )
        .unwrap();
        assert!(base.image.width() <= limit && base.image.height() <= limit);
    }

    #[test]
    fn native_resolution_preview_shares_pixels_without_upsampling() {
        let original = Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(
            12,
            8,
            |x, y| image::Rgb([x as f32 / 12.0, y as f32 / 8.0, 0.25]),
        )));
        for resolution in [12, 24] {
            let preview = shared_preview_at_resolution(&original, resolution);
            assert!(Arc::ptr_eq(&original, &preview));
            assert_eq!(preview.dimensions(), (12, 8));
        }
        let reduced = shared_preview_at_resolution(&original, 6);
        assert_eq!(reduced.dimensions(), (6, 4));
        // Reduced as the export resizes (TPX2), not area-averaged.
        assert_eq!(
            reduced.as_bytes(),
            resample_f32_image(&original, 6, 6).as_bytes()
        );
    }
    #[test]
    fn final_preview_defers_interactive_resampling_and_preserves_prepared_pixels() {
        // A colour beyond sRGB (negative red) in one corner.
        let original = Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(
            12,
            8,
            |x, y| {
                image::Rgb(if x < 3 && y < 3 {
                    [-0.1, 0.1, 0.8]
                } else {
                    [0.0; 3]
                })
            },
        )));
        assert!(prepare_interactive_preview(&original, 12, 1.4, false, None).is_none());
        let full = prepare_interactive_preview(&original, 12, 1.0, true, None).unwrap();
        assert!(Arc::ptr_eq(&original, &full));
        let small = prepare_interactive_preview(&original, 12, 1.4, true, None).unwrap();
        assert_eq!(
            small.as_bytes(),
            rawtonic_engine::image_processing::downscale_f32_image_signed(&original, 8, 5)
                .as_bytes()
        );
        assert!(small.to_rgb32f().get_pixel(0, 0)[0] < -0.05);
        for interactive in [false, true] {
            let cached =
                prepare_interactive_preview(&original, 12, 1.4, interactive, Some(&small)).unwrap();
            assert!(Arc::ptr_eq(&small, &cached));
        }
    }
}

#[cfg(test)]
mod face_path_tests {
    use super::*;

    #[test]
    fn closed_mouth_teeth_preserves_fit_base_at_color_zero() {
        let dims = (640, 480);
        let source = Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(
            dims.0,
            dims.1,
            |x, y| {
                let level = if (x / 7 + y / 9) % 2 == 0 { 0.25 } else { 0.75 };
                image::Rgb([level; 3])
            },
        )));
        let off = serde_json::json!({
            "fringeVersion": 1, "colorNoiseReduction": 0, "lumaNoiseReduction": 0,
            "lensDistortionEnabled": true, "lensDistortionAmount": 100,
            "lensDistortionParams": {"k1": -0.075, "model": 0}
        });
        let mut on = off.clone();
        on["faceRetouch"] = serde_json::json!({
            "settings": {"teethBrightness": 100},
            "faces": [{"crop": [1.0, 0.0, 20.0, 0.0, 1.0, 20.0],
                       "size": 100, "eyeDistance": 80.0, "skin": ""}]
        });
        let dim = 256;
        let scale = reduced_preview_scale(dims.0, dims.1, &off, dim).unwrap();
        let build = |recipe: &serde_json::Value, input: Option<&image::Rgb32FImage>| {
            build_reduced_preview_base(
                &source, 1.0, dims, recipe, true, dim, scale, false, input, None,
            )
            .unwrap()
            .image
        };
        let with_teeth = build(&on, None);
        assert!(
            with_teeth.as_rgb32f() == build(&off, None).as_rgb32f(),
            "the uncorrected base path itself is unchanged"
        );
        let warped = apply_geometry_warp(Cow::Borrowed(source.as_ref()), &off, true).unwrap();
        let input = rawtonic_engine::edge_fringe::apply_for_recipe(warped, &off, 1.0).unwrap();
        let (w, h) = reduced_base_dims(dims, scale);
        let input = rawtonic_engine::lanczos::resize_wide_gamut(input.as_rgb32f().unwrap(), w, h);
        let effective_base = |recipe: &serde_json::Value| {
            let adjustments = rawtonic_engine::image_processing::get_all_adjustments_from_json(
                recipe, true, None,
            );
            let input =
                crate::color_noise_view::applies(&adjustments, recipe, true).then_some(&input);
            build(recipe, input)
        };
        let baseline = effective_base(&off);
        let baseline = baseline.as_rgb32f().unwrap();
        let edited = effective_base(&on);
        let edited = edited.as_rgb32f().unwrap();
        let outside_changed = baseline
            .enumerate_pixels()
            .filter(|(x, y, p)| *x >= 160 && *y >= 120 && edited.get_pixel(*x, *y) != *p)
            .count();
        assert_eq!(outside_changed, 0, "pixels far from the face changed");
        assert_eq!(
            baseline.as_raw(),
            edited.as_raw(),
            "a closed mouth has no effect"
        );

        // The same base still shows a visible effect when there are teeth.
        on["faceRetouch"]["faces"][0]["parsedTeeth"] =
            serde_json::json!([[[35, 36], [104, 36], [104, 88], [35, 88]]]);
        let open = effective_base(&on);
        let open = open.as_rgb32f().unwrap();
        let mut changed = 0;
        for (x, y, pixel) in baseline.enumerate_pixels() {
            if pixel != open.get_pixel(x, y) {
                assert!(x < 70 && y < 60, "change outside the mouth at {x}, {y}");
                changed += 1;
            }
        }
        assert!(changed > 0, "visible teeth must respond");
    }

    /// Compare the production corrected Fit base and full export on a private RAW.
    /// Use FACE_FIT_RAW and FACE_MODELS plus the local ONNX runtime.
    #[test]
    #[ignore = "needs a portrait RAW, the face models and a native GPU"]
    fn face_fit_compares_to_a_reduced_export() {
        use rawtonic_engine::image_loader::{BaseImageOptions, load_base_image_measured};
        use rawtonic_engine::output_color_space::OutputColorSpace;
        use rawtonic_engine::recipe_versions::RecipeVersions;
        use rawtonic_export::export_processing::{
            ExportSource, RenderEnv, prepare_export_source, process_image_for_export_pipeline,
        };
        use rawtonic_faces::portrait::PortraitModel;
        use rawtonic_gpu::gpu_processing::{GpuContext, GpuProcessorSlot, RenderOutputPrecision};
        use serde_json::json;

        let path = std::env::var("FACE_FIT_RAW").expect("portrait RAW");
        let models = std::path::PathBuf::from(std::env::var_os("FACE_MODELS").expect("models"));
        let ctx = GpuContext::headless().unwrap();
        let mut recipe = json!({
            "renderVersion": 7, "fringeVersion": 6, "colorNoiseVersion": 11,
            "colorNoiseReduction": 25, "lumaNoiseReduction": 0,
        });
        let (decoded, measures) = load_base_image_measured(
            &std::fs::read(&path).unwrap(),
            &path,
            false,
            &BaseImageOptions::default().for_recipe(&recipe, &path),
            None,
        )
        .unwrap();
        let source = Arc::new(decoded);
        let dims = source.dimensions();
        let image = rawtonic_faces::recipe::display_rgb8(&source, true);
        let detector = rawtonic_faces::FaceModels::load(&models).unwrap();
        let portrait = PortraitModel::from_dir(&models).unwrap();
        let analysis = rawtonic_faces::analyze(&image, &detector).unwrap();
        let faces =
            rawtonic_faces::recipe::retouch_faces(&image, &analysis, Some(&portrait)).unwrap();
        let face = faces
            .iter()
            .find(|face| {
                face["parsedTeeth"]
                    .as_array()
                    .is_some_and(|loops| !loops.is_empty())
            })
            .expect("a face with visible teeth");
        let bounds: [f64; 4] = serde_json::from_value(face["box"].clone()).unwrap();

        let display_dim = 1024;
        let scale = reduced_preview_scale(dims.0, dims.1, &recipe, display_dim).unwrap();
        let adjustments =
            rawtonic_engine::image_processing::get_all_adjustments_from_json(&recipe, true, None);
        let input = rawtonic_gpu::gpu_processing::color_noise_view::reduced_render_input(
            &ctx,
            &source,
            &recipe,
            &adjustments.global,
            reduced_base_dims(dims, scale),
            &|| false,
            &|work| work(),
            None,
        )
        .unwrap()
        .unwrap();
        let fit_processor = GpuProcessorSlot::new(None);
        let export_processor = GpuProcessorSlot::new(None);
        let fit_cache = std::sync::Mutex::new(None);
        let export_cache = std::sync::Mutex::new(None);
        let env = |processor, image_cache| RenderEnv {
            context: &ctx,
            processor,
            image_cache,
            tonemapper_override: &|_| None,
            load_lut: &|_| None,
            render_inputs: None,
        };
        let render = |recipe: &serde_json::Value, source, env: &RenderEnv<'_>| {
            process_image_for_export_pipeline(
                &path,
                source,
                recipe,
                &RecipeVersions::of(recipe, true),
                env,
                true,
                "Face Fit measurement",
                RenderOutputPrecision::SixteenBit,
                OutputColorSpace::Srgb,
            )
            .unwrap()
        };
        let fit_recipe = json!({
            "renderVersion": 7, "colorNoiseVersion": 11,
            "colorNoiseReduction": 0, "lumaNoiseReduction": 0,
        });
        let mut baseline = None;
        for (name, settings) in [
            ("Off", json!({})),
            ("Teeth 100", json!({"teethBrightness": 100})),
            ("Shine 100", json!({"shine": 100})),
            ("Blemishes 100", json!({"blemishes": 100})),
            ("Texture -100", json!({"texture": -100})),
        ] {
            if name != "Off" {
                recipe["faceRetouch"] = json!({
                    "settings": settings, "faces": [face],
                    "frame": rawtonic_engine::face_retouch::frame_key(&recipe),
                    "irisDisk": rawtonic_faces::recipe::iris_disk(Some(&portrait)),
                });
            }
            let base = build_reduced_preview_base(
                &source,
                1.0,
                dims,
                &recipe,
                true,
                display_dim,
                scale,
                false,
                Some(&input),
                None,
            )
            .unwrap();
            let fit = render(
                &fit_recipe,
                ExportSource {
                    pristine: base.image,
                    patched: None,
                    converted: false,
                    measures,
                    library: None,
                    original: None,
                },
                &env(&fit_processor, &fit_cache),
            );
            let exported =
                prepare_export_source(&path, Arc::clone(&source), measures, &recipe).unwrap();
            let exported = render(&recipe, exported, &env(&export_processor, &export_cache));
            let (w, h) = reduced_base_dims(dims, display_dim as f32 / dims.0.max(dims.1) as f32);
            let shrink = |image: &DynamicImage| {
                rawtonic_engine::lanczos::resize_exact(image, w, h).into_rgb8()
            };
            let (fit, exported) = (shrink(&fit), shrink(&exported));
            let (sx, sy) = (
                fit.width() as f64 / dims.0 as f64,
                fit.height() as f64 / dims.1 as f64,
            );
            let in_face = |x: u32, y: u32| {
                let (x, y) = (x as f64 / sx, y as f64 / sy);
                (bounds[0]..bounds[0] + bounds[2]).contains(&x)
                    && (bounds[1]..bounds[1] + bounds[3]).contains(&y)
            };
            let (mut sum, mut peak, mut count, mut moved) = (0u64, 0u8, 0u64, 0u64);
            for (x, y, p) in fit.enumerate_pixels().filter(|(x, y, _)| in_face(*x, *y)) {
                let q = exported.get_pixel(x, y);
                if let Some(before) = baseline.as_ref() {
                    let before: &image::RgbImage = before;
                    moved += u64::from(before.get_pixel(x, y) != p);
                }
                for c in 0..3 {
                    let diff = p[c].abs_diff(q[c]);
                    sum += u64::from(diff);
                    peak = peak.max(diff);
                    count += 1;
                }
            }
            assert!(count > 0);
            println!(
                "{name}: mean {:.4}, peak {peak}, {} face pixels, {moved} changed in Fit",
                sum as f64 / count as f64,
                count / 3
            );
            if name == "Off" {
                baseline = Some(fit);
            } else {
                assert!(moved > 0, "{name} must change captured pixels");
            }
        }
    }

    #[test]
    #[ignore = "FACESH1 reproducer: requires a native GPU and currently fails"]
    fn export_color_noise_preserves_pixels_far_from_face() {
        use base64::Engine as _;
        use rawtonic_engine::output_color_space::OutputColorSpace;
        use rawtonic_engine::recipe_versions::RecipeVersions;
        use rawtonic_export::export_processing::{
            RenderEnv, prepare_export_source, process_image_for_export_pipeline,
        };
        use rawtonic_gpu::gpu_processing::{GpuContext, GpuProcessorSlot, RenderOutputPrecision};

        let source = Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(
            640,
            480,
            |x, y| {
                let hash = (x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b))
                    .wrapping_mul(0xc2b2ae35);
                let chroma = ((hash >> 24) as f32 / 255.0 - 0.5) * 0.07;
                image::Rgb([0.32 + chroma, 0.23, 0.18 - chroma])
            },
        )));
        let skin = image::GrayImage::from_pixel(100, 100, image::Luma([255]));
        let mut png = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageLuma8(skin)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let skin = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png.into_inner())
        );

        let ctx = GpuContext::headless().unwrap();
        let processor = GpuProcessorSlot::new(None);
        let env = RenderEnv {
            context: &ctx,
            processor: &processor,
            image_cache: &std::sync::Mutex::new(None),
            tonemapper_override: &|_| None,
            load_lut: &|_| None,
            render_inputs: None,
        };
        let render = |recipe: &serde_json::Value| {
            let path = "synthetic.dng";
            let prepared = prepare_export_source(path, Arc::clone(&source), None, recipe).unwrap();
            process_image_for_export_pipeline(
                path,
                prepared,
                recipe,
                &RecipeVersions::of(recipe, true),
                &env,
                true,
                "FACESH1",
                RenderOutputPrecision::SixteenBit,
                OutputColorSpace::Srgb,
            )
            .unwrap()
            .to_rgba16()
        };
        let mut off = serde_json::json!({
            "colorNoiseVersion": 11, "colorNoiseReduction": 0, "lumaNoiseReduction": 0
        });
        let mut on = off.clone();
        on["faceRetouch"] = serde_json::json!({
            "settings": {"texture": -100, "evenSkin": 100},
            "faces": [{"crop": [4.0, 0.0, 0.0, 0.0, 4.0, 0.0],
                       "size": 100, "eyeDistance": 240.0, "skin": skin}]
        });
        type ExportPixels = image::ImageBuffer<image::Rgba<u16>, Vec<u16>>;
        let count_far_changes = |off: &ExportPixels, on: &ExportPixels| {
            off.enumerate_pixels()
                .filter(|(x, y, p)| *x >= 520 && on.get_pixel(*x, *y) != *p)
                .count()
        };
        let unfiltered = render(&off);
        let retouched = render(&on);
        assert!(
            unfiltered
                .enumerate_pixels()
                .any(|(x, y, p)| { x < 400 && y < 400 && retouched.get_pixel(x, y) != p }),
            "retouch must affect skin"
        );
        assert_eq!(
            count_far_changes(&unfiltered, &retouched),
            0,
            "Color 0 control"
        );
        off["colorNoiseReduction"] = serde_json::json!(50);
        on["colorNoiseReduction"] = serde_json::json!(50);
        assert_eq!(
            count_far_changes(&render(&off), &render(&on)),
            0,
            "Color 50: pixels far from the face changed"
        );
    }
}

#[cfg(test)]
mod lateral_ca_sharing_tests {
    use super::*;
    use rawtonic_engine::lateral_ca;
    use serde_json::json;

    /// Rings and spokes with red rendered 0.8 ‰ larger than green.
    fn photo(w: u32, h: u32) -> image::Rgb32FImage {
        let (cx, cy) = ((w as f32 - 1.0) / 2.0, (h as f32 - 1.0) / 2.0);
        let value = |x: f32, y: f32| {
            let (dx, dy) = (x - cx, y - cy);
            let rings = (((dx * dx + dy * dy).sqrt() / 23.0).sin() > 0.0) as u8 as f32;
            let spokes = ((dy.atan2(dx) * 40.0).sin() > 0.0) as u8 as f32;
            0.05 + 0.3 * rings + 0.15 * spokes
        };
        image::Rgb32FImage::from_fn(w, h, |x, y| {
            let (x, y) = (x as f32, y as f32);
            let red = value(cx + (x - cx) / 1.0008, cy + (y - cy) / 1.0008);
            image::Rgb([red, value(x, y), value(x, y) * 0.8])
        })
    }

    #[test]
    fn a_cached_preview_base_warps_with_the_exports_estimate() {
        let full = DynamicImage::ImageRgb32F(photo(3000, 2000));
        let reduced = crate::image_processing::downscale_f32_image(&full, 1500, 1500);
        let full_dims = full.dimensions();
        let off = json!({"autoCaVersion": 2, "autoChromaticAberration": false});
        let on = json!({"autoCaVersion": 2, "autoChromaticAberration": true});
        // The geometry cache's hash is the same for both recipes.
        assert_eq!(
            calculate_visual_hash("/a.RW2", &off),
            calculate_visual_hash("/a.RW2", &on)
        );
        // Built with Remove CA off, the base has no shared estimate: a hit
        // with it on must rebuild rather than measure the reduced copy.
        share_lateral_ca(&full, &reduced, &off);
        assert!(lateral_ca_is_shared(&reduced, full_dims, &off));
        assert!(!lateral_ca_is_shared(&reduced, full_dims, &on));
        share_lateral_ca(&full, &reduced, &on);
        assert!(lateral_ca_is_shared(&reduced, full_dims, &on));
        // The preview's warp then uses the export's full-resolution estimate.
        let (full_rgb, reduced_rgb) = (full.as_rgb32f().unwrap(), reduced.as_rgb32f().unwrap());
        assert!(lateral_ca::estimate_for(full_rgb, 2, None).is_some());
        assert_eq!(
            lateral_ca::estimate_for(reduced_rgb, 2, None),
            lateral_ca::estimate_for(full_rgb, 2, None)
        );
        // From version 3 a change of the lens data's own CA is another estimate.
        let lens = |vr: f64| json!({"autoCaVersion": 3, "lensDistortionParams": {"tca_vr": vr, "tca_vb": 1.0}});
        share_lateral_ca(&full, &reduced, &lens(1.0003));
        assert!(lateral_ca_is_shared(&reduced, full_dims, &lens(1.0003)));
        assert!(!lateral_ca_is_shared(&reduced, full_dims, &lens(1.0005)));
        // Not reduced: the warp measures the image the export measures.
        assert!(lateral_ca_is_shared(&reduced, reduced.dimensions(), &on));
    }

    #[test]
    fn an_interim_preview_base_does_not_measure_its_reduced_copy() {
        // A decode's draft, shown until the decode is in.
        let full = DynamicImage::ImageRgb32F(photo(3000, 2000));
        // (A size no other test's reduced copy has: the estimates are cached
        // per pixels for the whole process.)
        let draft = crate::image_processing::downscale_f32_image(&full, 1400, 1400);
        let scale = draft.width() as f32 / 3000.0;
        let on = json!({"autoCaVersion": 2, "autoChromaticAberration": true});
        let off = json!({"autoCaVersion": 2, "autoChromaticAberration": false});
        let base = |recipe: &serde_json::Value, interim: bool| {
            build_reduced_preview_base(
                &draft,
                scale,
                (3000, 2000),
                recipe,
                true,
                1400,
                scale,
                interim,
                None,
                None,
            )
            .unwrap()
            .image
            .to_rgb32f()
        };
        // Without the whole decode's estimate the draft warps as with an
        // estimate that found nothing (here: no correction) ...
        let interim = base(&on, true);
        assert_eq!(interim, base(&off, true));
        assert!(!lateral_ca_is_shared(&draft, (3000, 2000), &on));
        // ... where measuring the draft itself would correct it.
        assert_ne!(interim, base(&on, false));
        // Once the decode shared its estimate, the draft warps with that.
        share_lateral_ca(&full, &draft, &on);
        assert_eq!(base(&on, true), base(&on, false));
    }
}

#[cfg(test)]
mod mask_source_build_tests {
    use super::{BuildSlot, cached_or_built};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    /// The editor photo, its geometry and the cached build (photo, geometry),
    /// as `full_warped_image` sees them; a build key is (photo, geometry).
    #[derive(Default)]
    struct Editor {
        view: Mutex<(u32, u32)>,
        cached: Mutex<Option<(u32, u32)>>,
        slot: BuildSlot<(u32, u32)>,
        builds: AtomicUsize,
    }

    type Gate = Option<mpsc::Receiver<()>>;

    impl Editor {
        fn new(photo: u32) -> Arc<Self> {
            let editor = Self::default();
            *editor.view.lock().unwrap() = (photo, 0);
            Arc::new(editor)
        }

        fn show(&self, photo: u32, geometry: u32) {
            *self.view.lock().unwrap() = (photo, geometry);
        }

        /// The source of `key`, built after `gate` releases it; publishes
        /// like `full_warped_image`.
        fn get(&self, key: (u32, u32), prewarm: bool, gate: Gate) -> Option<(u32, u32)> {
            let lookup = || {
                let current = self.view.lock().unwrap().0 == key.0;
                let cached = *self.cached.lock().unwrap();
                (current, cached.filter(|&c| current && c == key))
            };
            cached_or_built(&self.slot, key, lookup, prewarm, |ticket| {
                self.builds.fetch_add(1, Ordering::SeqCst);
                if let Some(gate) = gate {
                    gate.recv().unwrap();
                }
                let mut cached = self.cached.lock().unwrap();
                if self.view.lock().unwrap().0 == key.0 && self.slot.may_publish(ticket) {
                    *cached = Some(key);
                }
                key
            })
        }

        fn spawn(
            self: &Arc<Self>,
            key: (u32, u32),
            prewarm: bool,
            gate: Gate,
        ) -> std::thread::JoinHandle<Option<(u32, u32)>> {
            let editor = Arc::clone(self);
            std::thread::spawn(move || editor.get(key, prewarm, gate))
        }

        fn wait_for_builds(&self, n: usize) {
            for _ in 0..500 {
                if self.builds.load(Ordering::SeqCst) >= n {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            panic!("build {n} did not start");
        }
    }

    #[test]
    fn a_stroke_during_a_prewarm_waits_for_it_and_reuses_it() {
        let editor = Editor::new(1);
        let (release, gate) = mpsc::channel();
        let prewarm = editor.spawn((1, 0), true, Some(gate));
        editor.wait_for_builds(1);
        let stroke = editor.spawn((1, 0), false, None);
        std::thread::sleep(Duration::from_millis(30));
        assert!(!stroke.is_finished());
        release.send(()).unwrap();
        assert_eq!(prewarm.join().unwrap(), Some((1, 0)));
        assert_eq!(stroke.join().unwrap(), Some((1, 0)));
        assert_eq!(editor.builds.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_new_photo_builds_at_once_while_an_old_build_runs() {
        let editor = Editor::new(1);
        let (release, gate) = mpsc::channel();
        let old = editor.spawn((1, 0), true, Some(gate));
        editor.wait_for_builds(1);
        editor.show(2, 0);
        assert_eq!(editor.get((2, 0), true, None), Some((2, 0)));
        assert_eq!(editor.get((2, 0), false, None), Some((2, 0)), "cached");
        release.send(()).unwrap();
        old.join().unwrap();
        assert_eq!(editor.builds.load(Ordering::SeqCst), 2);
        assert_eq!(*editor.cached.lock().unwrap(), Some((2, 0)));
    }

    #[test]
    fn an_older_geometry_ending_last_does_not_replace_the_newer_one() {
        let editor = Editor::new(1);
        let (release, gate) = mpsc::channel();
        let old = editor.spawn((1, 0), true, Some(gate));
        editor.wait_for_builds(1);
        // A lens edit on the same photo: a new key, built at once.
        editor.show(1, 1);
        assert_eq!(editor.get((1, 1), true, None), Some((1, 1)));
        release.send(()).unwrap();
        assert_eq!(old.join().unwrap(), Some((1, 0)));
        assert_eq!(*editor.cached.lock().unwrap(), Some((1, 1)));
        assert_eq!(editor.get((1, 1), false, None), Some((1, 1)));
        assert_eq!(editor.builds.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_prewarm_waiting_for_a_photo_no_longer_edited_builds_nothing() {
        let editor = Editor::new(1);
        let (release, gate) = mpsc::channel();
        let first = editor.spawn((1, 0), true, Some(gate));
        editor.wait_for_builds(1);
        let stale = editor.spawn((1, 0), true, None);
        std::thread::sleep(Duration::from_millis(30));
        editor.show(2, 0);
        release.send(()).unwrap();
        first.join().unwrap();
        assert_eq!(stale.join().unwrap(), None);
        assert_eq!(editor.builds.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn other_photos_build_without_caching_and_never_for_a_prewarm() {
        let editor = Editor::new(2);
        assert_eq!(editor.get((1, 0), false, None), Some((1, 0)));
        assert_eq!(editor.get((1, 0), true, None), None);
        assert_eq!(editor.builds.load(Ordering::SeqCst), 1);
        assert_eq!(*editor.cached.lock().unwrap(), None);
    }

    #[test]
    fn waiters_wake_when_a_build_panics() {
        let editor = Editor::new(1);
        let failed = {
            let editor = Arc::clone(&editor);
            std::thread::spawn(move || {
                cached_or_built(
                    &editor.slot,
                    (1, 0),
                    || (true, None),
                    false,
                    |_| -> (u32, u32) { panic!("build failed") },
                )
            })
        };
        assert!(failed.join().is_err());
        assert_eq!(editor.get((1, 0), false, None), Some((1, 0)));
    }

    /// G74 OBJW2: what an object click holds (`shared_full_warped_image`):
    /// the cached source, or the one being built once its build ends; it
    /// builds nothing itself.
    #[test]
    fn a_held_source_waits_for_its_build_and_builds_nothing() {
        let editor = Editor::new(1);
        let held = |editor: &Editor| {
            editor
                .slot
                .after_build(&(1, 0), || *editor.cached.lock().unwrap())
        };
        assert_eq!(held(&editor), None);
        let (release, gate) = mpsc::channel();
        let prewarm = editor.spawn((1, 0), true, Some(gate));
        editor.wait_for_builds(1);
        let click = {
            let editor = Arc::clone(&editor);
            std::thread::spawn(move || held(&editor))
        };
        std::thread::sleep(Duration::from_millis(30));
        assert!(!click.is_finished());
        release.send(()).unwrap();
        prewarm.join().unwrap();
        assert_eq!(click.join().unwrap(), Some((1, 0)));
        assert_eq!(held(&editor), Some((1, 0)));
        assert_eq!(editor.builds.load(Ordering::SeqCst), 1);
    }
}

#[cfg(test)]
mod curve_input_tests {
    use super::{prophoto_pixels, prophoto_to_linear_srgb};
    use rawtonic_engine::output_color_space::OutputColorSpace;

    #[test]
    fn the_curve_input_keeps_colours_beyond_srgb() {
        let space = OutputColorSpace::ProPhoto;
        let encoded = |linear: [f64; 3]| linear.map(|v| space.transfer().from_linear(v) * 255.0);
        // A deep red beyond sRGB: its green is negative in sRGB, which an
        // sRGB sample would have clipped to zero.
        let srgb = prophoto_to_linear_srgb(encoded([0.4, 0.05, 0.02]));
        assert!(srgb[1] < -0.02, "{srgb:?}");
        let back = space.from_linear_srgb();
        for (r, row) in back.iter().enumerate() {
            let v: f64 = (0..3).map(|c| row[c] * srgb[c]).sum();
            assert!((v - [0.4, 0.05, 0.02][r]).abs() < 1e-9, "{r}: {v}");
        }
        // Grey stays grey.
        let grey = prophoto_to_linear_srgb([128.0; 3]);
        assert!((grey[0] - grey[1]).abs() < 1e-6 && (grey[1] - grey[2]).abs() < 1e-6);
        // Each pixel on its own (averaged by the frontend in the curve's
        // input space), black and white apart.
        let pixels = prophoto_pixels(&[255, 255, 255, 255, 0, 0, 0, 255]);
        assert_eq!(pixels.len(), 2);
        assert!(
            pixels[0].iter().all(|v| (v - 1.0).abs() < 1e-6),
            "{pixels:?}"
        );
        assert!(pixels[1].iter().all(|v| v.abs() < 1e-9), "{pixels:?}");
    }
}

#[cfg(test)]
mod still_tests {
    use super::{StillDisplay, present_if_current};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const FIT: [f32; 4] = [0.0, 0.0, 100.0, 80.0];

    struct Shown {
        frame: Option<String>,
        /// The frame is a still (no developed frame of it yet).
        still: bool,
        viewport: Option<[f32; 4]>,
    }

    impl StillDisplay for Shown {
        fn frame_path(&self) -> Option<&str> {
            self.frame.as_deref()
        }
        fn shows_still_of(&self, path: &str) -> bool {
            self.still && self.frame.as_deref() == Some(path)
        }
        fn viewport(&self) -> Option<[f32; 4]> {
            self.viewport
        }
    }

    fn present(display: &mut Shown) -> bool {
        display.frame = Some("B".into());
        display.still = true;
        true
    }

    #[test]
    fn a_still_shows_only_while_its_photograph_is_wanted_and_undeveloped_at_fit() {
        let display = Mutex::new(Some(Shown {
            frame: Some("A".into()),
            still: false,
            viewport: Some(FIT),
        }));
        let current = Mutex::new("C".to_string());
        assert!(!present_if_current(
            &display, &current, "B", FIT, false, present
        ));
        *current.lock().unwrap() = "B".into();
        assert!(!present_if_current(
            &display, &current, "B", [0.0; 4], false, present
        ));
        display.lock().unwrap().as_mut().unwrap().frame = Some("B".into());
        assert!(!present_if_current(
            &display, &current, "B", FIT, false, present
        ));
        display.lock().unwrap().as_mut().unwrap().frame = Some("A".into());
        assert!(present_if_current(
            &display, &current, "B", FIT, false, present
        ));
        let shown = display.lock().unwrap();
        assert_eq!(shown.as_ref().unwrap().frame.as_deref(), Some("B"));
        assert!(shown.as_ref().unwrap().still);
    }

    /// The camera JPEG at the size shown replaces the photograph's
    /// thumbnail still, never its developed frame nor another's still.
    #[test]
    fn a_better_still_replaces_only_a_still_of_its_photograph() {
        let display = Mutex::new(Some(Shown {
            frame: Some("B".into()),
            still: true,
            viewport: Some(FIT),
        }));
        let current = Mutex::new("B".to_string());
        assert!(!present_if_current(
            &display, &current, "B", FIT, false, present
        ));
        assert!(present_if_current(
            &display, &current, "B", FIT, true, present
        ));
        // B's developed frame is in.
        display.lock().unwrap().as_mut().unwrap().still = false;
        assert!(!present_if_current(
            &display, &current, "B", FIT, true, present
        ));
        // A still of A is shown while B is asked for: B's still replaces it
        // as any frame of another photograph.
        {
            let mut shown = display.lock().unwrap();
            let shown = shown.as_mut().unwrap();
            shown.frame = Some("A".into());
            shown.still = true;
        }
        *current.lock().unwrap() = "A".into();
        assert!(!present_if_current(
            &display, &current, "B", FIT, true, present
        ));
    }

    #[test]
    fn a_still_never_covers_a_frame_of_a_photograph_asked_for_after_it() {
        let display = Arc::new(Mutex::new(Some(Shown {
            frame: Some("A".into()),
            still: false,
            viewport: Some(FIT),
        })));
        let current = Arc::new(Mutex::new("B".to_string()));
        // The developed frame of C is being presented while B's still waits
        // for the display.
        let presenting = display.lock().unwrap();
        let still = {
            let (display, current) = (Arc::clone(&display), Arc::clone(&current));
            std::thread::spawn(move || {
                present_if_current(&display, &current, "B", FIT, false, present)
            })
        };
        std::thread::sleep(Duration::from_millis(50));
        *current.lock().unwrap() = "C".into();
        let mut presenting = presenting;
        presenting.as_mut().unwrap().frame = Some("C".into());
        drop(presenting);
        assert!(!still.join().unwrap());
        assert_eq!(
            display.lock().unwrap().as_ref().unwrap().frame.as_deref(),
            Some("C")
        );
    }
}

#[cfg(test)]
mod levels_input_tests {
    use super::{level_counts, levels_input_probe};
    use serde_json::json;

    #[test]
    fn the_probe_leaves_out_levels_and_what_follows_them() {
        let recipe = json!({
            "exposure": 0.5,
            "levels": {"rgb": {"inBlack": 40}},
            "curves": {"luma": [{"x": 0, "y": 20}, {"x": 255, "y": 255}]},
            "regionCurve": {"highlights": 30},
            "grainAmount": 20,
            "lutPath": "/look.cube",
        });
        let probe = levels_input_probe(&recipe);
        assert_eq!(probe, json!({"exposure": 0.5}));
    }

    #[test]
    fn counts_every_pixel_per_channel() {
        let mut image = image::RgbaImage::new(4, 1);
        for (x, value) in [10u8, 20, 30, 40].into_iter().enumerate() {
            image.put_pixel(x as u32, 0, image::Rgba([value, 255 - value, 7, 255]));
        }
        let counts = level_counts(&image::DynamicImage::ImageRgba8(image));
        assert_eq!(counts[0][10], 1);
        assert_eq!(counts[0][30], 1);
        assert_eq!(counts[0][20], 1);
        assert_eq!(counts[1][245], 1);
        assert_eq!(counts[2][7], 4);
        assert_eq!(
            counts
                .iter()
                .map(|c| c.iter().sum::<u32>())
                .collect::<Vec<_>>(),
            [4, 4, 4]
        );
    }
}

#[cfg(test)]
mod color_range_input_tests {
    use super::{color_range_input, pick_block};

    /// Shader `color_range_probe_pixel` of linear ProPhoto `pro` with `influence`.
    fn encoded(pro: [f64; 3], influence: f64) -> ([u8; 4], [u8; 4]) {
        let code = pro.map(|v| (v.sqrt() * 65535.0).round() as u16);
        (
            [
                (code[0] >> 8) as u8,
                (code[1] >> 8) as u8,
                (code[2] >> 8) as u8,
                0,
            ],
            [
                code[0] as u8,
                code[1] as u8,
                code[2] as u8,
                (influence * 255.0).round() as u8,
            ],
        )
    }

    #[test]
    fn the_target_block_is_the_eyedroppers_block_at_full_resolution() {
        // x = 0.5 on a 1,000-px preview of a 4,000-px photo: the eyedropper
        // reads preview columns 495..506, full-resolution columns 1980..2024.
        let shown = |b: [f32; 4]| [b[0] * 4000.0, b[1] * 2000.0, b[2] * 4000.0, b[3] * 2000.0];
        let block = pick_block((0.5, 0.25), (1000, 500)).unwrap();
        assert_eq!(shown(block), [1980.0, 480.0, 44.0, 44.0]);
        // At the edge it is cut as the eyedropper's block is.
        assert_eq!(
            shown(pick_block((0.0, 0.0), (1000, 500)).unwrap()),
            [0.0, 0.0, 24.0, 24.0]
        );
        assert!(pick_block((1.5, 0.0), (1000, 500)).is_none());
    }

    #[test]
    fn decodes_both_renders_into_unclipped_colours_and_influences() {
        // A blue beyond sRGB (ProPhoto red low) and a dark grey.
        let pixels = [([0.06, 0.02, 0.7], 0.5), ([0.002, 0.002, 0.002], 1.0)];
        let (high, low): (Vec<_>, Vec<_>) = pixels.iter().map(|(p, m)| encoded(*p, *m)).unzip();
        let input = color_range_input(high.as_flattened(), low.as_flattened()).unwrap();
        assert_eq!(input.influence, vec![128.0 / 255.0, 1.0]);
        // Linear sRGB: red below 0, kept.
        assert!(input.pixels[0][0] < -0.05, "{:?}", input.pixels[0]);
        // The grey stays grey to 16-bit precision.
        let grey = input.pixels[1];
        assert!(grey.iter().all(|v| (v - 0.002).abs() < 2e-5), "{grey:?}");
        // A render without the probe (alpha above 0), or of another size: none.
        let mut plain = high.clone();
        plain[1][3] = 255;
        assert!(color_range_input(plain.as_flattened(), low.as_flattened()).is_none());
        assert!(color_range_input(high[..1].as_flattened(), low.as_flattened()).is_none());
        assert!(color_range_input(&[], &[]).is_none());
    }
}

#[cfg(test)]
mod mixer_input_tests {
    use super::{MixerProbe, MixerSample, mixer_sample};
    use serde_json::json;

    /// The arguments TargetedAdjustmentOverlay sends (`Invokes.SampleMixerInput`).
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[allow(dead_code)]
    struct Args {
        path: String,
        normalized_x: f64,
        normalized_y: f64,
        adjustments: serde_json::Value,
        mixer: MixerProbe,
    }

    #[test]
    fn the_frontends_arguments_and_the_answer_keep_their_shape() {
        for (name, mixer) in [
            ("colorMixer", MixerProbe::ColorMixer),
            ("blackAndWhite", MixerProbe::BlackAndWhite),
        ] {
            let args: Args = serde_json::from_value(json!({
                "path": "/photos/a.raf",
                "normalizedX": 0.25,
                "normalizedY": 0.75,
                "adjustments": {"exposure": 0.5},
                "mixer": name,
            }))
            .unwrap();
            assert_eq!(args.mixer, mixer);
        }
        assert_eq!(
            serde_json::to_value(MixerSample {
                hue: 262.0,
                chroma: 0.1
            })
            .unwrap(),
            json!({"hue": 262.0, "chroma": 0.1})
        );
    }

    /// One probe pixel (shader `mixer_probe_pixel`) of Oklab hue `degrees`
    /// and `chroma`.
    fn pixel(degrees: f64, chroma: f64) -> [u8; 4] {
        let (b, a) = degrees.to_radians().sin_cos();
        let code = |v: f64| (v * 255.0).round() as u8;
        [
            code(chroma * 4.0),
            code(0.5 + 0.5 * a),
            code(0.5 + 0.5 * b),
            0,
        ]
    }

    #[test]
    fn hue_and_chroma_come_back_from_the_probe_pixels() {
        let sample = mixer_sample(&pixel(262.0, 0.12)).unwrap();
        assert!((sample.hue - 262.0).abs() < 0.5, "{sample:?}");
        assert!((sample.chroma - 0.12).abs() < 0.002, "{sample:?}");
        // Hues either side of 0 average to 0, not 180; a greyer pixel counts
        // less.
        let pixels = [pixel(350.0, 0.1), pixel(10.0, 0.1), pixel(90.0, 0.0)].concat();
        let sample = mixer_sample(&pixels).unwrap();
        assert!(sample.hue < 1.0 || sample.hue > 359.0, "{sample:?}");
    }

    #[test]
    fn a_render_without_the_probe_gives_no_sample() {
        assert_eq!(mixer_sample(&[]), None);
        // A photo pixel (alpha 1): the pipeline had no probe.
        assert_eq!(mixer_sample(&[200, 120, 90, 255]), None);
    }
}

#[cfg(test)]
mod levels_picker_tests {
    use super::{
        ProbeOutput, levels_input_codes, levels_probe_check, levels_probe_marked,
        sample_levels_with,
    };

    #[test]
    fn replacing_the_levels_processor_retries_then_falls_back() {
        let image = |pixel| image::RgbaImage::from_pixel(1, 1, image::Rgba(pixel)).into();
        let high = [129, 0, 255, 0];
        let low = [1, 0, 255, levels_probe_check(&high)];
        for replacements in [1, 3] {
            let mut calls = 0;
            let values = sample_levels_with(|outputs| {
                calls += 1;
                match outputs {
                    [
                        ProbeOutput::LevelsPrecise { low: false },
                        ProbeOutput::LevelsPrecise { low: true },
                    ] if calls <= replacements => {
                        Err(crate::gpu_processing::PREVIEW_PROCESSOR_CHANGED.into())
                    }
                    [
                        ProbeOutput::LevelsPrecise { low: false },
                        ProbeOutput::LevelsPrecise { low: true },
                    ] => Ok(Some(vec![image(high), image(low)])),
                    [ProbeOutput::LevelsInput] => Ok(Some(vec![image([128, 0, 255, 255])])),
                    _ => panic!("Unexpected probe"),
                }
            })
            .unwrap()
            .unwrap();
            assert_eq!(calls, replacements + 1);
            assert_eq!(
                values,
                vec![[
                    if replacements == 1 {
                        33_025.0 / 257.0
                    } else {
                        128.0
                    },
                    0.0,
                    255.0
                ]]
            );
        }
        assert_eq!(
            sample_levels_with(|_| Err("GPU device lost".into())).unwrap_err(),
            "GPU device lost"
        );
    }

    #[test]
    fn the_levels_probe_reads_sixteen_bit_codes_from_its_two_renders() {
        // 128.5 of 255 is 33,024.5 of 65,535, rounded half up to 33,025
        // (0x8101): between 8-bit levels. 0x0101 is level 1 exactly.
        let high = [0x81, 0x00, 0xff, 0, 0x01, 0x00, 0x00, 0];
        // Alpha: the check byte of each pixel's high bytes.
        let check = [
            levels_probe_check(&[0x81, 0x00, 0xff, 0]),
            levels_probe_check(&[0x01, 0x00, 0x00, 0]),
        ];
        let low = [0x01, 0x00, 0xff, check[0], 0x01, 0x00, 0x00, check[1]];
        let marked = levels_probe_marked(&high).expect("probe pixels");
        let values = levels_input_codes(marked, &low).unwrap();
        assert_eq!(values.len(), 2);
        assert!((values[0][0] - 33_025.0 / 257.0).abs() < 1e-9, "{values:?}");
        assert!((values[0][0] - 128.5).abs() < 1.0 / 256.0, "{values:?}");
        assert_eq!(values[0][1], 0.0);
        assert!((values[0][2] - 255.0).abs() < 1e-9, "{values:?}");
        assert!((values[1][0] - 1.0).abs() < 1e-9, "{values:?}");
        // A photo pixel (alpha above 0): the pipeline had no probe.
        assert_eq!(levels_probe_marked(&[128, 128, 128, 255]), None);
        assert_eq!(levels_probe_marked(&[]), None);
        // Renders of different sizes do not pair.
        assert_eq!(levels_input_codes(marked, &low[..4]), None);
        // Nor do two renders of different colours: 0x80ff's high byte with
        // 0x8100's low byte would read 0x8000, a level off.
        let high = [0x80, 0x00, 0x00, 0];
        let other = [0x00, 0x00, 0x00, levels_probe_check(&[0x81, 0x00, 0x00, 0])];
        assert_eq!(
            levels_input_codes(levels_probe_marked(&high).unwrap(), &other),
            None
        );
    }
}

#[cfg(test)]
mod negative_before_after_tests {
    use super::{preview_source_for_recipe, split_frame_key, split_render_key};
    use crate::app_settings::AppSettings;
    use crate::app_state::AppState;
    use crate::image_loader::{
        DecodeMeasures, DecodeVariant, decode_preferences, decoded_cache_key_for,
    };
    use crate::state::develop::DevelopSession;
    use crate::state::source::LoadedImage;
    use image::{DynamicImage, Rgb, Rgb32FImage};
    use std::collections::HashMap;
    use std::sync::Arc;

    #[test]
    fn split_before_and_held_peek_select_matching_raw_decode_variant() {
        let state = AppState::default();
        let develop = DevelopSession::default();
        let settings = AppSettings::default();
        let decoder = decode_preferences(&settings);
        let path = "/virtual/film_scan.dng";

        let normal_img = Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            8,
            8,
            Rgb([0.5, 0.5, 0.5]),
        )));
        let transmission_img = Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            8,
            8,
            Rgb([0.8, 0.4, 0.2]),
        )));
        let normal_variant = DecodeVariant {
            raw_transmission: false,
            ..DecodeVariant::default()
        };
        let transmission_variant = DecodeVariant {
            raw_transmission: true,
            ..DecodeVariant::default()
        };
        let normal_measures = DecodeMeasures {
            noise_level: Some(0.02),
            ..DecodeMeasures::default()
        };
        let transmission_measures = DecodeMeasures {
            noise_level: Some(0.05),
            ..DecodeMeasures::default()
        };

        // Cache the normal white-balanced RAW decode, as exists after opening a RAW
        // and then enabling Negative (or after the first Before view decodes it).
        let normal_key = decoded_cache_key_for(path, None, normal_variant, &decoder);
        develop.decoded_image_cache.lock().unwrap().insert(
            normal_key,
            Arc::clone(&normal_img),
            HashMap::new(),
            Some(normal_measures),
        );

        let open_loaded = LoadedImage {
            path: path.to_string(),
            image: Arc::clone(&transmission_img),
            is_raw: true,
            decode: Some(transmission_variant),
            preview_decode: None,
            ai_denoise: None,
            decoder: Some(decoder.clone()),
            measures: Some(transmission_measures),
        };

        // 1. Active Negative edit keeps the open camera-RGB transmission decode.
        let active_recipe = serde_json::json!({
            "negative": { "enabled": true, "mode": "color" }
        });
        let (matched_active, _, _) = preview_source_for_recipe(
            &state,
            &develop,
            &settings,
            &active_recipe,
            (open_loaded.clone(), 1.0, (8, 8)),
        )
        .unwrap();
        assert!(Arc::ptr_eq(&matched_active.image, &transmission_img));
        assert_eq!(matched_active.decode, Some(transmission_variant));

        // 2. Before recipe (used by both native Before/After split and held `\` peek)
        //    selects the normal white-balanced RAW decode and its DecodeMeasures.
        let before_recipe = serde_json::json!({});
        let (matched_before, scale, dims) = preview_source_for_recipe(
            &state,
            &develop,
            &settings,
            &before_recipe,
            (open_loaded.clone(), 1.0, (8, 8)),
        )
        .unwrap();
        assert!(Arc::ptr_eq(&matched_before.image, &normal_img));
        assert_eq!(matched_before.decode, Some(normal_variant));
        assert_eq!(matched_before.measures, Some(normal_measures));
        assert_eq!(scale, 1.0);
        assert_eq!(dims, (8, 8));

        // 3. Split render keys distinguish the normal Before decode from the transmission decode.
        let frame_key = split_frame_key(path, &before_recipe);
        let key_transmission =
            split_render_key(frame_key, &transmission_img, 1, 512, &before_recipe, false);
        let key_normal = split_render_key(frame_key, &normal_img, 1, 512, &before_recipe, false);
        assert_ne!(key_transmission, key_normal);

        // 4. Reverse direction: when open RAW is normal and a comparison recipe has Negative on,
        //    the transmission decode is selected from cache.
        let transmission_key = decoded_cache_key_for(path, None, transmission_variant, &decoder);
        develop.decoded_image_cache.lock().unwrap().insert(
            transmission_key,
            Arc::clone(&transmission_img),
            HashMap::new(),
            Some(transmission_measures),
        );
        let (matched_reverse, _, _) = preview_source_for_recipe(
            &state,
            &develop,
            &settings,
            &active_recipe,
            (matched_before, 1.0, (8, 8)),
        )
        .unwrap();
        assert!(Arc::ptr_eq(&matched_reverse.image, &transmission_img));
        assert_eq!(matched_reverse.decode, Some(transmission_variant));
    }

    #[test]
    fn offline_before_uses_matching_stored_proxy_or_reports_unavailable() {
        let state = AppState::default();
        let develop = DevelopSession::default();
        let settings = AppSettings::default();
        let path = "/offline-drive/film_scan.dng";
        *state.source.offline_source.lock().unwrap() = Some(path.to_string());

        let transmission_img = Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            16,
            12,
            Rgb([0.8, 0.4, 0.2]),
        )));
        let normal_proxy_img = Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            8,
            6,
            Rgb([0.5, 0.5, 0.5]),
        )));
        let transmission_variant = DecodeVariant {
            raw_transmission: true,
            ..DecodeVariant::default()
        };
        let normal_variant = DecodeVariant {
            raw_transmission: false,
            ..DecodeVariant::default()
        };
        let offline_open = LoadedImage {
            path: path.to_string(),
            image: Arc::clone(&transmission_img),
            is_raw: true,
            decode: None,
            preview_decode: Some(transmission_variant),
            ai_denoise: None,
            decoder: None,
            measures: None,
        };
        let before_recipe = serde_json::json!({});

        // Without a normal stored proxy, offline Before must fail rather than show
        // the un-white-balanced transmission preview.
        let err = preview_source_for_recipe(
            &state,
            &develop,
            &settings,
            &before_recipe,
            (offline_open.clone(), 1.0, (16, 12)),
        )
        .err()
        .expect("offline Before without matching proxy must report unavailable");
        assert!(err.contains("offline"), "{err}");

        // With a matching normal stored proxy in proxy_memory, offline Before uses it.
        state
            .source
            .proxy_memory
            .lock()
            .unwrap()
            .insert(crate::state::source::LoadedProxy {
                path: path.to_string(),
                image: Arc::clone(&normal_proxy_img),
                full_width: 16,
                full_height: 12,
                is_raw: true,
                made_for: Some(normal_variant),
                measures: None,
            });
        let (matched, scale, full_dims) = preview_source_for_recipe(
            &state,
            &develop,
            &settings,
            &before_recipe,
            (offline_open, 1.0, (16, 12)),
        )
        .unwrap();
        assert!(Arc::ptr_eq(&matched.image, &normal_proxy_img));
        assert_eq!(matched.preview_decode, Some(normal_variant));
        assert!((scale - 0.5).abs() < 1e-6);
        assert_eq!(full_dims, (16, 12));
    }

    #[test]
    fn offline_held_before_returns_typed_render_failed_while_working_before_succeeds() {
        use super::{FramePass, PREVIEW_RENDER_FAILED, PreviewJobContext, process_preview_job};
        use crate::ipc::ErrorCode;

        let Ok(context) = crate::gpu_processing::GpuContext::headless() else {
            return;
        };
        let state = AppState::default();
        let develop = DevelopSession::default();
        let gpu = crate::state::gpu::GpuState::default();
        let settings = AppSettings::default();
        let path = "/offline-drive/held_before_scan.dng";
        *state.source.offline_source.lock().unwrap() = Some(path.to_string());

        let transmission_img = Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            32,
            24,
            Rgb([0.8, 0.4, 0.2]),
        )));
        let normal_proxy_img = Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            16,
            12,
            Rgb([0.5, 0.5, 0.5]),
        )));
        let transmission_variant = DecodeVariant {
            raw_transmission: true,
            ..DecodeVariant::default()
        };
        let normal_variant = DecodeVariant {
            raw_transmission: false,
            ..DecodeVariant::default()
        };
        *state.source.original_image.lock().unwrap() = Some(LoadedImage {
            path: path.to_string(),
            image: Arc::clone(&transmission_img),
            is_raw: true,
            decode: None,
            preview_decode: Some(transmission_variant),
            ai_denoise: None,
            decoder: None,
            measures: None,
        });

        let before_recipe = serde_json::json!({});
        // 1. Offline held Before with only a transmission preview must return typed
        //    ErrorCode::RenderFailed (not Internal) so the frontend shows a toast and
        //    clears the Before badge instead of showing the edited image as Before.
        let err = process_preview_job(
            PreviewJobContext {
                app_handle: None,
                gpu: &gpu,
                context: &context,
                settings: &settings,
                visible_roi: None,
            },
            &state,
            &develop,
            before_recipe.clone(),
            false,
            false,
            Some(256),
            None,
            false,
            false,
            None,
            None,
            false,
            false,
            1,
            FramePass::Requested,
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::RenderFailed);
        assert!(
            err.message.starts_with(PREVIEW_RENDER_FAILED),
            "{}",
            err.message
        );
        assert!(err.message.contains("offline"), "{}", err.message);

        // 2. Working offline Before when a matching normal stored proxy exists succeeds.
        state
            .source
            .proxy_memory
            .lock()
            .unwrap()
            .insert(crate::state::source::LoadedProxy {
                path: path.to_string(),
                image: Arc::clone(&normal_proxy_img),
                full_width: 32,
                full_height: 24,
                is_raw: true,
                made_for: Some(normal_variant),
                measures: None,
            });
        let ok = process_preview_job(
            PreviewJobContext {
                app_handle: None,
                gpu: &gpu,
                context: &context,
                settings: &settings,
                visible_roi: None,
            },
            &state,
            &develop,
            before_recipe,
            false,
            false,
            Some(256),
            None,
            false,
            false,
            None,
            None,
            false,
            false,
            2,
            FramePass::Requested,
        );
        assert!(
            ok.is_ok(),
            "offline Before with matching normal proxy should render: {ok:?}"
        );
    }

    /// DEVLOSS2: a preview job that meets a lost graphics device answers
    /// with the lost error and its thread lives on; the same request then
    /// renders on the new device. wgpu's panic in the poll used to end the
    /// preview worker, and no photo came back until a restart.
    #[test]
    fn a_preview_job_survives_a_lost_device_and_renders_on_the_new_one() {
        use super::{FramePass, PreviewJobContext, process_preview_job};
        use crate::gpu_processing::GpuContext;
        use crate::ipc::ErrorCode;

        let Ok(lost) = GpuContext::headless() else {
            return;
        };
        let state = AppState::default();
        let develop = DevelopSession::default();
        let gpu = crate::state::gpu::GpuState::default();
        let settings = AppSettings::default();
        *state.source.original_image.lock().unwrap() = Some(LoadedImage {
            path: "/virtual/devloss2.jpg".to_string(),
            image: Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
                32,
                24,
                Rgb([0.5, 0.5, 0.5]),
            ))),
            is_raw: false,
            decode: None,
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        });
        let render = |context: &GpuContext, generation| {
            process_preview_job(
                PreviewJobContext {
                    app_handle: None,
                    gpu: &gpu,
                    context,
                    settings: &settings,
                    visible_roi: None,
                },
                &state,
                &develop,
                serde_json::json!({ "exposure": 0.5 }),
                false,
                false,
                Some(256),
                None,
                false,
                false,
                None,
                None,
                false,
                false,
                generation,
                FramePass::Requested,
            )
        };
        rawtonic_rawdecode::gpu_poll::test_support::lose(&lost.device);
        let error = render(&lost, 1).unwrap_err();
        assert_eq!(error.code, ErrorCode::DeviceLost, "{}", error.message);

        crate::gpu_recovery::drop_device_state(&gpu, Some(&develop));
        let new = GpuContext::headless().expect("a device started before");
        let again = render(&new, 2);
        assert!(again.is_ok(), "renders on the new device: {again:?}");
    }

    /// A RAW opened online whose drive went away since (review NG2B r1): a
    /// Before of the other decode mode is a matching stored preview or an
    /// error, never the open transmission decode under the Before label.
    #[test]
    fn a_disconnected_raw_s_before_is_a_stored_preview_or_an_error() {
        let state = AppState::default();
        let develop = DevelopSession::default();
        let settings = AppSettings::default();
        let path = "/disconnected-drive-ng2b/scan.dng";
        let transmission = DecodeVariant {
            raw_transmission: true,
            ..DecodeVariant::default()
        };
        let normal = DecodeVariant {
            raw_transmission: false,
            ..DecodeVariant::default()
        };
        let open = LoadedImage {
            path: path.to_string(),
            image: Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
                32,
                24,
                Rgb([0.8, 0.4, 0.2]),
            ))),
            is_raw: true,
            decode: Some(transmission),
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        };
        assert!(!super::is_offline(&state, &open));
        let before = serde_json::json!({});
        let err = super::preview_source_for_recipe(
            &state,
            &develop,
            &settings,
            &before,
            (open.clone(), 1.0, (32, 24)),
        )
        .err()
        .expect("the open transmission decode must not stand in");
        assert!(err.contains("offline"), "{err}");
        let stored = Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_pixel(
            16,
            12,
            Rgb([0.5, 0.5, 0.5]),
        )));
        state
            .source
            .proxy_memory
            .lock()
            .unwrap()
            .insert(crate::state::source::LoadedProxy {
                path: path.to_string(),
                image: Arc::clone(&stored),
                full_width: 32,
                full_height: 24,
                is_raw: true,
                made_for: Some(normal),
                measures: None,
            });
        let (shown, scale, dims) = super::preview_source_for_recipe(
            &state,
            &develop,
            &settings,
            &before,
            (open, 1.0, (32, 24)),
        )
        .expect("the stored normal preview");
        assert!(Arc::ptr_eq(&shown.image, &stored));
        assert_eq!((scale, dims), (0.5, (32, 24)));
    }

    #[test]
    fn fit_view_100pct_zoom_and_export_share_luma_nr_measures_with_face_retouch_and_edge_fringe() {
        use super::{generate_shared_transformed_preview, reduced_preview_scale};
        use crate::image_processing::get_all_adjustments_from_json;
        use base64::Engine as _;

        // Initialise headless GPU upfront so Edge Fringe v7 (GPU) is registered
        // whenever a GPU is available; fall back to CPU Edge Fringe v4 in
        // headless CI without a GPU adapter.
        let gpu_ctx = crate::gpu_processing::GpuContext::headless().ok();
        let fringe_version = if gpu_ctx.is_some() { 7 } else { 4 };

        let (w, h) = (640u32, 480u32);
        let base = [0.70f32, 0.42, 0.20];
        let dmax = [1.0f32, 1.1, 1.2];
        // Synthetic grainy portrait negative scan with:
        // - opaque film holder border outside crop (x < 40 || x >= 600 || y < 30 || y >= 450),
        // - realistic per-pixel grain across the whole frame + skin patch inside the face,
        // - high-contrast chromatic edge so Edge Fringe v7 is exercised as well.
        let scan = Arc::new(DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(
            w,
            h,
            |x, y| {
                if x < 40 || x >= w - 40 || y < 30 || y >= h - 30 {
                    return Rgb([0.0, 0.0, 0.0]);
                }
                let u = (x - 40) as f32 / (w - 80) as f32;
                let v = (y - 30) as f32 / (h - 60) as f32;
                let hash = x
                    .wrapping_mul(374_761_393)
                    .wrapping_add(y.wrapping_mul(668_265_263));
                let hash = (hash ^ (hash >> 13)).wrapping_mul(1_274_126_177);
                let n = (((hash >> 16) & 0xff) as f32 / 255.0) * 2.0 - 1.0;
                let step = if (x / 16 + y / 16) % 2 == 0 {
                    0.02
                } else {
                    -0.02
                };
                // Warm skin-like tint in the face region (100..500, 60..420) plus
                // sharp coloured edge near x = 520 for Edge Fringe.
                let (dr, dg, db) = if (100..500).contains(&x) && (60..420).contains(&y) {
                    (0.05, 0.0, -0.04)
                } else if x > 520 {
                    (-0.18, 0.0, 0.18)
                } else {
                    (0.0, 0.0, 0.0)
                };
                let base_share = 0.42 + 0.20 * (0.5 * u + 0.5 * v) + step + 0.024 * n;
                let shares = [
                    (base_share + dr).clamp(0.05, 0.95),
                    (base_share + dg).clamp(0.05, 0.95),
                    (base_share + db).clamp(0.05, 0.95),
                ];
                Rgb(std::array::from_fn(|c| {
                    base[c] / 10f32.powf(dmax[c] * shares[c])
                }))
            },
        )));

        // Build a real Face Retouch skin mask covering the portrait face region
        // (crop maps 100x100 mask to 400x360 pixels inside the frame).
        let skin_mask = image::GrayImage::from_pixel(100, 100, image::Luma([255]));
        let mut png = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageLuma8(skin_mask)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let skin_url = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png.into_inner())
        );

        let recipe = serde_json::json!({
            "negative": {
                "version": 1,
                "enabled": true,
                "type": "color",
                "base": base,
                "highlight": [0.07, 0.033, 0.012],
                "balance": [0, 0, 0],
                "exposure": 0,
                "grade": 0
            },
            "crop": { "x": 40.0, "y": 30.0, "width": 560.0, "height": 420.0 },
            "faceRetouch": {
                "settings": { "evenSkin": 95.0, "texture": -90.0 },
                "faces": [{
                    "crop": [4.0, 0.0, 100.0, 0.0, 3.6, 60.0],
                    "size": 100,
                    "eyeDistance": 120.0,
                    "skin": skin_url,
                    "blemishes": [],
                    "kept": []
                }]
            },
            "fringeVersion": fringe_version,
            "lumaNoiseReduction": 55.0,
            "lumaNoiseVersion": 3
        });

        // 1. Verify fit view STILL takes the fast reduced path (fit-view latency
        //    protected) while 100 % zoom takes the full-resolution path.
        assert!(
            reduced_preview_scale(w, h, &recipe, 220).is_some(),
            "fit view with Negative + Face Retouch + Edge Fringe must keep reduced preview path"
        );
        assert!(
            reduced_preview_scale(w, h, &recipe, 640).is_none(),
            "100 % zoom must take the full-resolution preview path"
        );

        let loaded = LoadedImage {
            path: "/virtual/grainy_portrait.dng".into(),
            image: Arc::clone(&scan),
            is_raw: true,
            decode: Some(DecodeVariant {
                raw_transmission: true,
                ..DecodeVariant::default()
            }),
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        };

        // Use SEPARATE DevelopSessions so fit view and 100 % zoom compute
        // independently (proving mathematical identity, not merely cache reuse).
        let develop_fit = DevelopSession::default();
        let develop_zoom = DevelopSession::default();
        let prep_key = crate::preview_cache::preparation_key(&recipe);
        let fit =
            generate_shared_transformed_preview(&develop_fit, &loaded, &recipe, 220, prep_key)
                .unwrap();
        let zoom =
            generate_shared_transformed_preview(&develop_zoom, &loaded, &recipe, 640, prep_key)
                .unwrap();

        let fit_measures = fit.measures.expect("fit view measures");
        let zoom_measures = zoom.measures.expect("100 % zoom measures");
        assert_eq!(fit_measures, zoom_measures);

        // 2. Verify Face Retouch (Even Skin) + Edge Fringe actually modified the
        //    full-res prepared frame and lowered its post-retouch block noise
        //    (proving the differing stages really ran and would have diverged).
        let zoom_post_retouch_measures =
            rawtonic_engine::negative::positive_measures_of_frame(&zoom.image, true);
        let pre_block = zoom_measures
            .block_noise_level
            .expect("pre-retouch block_noise_level");
        let post_block = zoom_post_retouch_measures
            .block_noise_level
            .expect("post-retouch block_noise_level");
        assert!(
            post_block < pre_block * 0.85,
            "Even Skin must visibly smooth the portrait face so post-retouch block noise drops: pre={pre_block}, post={post_block}"
        );
        let naive_downsampled =
            rawtonic_engine::negative::positive_measures_of_frame(&fit.image, true);
        assert!(
            zoom_measures.noise_level.unwrap() > naive_downsampled.noise_level.unwrap() * 1.5,
            "fit-view downsampling must cut grain on fit.image"
        );

        // 3. Verify shared cache reuse on the same DevelopSession across fit view
        //    and 100 % zoom (and across Even Skin slider changes!).
        let zoom_same_session =
            generate_shared_transformed_preview(&develop_fit, &loaded, &recipe, 640, prep_key)
                .unwrap();
        assert_eq!(zoom_same_session.measures, Some(fit_measures));

        // 4. Verify GPU Luminance NR uniforms match across fit view, 100 % zoom,
        //    AND the real Export pipeline (`prepare_export_render`)!
        let mut adj_fit = get_all_adjustments_from_json(&recipe, true, None);
        let mut adj_zoom = get_all_adjustments_from_json(&recipe, true, None);
        crate::baseline_exposure::apply_base_look(
            &mut adj_fit.global,
            &loaded.path,
            Some(&fit_measures),
            None,
        );
        crate::baseline_exposure::apply_base_look(
            &mut adj_zoom.global,
            &loaded.path,
            Some(&zoom_measures),
            None,
        );
        assert_eq!(adj_fit.global.noise_level, adj_zoom.global.noise_level);
        assert_eq!(adj_fit.global.luma_nr_noise, adj_zoom.global.luma_nr_noise);
        assert!(adj_fit.global.luma_nr_noise > 0.0);

        if let Some(ctx) = gpu_ctx {
            // Exercise the real Export preparation path with Face Retouch + Edge Fringe!
            let patched =
                rawtonic_engine::image_loader::composite_patches_on_source(&scan, &recipe, true)
                    .unwrap();
            let export_source = rawtonic_export::export_processing::ExportSource {
                pristine: Arc::clone(&scan),
                patched: Some(Arc::new(patched)),
                converted: true,
                measures: None,
                library: None,
                original: None,
            };
            let versions = rawtonic_engine::recipe_versions::RecipeVersions::of(&recipe, true);
            let export_proc = rawtonic_gpu::gpu_processing::GpuProcessorSlot::new(None);
            let export_cache = std::sync::Mutex::new(None);
            let env = rawtonic_export::export_processing::RenderEnv {
                context: &ctx,
                processor: &export_proc,
                image_cache: &export_cache,
                tonemapper_override: &|_| None,
                load_lut: &|_| None,
                render_inputs: None,
            };
            let prepared_export = rawtonic_export::export_processing::prepare_export_render(
                &loaded.path,
                export_source,
                &recipe,
                &versions,
                &env,
                true,
            )
            .unwrap();
            let export_global = prepared_export.global_adjustments();
            assert_eq!(export_global.noise_level, adj_fit.global.noise_level);
            assert_eq!(export_global.luma_nr_noise, adj_fit.global.luma_nr_noise);
            assert_eq!(export_global.image_key, adj_fit.global.image_key);
            assert_eq!(export_global.airlight, adj_fit.global.airlight);

            // Also verify real GPU-rendered pixels with Luminance NR respond to
            // the shared pre-retouch noise level vs post-retouch collapsed noise.
            let gpu = crate::state::gpu::GpuState::default();
            let develop_gpu = DevelopSession::default();
            let mut adj_fit_gpu = adj_fit.clone();
            adj_fit_gpu.global.detail_scale = fit.scale;
            let mut adj_post_retouch = get_all_adjustments_from_json(&recipe, true, None);
            crate::baseline_exposure::apply_base_look(
                &mut adj_post_retouch.global,
                &loaded.path,
                Some(&zoom_post_retouch_measures),
                None,
            );
            adj_post_retouch.global.detail_scale = fit.scale;
            let render = |hash, adj| {
                crate::gpu_processing::process_and_get_dynamic_image(
                    &ctx,
                    &gpu,
                    &develop_gpu,
                    &fit.image,
                    hash,
                    crate::image_processing::RenderRequest {
                        adjustments: adj,
                        mask_bitmaps: &[],
                        lut: None,
                        roi: None,
                    },
                    "test_fit_luma_nr",
                )
                .unwrap()
            };
            let rendered_shared = render(1, adj_fit_gpu).to_rgba8();
            let rendered_post_retouch = render(2, adj_post_retouch).to_rgba8();
            let max_diff = rendered_shared
                .as_raw()
                .iter()
                .zip(rendered_post_retouch.as_raw().iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(
                max_diff > 0,
                "shared pre-retouch measures must produce a visibly different Luminance NR render than post-Even-Skin measures (pre_block={pre_block}, post_block={post_block})"
            );
        }
    }
}
