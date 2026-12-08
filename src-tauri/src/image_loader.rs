//! Desktop glue for `rawtonic_engine::image_loader` (ADR 0009): the Tauri commands
//! and app-state access stay here, the logic lives in the engine crate.
pub use rawtonic_engine::image_loader::*;

use crate::app_settings::AppSettings;
use crate::app_state::AppState;
use crate::exif_processing;
use crate::file_management::{parse_virtual_path, read_file_mapped};
use crate::formats::{is_raw_file, unsupported_raw_format};
use crate::image_processing::ImageMetadata;
use crate::ipc::{CommandError, ErrorCode};
use crate::state::develop::{DevelopSession, Scope};
use crate::state::lock::lock_recover;
use crate::state::merge::MergeState;
use crate::state::source::{LoadedImage, SourceSignal, SourceState};
use anyhow::{Result, anyhow};
use image::{DynamicImage, GenericImageView};
use rawtonic_engine::recipe_versions::{AI_DENOISE_FAST, AI_DENOISE_FULL, AI_DENOISE_QUALITY_KEY};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::panic;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
#[cfg(feature = "performance-profiling")]
use std::time::Instant;

#[derive(serde::Serialize)]
pub struct LoadImageResult {
    pub width: u32,
    pub height: u32,
    pub metadata: ImageMetadata,
    pub exif: HashMap<String, String>,
    pub is_raw: bool,
    /// The AI Denoise amount the source was developed with (0 … 100).
    pub ai_denoise: f32,
    /// Its `aiDenoiseVersion` (1 when off).
    pub ai_denoise_version: u8,
    /// Its `aiDenoiseQuality` as it rendered: "fast" or "full" ("full" when
    /// off).
    pub ai_denoise_quality: &'static str,
    /// Why the recipe's AI Denoise could not be applied, if it could not.
    pub ai_denoise_error: Option<String>,
    /// The source is the rawler decode of a sensor AI Denoise skipped,
    /// although the recipe without AI Denoise decodes with Apple RAW 9
    /// (`skipped_stands_in`): the editor develops it again once AI Denoise
    /// is off.
    pub ai_denoise_stand_in: bool,
    /// The RAW is offline and the photograph opened on its preview proxy:
    /// "full" (its 1:1 preview, full resolution) or "standard".
    pub offline: Option<&'static str>,
    /// The source was developed for the multi-scale colour noise filter
    /// (without the decode-time chroma clean-up); None for preview data.
    pub color_noise_multiscale: Option<bool>,
    /// The source was developed with `DeadTest::Adjacent` or `Isolated`
    /// (`renderVersion` 3); None for preview data.
    pub dead_pixel_adjacent: Option<bool>,
    /// ... with `DeadTest::Isolated`, `IsolatedTexture`, `IsolatedBlack`,
    /// `IsolatedCross` or `IsolatedMedian` (`renderVersion` 15); None for
    /// preview data.
    pub defects_isolated: Option<bool>,
    /// ... with `DeadTest::IsolatedTexture`, `IsolatedBlack`,
    /// `IsolatedCross` or `IsolatedMedian` (`renderVersion` 16); None for
    /// preview data.
    pub defects_texture: Option<bool>,
    /// ... with `DeadTest::IsolatedBlack`, `IsolatedCross` or
    /// `IsolatedMedian` (`renderVersion` 17); None for preview data.
    pub defects_black: Option<bool>,
    /// ... with `DeadTest::IsolatedCross` or `IsolatedMedian`
    /// (`renderVersion` 18); None for preview data.
    pub defects_cross: Option<bool>,
    /// ... with `DeadTest::IsolatedMedian` (`renderVersion` 19); None for
    /// preview data.
    pub defects_median: Option<bool>,
    /// The `sourceFrameVersion` a first edit made on what is shown carries
    /// when it is not the newest (`new_edit_frame`); None otherwise.
    pub new_edit_frame: Option<u32>,
    /// The source was developed with `BlackLevels::Unbiased` or
    /// `UnbiasedBorder` (`renderVersion` 8); None for preview data.
    pub unbiased_black: Option<bool>,
    /// ... with `BlackLevels::UnbiasedBorder` (`renderVersion` 11) or
    /// `UnbiasedWide`; None for preview data.
    pub border_black: Option<bool>,
    /// ... with `BlackLevels::UnbiasedWide` (`renderVersion` 26); None for
    /// preview data.
    pub wide_black: Option<bool>,
    /// The source's clipped colours were rebuilt with
    /// `HighlightRebuild::Ratios` (`renderVersion` 9); None for preview data.
    pub highlight_ratios: Option<bool>,
    /// The source's DNG lens warp moved the camera planes
    /// (`WarpPlanes::Camera`, `renderVersion` 14); None for preview data and
    /// for files whose decode it never changes (no lens warp with different
    /// coefficients per plane, `warp_planes_matter_at`).
    pub camera_plane_warp: Option<bool>,
    /// The RAW source was developed into non-negative sensor-linear camera RGB
    /// for an active film negative conversion (`DecodeVariant::raw_transmission`);
    /// None for preview data.
    pub raw_transmission: Option<bool>,
    /// The RAW data could not be developed and the camera's embedded preview
    /// is shown instead (an unsupported camera or RAW mode, a damaged file).
    pub developed_from_preview: bool,
    /// The preview stands in for a Nikon HE or HE★ NEF.
    pub unsupported_nikon_high_efficiency: bool,
    /// ... and a camera sample could help (Develop offers camera help): not
    /// for a format no open decoder reads.
    pub camera_help: bool,
}

pub fn load_and_composite(
    base_image: &[u8],
    path: &str,
    adjustments: &Value,
    use_fast_raw_dev: bool,
    settings: &AppSettings,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
) -> Result<DynamicImage> {
    let base_image = load_base_image_for_recipe(
        base_image,
        path,
        use_fast_raw_dev,
        settings,
        cancel_token,
        None,
        adjustments,
    )?;
    match rawtonic_engine::image_loader::prepare_render_base(
        &base_image,
        adjustments,
        is_raw_file(path),
    )? {
        Cow::Borrowed(_) => Ok(base_image),
        Cow::Owned(composited) => Ok(composited),
    }
}

pub fn load_base_image_from_bytes(
    bytes: &[u8],
    path_for_ext_check: &str,
    use_fast_raw_dev: bool,
    settings: &AppSettings,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
) -> Result<DynamicImage> {
    load_base_image_from_bytes_with(
        bytes,
        path_for_ext_check,
        use_fast_raw_dev,
        settings,
        cancel_token,
        None,
    )
}

/// `load_base_image_from_bytes` with AI Denoise (ai_denoise.rs) for full
/// RAW developments.
pub fn load_base_image_from_bytes_with(
    bytes: &[u8],
    path_for_ext_check: &str,
    use_fast_raw_dev: bool,
    settings: &AppSettings,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
    denoise: Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
) -> Result<DynamicImage> {
    load_base_image_from_bytes_with_draft(
        bytes,
        path_for_ext_check,
        use_fast_raw_dev,
        settings,
        cancel_token,
        denoise,
        None,
    )
}

/// `load_base_image_from_bytes_with`; a full RAW development hands `draft`
/// an early reduced development first (raw_processing::DraftSink).
pub fn load_base_image_from_bytes_with_draft(
    bytes: &[u8],
    path_for_ext_check: &str,
    use_fast_raw_dev: bool,
    settings: &AppSettings,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
    denoise: Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    draft: Option<Arc<rawtonic_rawdecode::raw_processing::DraftSink>>,
) -> Result<DynamicImage> {
    load_base_image_from_bytes_for(
        bytes,
        path_for_ext_check,
        use_fast_raw_dev,
        settings,
        cancel_token,
        denoise,
        draft,
        None,
    )
}

/// `load_base_image_from_bytes_with` for the recipe rendered,
/// `adjustments`: its colour noise filter decides the decode-time chroma
/// clean-up (`load_base_image_from_bytes_for`).
pub fn load_base_image_for_recipe(
    bytes: &[u8],
    path_for_ext_check: &str,
    use_fast_raw_dev: bool,
    settings: &AppSettings,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
    denoise: Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    adjustments: &Value,
) -> Result<DynamicImage> {
    load_base_image_for_recipe_measured(
        bytes,
        path_for_ext_check,
        use_fast_raw_dev,
        settings,
        cancel_token,
        denoise,
        adjustments,
    )
    .map(|(image, _)| image)
}

/// `load_base_image_for_recipe` with the measures of a full RAW decode
/// (`DecodeMeasures`).
pub fn load_base_image_for_recipe_measured(
    bytes: &[u8],
    path_for_ext_check: &str,
    use_fast_raw_dev: bool,
    settings: &AppSettings,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
    denoise: Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    adjustments: &Value,
) -> Result<(DynamicImage, Option<DecodeMeasures>)> {
    let variant = decode_variant(adjustments, path_for_ext_check);
    load_base_image_measured_for(
        bytes,
        path_for_ext_check,
        use_fast_raw_dev,
        settings,
        cancel_token,
        denoise,
        None,
        Some(variant),
    )
}

/// What the stored recipe of the photograph at `path` (a source or a
/// virtual copy's path) asks of its decode (`decode_variant`): a
/// never-edited RAW renders as a new edit. A source path decides by its
/// master recipe.
pub fn stored_decode_variant(path: &str) -> DecodeVariant {
    let (source, sidecar) = parse_virtual_path(path);
    let metadata = exif_processing::load_sidecar(&sidecar);
    decode_variant(&metadata.adjustments, &source.to_string_lossy())
}

/// The base image options of the app's preferences for a photograph whose
/// recipe asks for `variant` (`BaseImageOptions::for_variant`).
pub fn base_options(settings: &AppSettings, variant: DecodeVariant) -> BaseImageOptions {
    BaseImageOptions::from_preferences(
        settings.linear_raw_mode.clone(),
        settings.raw_preprocessing_color_nr,
        settings.raw_preprocessing_sharpening,
        settings.apply_preprocessing_to_non_raws,
    )
    .for_variant(variant)
}

/// `load_base_image_from_bytes_with_draft` for a recipe whose colour noise
/// filter and dead-photosite test are known: `variant` (`decode_variant`
/// of the recipe rendered); None decides by the photograph's stored master
/// recipe (`stored_decode_variant`). Fast developments never run the
/// clean-up; they keep the recipe's dead-photosite test (it runs before
/// their demosaicing too).
#[allow(clippy::too_many_arguments)]
pub fn load_base_image_from_bytes_for(
    bytes: &[u8],
    path_for_ext_check: &str,
    use_fast_raw_dev: bool,
    settings: &AppSettings,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
    denoise: Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    draft: Option<Arc<rawtonic_rawdecode::raw_processing::DraftSink>>,
    variant: Option<DecodeVariant>,
) -> Result<DynamicImage> {
    load_base_image_measured_for(
        bytes,
        path_for_ext_check,
        use_fast_raw_dev,
        settings,
        cancel_token,
        denoise,
        draft,
        variant,
    )
    .map(|(image, _)| image)
}

/// Whether `load_base_image_measured_for` should take Apple's RAW 9 engine.
/// AI Denoise needs Rawtonic's own mosaic, and film negative conversion needs
/// sensor-linear camera-RGB transmission (`DecodeVariant::raw_transmission`),
/// so both must bypass Apple RAW 9's extended linear sRGB output.
fn should_use_apple_raw9(
    is_raw: bool,
    use_fast_raw_dev: bool,
    settings: &AppSettings,
    has_denoise: bool,
    variant: DecodeVariant,
) -> bool {
    is_raw
        && !use_fast_raw_dev
        && settings.use_apple_raw9.unwrap_or(false)
        && !has_denoise
        && !variant.raw_transmission
}

/// `load_base_image_from_bytes_for` with the measures of a full RAW decode
/// (`DecodeMeasures`; None for fast developments, Apple's RAW engine,
/// embedded previews and other formats), which travel with its pixels.
#[allow(clippy::too_many_arguments)]
pub fn load_base_image_measured_for(
    bytes: &[u8],
    path_for_ext_check: &str,
    use_fast_raw_dev: bool,
    settings: &AppSettings,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
    denoise: Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    draft: Option<Arc<rawtonic_rawdecode::raw_processing::DraftSink>>,
    variant: Option<DecodeVariant>,
) -> Result<(DynamicImage, Option<DecodeMeasures>)> {
    let variant = variant.unwrap_or_else(|| stored_decode_variant(path_for_ext_check));
    let variant = DecodeVariant {
        multiscale: variant.multiscale && !use_fast_raw_dev,
        ..variant
    };
    let mut options = base_options(settings, variant);
    options.mosaic_denoise = denoise;
    options.draft = draft;

    {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("source_exif_cache");
        crate::exif_processing::persist_exif_if_missing(
            Path::new(path_for_ext_check),
            path_for_ext_check,
            bytes,
        );
    }

    // AI Denoise works on Rawtonic's own mosaic, and film negative conversion
    // needs sensor-linear camera-RGB transmission before white balance, camera
    // matrix and gamut clipping, so both develop with rawler.
    if unsupported_raw_format(Path::new(path_for_ext_check)).is_none()
        && should_use_apple_raw9(
            is_raw_file(path_for_ext_check),
            use_fast_raw_dev,
            settings,
            options.mosaic_denoise.is_some(),
            variant,
        )
    {
        if cancel_token
            .as_ref()
            .is_some_and(rawtonic_runtime::CancelToken::is_cancelled)
        {
            return Err(anyhow!("Load cancelled"));
        }

        match crate::apple_raw::develop_raw9(
            bytes,
            path_for_ext_check,
            &crate::apple_raw::Raw9Options::for_loading(),
        ) {
            Ok(mut image) => {
                // Saved Apple RAW 9 edits of the Canon bodies whose rawler
                // white moved to Adobe's keep their brightness (RAWL3).
                let gain =
                    rawtonic_engine::baseline_exposure::apple_raw9_gain(path_for_ext_check, bytes);
                if gain != 1.0
                    && let DynamicImage::ImageRgba32F(buffer) = &mut image
                {
                    for px in buffer.pixels_mut() {
                        px.0[0] *= gain;
                        px.0[1] *= gain;
                        px.0[2] *= gain;
                    }
                }
                // A successful Apple decode replaces an earlier embedded preview.
                note_preview_fallback(path_for_ext_check, None);
                return Ok((image, None));
            }
            Err(e) => log::warn!(
                "Apple RAW 9 unavailable for '{}', falling back to rawler: {}",
                path_for_ext_check,
                e
            ),
        }
    }

    crate::image_loader::load_base_image_measured(
        bytes,
        path_for_ext_check,
        use_fast_raw_dev,
        &options,
        cancel_token,
    )
}

#[tauri::command]
pub async fn load_embedded_preview(path: String) -> Result<tauri::ipc::Response, String> {
    tokio::task::spawn_blocking(move || {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("selected_embedded_preview");
        let (source_path, _) = parse_virtual_path(&path);
        if crate::file_management::is_cloud_placeholder(&source_path) || !is_raw_file(&source_path)
        {
            return Ok(tauri::ipc::Response::new(Vec::new()));
        }
        let bytes = read_file_mapped(&source_path).map_err(|error| error.to_string())?;
        let jpeg = panic::catch_unwind(panic::AssertUnwindSafe(|| priority_embedded_jpeg(&bytes)))
            .ok()
            .flatten()
            .unwrap_or_default();
        Ok(tauri::ipc::Response::new(jpeg))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Why a tool that needs full-resolution pixels cannot run on an offline
/// photograph shown from its Standard preview.
pub const OFFLINE_NEEDS_ORIGINAL: &str = "This photograph is offline and shown from its Standard preview: this tool needs the RAW file or a 1:1 preview. Reconnect the RAW file, or build 1:1 previews while it is available.";

/// The open photograph's full decode. While it is still running behind its
/// preview proxy (the editor already shows and edits the photograph), waits
/// for it (briefly, a decode takes well under a second) instead of failing
/// the command that needs full resolution. An offline photograph on its
/// Standard preview gets no decode: `OFFLINE_NEEDS_ORIGINAL` at once (on its
/// 1:1 preview, that is the source and is returned).
pub fn wait_for_original_image(source: &SourceState) -> Result<LoadedImage, String> {
    source
        .source_signal
        .wait_for(DECODE_WAIT, || original_image_settled(source))
        .unwrap_or_else(|| Err(no_original(source)))
}

/// `wait_for_original_image` for async commands: waits without holding
/// the async runtime's worker thread.
pub async fn original_image(source: &SourceState) -> Result<LoadedImage, String> {
    source
        .source_signal
        .wait_for_async(DECODE_WAIT, || original_image_settled(source))
        .await
        .unwrap_or_else(|| Err(no_original(source)))
}

const DECODE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
const NO_PHOTOGRAPH: &str = "No photograph is loaded";

/// The answer for `wait_for_original_image` once there is one: the full
/// decode, or why there will be none; `None` while it is still decoding.
fn original_image_settled(source: &SourceState) -> Option<Result<LoadedImage, String>> {
    let original = source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let offline = source
        .offline_source
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some();
    let proxy = source
        .proxy_image
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some();
    settled(original, offline, proxy)
}

/// `original_image_settled` from the open photo's source slots: its full
/// decode (`original`), whether it is offline, and whether a preview proxy
/// stands in while something decodes.
fn settled(
    original: Option<LoadedImage>,
    offline: bool,
    proxy: bool,
) -> Option<Result<LoadedImage, String>> {
    match (original, offline, proxy) {
        (Some(loaded), _, _) => Some(Ok(loaded)),
        // On its Standard preview: no decode will come.
        (None, true, true) => Some(Err(OFFLINE_NEEDS_ORIGINAL.to_string())),
        // Its 1:1 preview is being made the source (`open_offline`).
        (None, true, false) => None,
        (None, false, true) => None,
        (None, false, false) => Some(Err(NO_PHOTOGRAPH.to_string())),
    }
}

/// Why a wait for the full decode ended without one.
fn no_original(source: &SourceState) -> String {
    let offline = source
        .offline_source
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some();
    if offline {
        OFFLINE_NEEDS_ORIGINAL
    } else {
        NO_PHOTOGRAPH
    }
    .to_string()
}

fn publish_loaded_image(
    original_image: &std::sync::Mutex<Option<LoadedImage>>,
    signal: &SourceSignal,
    generation: &AtomicUsize,
    expected_generation: usize,
    loaded: LoadedImage,
) -> Result<(), String> {
    let mut original = original_image.lock().unwrap_or_else(|e| e.into_inner());
    // A newer cache hit may finish while this request is waiting for the
    // source lock. Check after acquiring it so an old decode cannot replace it.
    if generation.load(Ordering::SeqCst) != expected_generation {
        return Err("Load cancelled".to_string());
    }
    *original = Some(loaded);
    drop(original);
    signal.changed();
    Ok(())
}

/// Full size of the photograph whose preview proxy `load_image_proxy` made
/// current.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyInfo {
    pub width: u32,
    pub height: u32,
    pub is_raw: bool,
    /// See `LoadImageResult::new_edit_frame`.
    pub new_edit_frame: Option<u32>,
}

/// Makes the photograph's stored preview proxy (preview_proxy.rs) the
/// preview source until `load_image` has decoded it, so Develop shows the
/// developed photograph at once. None without a stored proxy (`load_image`
/// then hands over a draft, `DRAFT_EVENT`) or when the full decode is
/// already in memory (then `load_image` is quick anyway): decoded before,
/// or kept by the prefetch for this photograph (`proxy_worker`).
#[tauri::command]
pub async fn load_image_proxy(
    path: String,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<Option<ProxyInfo>, String> {
    let develop = tauri::Manager::state::<DevelopSession>(&app_handle);
    let merges = tauri::Manager::state::<MergeState>(&app_handle);
    #[cfg(feature = "performance-profiling")]
    let performance_start = Instant::now();
    let (source_path, sidecar_path) = parse_virtual_path(&path);
    let source_path_str = source_path.to_string_lossy().to_string();
    if !is_raw_file(&source_path_str) {
        return Ok(None);
    }
    open_source(&state.source, &develop, &path);
    crate::editor_preview::release_still_for(
        &tauri::Manager::state::<crate::state::gpu::GpuState>(&app_handle),
        &state.source.current_source,
    );
    let settings = crate::state::settings::current(&app_handle);
    let recipe = exif_processing::load_sidecar(&sidecar_path).adjustments;
    let wanted = decode_variant(&recipe, &source_path_str);
    let decoded_key = decoded_cache_key(&source_path_str, None, wanted);
    if develop
        .decoded_image_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&decoded_key)
        .is_some()
        || crate::proxy_worker::keeps_decode_of(
            &decoded_key,
            &crate::preview_proxy::current_key(&source_path, &settings, wanted),
        )
    {
        return Ok(None);
    }
    // Only previews that stand for this photograph's decode variant and
    // frame stand in until the decode.
    if !crate::preview_proxy::may_stand_for_variant(&source_path, wanted) {
        return Ok(None);
    }
    let remembered = state
        .source
        .proxy_memory
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&path, wanted);
    let loaded = if let Some(loaded) = remembered {
        Some(loaded)
    } else {
        let read_path = path.clone();
        let read_source = source_path.clone();
        let proxy = tokio::task::spawn_blocking(move || {
            crate::preview_proxy::read_kind(
                &read_source,
                crate::preview_proxy::ProxyKind::Standard,
                &settings,
                Some(&recipe),
            )
        })
        .await
        .map_err(|e| e.to_string())?;
        proxy.map(|proxy| {
            state
                .source
                .proxy_memory
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remember(&read_path, proxy)
        })
    };
    let Some(loaded) = loaded else {
        return Ok(None);
    };
    // Another photograph was asked for meanwhile, or the decode finished.
    let current = state
        .source
        .current_source
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let decoded = state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|o| o.path == path);
    if current != path || decoded {
        return Ok(None);
    }
    let info = ProxyInfo {
        width: loaded.full_width,
        height: loaded.full_height,
        is_raw: true,
        new_edit_frame: new_edit_frame(
            &source_path_str,
            loaded.made_for.map_or(0, |made_for| made_for.frame),
        ),
    };
    // The preview job renders the proxy, not the previous photograph's
    // decode (`load_image`, which clears it too, may start later).
    if state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|o| o.path != path)
    {
        clear_source_caches(&state.source, &develop, &merges);
    }
    *state
        .source
        .proxy_image
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(loaded);
    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({
            "stage": "load_image_proxy", "ms": performance_start.elapsed().as_secs_f64() * 1000.0,
            "width": info.width, "height": info.height,
            "start_epoch_ms": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
                - performance_start.elapsed().as_secs_f64() * 1000.0
        })
    );
    Ok(Some(info))
}

/// How long the preview proxy written after a decode waits for the decode's
/// first frame (none comes when Develop is left meanwhile).
const DECODED_FRAME_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The decode to write a preview proxy from, once a frame of it was
/// rendered: written beside that frame, the proxy and its new thumbnail
/// (developed again, with their own lateral CA estimate) took the cores the
/// frame needed, 0.8 s later for a 26 MP RAF on a Ryzen 5 3600X. None when
/// the photograph was left before its frame (`still_open`) or the decode is
/// gone from memory: the proxy is then written by a later decode of it.
fn decode_for_proxy(
    rendered: &crate::state::source::RenderedSource,
    decode: &std::sync::Weak<DynamicImage>,
    still_open: impl Fn() -> bool,
    timeout: std::time::Duration,
) -> Option<Arc<DynamicImage>> {
    if !rendered.wait(decode, timeout) && !still_open() {
        return None;
    }
    decode.upgrade()
}

/// An offline recipe whose frame or decode variant differs from its previews.
const OTHER_VARIANT_OFFLINE: &str = "The saved edit develops the RAW differently from its stored previews. Reconnect the original to open it.";

/// The `sourceFrameVersion` a first edit of the RAW at `source` carries when
/// it is made on a source of frame `shown` (`DecodeVariant::frame`): None
/// where that is the newest version's frame, else `shown` (a version that
/// develops it). A never-edited photograph shown offline on previews of an
/// older frame (no decode can follow) is edited in the frame it shows
/// (src/hooks/useImageLoader.ts), so its edit never lands on another frame.
pub fn new_edit_frame(source: &str, shown: u32) -> Option<u32> {
    let newest =
        rawtonic_engine::source_frame::effective(source, rawtonic_engine::source_frame::VERSION);
    (shown != newest).then_some(shown)
}

/// Whether the pixels of a sensor AI Denoise skipped (rawler's decode, never
/// Apple's engine) differ from the plain decode of the same recipe without
/// AI Denoise: with Apple RAW 9 on.
pub fn skipped_stands_in(settings: &AppSettings) -> bool {
    settings.use_apple_raw9.unwrap_or(false)
}

/// The preferences that change a decode's pixels (linear RAW mode,
/// preprocessing colour noise and sharpening, preprocessing of other
/// formats, Apple RAW 9), as the identity of a decode: part of the
/// decoded-image cache key, of the open photograph (`LoadedImage::decoder`)
/// and of the preview proxies' key (`preview_proxy::decoder_key`).
pub fn decode_preferences(settings: &AppSettings) -> String {
    format!(
        "linear={};cnr={:?};sharp={:?};nonraw={:?};raw9={:?}",
        settings.linear_raw_mode,
        settings.raw_preprocessing_color_nr.unwrap_or(0.5),
        settings.raw_preprocessing_sharpening.unwrap_or(0.35),
        settings.apply_preprocessing_to_non_raws.unwrap_or(false),
        settings.use_apple_raw9.unwrap_or(false),
    )
}

/// The decode preferences in force, published by the settings store before
/// readers see the settings (like the develop defaults); None until it has
/// read the file (the defaults then).
static DECODE_PREFERENCES: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Publishes the preferences of `settings` (`decode_preferences`).
pub(crate) fn publish_decode_preferences(settings: &AppSettings) {
    *DECODE_PREFERENCES
        .write()
        .unwrap_or_else(|e| e.into_inner()) = Some(decode_preferences(settings));
}

/// The decode preferences in force (`decode_preferences`).
pub fn current_decode_preferences() -> String {
    DECODE_PREFERENCES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| decode_preferences(&AppSettings::default()))
}

/// A decode AI Denoise skipped (`settle_decode`).
#[derive(Debug, PartialEq)]
struct SkippedSensor {
    /// Why the recipe's AI Denoise was not applied.
    error: String,
    /// See `skipped_stands_in`.
    stands_in: bool,
}

/// What follows a full decode made for `denoise`: a sensor the denoiser
/// skips develops without AI Denoise, but by the decoder AI Denoise asks
/// for (never Apple's RAW engine): its pixels keep standing for the
/// recipe's AI Denoise (`LoadedImage::ai_denoise`) and are not cached, so
/// they never stand in for a decode without it; it returns what the editor
/// is told (`stands_in`: `skipped_stands_in` of the preferences). Any other decode goes into the decoded-image cache under `key`.
#[allow(clippy::too_many_arguments)]
fn settle_decode(
    develop: &DevelopSession,
    denoise: Option<&rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    xtrans: bool,
    stands_in: bool,
    key: &str,
    image: &Arc<DynamicImage>,
    exif: &HashMap<String, String>,
    measures: Option<DecodeMeasures>,
) -> Option<SkippedSensor> {
    if denoise.is_some_and(|d| !d.was_applied()) {
        return Some(SkippedSensor {
            error: skipped_reason(xtrans).to_string(),
            stands_in,
        });
    }
    develop
        .decoded_image_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key.to_string(), image.clone(), exif.clone(), measures);
    None
}

const NOT_BAYER: &str = "AI Denoise works on Bayer and X-Trans sensors only; this photograph's sensor (Foveon or a linear DNG) is not supported";

/// An X-Trans photo whose AI Denoise is older than version 6
/// (`XTRANS_AI_DENOISE_VERSION`): it rendered without AI Denoise when it was
/// made and still does, until the user changes its AI Denoise.
const XTRANS_EARLIER_VERSION: &str = "This edit's AI Denoise is from before AI Denoise for X-Trans sensors and is not applied; move the AI Denoise slider to apply it";

/// Why a decode skipped the recipe's AI Denoise (`settle_decode`).
fn skipped_reason(xtrans: bool) -> &'static str {
    if xtrans {
        XTRANS_EARLIER_VERSION
    } else {
        NOT_BAYER
    }
}

/// The decoded-image cache key of a full decode of the source at `path`:
/// the path, plus the AI Denoise amount and marks for a base developed for
/// the multi-scale colour noise filter (no decode-time chroma clean-up) and
/// for the second dead-photosite test, and the frame (`source_frame`), so
/// bases of different variants never stand for each other. A base of the default variant without AI Denoise
/// keeps the plain path. The decode preferences in force are part of it
/// (`current_decode_preferences`): a decode made under other preferences is
/// another decode.
pub fn decoded_cache_key(
    path: &str,
    denoise: Option<&rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    variant: DecodeVariant,
) -> String {
    decoded_cache_key_for(path, denoise, variant, &current_decode_preferences())
}

/// `decoded_cache_key` under `preferences` (`decode_preferences`).
pub(crate) fn decoded_cache_key_for(
    path: &str,
    denoise: Option<&rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    variant: DecodeVariant,
    preferences: &str,
) -> String {
    let mut key = path.to_string();
    // The default preferences keep the plain path.
    if preferences != decode_preferences(&AppSettings::default()) {
        key.push_str("\u{1}decoder ");
        key.push_str(preferences);
    }
    if let Some(d) = denoise {
        // The amounts' own precision: 40 and 40.02 are other decodes.
        key.push_str(&format!("\u{1}ai-denoise {}", d.amount));
        // Versions differ in the noise scale, the model and whether the
        // sensor's local means are kept (versions 3 and 4 only in that).
        if d.noise_scale != 1.0 {
            key.push_str(&format!(" ×{}", d.noise_scale));
        }
        if d.sensor_means {
            key.push_str(" means");
        }
        // The model and backend, not the instance's address: a released
        // denoiser's address can be given to another model (G74/MEMUNL1).
        key.push(' ');
        key.push_str(&d.denoiser.result_identity());
    }
    if variant.multiscale {
        key.push_str("\u{1}cnr-ms");
    }
    match variant.dead_test {
        DeadTest::SameColour => {}
        DeadTest::Adjacent => key.push_str("\u{1}dead-adjacent"),
        DeadTest::Isolated => key.push_str("\u{1}defects-isolated"),
        DeadTest::IsolatedTexture => key.push_str("\u{1}defects-texture"),
        DeadTest::IsolatedBlack => key.push_str("\u{1}defects-black"),
        DeadTest::IsolatedCross => key.push_str("\u{1}defects-cross"),
        DeadTest::IsolatedMedian => key.push_str("\u{1}defects-median"),
    }
    if variant.frame > 0 {
        key.push_str(&format!("\u{1}frame {}", variant.frame));
    }
    match variant.black {
        BlackLevels::Clipped => {}
        BlackLevels::Unbiased => key.push_str("\u{1}black-unbiased"),
        BlackLevels::UnbiasedBorder => key.push_str("\u{1}black-unbiased-border"),
        BlackLevels::UnbiasedWide => key.push_str("\u{1}black-unbiased-wide"),
    }
    if variant.highlights == HighlightRebuild::Ratios {
        key.push_str("\u{1}highlights-ratios");
    }
    if variant.warp_planes == WarpPlanes::Camera {
        key.push_str("\u{1}warp-camera-planes");
    }
    if variant.raw_transmission {
        key.push_str("\u{1}raw-transmission");
    }
    key
}

/// Loads (or reuses from `develop.decoded_image_cache` when `with_clip_mask`
/// is false) the non-negative sensor-linear camera-RGB transmission decode of
/// a RAW photo for `js_adjustments`, caching the decoded image under its
/// `raw_transmission = true` cache key so enabling Negative immediately after
/// hits cache without decoding the RAW twice.
pub(crate) async fn load_raw_transmission_for_recipe(
    path: &str,
    js_adjustments: &Value,
    with_clip_mask: bool,
    app_handle: &tauri::AppHandle,
) -> Result<
    (
        Arc<DynamicImage>,
        Option<rawtonic_rawdecode::raw_processing::SensorClip>,
    ),
    String,
> {
    let develop = tauri::Manager::state::<DevelopSession>(app_handle);
    let (source_path, _) = parse_virtual_path(path);
    let source = source_path.to_string_lossy().to_string();
    let settings = crate::state::settings::current(app_handle);
    let decoder = decode_preferences(&settings);
    let mut variant = decode_variant(js_adjustments, &source);
    variant.raw_transmission = true;
    let denoise = crate::ai_denoise::option_for(app_handle, js_adjustments, &source_path)
        .await
        .ok()
        .flatten();
    let key = decoded_cache_key_for(&source, denoise.as_ref(), variant, &decoder);
    if !with_clip_mask
        && let Some((cached, _, _)) = develop
            .decoded_image_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_measured(&key)
    {
        return Ok((cached, None));
    }
    let decode_source = source.clone();
    let decode_settings = settings.clone();
    let (image, clip, exif, skipped) = tokio::task::spawn_blocking(move || {
        let bytes = fs::read(&decode_source).map_err(|e| e.to_string())?;
        let mut options = base_options(&decode_settings, variant);
        options.mosaic_denoise = denoise.clone();
        let (image, clip) = rawtonic_engine::image_loader::load_base_image_transmission(
            &bytes,
            &decode_source,
            &options,
            with_clip_mask,
            None,
        )
        .map_err(|e| e.to_string())?;
        let skipped = denoise.as_ref().is_some_and(|d| !d.was_applied());
        let exif = exif_processing::read_exif_data(&decode_source, &bytes);
        Ok::<_, String>((image, clip, exif, skipped))
    })
    .await
    .map_err(|e| e.to_string())??;
    let image = Arc::new(image);
    if !skipped {
        develop
            .decoded_image_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, Arc::clone(&image), exif, None);
    }
    Ok((image, clip))
}

/// Drops the open photograph's source and everything derived from it.
pub(crate) fn clear_source_caches(
    source: &SourceState,
    develop: &DevelopSession,
    merges: &MergeState,
) {
    *source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    clear_derived_caches(develop, merges);
}

/// Makes `path` the open photograph (`current_source`). The bitmaps the
/// editor sent for it (`patch_cache`: AI patches, AI mask and relight data,
/// in the photograph's own frame) are dropped only for another photograph:
/// they do not depend on its decode, and the editor sends each just once
/// per photograph it opens (`patchesSentToBackend`), also when a stored
/// proxy's frame carried them before `load_image` decodes it.
pub(crate) fn open_source(source: &SourceState, develop: &DevelopSession, path: &str) {
    let mut current = source
        .current_source
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if *current != path {
        develop.invalidate(Scope::OtherPhoto);
        *current = path.to_string();
    }
}

/// Drops what was computed from the open photograph's source (previews,
/// warps, masks, tool results) and a merge result waiting to be saved.
fn clear_derived_caches(develop: &DevelopSession, merges: &MergeState) {
    develop.invalidate(Scope::Source);
    *lock_recover(&merges.result) = None;
}

/// The error of a load or develop a newer one (or another photograph)
/// replaced.
const LOAD_CANCELLED: &str = "Load cancelled";

/// The rejection of `publish_loaded_image` (a newer load replaced this one
/// while it waited for the source lock) as the cancelled develop it is: the
/// editor reads the code and shows and retries nothing.
fn publish_cancelled() -> CommandError {
    CommandError::cancelled(LOAD_CANCELLED)
}

/// The `aiDenoiseQuality` a source developed with `applied` reports.
fn quality_name(applied: Option<AiDenoiseSettings>) -> &'static str {
    if applied.is_some_and(|ai| ai.fast) {
        AI_DENOISE_FAST
    } else {
        AI_DENOISE_FULL
    }
}

/// Develops the open photograph again with AI Denoise at `amount` (0 … 100)
/// of `version` (`aiDenoiseVersion`, None: 1) and `quality`
/// (`aiDenoiseQuality`, None: "full"), for the colour noise filter
/// of its recipe (`multiscale`, see `load_base_image_from_bytes_for`; None:
/// its stored recipe's) and for its dead-photosite test
/// (`dead_pixel_adjacent`: `DeadTest::Adjacent`, with `defects_isolated`
/// `Isolated`, with `defects_texture` `IsolatedTexture`, with
/// `defects_black` `IsolatedBlack`, with `defects_cross` `IsolatedCross`,
/// with `defects_median` `IsolatedMedian`; None: its stored recipe's), black handling (`unbiased_black`: `BlackLevels::Unbiased`,
/// with `border_black` `UnbiasedBorder`, with `wide_black` `UnbiasedWide`;
/// None: its stored recipe's) and
/// highlight rebuild (`highlight_ratios`:
/// `HighlightRebuild::Ratios`; None: its stored recipe's) and the planes a
/// DNG lens warp moves (`camera_plane_warp`: `WarpPlanes::Camera`; None: its
/// stored recipe's), and makes
/// that the source; returns the AI Denoise amount it was developed with.
/// The editor also calls it after decode preferences change, including for
/// non-RAWs (at zero AI Denoise). The frame
/// stays the open source's: a source of another frame (another size) is
/// opened again instead (`load_image`), and a develop that would change the
/// size fails rather than replace the source under the editor's overlays.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn apply_ai_denoise(
    path: String,
    amount: f32,
    version: Option<u8>,
    quality: Option<String>,
    multiscale: Option<bool>,
    dead_pixel_adjacent: Option<bool>,
    defects_isolated: Option<bool>,
    defects_texture: Option<bool>,
    defects_black: Option<bool>,
    defects_cross: Option<bool>,
    defects_median: Option<bool>,
    unbiased_black: Option<bool>,
    border_black: Option<bool>,
    wide_black: Option<bool>,
    highlight_ratios: Option<bool>,
    camera_plane_warp: Option<bool>,
    raw_transmission: Option<bool>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<f32, CommandError> {
    // Not a command argument (`src/contracts/commandErrors.test.ts` pins them).
    let develop = tauri::Manager::state::<DevelopSession>(&app_handle);
    let merges = tauri::Manager::state::<MergeState>(&app_handle);
    let (source_path, _) = parse_virtual_path(&path);
    let source = source_path.to_string_lossy().to_string();
    let is_raw = is_raw_file(&source);
    if !is_raw && amount != 0.0 {
        return Err("AI Denoise works on RAW files only".into());
    }
    let stored = stored_decode_variant(&path);
    let open = state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|o| o.path == path)
        .map(|o| (o.decode.map(|d| d.frame), o.image.dimensions()));
    let variant = DecodeVariant {
        multiscale: multiscale.unwrap_or(stored.multiscale),
        dead_test: match (
            dead_pixel_adjacent.unwrap_or(stored.dead_test != DeadTest::SameColour),
            defects_isolated.unwrap_or(matches!(
                stored.dead_test,
                DeadTest::Isolated
                    | DeadTest::IsolatedTexture
                    | DeadTest::IsolatedBlack
                    | DeadTest::IsolatedCross
                    | DeadTest::IsolatedMedian
            )),
            defects_texture.unwrap_or(matches!(
                stored.dead_test,
                DeadTest::IsolatedTexture
                    | DeadTest::IsolatedBlack
                    | DeadTest::IsolatedCross
                    | DeadTest::IsolatedMedian
            )),
            defects_black.unwrap_or(matches!(
                stored.dead_test,
                DeadTest::IsolatedBlack | DeadTest::IsolatedCross | DeadTest::IsolatedMedian
            )),
            defects_cross.unwrap_or(matches!(
                stored.dead_test,
                DeadTest::IsolatedCross | DeadTest::IsolatedMedian
            )),
            defects_median.unwrap_or(stored.dead_test == DeadTest::IsolatedMedian),
        ) {
            (_, _, _, _, _, true) => DeadTest::IsolatedMedian,
            (_, _, _, _, true, false) => DeadTest::IsolatedCross,
            (_, _, _, true, false, false) => DeadTest::IsolatedBlack,
            (_, _, true, false, false, false) => DeadTest::IsolatedTexture,
            (_, true, false, false, false, false) => DeadTest::Isolated,
            (true, false, false, false, false, false) => DeadTest::Adjacent,
            (false, false, false, false, false, false) => DeadTest::SameColour,
        },
        frame: open.and_then(|(frame, _)| frame).unwrap_or(stored.frame),
        black: match (
            unbiased_black.unwrap_or(stored.black.unbiased()),
            border_black.unwrap_or(matches!(
                stored.black,
                BlackLevels::UnbiasedBorder | BlackLevels::UnbiasedWide
            )),
            wide_black.unwrap_or(stored.black == BlackLevels::UnbiasedWide),
        ) {
            (false, _, _) => BlackLevels::Clipped,
            (true, false, _) => BlackLevels::Unbiased,
            (true, true, false) => BlackLevels::UnbiasedBorder,
            (true, true, true) => BlackLevels::UnbiasedWide,
        },
        highlights: match highlight_ratios {
            Some(true) => HighlightRebuild::Ratios,
            Some(false) => HighlightRebuild::Offsets,
            None => stored.highlights,
        },
        warp_planes: match camera_plane_warp {
            Some(true) => WarpPlanes::Camera,
            Some(false) => WarpPlanes::Output,
            None => stored.warp_planes,
        },
        raw_transmission: raw_transmission.unwrap_or(stored.raw_transmission),
    };
    let recipe = serde_json::json!({
        "aiDenoise": amount,
        "aiDenoiseVersion": version.unwrap_or(1),
        AI_DENOISE_QUALITY_KEY: quality.as_deref().unwrap_or(AI_DENOISE_FULL),
    });
    // One snapshot of the preferences for the decode, its key and the source
    // it becomes (the model may take a while to load).
    let settings = crate::state::settings::current(&app_handle);
    let decoder = decode_preferences(&settings);
    let denoise = crate::ai_denoise::option_for(&app_handle, &recipe, &source_path).await?;
    let applied_ai = ai_denoise_settings(&recipe).filter(|_| denoise.is_some());
    let applied = if denoise.is_some() {
        amount.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let my_generation = state
        .source
        .load_image_generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    let tracker = state.source.load_image_generation.clone();
    let key = decoded_cache_key_for(&source, denoise.as_ref(), variant, &decoder);
    let cached = develop
        .decoded_image_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_measured(&key);
    let (image, measures, skipped) = match cached {
        Some((image, _, measures)) => (image, measures, false),
        None => {
            let cancel_token = Some(rawtonic_runtime::CancelToken::new(tracker, my_generation));
            let decode_source = source.clone();
            let denoise_fast = applied_ai.map(|ai| ai.fast);
            let ((image, measures), exif, skipped) = tokio::task::spawn_blocking(move || {
                // AI Denoise counts in the memory budget while it runs.
                let warm = denoise
                    .as_ref()
                    .is_some_and(crate::memory_broker::ai_denoise_warm);
                let network = denoise.as_ref().map(|denoise| {
                    crate::memory_broker::Network::for_loaded_denoiser(
                        denoise,
                        denoise_fast.unwrap_or(false),
                    )
                });
                let denoise = denoise.zip(network).map(|(denoise, network)| {
                    crate::memory_broker::counting_ai_denoise(
                        denoise,
                        network,
                        rawtonic_runtime::memory_budget::Class::Visible,
                        !warm,
                    )
                });
                let _denoise_memory = denoise_fast.and(network).and_then(|network| {
                    crate::memory_broker::photo_pixels(Path::new(&decode_source)).map(|pixels| {
                        crate::memory_broker::hold_ai_denoise_decode(pixels, network, warm)
                    })
                });
                let bytes = fs::read(&decode_source).map_err(|e| e.to_string())?;
                let image = load_base_image_measured_for(
                    &bytes,
                    &decode_source,
                    false,
                    &settings,
                    cancel_token,
                    denoise.clone(),
                    None,
                    Some(variant),
                )
                .map_err(|e| e.to_string())?;
                let skipped = denoise.as_ref().is_some_and(|d| !d.was_applied());
                let exif = exif_processing::read_exif_data(&decode_source, &bytes);
                Ok::<_, String>((image, exif, skipped))
            })
            .await
            .map_err(|e| e.to_string())?
            // A newer load or another photograph stopped the decode.
            .map_err(|e| {
                CommandError::from(e).or_cancelled(
                    state.source.load_image_generation.load(Ordering::SeqCst) != my_generation,
                )
            })?;
            let image = Arc::new(image);
            if !skipped {
                develop
                    .decoded_image_cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, image.clone(), exif, measures);
            }
            (image, measures, skipped)
        }
    };
    if *state
        .source
        .current_source
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        != path
    {
        return Err(CommandError::cancelled(LOAD_CANCELLED));
    }
    // Developed again in the same frame: the same size as the source it
    // replaces.
    if let Some((_, size)) = open
        && image.dimensions() != size
    {
        return Err(format!(
            "Developed again at {:?} instead of the open {:?}: the photograph has to be opened again",
            image.dimensions(),
            size
        )
        .into());
    }
    publish_loaded_image(
        &state.source.original_image,
        &state.source.source_signal,
        &state.source.load_image_generation,
        my_generation,
        LoadedImage {
            path,
            image,
            is_raw,
            decode: Some(variant),
            preview_decode: None,
            ai_denoise: applied_ai,
            decoder: Some(decoder),
            measures,
        },
    )
    .map_err(|_| publish_cancelled())?;
    clear_derived_caches(&develop, &merges);
    if skipped {
        // Published as the load does (its pixels stand in for the recipe's
        // AI Denoise, under the preferences just in force); the editor is
        // told, shows them and marks the amount failed.
        let xtrans = crate::ai_denoise::sensor_kind(&source_path).await
            == rawtonic_rawdecode::raw_processing::SensorKind::XTrans;
        return Err(CommandError::new(
            ErrorCode::Unsupported,
            skipped_reason(xtrans),
        ));
    }
    Ok(applied)
}

/// Event with a never-opened photograph's draft (`DraftInfo`), made by its
/// full decode before demosaicing and shown until the decode is in.
pub const DRAFT_EVENT: &str = "develop-draft-ready";

#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct DraftInfo {
    path: String,
    width: u32,
    height: u32,
    is_raw: bool,
}

/// How long the full development waits for its draft's first frame (none
/// comes while Develop is not shown).
const DRAFT_FRAME_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// The draft sink of the full decode of `path` (load request `generation`):
/// the draft becomes the preview source while that photograph is still the
/// one asked for and shows nothing else, and the editor is told. Never
/// stored as a preview proxy. Returns once a frame of the draft is rendered
/// (at most `DRAFT_FRAME_WAIT`): the full development starts then. Beside
/// it, the frame's CPU work (colour noise pyramid) took three times as long:
/// a 24 MP CR3's first frame came 0.5 s after the draft on a Ryzen 5 3600X.
fn draft_sink(
    app_handle: &tauri::AppHandle,
    path: &str,
    generation: usize,
) -> Arc<rawtonic_rawdecode::raw_processing::DraftSink> {
    use tauri::{Emitter, Manager};
    let app = app_handle.clone();
    let path = path.to_string();
    Arc::new(rawtonic_rawdecode::raw_processing::DraftSink(Box::new(
        move |image, (full_width, full_height)| {
            let state = app.state::<AppState>();
            if state.source.load_image_generation.load(Ordering::SeqCst) != generation
                || *state
                    .source
                    .current_source
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    != path
            {
                return;
            }
            let image = Arc::new(image);
            let draft = Arc::downgrade(&image);
            {
                let mut proxy = state
                    .source
                    .proxy_image
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if proxy.as_ref().is_some_and(|p| p.path == path) {
                    return;
                }
                *proxy = Some(crate::state::source::LoadedProxy {
                    path: path.clone(),
                    image,
                    full_width,
                    full_height,
                    is_raw: true,
                    made_for: None,
                    measures: None,
                });
            }
            #[cfg(feature = "performance-profiling")]
            log::info!(
                "[PERF] {}",
                serde_json::json!({"stage": "develop_draft", "width": full_width, "height": full_height,
                    "epoch_ms": crate::performance::epoch_ms()})
            );
            let _ = app.emit(
                DRAFT_EVENT,
                DraftInfo {
                    path: path.clone(),
                    width: full_width,
                    height: full_height,
                    is_raw: true,
                },
            );
            #[cfg(feature = "performance-profiling")]
            let waited = Instant::now();
            let _rendered = state.source.rendered_source.wait(&draft, DRAFT_FRAME_WAIT);
            #[cfg(feature = "performance-profiling")]
            log::info!(
                "[PERF] {}",
                serde_json::json!({"stage": "draft_frame_wait", "ms": waited.elapsed().as_secs_f64() * 1000.0,
                    "rendered": _rendered})
            );
        },
    )))
}

#[tauri::command]
pub async fn load_image(
    path: String,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<LoadImageResult, CommandError> {
    let develop = tauri::Manager::state::<DevelopSession>(&app_handle);
    let merges = tauri::Manager::state::<MergeState>(&app_handle);
    #[cfg(feature = "performance-profiling")]
    let performance_start = Instant::now();
    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({"stage": "load_image_received", "epoch_ms": crate::performance::epoch_ms()})
    );
    let my_generation = state
        .source
        .load_image_generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    let generation_tracker = state.source.load_image_generation.clone();
    let cancel_token = Some(rawtonic_runtime::CancelToken::new(
        generation_tracker.clone(),
        my_generation,
    ));
    open_source(&state.source, &develop, &path);
    crate::editor_preview::release_still_for(
        &tauri::Manager::state::<crate::state::gpu::GpuState>(&app_handle),
        &state.source.current_source,
    );
    *state
        .source
        .offline_source
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    {
        // Another photograph's proxy is of no use any more.
        let mut proxy = state
            .source
            .proxy_image
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if proxy.as_ref().is_some_and(|p| p.path != path) {
            *proxy = None;
        }
    }
    state.source.source_signal.changed();

    // The step onto it opened its kept decode already (`open_kept_decode`):
    // that source and what was computed from it stay when the decoded
    // cache answers with the same decode below.
    let opened_already = state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|o| o.path == path)
        .map(|o| Arc::clone(&o.image));
    if opened_already.is_none() {
        clear_source_caches(&state.source, &develop, &merges);
    }

    let (source_path, sidecar_path) = parse_virtual_path(&path);
    let source_path_str = source_path.to_string_lossy().to_string();
    // Another file than the one opened before (replaced on disk): nothing
    // decoded from the old one may stand for it.
    if crate::session_bridge::note_file_opened(&source_path) {
        develop
            .decoded_image_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        clear_source_caches(&state.source, &develop, &merges);
    }

    let mut metadata: ImageMetadata = crate::exif_processing::load_sidecar(&sidecar_path);
    // A camera TIFF's edit made on its embedded thumbnail opens moved to
    // the full frame (`recipe_frame`); the sidecar is written only when the
    // user saves.
    rawtonic_engine::recipe_frame::conform(&mut metadata.adjustments, &source_path);

    // An offline RAW renders with what its previews keep of the file (base
    // look, colour, lens defaults); one that can be read with its file.
    let stored_exif = if is_raw_file(&source_path_str) {
        crate::preview_proxy::prepare_offline(&source_path)
    } else {
        None
    };

    let settings = crate::state::settings::current(&app_handle);
    let proxy_settings = settings.clone();
    // The decode's preferences, for what follows it (the decode moves its own).
    let decoder = decode_preferences(&settings);
    let decode_stands_in = skipped_stands_in(&settings);

    // Offline (missing, unreadable or not downloaded): the photograph
    // opens on its preview proxies, as Lightroom's smart previews and
    // Capture One's previews of offline images.
    if is_raw_file(&source_path_str)
        && !crate::preview_proxy::source_available(&source_path)
        && let Some(result) = open_offline(
            &state,
            &path,
            &source_path,
            my_generation,
            metadata.clone(),
            stored_exif,
            &settings,
        )
        .await?
    {
        return Ok(result);
    }

    let path_clone = source_path_str.clone();

    // AI Denoise from the recipe; if its model cannot be had, the photograph
    // still opens and the frontend reports why.
    let (denoise, mut ai_denoise_error) = if is_raw_file(&source_path_str) {
        match crate::ai_denoise::option_for(&app_handle, &metadata.adjustments, &source_path).await
        {
            Ok(denoise) => (denoise, None),
            Err(e) => (None, Some(e.message)),
        }
    } else {
        (None, None)
    };
    // The AI Denoise the photograph is developed with.
    let applied_ai = rawtonic_engine::image_loader::ai_denoise_settings(&metadata.adjustments)
        .filter(|_| denoise.is_some());
    // Report the same f32 percentage the decoder read from the recipe.
    // Multiplying its normalized amount by 100 can lose another bit.
    let mut ai_denoise = applied_ai.map_or(0.0, |_| {
        (metadata.adjustments["aiDenoise"].as_f64().unwrap_or(0.0) as f32).clamp(0.0, 100.0)
    });
    let ai_denoise_version = applied_ai.map_or(1, |ai| ai.version);
    let ai_denoise_quality = quality_name(applied_ai);
    let mut ai_denoise_stand_in = false;
    // The opened recipe decides the decode-time chroma clean-up, the
    // dead-photosite test and the frame (a virtual copy's own recipe).
    let variant = decode_variant(&metadata.adjustments, &source_path_str);
    // A photograph shown on nothing developed yet (no stored proxy) gets a
    // draft from its decode.
    let draft = (is_raw_file(&source_path_str)
        && state
            .source
            .proxy_image
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_none_or(|p| p.path != path))
    .then(|| draft_sink(&app_handle, &path, my_generation));
    let cache_key = decoded_cache_key_for(&source_path_str, denoise.as_ref(), variant, &decoder);
    // The memory budget learns when its network runs.
    let denoise_warm = denoise
        .as_ref()
        .is_some_and(crate::memory_broker::ai_denoise_warm);
    let denoise_fast = applied_ai.map(|ai| ai.fast);
    let network = denoise.as_ref().map(|denoise| {
        crate::memory_broker::Network::for_loaded_denoiser(denoise, denoise_fast.unwrap_or(false))
    });
    let decode_denoise = denoise.clone().zip(network).map(|(denoise, network)| {
        crate::memory_broker::counting_ai_denoise(
            denoise,
            network,
            rawtonic_runtime::memory_budget::Class::Visible,
            !denoise_warm,
        )
    });

    let cached_data = {
        let mut cache = develop
            .decoded_image_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let cached = cache.get_measured(&cache_key);
        if cached.is_none() {
            cache.make_room_for_next();
        }
        cached
    };

    #[cfg(feature = "performance-profiling")]
    let was_cached = cached_data.is_some();
    let (pristine_arc, exif_data, measures) = if let Some((cached_img, cached_exif, measures)) =
        cached_data
    {
        (cached_img, cached_exif, measures)
    } else {
        if let Some(message) = offline_without_preview(&source_path) {
            return Err(message.into());
        }
        if crate::file_management::is_cloud_placeholder(&source_path) {
            return Err(format!(
                "'{}' is stored in iCloud and hasn't been downloaded yet. Download it in Finder, then try again.",
                source_path_str
            ).into());
        }

        let held_key = cache_key.clone();
        let ((pristine_img, measures), exif_data_loaded) = tokio::task::spawn_blocking(move || {
            if generation_tracker.load(Ordering::SeqCst) != my_generation {
                return Err("Load cancelled".into());
            }
            #[cfg(feature = "performance-profiling")]
            log::info!(
                "[PERF] {}",
                serde_json::json!({"stage": "load_image_decode_start", "epoch_ms": crate::performance::epoch_ms()})
            );
            // The multi view's background work holds the decodes of other
            // cells for their 1:1 previews: a cell made the primary opens
            // on its decode (finished first, when under way) instead of
            // decoding the RAW again.
            // Stepping through photographs: the prefetch decoding this one
            // ahead is finished and taken over (one decoding another is
            // cancelled for this decode).
            let held = crate::multi_view_prefetch::held_or_pending_decode(
                &held_key,
                &settings,
                std::time::Duration::from_secs(3),
            )
            .or_else(|| {
                crate::proxy_worker::decode_for_open(
                    &held_key,
                    crate::preview_proxy::current_key(Path::new(&path_clone), &settings, variant),
                    std::time::Duration::from_secs(3),
                )
            });
            // Its decode goes first (the background work waits).
            let _decoding = held.is_none().then(crate::multi_view_prefetch::PrimaryDecode::start);
            // AI Denoise counts in the memory budget while it runs.
            let network = denoise_fast.and(network).filter(|_| held.is_none());
            let _denoise_memory = network.and_then(|network| {
                crate::memory_broker::photo_pixels(Path::new(&path_clone)).map(|pixels| {
                    crate::memory_broker::hold_ai_denoise_decode(pixels, network, denoise_warm)
                })
            });

            #[allow(clippy::type_complexity)]
            let result: Result<((Arc<DynamicImage>, Option<DecodeMeasures>), HashMap<String, String>), CommandError> =
                (|| match rawtonic_engine::file_io::read_file_mapped_with_metadata(Path::new(&path_clone)) {
                    Ok((mmap, file_metadata)) => {
                        if generation_tracker.load(Ordering::SeqCst) != my_generation {
                            return Err("Load cancelled".into());
                        }
                        if let Some(held) = held {
                            let exif = exif_processing::read_exif_data(&path_clone, &mmap);
                            return Ok((held, exif));
                        }

                        // The decode reads every byte: from a share ahead of
                        // the mapping's faults, and the base look the first
                        // render applies from the same mapping.
                        let read_ahead = crate::file_management::read_ahead_for_decode(
                            Path::new(&path_clone),
                            cancel_token.clone(),
                        );
                        let mmap: SharedBytes = Arc::new(mmap);
                        let decoded = crate::baseline_exposure::decode_with_base_look(
                            &path_clone,
                            mmap.clone(),
                            rawtonic_fs::FileStamp::from_metadata(&file_metadata),
                            || {
                                load_base_image_measured_for(
                                    (*mmap).as_ref(),
                                    &path_clone,
                                    false,
                                    &settings,
                                    cancel_token.clone(),
                                    decode_denoise.clone(),
                                    draft.clone(),
                                    Some(variant),
                                )
                            },
                        );
                        drop(read_ahead);
                        let (img, measures) = decoded?;
                        let mmap: &[u8] = (*mmap).as_ref();
                        let exif = {
                            #[cfg(feature = "performance-profiling")]
                            let _stage =
                                crate::performance::PerformanceStage::new("source_exif_read");
                            exif_processing::read_exif_data(&path_clone, mmap)
                        };
                        Ok(((Arc::new(img), measures), exif))
                    }
                    Err(e) => {
                        log::warn!(
                            "Failed to memory-map file '{}': {}. Falling back to standard read.",
                            path_clone,
                            e
                        );
                        let bytes = fs::read(&path_clone).map_err(|io_err| {
                            format!("Fallback read failed for {}: {}", path_clone, io_err)
                        })?;

                        if generation_tracker.load(Ordering::SeqCst) != my_generation {
                            return Err("Load cancelled".into());
                        }

                        let (img, measures) = load_base_image_measured_for(
                            &bytes,
                            &path_clone,
                            false,
                            &settings,
                            cancel_token.clone(),
                            decode_denoise.clone(),
                            draft.clone(),
                            Some(variant),
                        )?;
                        let exif = {
                            #[cfg(feature = "performance-profiling")]
                            let _stage =
                                crate::performance::PerformanceStage::new("source_exif_read");
                            exif_processing::read_exif_data(&path_clone, &bytes)
                        };
                        Ok(((Arc::new(img), measures), exif))
                    }
                })();
            result
        })
        .await
        .map_err(|e| e.to_string())??;

        let arc_img = pristine_img;
        // Why a skipped sensor was skipped: an X-Trans edit from before
        // version 6, or a sensor AI Denoise does not take.
        let xtrans = denoise.as_ref().is_some_and(|d| !d.was_applied())
            && crate::ai_denoise::sensor_kind(&source_path).await
                == rawtonic_rawdecode::raw_processing::SensorKind::XTrans;
        if let Some(skipped) = settle_decode(
            &develop,
            denoise.as_ref(),
            xtrans,
            decode_stands_in,
            &cache_key,
            &arc_img,
            &exif_data_loaded,
            measures,
        ) {
            ai_denoise = 0.0;
            ai_denoise_error = Some(skipped.error);
            ai_denoise_stand_in = skipped.stands_in;
        }

        (arc_img, exif_data_loaded, measures)
    };

    if state.source.load_image_generation.load(Ordering::SeqCst) != my_generation {
        return Err("Load cancelled".into());
    }
    // Another decode than the one opened at the step: what was computed
    // from that one goes.
    if opened_already
        .as_ref()
        .is_some_and(|opened| !Arc::ptr_eq(&pristine_arc, opened))
    {
        clear_source_caches(&state.source, &develop, &merges);
    }

    let is_raw = is_raw_file(&source_path_str);

    let (orig_width, orig_height) = pristine_arc.dimensions();

    // Weak: a decode left for another photograph stays only as long as the
    // decoded-image cache keeps it.
    let proxy_source = Arc::downgrade(&pristine_arc);
    publish_loaded_image(
        &state.source.original_image,
        &state.source.source_signal,
        &state.source.load_image_generation,
        my_generation,
        LoadedImage {
            path: path.clone(),
            image: pristine_arc,
            is_raw,
            decode: Some(variant),
            preview_decode: None,
            ai_denoise: applied_ai,
            decoder: Some(decoder),
            measures,
        },
    )?;
    // Develop's memory at its stages, for runs on small machines (G74/MEM18;
    // the AI work made ahead logs its own, `ai_ahead`).
    log::info!(
        "Develop memory: full-resolution decode of {path} ({orig_width}x{orig_height}) done; {}",
        crate::memory_pressure::memory_line()
    );
    // The full decode replaces the proxy; keep (or make) the proxy on disk
    // for the next time, at the size the viewer needs (from an undenoised
    // decode only: the proxy stands for the photograph without AI Denoise).
    *state
        .source
        .proxy_image
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    state.source.source_signal.changed();
    // Proxies stand for the master recipe's decode variant: a virtual copy
    // developed for another one leaves them as they are.
    let preview_fallback = is_raw
        .then(|| preview_fallback_reason(&source_path_str))
        .flatten();
    let unsupported_nikon_high_efficiency =
        preview_fallback == Some(PreviewFallback::UnsupportedNikonHighEfficiency);
    if is_raw
        && !unsupported_nikon_high_efficiency
        && denoise.is_none()
        && variant == stored_decode_variant(&source_path_str)
    {
        let settings = proxy_settings;
        let size = crate::preview_proxy::standard_size(
            state.preview.last_preview_dim.load(Ordering::Relaxed),
            &settings,
        );
        let source = source_path.clone();
        let app = app_handle.clone();
        let thumbnail_path = path.clone();
        rawtonic_runtime::spawn_render_thread("draft-proxy", move || {
            if crate::preview_proxy::proxy_path(&source).is_none()
                || crate::preview_proxy::stored_size(&source, &settings).is_some_and(|s| s >= size)
            {
                return;
            }
            use tauri::Manager;
            let state = app.state::<AppState>();
            let still_open = || {
                *state
                    .source
                    .current_source
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    == thumbnail_path
            };
            let Some(proxy_source) = decode_for_proxy(
                &state.source.rendered_source,
                &proxy_source,
                still_open,
                DECODED_FRAME_WAIT,
            ) else {
                return;
            };
            #[cfg(feature = "performance-profiling")]
            let _stage = crate::performance::PerformanceStage::new("preview_proxy_write");
            match crate::preview_proxy::write(
                &source,
                &proxy_source,
                size,
                &settings,
                variant,
                measures,
            ) {
                Ok(proxy) => {
                    app.state::<AppState>()
                        .source
                        .proxy_memory
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remember(&thumbnail_path, proxy);
                    crate::file_management::refresh_thumbnail(&app, &thumbnail_path);
                    crate::proxy_worker::apply_limits_near(&app, &thumbnail_path);
                }
                Err(e) => log::warn!("Preview proxy for {} not written: {}", source.display(), e),
            }
        });
    }

    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({
            "stage": "load_image", "ms": performance_start.elapsed().as_secs_f64() * 1000.0,
            "cached": was_cached, "width": orig_width, "height": orig_height,
            "epoch_ms": crate::performance::epoch_ms()
        })
    );
    // The decode keeps the file's EXIF (also in its cache): the capture
    // time the library corrected since then is shown over it.
    let exif_data = crate::session_bridge::with_capture_override(&source_path, exif_data);
    crate::contribute::note_camera(&exif_data);
    Ok(LoadImageResult {
        width: orig_width,
        height: orig_height,
        metadata,
        exif: exif_data,
        is_raw,
        ai_denoise,
        ai_denoise_version,
        ai_denoise_quality,
        ai_denoise_error,
        ai_denoise_stand_in,
        offline: None,
        color_noise_multiscale: Some(variant.multiscale),
        dead_pixel_adjacent: Some(variant.dead_test != DeadTest::SameColour),
        defects_isolated: Some(matches!(
            variant.dead_test,
            DeadTest::Isolated
                | DeadTest::IsolatedTexture
                | DeadTest::IsolatedBlack
                | DeadTest::IsolatedCross
                | DeadTest::IsolatedMedian
        )),
        defects_texture: Some(matches!(
            variant.dead_test,
            DeadTest::IsolatedTexture
                | DeadTest::IsolatedBlack
                | DeadTest::IsolatedCross
                | DeadTest::IsolatedMedian
        )),
        defects_black: Some(matches!(
            variant.dead_test,
            DeadTest::IsolatedBlack | DeadTest::IsolatedCross | DeadTest::IsolatedMedian
        )),
        defects_cross: Some(matches!(
            variant.dead_test,
            DeadTest::IsolatedCross | DeadTest::IsolatedMedian
        )),
        defects_median: Some(variant.dead_test == DeadTest::IsolatedMedian),
        new_edit_frame: is_raw
            .then(|| new_edit_frame(&source_path_str, variant.frame))
            .flatten(),
        unbiased_black: Some(variant.black.unbiased()),
        border_black: Some(matches!(
            variant.black,
            BlackLevels::UnbiasedBorder | BlackLevels::UnbiasedWide
        )),
        wide_black: Some(variant.black == BlackLevels::UnbiasedWide),
        highlight_ratios: Some(variant.highlights == HighlightRebuild::Ratios),
        camera_plane_warp: (may_hold_dng_opcodes(&source_path_str)
            && rawtonic_rawdecode::raw_processing::warp_planes_matter_at(std::path::Path::new(
                &source_path_str,
            )))
        .then_some(variant.warp_planes == WarpPlanes::Camera),
        raw_transmission: Some(variant.raw_transmission),
        developed_from_preview: preview_fallback.is_some(),
        unsupported_nikon_high_efficiency,
        camera_help: matches!(preview_fallback, Some(PreviewFallback::Other(_))),
    })
}

/// Stepping onto `path` (a RAW opened with decode `variant`, no AI Denoise)
/// whose decode the step prefetch keeps ahead (`proxy_worker::kept_decode`):
/// the decode becomes the open photograph's source at once, so its
/// developed frame can be rendered before the webview's load arrives. The
/// decode is shared with the kept slot, not copied. It is the decode the
/// load makes itself (same function, settings and variant), so an export of
/// the open photograph, which reuses this source, is unchanged: measured in
/// two 80-step culling runs, each kept decode made the source here was
/// byte-identical to a fresh decode as `load_image` makes it (159/159, 19 of
/// photographs with saved edits; notes:
/// benchmark-results/fs2-culling-c1-2026-11-01/REPORT.md). None when no
/// decode is kept for it or another photograph was asked for meanwhile.
pub(crate) fn open_kept_decode(
    state: &AppState,
    develop: &DevelopSession,
    merges: &MergeState,
    path: &str,
    variant: DecodeVariant,
    settings: &AppSettings,
) -> Option<OpenedDecode> {
    let (source_path, _) = parse_virtual_path(path);
    let source_path_str = source_path.to_string_lossy().to_string();
    let key = decoded_cache_key(&source_path_str, None, variant);
    let now = crate::preview_proxy::current_key(&source_path, settings, variant);
    let (image, measures) = crate::proxy_worker::kept_decode(&key, &now)?;
    let mut original = state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Checked under the source lock: a load of a photograph asked for
    // later clears it after this, so this decode cannot replace that one's.
    let asked_for = *state
        .source
        .current_source
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        == path;
    if !asked_for {
        return None;
    }
    let opened = OpenedDecode {
        key,
        image: Arc::clone(&image),
        measures,
    };
    if original.as_ref().is_some_and(|o| o.path == path) {
        // Its load was quicker: the source is in already.
        return Some(opened);
    }
    *original = Some(LoadedImage {
        path: path.to_string(),
        image,
        is_raw: true,
        decode: Some(variant),
        preview_decode: None,
        ai_denoise: None,
        decoder: None,
        measures,
    });
    drop(original);
    clear_derived_caches(develop, merges);
    {
        let mut proxy = state
            .source
            .proxy_image
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if proxy.as_ref().is_some_and(|p| p.path != path) {
            *proxy = None;
        }
    }
    state.source.source_signal.changed();
    Some(opened)
}

/// A kept decode made the open photograph's source (`open_kept_decode`).
pub(crate) struct OpenedDecode {
    key: String,
    image: Arc<DynamicImage>,
    measures: Option<DecodeMeasures>,
}

impl OpenedDecode {
    pub(crate) fn size(&self) -> (u32, u32) {
        self.image.dimensions()
    }

    /// Into the decoded cache with the EXIF of `path`'s file, where the
    /// photograph's `load_image` finds it (a cache hit that keeps the source
    /// and what was computed from it). Its load takes the same decode from
    /// the kept slot when it comes first.
    pub(crate) fn remember(self, develop: &DevelopSession, path: &str) {
        let (source_path, _) = parse_virtual_path(path);
        let Ok(mmap) = read_file_mapped(&source_path) else {
            return;
        };
        let exif = exif_processing::read_exif_data(&source_path.to_string_lossy(), &mmap);
        develop
            .decoded_image_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(self.key, self.image, exif, self.measures);
    }
}

/// The error for a photograph whose file is gone and that has no preview to
/// open on (it was never shown before it went offline), instead of a failed
/// file read. None when the file is there.
fn offline_without_preview(source: &Path) -> Option<String> {
    if source.exists() {
        return None;
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| source.display().to_string());
    Some(format!(
        "{name} is offline and has no preview yet: connect its drive, or right-click it › Locate Photo…"
    ))
}

/// Opens an offline photograph (its RAW cannot be read) on its preview
/// proxies: its 1:1 proxy becomes the source at full resolution (zoom,
/// masks and tools work as with the decode, from the stored data); else its
/// Standard proxy stays the source and no decode follows. None without
/// either.
async fn open_offline(
    state: &tauri::State<'_, AppState>,
    path: &str,
    source: &Path,
    generation: usize,
    metadata: ImageMetadata,
    stored_exif: Option<HashMap<String, String>>,
    settings: &AppSettings,
) -> Result<Option<LoadImageResult>, String> {
    use crate::preview_proxy::{self, ProxyKind};
    let wanted = decode_variant(&metadata.adjustments, &source.to_string_lossy());
    let exif = crate::session_bridge::with_capture_override(
        source,
        crate::exif_processing::read_rrexif_sidecar(source)
            .or(stored_exif)
            .unwrap_or_default(),
    );
    let read_source = source.to_path_buf();
    let read_settings = settings.clone();
    let read_recipe = metadata.adjustments.clone();
    let full = tokio::task::spawn_blocking(move || {
        preview_proxy::read_kind(
            &read_source,
            ProxyKind::Full,
            &read_settings,
            Some(&read_recipe),
        )
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Some(full) = full {
        let proxy_variant = crate::preview_proxy::variant_of_key(&full.key.decoder);
        let proxy_frame = proxy_variant.frame;
        let (width, height) = full.image.dimensions();
        *state
            .source
            .proxy_image
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        // Marks the source as preview data (exports never reuse it).
        *state
            .source
            .offline_source
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(path.to_string());
        // Waiters wake when the 1:1 preview is published (or this fails).
        publish_loaded_image(
            &state.source.original_image,
            &state.source.source_signal,
            &state.source.load_image_generation,
            generation,
            LoadedImage {
                path: path.to_string(),
                image: Arc::new(full.image),
                is_raw: true,
                decode: None,
                preview_decode: Some(proxy_variant),
                ai_denoise: None,
                decoder: None,
                measures: full.measures,
            },
        )
        .inspect_err(|_| state.source.source_signal.changed())?;
        return Ok(Some(LoadImageResult {
            width,
            height,
            metadata,
            exif,
            is_raw: true,
            ai_denoise: 0.0,
            ai_denoise_version: 1,
            ai_denoise_quality: AI_DENOISE_FULL,
            ai_denoise_error: None,
            ai_denoise_stand_in: false,
            offline: Some("full"),
            color_noise_multiscale: None,
            dead_pixel_adjacent: None,
            defects_isolated: None,
            defects_texture: None,
            defects_black: None,
            defects_cross: None,
            defects_median: None,
            new_edit_frame: new_edit_frame(&source.to_string_lossy(), proxy_frame),
            unbiased_black: None,
            border_black: None,
            wide_black: None,
            highlight_ratios: None,
            camera_plane_warp: None,
            raw_transmission: None,
            developed_from_preview: false,
            unsupported_nikon_high_efficiency: false,
            camera_help: false,
        }));
    }
    let remembered = state
        .source
        .proxy_memory
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path, wanted);
    let standard = match remembered {
        Some(proxy) => Some(proxy),
        None => {
            let read_source = source.to_path_buf();
            let read_settings = settings.clone();
            let read_recipe = metadata.adjustments.clone();
            tokio::task::spawn_blocking(move || {
                preview_proxy::read_kind(
                    &read_source,
                    ProxyKind::Standard,
                    &read_settings,
                    Some(&read_recipe),
                )
            })
            .await
            .map_err(|e| e.to_string())?
            .map(|proxy| {
                state
                    .source
                    .proxy_memory
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remember(path, proxy)
            })
        }
    };
    let Some(standard) = standard else {
        let other_variant = [ProxyKind::Full, ProxyKind::Standard]
            .into_iter()
            .any(|kind| {
                preview_proxy::stands_for(source, &metadata.adjustments, kind) == Some(false)
            });
        return if other_variant {
            Err(OTHER_VARIANT_OFFLINE.to_string())
        } else {
            Ok(None)
        };
    };
    let proxy_frame = standard.made_for.map_or(0, |made_for| made_for.frame);
    if state.source.load_image_generation.load(Ordering::SeqCst) != generation {
        return Err("Load cancelled".to_string());
    }
    let (width, height) = (standard.full_width, standard.full_height);
    *state
        .source
        .proxy_image
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(standard);
    *state
        .source
        .offline_source
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(path.to_string());
    state.source.source_signal.changed();
    Ok(Some(LoadImageResult {
        width,
        height,
        metadata,
        exif,
        is_raw: true,
        ai_denoise: 0.0,
        ai_denoise_version: 1,
        ai_denoise_quality: AI_DENOISE_FULL,
        ai_denoise_error: None,
        ai_denoise_stand_in: false,
        offline: Some("standard"),
        color_noise_multiscale: None,
        dead_pixel_adjacent: None,
        defects_isolated: None,
        defects_texture: None,
        defects_black: None,
        defects_cross: None,
        defects_median: None,
        new_edit_frame: new_edit_frame(&source.to_string_lossy(), proxy_frame),
        unbiased_black: None,
        border_black: None,
        wide_black: None,
        highlight_ratios: None,
        camera_plane_warp: None,
        raw_transmission: None,
        developed_from_preview: false,
        unsupported_nikon_high_efficiency: false,
        camera_help: false,
    }))
}

/// Develops the synthetic DNG with `denoise` through the decode the app
/// and an export run (`rawtonic_engine::image_loader::load_base_image`,
/// `develop_raw_image`): its `mosaic_denoise::apply` sets
/// `MosaicDenoise::applied`, which is what a development reports. Tests
/// that need a denoise that ran take this path instead of setting the flag
/// themselves, so the production path is what they assert on
/// (G74/MEMNR2 review r3).
#[cfg(test)]
pub(crate) fn develop_with_denoise(denoise: &rawtonic_rawdecode::mosaic_denoise::MosaicDenoise) {
    rawtonic_engine::image_loader::load_base_image(
        &rawtonic_rawdecode::fingerprint::synthetic::synthetic_dng(),
        "synthetic.dng",
        false,
        &rawtonic_engine::image_loader::BaseImageOptions {
            mosaic_denoise: Some(denoise.clone()),
            ..Default::default()
        },
        None,
    )
    .expect("the synthetic DNG develops");
    assert!(
        denoise.was_applied(),
        "the decode ran the denoiser; a development that reports nothing applied did not"
    );
}

#[cfg(test)]
mod activation_tests {
    use super::*;
    use crate::ipc::ErrorCode;

    #[test]
    fn apple_raw9_is_bypassed_for_raw_transmission_negative_decode() {
        let apple_on = AppSettings {
            use_apple_raw9: Some(true),
            ..AppSettings::default()
        };
        let normal = DecodeVariant::default();
        let transmission = DecodeVariant {
            raw_transmission: true,
            ..DecodeVariant::default()
        };
        assert!(should_use_apple_raw9(true, false, &apple_on, false, normal));
        assert!(!should_use_apple_raw9(
            true,
            false,
            &apple_on,
            false,
            transmission
        ));
        assert!(!should_use_apple_raw9(true, true, &apple_on, false, normal));
        assert!(!should_use_apple_raw9(true, false, &apple_on, true, normal));
        assert!(!should_use_apple_raw9(
            false, false, &apple_on, false, normal
        ));
    }

    #[test]
    fn a_wait_during_the_offline_preview_activation_keeps_waiting() {
        let loaded = LoadedImage {
            path: "a.raf".into(),
            image: Arc::new(DynamicImage::new_rgb8(2, 1)),
            is_raw: true,
            decode: None,
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        };
        // Marked offline, its 1:1 preview not published yet.
        assert!(settled(None, true, false).is_none());
        assert!(matches!(settled(Some(loaded), true, false), Some(Ok(_))));
        assert_eq!(
            settled(None, true, true).unwrap().err().as_deref(),
            Some(OFFLINE_NEEDS_ORIGINAL)
        );
        // Decoding behind its proxy; nothing open.
        assert!(settled(None, false, true).is_none());
        assert_eq!(
            settled(None, false, false).unwrap().err().as_deref(),
            Some(NO_PHOTOGRAPH)
        );
    }

    #[test]
    fn publishing_a_source_recovers_a_poisoned_slot() {
        let original = std::sync::Mutex::new(None);
        let _ = std::panic::catch_unwind(|| {
            let _guard = original.lock().unwrap();
            panic!("poison source slot");
        });
        let loaded = LoadedImage {
            path: "a.raf".into(),
            image: Arc::new(DynamicImage::new_rgb8(2, 1)),
            is_raw: true,
            decode: None,
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        };
        publish_loaded_image(
            &original,
            &SourceSignal::default(),
            &AtomicUsize::new(1),
            1,
            loaded,
        )
        .unwrap();
        assert_eq!(
            original
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .unwrap()
                .path,
            "a.raf"
        );
    }

    #[test]
    fn obsolete_load_cannot_replace_a_newer_activated_source() {
        let original = std::sync::Mutex::new(None);
        let signal = SourceSignal::default();
        let generation = AtomicUsize::new(1);
        let loaded = |path: &str| LoadedImage {
            path: path.to_owned(),
            image: Arc::new(DynamicImage::new_rgb8(2, 1)),
            is_raw: true,
            decode: None,
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        };
        publish_loaded_image(&original, &signal, &generation, 1, loaded("first.raf")).unwrap();
        generation.store(2, Ordering::SeqCst);
        publish_loaded_image(&original, &signal, &generation, 2, loaded("cached.raf")).unwrap();
        let active_pixels = original.lock().unwrap().as_ref().unwrap().image.clone();
        assert!(
            publish_loaded_image(&original, &signal, &generation, 1, loaded("first.raf")).is_err()
        );
        let active = original.lock().unwrap();
        let active = active.as_ref().unwrap();
        assert_eq!(active.path, "cached.raf");
        assert!(Arc::ptr_eq(&active.image, &active_pixels));
    }

    /// `apply_ai_denoise`'s publish step: a newer load that replaced this
    /// develop while it waited for the source lock leaves the newer source
    /// in place and rejects as the cancellation it is, so the editor neither
    /// shows an error nor marks the amount failed.
    #[test]
    fn a_superseded_develop_publishes_nothing_and_reports_cancelled() {
        let original = std::sync::Mutex::new(None);
        let signal = SourceSignal::default();
        let loaded = |path: &str| LoadedImage {
            path: path.to_owned(),
            image: Arc::new(DynamicImage::new_rgb8(2, 1)),
            is_raw: true,
            decode: None,
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        };
        let publish = |generation: &AtomicUsize, expected: usize, path: &str| {
            publish_loaded_image(&original, &signal, generation, expected, loaded(path))
                .map_err(|_| publish_cancelled())
        };
        let generation = AtomicUsize::new(2);
        publish(&generation, 2, "opened.raf").unwrap();
        let active_pixels = original.lock().unwrap().as_ref().unwrap().image.clone();
        // The develop started as generation 2; a newer load moved on before
        // it could publish.
        generation.store(3, Ordering::SeqCst);
        let error = publish(&generation, 2, "developed.raf").unwrap_err();
        assert_eq!(error.code, ErrorCode::Cancelled);
        assert_eq!(error.message, LOAD_CANCELLED);
        let active = original.lock().unwrap();
        let active = active.as_ref().unwrap();
        assert_eq!(active.path, "opened.raf");
        assert!(Arc::ptr_eq(&active.image, &active_pixels));
    }

    #[test]
    fn ai_denoise_versions_never_share_a_decoded_base() {
        use rawtonic_engine::image_loader::ai_denoise_settings;
        use rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser;
        struct Same;
        impl MosaicDenoiser for Same {
            fn result_identity(&self) -> String {
                "same".into()
            }

            fn denoise(
                &self,
                mosaic: &[f32],
                _: usize,
                _: usize,
                _: [u8; 4],
            ) -> anyhow::Result<Vec<f32>> {
                Ok(mosaic.to_vec())
            }
        }
        // One denoiser for both, as versions 3 and 4 have one model.
        let denoiser: Arc<dyn MosaicDenoiser> = Arc::new(Same);
        let preferences = decode_preferences(&AppSettings::default());
        let key = |amount: u32, version: u32| {
            let recipe = serde_json::json!({ "aiDenoise": amount, "aiDenoiseVersion": version });
            let denoise = ai_denoise_settings(&recipe)
                .unwrap()
                .mosaic_denoise(denoiser.clone());
            decoded_cache_key_for(
                "/p/A.ORF",
                Some(&denoise),
                DecodeVariant::default(),
                &preferences,
            )
        };
        // Version 4 at the same amount is version 3's network result with
        // the sensor's means kept: other pixels, another base.
        assert_ne!(key(50, 3), key(50, 4));
        assert_ne!(key(80, 3), key(80, 4));
        assert_ne!(key(30, 3), key(30, 4));
        assert_eq!(key(50, 4), key(50, 4));
        assert_ne!(key(50, 4), key(60, 4));
        // Version 3's key is the one it had before version 4.
        assert!(key(50, 3).ends_with(" ×0.8 same"));
    }

    /// A decoded base is found by its denoiser's model, not by the
    /// instance's address: another model given a released denoiser's
    /// address never takes its base, and the same model loaded again does
    /// (G74/MEMUNL1 review r3).
    #[test]
    fn decoded_bases_key_on_the_denoisers_model_not_its_address() {
        use rawtonic_engine::image_loader::ai_denoise_settings;
        use rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser;
        struct Model(&'static str);
        impl MosaicDenoiser for Model {
            fn result_identity(&self) -> String {
                self.0.into()
            }

            fn denoise(
                &self,
                m: &[f32],
                _: usize,
                _: usize,
                _: [u8; 4],
            ) -> anyhow::Result<Vec<f32>> {
                Ok(m.to_vec())
            }
        }
        let preferences = decode_preferences(&AppSettings::default());
        let key = |denoiser: Arc<dyn MosaicDenoiser>| {
            let recipe = serde_json::json!({ "aiDenoise": 50, "aiDenoiseVersion": 5 });
            let denoise = ai_denoise_settings(&recipe)
                .unwrap()
                .mosaic_denoise(denoiser);
            decoded_cache_key_for(
                "/p/A.NEF",
                Some(&denoise),
                DecodeVariant::default(),
                &preferences,
            )
        };
        let full = key(Arc::new(Model("full")));
        // Loaded again after an unload: the same base.
        assert_eq!(key(Arc::new(Model("full"))), full);
        // Another model, wherever it is allocated: never the same base.
        assert_ne!(key(Arc::new(Model("fast"))), full);
    }

    #[test]
    fn bases_of_different_decode_variants_never_share_a_cache_entry() {
        // Settings-store tests can publish other preferences in parallel.
        let preferences = decode_preferences(&AppSettings::default());
        let key = |path, variant| decoded_cache_key_for(path, None, variant, &preferences);
        let ms = |multiscale, dead_test| DecodeVariant {
            multiscale,
            dead_test,
            frame: 0,
            black: BlackLevels::Clipped,
            highlights: HighlightRebuild::Offsets,
            warp_planes: WarpPlanes::Output,
            raw_transmission: false,
        };
        let plain = key("/p/A.ORF", DecodeVariant::default());
        let multiscale = key("/p/A.ORF", ms(true, DeadTest::SameColour));
        let adjacent = key("/p/A.ORF", ms(true, DeadTest::Adjacent));
        let isolated = key("/p/A.ORF", ms(true, DeadTest::Isolated));
        let texture = key("/p/A.ORF", ms(true, DeadTest::IsolatedTexture));
        let black = key("/p/A.ORF", ms(true, DeadTest::IsolatedBlack));
        let cross = key("/p/A.ORF", ms(true, DeadTest::IsolatedCross));
        let median = key("/p/A.ORF", ms(true, DeadTest::IsolatedMedian));
        // The default variant's base keeps the key it always had, the
        // multi-scale one too.
        assert_eq!(plain, "/p/A.ORF");
        assert_eq!(multiscale, "/p/A.ORF\u{1}cnr-ms");
        assert_ne!(adjacent, multiscale);
        assert_ne!(isolated, multiscale);
        assert_ne!(isolated, adjacent);
        assert_ne!(texture, isolated);
        assert_ne!(texture, adjacent);
        assert_ne!(black, texture);
        assert_ne!(cross, black);
        assert_ne!(median, cross);
        assert_ne!(median, black);
        assert_ne!(cross, texture);
        assert_ne!(black, isolated);
        assert_ne!(key("/p/A.ORF", ms(false, DeadTest::Adjacent)), plain);
        assert!(adjacent.starts_with("/p/A.ORF\u{1}"));
        assert_ne!(key("/p/B.ORF", ms(true, DeadTest::SameColour)), multiscale);
        // Another frame of the RAW is another base.
        let framed = key(
            "/p/A.CR3",
            DecodeVariant {
                frame: 1,
                ..ms(true, DeadTest::Adjacent)
            },
        );
        assert_ne!(framed, key("/p/A.CR3", ms(true, DeadTest::Adjacent)));
        let unbiased = DecodeVariant {
            black: BlackLevels::Unbiased,
            ..ms(true, DeadTest::Adjacent)
        };
        assert_ne!(key("/p/A.ORF", unbiased), adjacent);
        let ratios = DecodeVariant {
            highlights: HighlightRebuild::Ratios,
            warp_planes: WarpPlanes::Output,
            ..unbiased
        };
        assert_ne!(key("/p/A.ORF", ratios), key("/p/A.ORF", unbiased));
        let border = DecodeVariant {
            black: BlackLevels::UnbiasedBorder,
            ..ratios
        };
        assert_ne!(key("/p/A.ORF", border), key("/p/A.ORF", ratios));
        let camera_planes = DecodeVariant {
            warp_planes: WarpPlanes::Camera,
            ..border
        };
        assert_ne!(key("/p/A.DNG", camera_planes), key("/p/A.DNG", border));
        let wide = DecodeVariant {
            black: BlackLevels::UnbiasedWide,
            ..border
        };
        assert_ne!(key("/p/A.ORF", wide), key("/p/A.ORF", border));
        let transmission = DecodeVariant {
            raw_transmission: true,
            ..wide
        };
        assert_ne!(key("/p/A.ORF", transmission), key("/p/A.ORF", wide));
    }

    #[test]
    fn the_stored_recipe_decides_the_decode_time_chroma_clean_up() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("A.ORF");
        std::fs::write(&raw, b"raw").unwrap();
        let raw_str = raw.to_string_lossy().to_string();
        // Never edited: the multi-scale filter, no clean-up, and the
        // isolation test with the texture rules and the colour-ratio repair
        // (a new edit's render version).
        assert_eq!(
            stored_decode_variant(&raw_str),
            DecodeVariant {
                multiscale: true,
                dead_test: DeadTest::IsolatedMedian,
                frame: 0,
                black: BlackLevels::UnbiasedWide,
                highlights: HighlightRebuild::Ratios,
                warp_planes: WarpPlanes::Output,
                raw_transmission: false,
            }
        );
        let settings = AppSettings::default();
        let today = BaseImageOptions::from_preferences(
            settings.linear_raw_mode.clone(),
            settings.raw_preprocessing_color_nr,
            settings.raw_preprocessing_sharpening,
            settings.apply_preprocessing_to_non_raws,
        );
        assert!(today.color_nr_amount > 0.0);
        let variant = |multiscale| DecodeVariant {
            multiscale,
            dead_test: DeadTest::SameColour,
            frame: 0,
            black: BlackLevels::Clipped,
            highlights: HighlightRebuild::Offsets,
            warp_planes: WarpPlanes::Output,
            raw_transmission: false,
        };
        assert_eq!(base_options(&settings, variant(true)).color_nr_amount, 0.0);
        assert_eq!(
            base_options(&settings, variant(true)).sharpening_amount,
            today.sharpening_amount
        );
        assert_eq!(
            base_options(&settings, variant(false)).color_nr_amount,
            today.color_nr_amount
        );
        let write = |path: &std::path::Path, adjustments: serde_json::Value| {
            let metadata =
                serde_json::json!({ "version": 1, "rating": 0, "adjustments": adjustments });
            std::fs::write(path, metadata.to_string()).unwrap();
        };
        // A legacy edit (old filter) keeps today's base; its v2 virtual
        // copy decides by its own recipe.
        write(
            &dir.path().join("A.ORF.rrdata"),
            serde_json::json!({ "colorNoiseReduction": 25 }),
        );
        write(
            &dir.path().join("A.ORF.c1.rrdata"),
            serde_json::json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 2 }),
        );
        assert!(!stored_decode_variant(&raw_str).multiscale);
        assert!(stored_decode_variant(&format!("{raw_str}?vc=c1")).multiscale);
        // Saved edits keep the first dead test until their render version
        // is 3.
        assert_eq!(
            stored_decode_variant(&raw_str).dead_test,
            DeadTest::SameColour
        );
        write(
            &dir.path().join("A.ORF.c2.rrdata"),
            serde_json::json!({ "colorNoiseReduction": 25, "renderVersion": 3 }),
        );
        assert_eq!(
            stored_decode_variant(&format!("{raw_str}?vc=c2")).dead_test,
            DeadTest::Adjacent
        );
        // ... and the clipped blacks until it is 8.
        assert_eq!(
            stored_decode_variant(&format!("{raw_str}?vc=c2")).black,
            BlackLevels::Clipped
        );
        write(
            &dir.path().join("A.ORF.c3.rrdata"),
            serde_json::json!({ "colorNoiseReduction": 25, "renderVersion": 8 }),
        );
        assert_eq!(
            stored_decode_variant(&format!("{raw_str}?vc=c3")).black,
            BlackLevels::Unbiased
        );
        // ... and the offset highlight rebuild until it is 9.
        assert_eq!(
            stored_decode_variant(&format!("{raw_str}?vc=c3")).highlights,
            HighlightRebuild::Offsets
        );
        write(
            &dir.path().join("A.ORF.c4.rrdata"),
            serde_json::json!({ "colorNoiseReduction": 25, "renderVersion": 9 }),
        );
        assert_eq!(
            stored_decode_variant(&format!("{raw_str}?vc=c4")).highlights,
            HighlightRebuild::Ratios
        );
        // ... and the border's black only beyond 8 extra levels until it
        // is 11.
        assert_eq!(
            stored_decode_variant(&format!("{raw_str}?vc=c4")).black,
            BlackLevels::Unbiased
        );
        write(
            &dir.path().join("A.ORF.c5.rrdata"),
            serde_json::json!({ "colorNoiseReduction": 25, "renderVersion": 11 }),
        );
        assert_eq!(
            stored_decode_variant(&format!("{raw_str}?vc=c5")).black,
            BlackLevels::UnbiasedBorder
        );
    }

    #[test]
    fn an_offline_photograph_without_preview_says_so_instead_of_a_failed_read() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("A.ORF");
        std::fs::write(&present, b"raw").unwrap();
        assert_eq!(offline_without_preview(&present), None);
        let message = offline_without_preview(&dir.path().join("Gone/B.ORF")).unwrap();
        assert!(message.starts_with("B.ORF is offline"), "{message}");
        assert!(message.contains("Locate Photo"), "{message}");
    }
}

#[cfg(test)]
mod decode_for_proxy_tests {
    use super::decode_for_proxy;
    use crate::state::source::RenderedSource;
    use image::DynamicImage;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn a_proxy_waits_for_its_frame_and_never_keeps_a_left_decode() {
        let rendered = RenderedSource::default();
        let wait = Duration::from_millis(20);
        let decode = Arc::new(DynamicImage::new_rgb32f(4, 4));
        let weak = Arc::downgrade(&decode);
        // Left before a frame of it: nothing is written.
        assert!(decode_for_proxy(&rendered, &weak, || false, wait).is_none());
        // Still open (Develop rendered nothing): written after the wait.
        assert!(decode_for_proxy(&rendered, &weak, || true, wait).is_some());
        // Rendered: written, also when the photograph was left since.
        rendered.mark(&decode);
        assert!(decode_for_proxy(&rendered, &weak, || false, Duration::ZERO).is_some());
        // Evicted from memory meanwhile: the waiting writer held no copy.
        drop(decode);
        assert!(decode_for_proxy(&rendered, &weak, || true, Duration::ZERO).is_none());
    }
}

#[cfg(test)]
mod patch_cache_tests {
    use super::*;

    /// The editor sends each AI mask bitmap once per photograph it opens
    /// (`patchesSentToBackend`); a stored proxy's frame carries them before
    /// `load_image` decodes the same photograph.
    #[test]
    fn bitmaps_sent_with_the_proxy_frame_outlive_the_decode() {
        let state = AppState::default();
        let develop = DevelopSession::default();
        let merges = MergeState::default();
        let sent =
            |develop: &DevelopSession| develop.patch_cache.lock().unwrap().contains_key("subject");
        // load_image_proxy, then the proxy frame carrying the bitmap.
        open_source(&state.source, &develop, "a.ARW");
        develop.patch_cache.lock().unwrap().insert(
            "subject".into(),
            serde_json::json!("data:image/png;base64,AA"),
        );
        // What load_image (and apply_ai_denoise) do on arrival.
        open_source(&state.source, &develop, "a.ARW");
        clear_source_caches(&state.source, &develop, &merges);
        assert!(sent(&develop));
        // Another photograph: its masks may share ids (pasted layers).
        open_source(&state.source, &develop, "b.ARW");
        assert!(!sent(&develop));
        assert_eq!(*state.source.current_source.lock().unwrap(), "b.ARW");
    }
}

#[cfg(test)]
mod develop_cache_scenarios {
    //! What each develop event costs in decodes and preview bases, with the
    //! loader's cache decisions: opening a photograph decodes it when the
    //! decoded cache lacks it (`load_image`), and its preview builds a base
    //! when the reusable bases lack it (`editor_preview`). The counts pin
    //! which caches each event's invalidation keeps (plan step 3.3).
    use super::*;
    use crate::preview_cache::PreviewBase;

    const DIM: u32 = 1920;

    #[derive(Debug, Default, PartialEq)]
    pub(crate) struct Counts {
        pub decodes: usize,
        pub bases: usize,
    }

    pub(crate) struct Editor<'a> {
        pub state: &'a AppState,
        pub develop: &'a DevelopSession,
        pub merges: &'a MergeState,
        pub counts: Counts,
    }

    impl Editor<'_> {
        /// Opens `path` as the editor does: another photograph's source and
        /// what was built from it are dropped, then its decode is taken from
        /// the cache or made, and its preview shown.
        pub fn open(&mut self, path: &str) {
            open_source(&self.state.source, self.develop, path);
            let other = self
                .state
                .source
                .original_image
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|o| o.path != path);
            if other {
                clear_source_caches(&self.state.source, self.develop, self.merges);
            }
            let key = decoded_cache_key_for(
                path,
                None,
                DecodeVariant::default(),
                &decode_preferences(&AppSettings::default()),
            );
            let cached = self.develop.decoded_image_cache.lock().unwrap().get(&key);
            let image = match cached {
                Some((image, _)) => image,
                None => {
                    self.counts.decodes += 1;
                    let image = Arc::new(DynamicImage::new_rgb32f(4, 4));
                    self.develop.decoded_image_cache.lock().unwrap().insert(
                        key,
                        Arc::clone(&image),
                        HashMap::new(),
                        None,
                    );
                    image
                }
            };
            *self.state.source.original_image.lock().unwrap() = Some(LoadedImage {
                path: path.to_string(),
                image,
                is_raw: true,
                decode: Some(DecodeVariant::default()),
                preview_decode: None,
                ai_denoise: None,
                decoder: None,
                measures: None,
            });
            self.preview(1);
        }

        /// Renders the open photograph's preview for a recipe whose
        /// geometry has `preparation_key`.
        pub fn preview(&mut self, preparation_key: u64) {
            let image = Arc::clone(
                &self
                    .state
                    .source
                    .original_image
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .image,
            );
            let mut bases = self.develop.reusable_previews.lock().unwrap();
            if bases.get(&image, preparation_key, DIM).is_none() {
                self.counts.bases += 1;
                let base = PreviewBase {
                    image: Arc::new(DynamicImage::new_rgb32f(2, 2)),
                    scale: 1.0,
                    unscaled_crop_offset: (0.0, 0.0),
                    measures: None,
                };
                bases.insert(&image, preparation_key, DIM, base);
            }
        }

        pub fn take_counts(&mut self) -> Counts {
            std::mem::take(&mut self.counts)
        }
    }

    #[test]
    fn decodes_and_preview_bases_per_develop_event() {
        let state = AppState::default();
        let develop = DevelopSession::default();
        let merges = MergeState::default();
        develop.decoded_image_cache.lock().unwrap().set_capacity(5);
        let mut editor = Editor {
            state: &state,
            develop: &develop,
            merges: &merges,
            counts: Counts::default(),
        };
        editor.open("a.ARW");
        assert_eq!(
            editor.take_counts(),
            Counts {
                decodes: 1,
                bases: 1
            }
        );
        // Photo switch and back: the first photograph's decode and preview
        // base are kept.
        editor.open("b.ARW");
        editor.open("a.ARW");
        assert_eq!(
            editor.take_counts(),
            Counts {
                decodes: 1,
                bases: 1
            }
        );
        // Recipe edit: a tone change keeps the base, a geometry change
        // builds one, neither decodes; going back to the first geometry
        // reuses its base.
        editor.preview(1);
        editor.preview(2);
        editor.preview(1);
        assert_eq!(
            editor.take_counts(),
            Counts {
                decodes: 0,
                bases: 1
            }
        );
        // The decoder's settings change: decoded again, base built again.
        {
            let _statics = crate::multi_view_prefetch::tests::STATICS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            develop.invalidate(Scope::Decoder);
        }
        editor.open("a.ARW");
        assert_eq!(
            editor.take_counts(),
            Counts {
                decodes: 1,
                bases: 1
            }
        );
    }
}

#[cfg(test)]
mod new_edit_frame_tests {
    use super::*;
    use rawtonic_engine::source_facts::{SourceFacts, VERSION, forget, register};

    /// An offline Sony aspect photo whose previews were built before frame
    /// version 2 (their facts list two frames) is edited in the frame they
    /// show: its first edit never claims the newest frame, which would
    /// develop the whole sensor once the RAW is back (review r1).
    #[test]
    fn previews_from_before_a_frame_version_pin_the_first_edit_to_theirs() {
        let arw = "/offline/ssz-new-edit-frame/DSC00018.ARW";
        register(
            arw,
            SourceFacts {
                version: 17,
                frames: Some(vec![0, 0]),
                ..Default::default()
            },
        );
        assert_eq!(new_edit_frame(arw, 0), Some(0));
        // Facts that know version 2 frame it alike: nothing to pin.
        register(
            arw,
            SourceFacts {
                version: VERSION,
                frames: Some(vec![0, 0, 0]),
                ..Default::default()
            },
        );
        assert_eq!(new_edit_frame(arw, 0), None);
        forget(arw);
        // A CR3's list from before version 2 still tells its newest frame
        // (version 2 changes only ARWs).
        let cr3 = "/offline/ssz-new-edit-frame/IMG_0001.CR3";
        register(
            cr3,
            SourceFacts {
                version: 17,
                frames: Some(vec![0, 1]),
                ..Default::default()
            },
        );
        assert_eq!(new_edit_frame(cr3, 1), None);
        assert_eq!(new_edit_frame(cr3, 0), Some(0));
        forget(cr3);
    }
}

#[cfg(test)]
mod decode_identity_tests {
    //! The decode preferences and a skipped sensor in the loader's decisions.
    use super::*;
    use rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser;

    fn settings_with(change: impl FnOnce(&mut AppSettings)) -> AppSettings {
        let mut settings = AppSettings::default();
        change(&mut settings);
        settings
    }

    #[test]
    fn raster_redevelopment_decodes_the_same_pixels_as_export() {
        use image::{ImageFormat, Rgb, RgbImage};

        let dir = tempfile::tempdir().unwrap();
        let original = DynamicImage::ImageRgb8(RgbImage::from_fn(32, 32, |x, y| {
            let v = if (8..24).contains(&x) { 145 } else { 65 };
            Rgb([v + (x * 19 % 29) as u8, v, v + (y * 17 % 23) as u8])
        }));
        let ai = crate::state::ai::AiState::default();
        let disabled = AppSettings::default();
        let enabled = settings_with(|s| s.apply_preprocessing_to_non_raws = Some(true));
        let stronger = AppSettings {
            raw_preprocessing_sharpening: Some(0.9),
            ..enabled.clone()
        };
        for (name, format) in [
            ("photo.jpg", ImageFormat::Jpeg),
            ("photo.tiff", ImageFormat::Tiff),
        ] {
            let mut encoded = std::io::Cursor::new(Vec::new());
            original.write_to(&mut encoded, format).unwrap();
            let bytes = encoded.into_inner();
            let path = dir.path().join(name);
            rawtonic_fs::atomic_write(&path, &bytes).unwrap();
            let source = path.to_str().unwrap();
            let variant = stored_decode_variant(source);
            let mut previous: Option<DynamicImage> = None;
            for settings in [&disabled, &enabled, &stronger] {
                let (developed, _) = load_base_image_measured_for(
                    &bytes,
                    source,
                    false,
                    settings,
                    None,
                    None,
                    None,
                    Some(variant),
                )
                .unwrap();
                let (export, _) = crate::export_processing::load_export_base_image(
                    &ai,
                    source,
                    false,
                    &Value::Null,
                    settings,
                    None,
                    crate::export_processing::DenoiseAdmission::Standard {
                        first_run_counted: true,
                    },
                )
                .unwrap();
                assert_eq!(developed.as_bytes(), export.as_bytes(), "{name}");
                if let Some(previous) = previous {
                    assert_ne!(developed.as_bytes(), previous.as_bytes(), "{name}");
                }
                previous = Some(developed);
            }
        }
    }

    /// Decodes made under other preferences (linear RAW mode, preprocessing
    /// colour noise and sharpening, preprocessing of other formats, Apple
    /// RAW 9) never share a decoded-image cache entry.
    #[test]
    fn decodes_under_other_preferences_never_share_a_cache_entry() {
        let key = |settings: &AppSettings| {
            decoded_cache_key_for(
                "/p/A.ORF",
                None,
                DecodeVariant::default(),
                &decode_preferences(settings),
            )
        };
        let plain = key(&AppSettings::default());
        assert_eq!(plain, key(&AppSettings::default()));
        let others = [
            settings_with(|s| s.linear_raw_mode = "linear".to_string()),
            settings_with(|s| s.raw_preprocessing_color_nr = Some(0.9)),
            settings_with(|s| s.raw_preprocessing_sharpening = Some(0.9)),
            settings_with(|s| s.apply_preprocessing_to_non_raws = Some(true)),
            settings_with(|s| s.use_apple_raw9 = Some(true)),
        ];
        for (i, other) in others.iter().enumerate() {
            assert_ne!(plain, key(other), "preference {i}");
            for (j, third) in others.iter().enumerate().skip(i + 1) {
                assert_ne!(key(other), key(third), "preferences {i} and {j}");
            }
        }
        // Unset preferences are their defaults: the same decode.
        assert_eq!(
            plain,
            key(&settings_with(|s| s.raw_preprocessing_color_nr = Some(0.5)))
        );
    }

    /// AI Denoise amounts a Preset Amount makes (40 → 40.02) are other
    /// decodes than the whole step: the key keeps the amounts' precision.
    #[test]
    fn ai_denoise_fractions_never_share_a_decoded_base() {
        let denoiser: Arc<dyn MosaicDenoiser> = Arc::new(Same);
        let key = |amount: f64| {
            let recipe = serde_json::json!({ "aiDenoise": amount, "aiDenoiseVersion": 4 });
            let denoise = rawtonic_engine::image_loader::ai_denoise_settings(&recipe)
                .unwrap()
                .mosaic_denoise(denoiser.clone());
            decoded_cache_key_for("/p/A.ORF", Some(&denoise), DecodeVariant::default(), "")
        };
        assert_ne!(key(40.0), key(40.02));
        assert_ne!(key(40.0), key(40.01));
        assert_ne!(key(50.0), key(50.4));
        assert_eq!(key(50.4), key(50.4));
    }

    /// The preview proxies' key keeps what it was (stored proxies stay valid).
    #[test]
    fn decode_preferences_are_the_proxy_keys_prefix() {
        assert_eq!(
            decode_preferences(&AppSettings::default()),
            format!(
                "linear={};cnr=0.5;sharp=0.35;nonraw=false;raw9=false",
                AppSettings::default().linear_raw_mode
            )
        );
    }

    struct Same;
    impl MosaicDenoiser for Same {
        fn result_identity(&self) -> String {
            "same".into()
        }

        fn denoise(
            &self,
            mosaic: &[f32],
            _: usize,
            _: usize,
            _: [u8; 4],
        ) -> anyhow::Result<Vec<f32>> {
            Ok(mosaic.to_vec())
        }
    }

    fn denoise() -> rawtonic_rawdecode::mosaic_denoise::MosaicDenoise {
        rawtonic_engine::image_loader::ai_denoise_settings(
            &serde_json::json!({ "aiDenoise": 50, "aiDenoiseVersion": 4 }),
        )
        .unwrap()
        .mosaic_denoise(Arc::new(Same))
    }

    /// A sensor the denoiser skips (Foveon, linear DNG, X-Trans before
    /// version 6) opens with the reason, is never cached (it would stand in
    /// for a decode without AI Denoise), and with Apple RAW 9 on is flagged:
    /// its rawler pixels differ from the plain decode the export makes.
    #[test]
    fn a_skipped_sensor_is_reported_and_never_cached() {
        let develop = DevelopSession::default();
        let image = Arc::new(DynamicImage::new_rgb32f(2, 2));
        let settle_on = |denoise: Option<&_>, xtrans: bool, settings: &AppSettings, key: &str| {
            let stands_in = skipped_stands_in(settings);
            settle_decode(
                &develop,
                denoise,
                xtrans,
                stands_in,
                key,
                &image,
                &HashMap::new(),
                None,
            )
        };
        let settle = |denoise: Option<&_>, settings: &AppSettings, key: &str| {
            settle_on(denoise, false, settings, key)
        };
        let cached = |key: &str| {
            develop
                .decoded_image_cache
                .lock()
                .unwrap()
                .get(key)
                .is_some()
        };

        let skipped = denoise();
        let off = AppSettings::default();
        let outcome = settle(Some(&skipped), &off, "skipped").unwrap();
        assert_eq!(outcome.error, NOT_BAYER);
        // An X-Trans edit from before version 6 is told how to apply it.
        let outcome = settle_on(Some(&skipped), true, &off, "skipped").unwrap();
        assert_eq!(outcome.error, XTRANS_EARLIER_VERSION);
        assert!(!cached("skipped"));
        assert!(
            !outcome.stands_in,
            "without Apple RAW 9 rawler is the plain decode"
        );
        assert!(!cached("skipped"));

        let apple = settings_with(|s| s.use_apple_raw9 = Some(true));
        let outcome = settle(Some(&skipped), &apple, "skipped").unwrap();
        assert!(outcome.stands_in);
        assert!(!cached("skipped"));

        // A denoiser that ran, or none asked for: cached, nothing reported.
        // It ran through a development, which sets `applied` itself
        // (`develop_with_denoise`; review r3).
        let ran = denoise();
        develop_with_denoise(&ran);
        assert_eq!(settle(Some(&ran), &apple, "ran"), None);
        assert!(cached("ran"));
        assert_eq!(settle(None, &apple, "plain"), None);
        assert!(cached("plain"));
    }
}
