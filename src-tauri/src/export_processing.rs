//! Desktop glue for `rawtonic_export::export_processing` (ADR 0009): the export
//! queue, its Tauri commands and events, sidecar and session access and the
//! metadata embedding stay here; the render and encoders live in the crate.
use rawtonic_export::existing_files::{
    self, Decision, ExistingFiles, ExportRecords, History, Outcome, Recorded,
};
pub use rawtonic_export::export_processing::*;
use rawtonic_export::file_export::require_local_tiff;
use rawtonic_export::original::Original;
use rawtonic_export::output::Written;
use rawtonic_export::queue::PartialExport;
use rawtonic_recipe::masks;

use crate::state::ai::AiState;
use crate::state::export::ExportState;
use crate::state::lock::lock_recover;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use image::{DynamicImage, GenericImageView, GrayImage, ImageBuffer, Luma, imageops};
use rawtonic_recipe::effects;
use rawtonic_recipe::geometry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::Emitter;
use tauri::Manager;

use crate::app_state::AppState;
use crate::exif_processing;
use crate::file_management::{parse_virtual_path, read_file_mapped};
use crate::formats::is_raw_file;
use crate::image_processing::{
    Crop, GpuContext, RenderRequest, downscale_f32_image, get_all_adjustments_from_json,
    get_or_init_gpu_context, process_and_get_dynamic_image,
    process_and_get_dynamic_image_with_precision, resolve_tonemapper_override_from_handle,
};
use crate::lut_processing::{
    convert_image_to_cube_lut, generate_identity_lut_image, get_or_load_lut,
};
use crate::mask_generation::{
    MaskBitmap, MaskDefinition, PhotoGeometry, generate_mask_bitmap, prepare_parametric_mask_source,
};

use crate::adjustment_utils::{apply_all_transformations, normalize_editor_recipe};
use crate::cache_utils::{calculate_full_job_hash, calculate_transform_hash};
use crate::editor_preview::generate_transformed_preview;
use crate::export_queue::Stage;
use crate::mask_generation::{get_cached_or_generate_mask, resolve_warped_image_for_masks};
use crate::state::develop::DevelopSession;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportCancellationRequest {
    Requested,
    AlreadyRequested,
    NoActiveTask,
}

struct ExportTaskGuard {
    task_token: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    cancellation_token: Arc<AtomicBool>,
    app_handle: Option<tauri::AppHandle>,
}

impl ExportTaskGuard {
    fn new(
        task_token: Arc<Mutex<Option<Arc<AtomicBool>>>>,
        cancellation_token: Arc<AtomicBool>,
    ) -> Self {
        Self {
            task_token,
            cancellation_token,
            app_handle: None,
        }
    }

    fn with_app_handle(
        task_token: Arc<Mutex<Option<Arc<AtomicBool>>>>,
        cancellation_token: Arc<AtomicBool>,
        app_handle: tauri::AppHandle,
    ) -> Self {
        let mut guard = Self::new(task_token, cancellation_token);
        guard.app_handle = Some(app_handle);
        guard
    }
}

impl Drop for ExportTaskGuard {
    fn drop(&mut self) {
        let app_handle = self.app_handle.clone();
        let _ = finish_export_task(
            &self.task_token,
            &self.cancellation_token,
            |cancelled| match (cancelled, app_handle) {
                (true, Some(app_handle)) => {
                    let _ = app_handle.emit("export-cancelled", ());
                }
                (false, Some(app_handle)) => {
                    let _ = app_handle.emit("export-error", "Export task terminated unexpectedly");
                }
                _ => {}
            },
        );
    }
}

fn register_export_task(
    task_token: &Mutex<Option<Arc<AtomicBool>>>,
) -> Result<Arc<AtomicBool>, String> {
    let mut active_token = task_token.lock().unwrap();
    if active_token.is_some() {
        return Err("An export is already in progress.".to_string());
    }

    let cancellation_token = Arc::new(AtomicBool::new(false));
    *active_token = Some(Arc::clone(&cancellation_token));
    Ok(cancellation_token)
}

fn request_export_cancellation<F>(
    task_token: &Mutex<Option<Arc<AtomicBool>>>,
    on_requested: F,
) -> ExportCancellationRequest
where
    F: FnOnce(),
{
    let active_token = task_token.lock().unwrap();
    let Some(cancellation_token) = active_token.as_ref() else {
        return ExportCancellationRequest::NoActiveTask;
    };

    if cancellation_token.swap(true, Ordering::SeqCst) {
        ExportCancellationRequest::AlreadyRequested
    } else {
        on_requested();
        ExportCancellationRequest::Requested
    }
}

fn finish_export_task<F>(
    task_token: &Mutex<Option<Arc<AtomicBool>>>,
    cancellation_token: &Arc<AtomicBool>,
    on_finish: F,
) -> bool
where
    F: FnOnce(bool),
{
    let mut active_token = task_token.lock().unwrap();
    let Some(current_token) = active_token.as_ref() else {
        return false;
    };
    if !Arc::ptr_eq(current_token, cancellation_token) {
        return false;
    }

    let cancelled = cancellation_token.load(Ordering::SeqCst);
    *active_token = None;

    on_finish(cancelled);
    true
}

/// Whether the open photograph's source `loaded` holds the pixels an
/// export of `adjustments` on `source` develops: the same decode variant
/// and the same AI Denoise (amount, version and so model). Anything else
/// is decoded afresh, and so is anything developed under other decode
/// preferences (linear RAW mode, preprocessing, Apple RAW 9).
fn reusable_for_export(
    loaded: &crate::state::source::LoadedImage,
    adjustments: &Value,
    source: &str,
    settings: &crate::app_settings::AppSettings,
) -> bool {
    loaded.decode == Some(crate::image_loader::decode_variant(adjustments, source))
        && loaded.decoder.as_deref()
            == Some(crate::image_loader::decode_preferences(settings).as_str())
        && loaded.ai_denoise
            == rawtonic_engine::image_loader::ai_denoise_settings(adjustments)
                .filter(|_| loaded.is_raw)
}

#[derive(Clone, Copy)]
pub(crate) enum DenoiseAdmission {
    Standard { first_run_counted: bool },
    FullCuda,
}

/// The pristine source of a full-resolution render, read from disk: RAWs
/// develop with the recipe's AI Denoise. Every export path (single images,
/// collages) loads its photos here so the same recipe develops alike; the
/// denoiser must be loaded beforehand (`ai_denoise::denoiser`), else such a
/// RAW fails. `denoise_admission` carries the photo's memory plan into the
/// decode, which can add the cost of an uncounted first run or CPU fallback.
pub(crate) fn load_export_base_image(
    ai_state: &AiState,
    source_path: &str,
    is_raw: bool,
    adjustments: &Value,
    settings: &crate::app_settings::AppSettings,
    denoise_progress: Option<rawtonic_rawdecode::mosaic_denoise::DenoiseProgress>,
    denoise_admission: DenoiseAdmission,
) -> Result<(DynamicImage, Option<crate::image_loader::DecodeMeasures>), String> {
    load_export_base_image_with_mapping(
        ai_state,
        source_path,
        is_raw,
        adjustments,
        settings,
        denoise_progress,
        denoise_admission,
        read_file_mapped(Path::new(source_path)),
    )
}

#[allow(clippy::too_many_arguments)]
fn load_export_base_image_with_mapping(
    ai_state: &AiState,
    source_path: &str,
    is_raw: bool,
    adjustments: &Value,
    settings: &crate::app_settings::AppSettings,
    denoise_progress: Option<rawtonic_rawdecode::mosaic_denoise::DenoiseProgress>,
    denoise_admission: DenoiseAdmission,
    mapping: Result<memmap2::Mmap, rawtonic_engine::file_io::ReadFileError>,
) -> Result<(DynamicImage, Option<crate::image_loader::DecodeMeasures>), String> {
    let ai = rawtonic_engine::image_loader::ai_denoise_settings(adjustments).filter(|_| is_raw);
    let denoise = if let Some(ai) = ai {
        let sensor = ai.sensor_for_source(Path::new(source_path));
        let models = lock_recover(&ai_state.denoisers);
        let denoise = ai
            .mosaic_denoise_for(sensor, |model| {
                models[crate::ai_denoise::slot(model)].clone()
            })
            .ok_or_else(|| {
                format!("{source_path} uses AI Denoise, but its model is not available")
            })?;
        // The memory budget learns when its network runs.
        let (network, first_run_counted) = match denoise_admission {
            DenoiseAdmission::Standard { first_run_counted } => (
                crate::memory_broker::Network::of_denoise(&denoise, ai.fast),
                first_run_counted,
            ),
            DenoiseAdmission::FullCuda => (crate::memory_broker::Network::FullCuda, true),
        };
        Some(crate::memory_broker::counting_ai_denoise(
            match denoise_progress {
                Some(progress) => denoise.with_progress(progress),
                None => denoise,
            },
            network,
            rawtonic_runtime::memory_budget::Class::Export,
            first_run_counted,
        ))
    } else {
        None
    };
    rawtonic_engine::image_loader::require_raw_development(source_path, || match mapping {
        Ok(mmap) => crate::image_loader::load_base_image_for_recipe_measured(
            &mmap,
            source_path,
            false,
            settings,
            None,
            denoise,
            adjustments,
        )
        .map_err(|e| export_load_error(e, "mmap")),
        Err(_) => {
            let bytes = fs::read(source_path).map_err(|e| e.to_string())?;
            crate::image_loader::load_base_image_for_recipe_measured(
                &bytes,
                source_path,
                false,
                settings,
                None,
                denoise,
                adjustments,
            )
            .map_err(|e| export_load_error(e, "bytes"))
        }
    })
}

// The persisted queue stores per-file errors as strings. Keep the codec
// message intact so the UI can localize it even after the job is reopened.
fn export_load_error(error: anyhow::Error, source: &str) -> String {
    if crate::image_loader::is_nikon_high_efficiency(&error) {
        error.to_string()
    } else {
        format!("Failed to load from {source}: {error}")
    }
}

/// A render of a region (x, y, width, height) of a prepared photograph.
pub(crate) type RenderRegion<'a> = dyn Fn([u32; 4]) -> Result<DynamicImage, String> + 'a;

/// What `render_unedited_full_size` hands its photograph's size and region
/// render to before rendering all of it.
pub(crate) type FirstRegion<'a> = dyn for<'r> Fn((u32, u32), &'r RenderRegion<'r>) + 'a;

/// A photograph not in the library yet, rendered at full size as the app
/// shows it unedited: the default recipe of a new photograph through the
/// export render (GPU), from `bytes` already read from it (a card's file is
/// read into memory, never mapped). For the import dialog's 100 % view;
/// once the photograph is ready to render, `first` may render a region of
/// it (its size, and a render of a region within it): from the same decode
/// and upload, the region's pixels are the whole render's there.
pub(crate) fn render_unedited_full_size(
    app_handle: &tauri::AppHandle,
    path: &str,
    bytes: &[u8],
    first: &FirstRegion,
) -> Result<DynamicImage, String> {
    let luts = app_handle.state::<crate::state::luts::LutState>();
    let develop = app_handle.state::<crate::state::develop::DevelopSession>();
    let gpu = app_handle.state::<crate::state::gpu::GpuState>();
    let context = get_or_init_gpu_context(&gpu, app_handle)?;
    let tonemapper_override = |is_raw| resolve_tonemapper_override_from_handle(app_handle, is_raw);
    let load_lut = |path: &str| get_or_load_lut(&luts, path).ok();
    let env = RenderEnv {
        context: &context,
        processor: &gpu.processor,
        image_cache: &develop.gpu_image_cache,
        tonemapper_override: &tonemapper_override,
        load_lut: &load_lut,
        render_inputs: None,
    };
    let unedited = decode_unedited(path, bytes, &crate::state::settings::current(app_handle))?;
    let prepared = prepare_unedited(unedited, &env)?;
    first(prepared.size(), &|region| {
        render_prepared_unedited(&prepared, Some(region), &env)
    });
    render_prepared_unedited(&prepared, None, &env)
}

/// The size `render_unedited_full_size` renders the RAW in `file` at, from
/// its header: the new recipe's crop (the camera's) of the developed frame,
/// which the decode turns upright. None where the header tells nothing.
/// Reads `file` in place (a mapping: only the metadata it needs).
pub(crate) fn unedited_size(
    path: &str,
    file: &rawtonic_engine::image_loader::SharedBytes,
) -> Option<(u32, u32)> {
    let (adjustments, _) = rawtonic_export::normalize::new_edit_from_source(
        Path::new(path),
        &rawler::rawsource::RawSource::new_from_shared(file.clone()),
    );
    let source = rawler::rawsource::RawSource::new_from_shared(file.clone()).with_path(path);
    let version = rawtonic_rawdecode::source_frame::effective(
        &source,
        rawtonic_engine::source_frame::requested(&adjustments),
    );
    let (w, h) = rawtonic_rawdecode::source_frame::frame(&source, version)?.size();
    Some(
        rawtonic_engine::image_processing::crop_rect(&adjustments[geometry::CROP.name()], w, h)
            .map_or((w, h), |(_, _, cw, ch)| (cw, ch)),
    )
}

#[cfg(test)]
fn render_unedited_full_size_with_env(
    path: &str,
    bytes: &[u8],
    settings: &crate::app_settings::AppSettings,
    env: &RenderEnv<'_>,
) -> Result<DynamicImage, String> {
    let prepared = prepare_unedited(decode_unedited(path, bytes, settings)?, env)?;
    render_prepared_unedited(&prepared, None, env)
}

/// A photograph not in the library yet, decoded for its unedited render
/// (`prepare_unedited`): the default recipe of a new photograph and the
/// source pixels, from the bytes only.
pub(crate) struct UneditedSource {
    path: String,
    is_raw: bool,
    adjustments: Value,
    versions: rawtonic_engine::recipe_versions::RecipeVersions,
    source: ExportSource,
}

pub(crate) fn decode_unedited(
    path: &str,
    bytes: &[u8],
    settings: &crate::app_settings::AppSettings,
) -> Result<UneditedSource, String> {
    let is_raw = is_raw_file(path);
    let (adjustments, normalized) =
        rawtonic_export::normalize::new_edit_from_bytes(Path::new(path), bytes);
    let versions = normalized.file_versions();
    normalized.lens?;
    // Decoded from the bytes only: the app's loader would also cache the
    // file's EXIF in sidecars beside it, and nothing may be written beside a
    // photograph that is not imported (with Apple's RAW engine preferred,
    // this view still develops with rawler).
    let frame = if is_raw {
        let source = rawler::rawsource::RawSource::new_from_slice(bytes).with_path(path);
        rawtonic_rawdecode::source_frame::effective(
            &source,
            rawtonic_engine::source_frame::requested(&adjustments),
        )
    } else {
        0
    };
    let options = crate::image_loader::base_options(
        settings,
        rawtonic_engine::image_loader::decode_variant_for_frame(&adjustments, path, frame),
    );
    let (pristine, measures) =
        crate::image_loader::load_base_image_measured(bytes, path, false, &options, None)
            .map_err(|e| e.to_string())?;
    let source = prepare_export_source(path, Arc::new(pristine), measures, &adjustments)?;
    Ok(UneditedSource {
        path: path.to_string(),
        is_raw,
        adjustments,
        versions,
        source,
    })
}

/// The export settings of the unedited render: an sRGB JPEG's pixels.
fn unedited_export_settings() -> Result<ExportSettings, String> {
    serde_json::from_value(serde_json::json!({
        "jpegQuality": 92,
        "tiffBitDepth": 16,
        "keepMetadata": false,
        "stripGps": true,
    }))
    .map_err(|e| e.to_string())
}

/// `unedited` transformed and uploaded for its renders
/// (`render_prepared_unedited`), so a region of it and then all of it
/// render from one decode, transform and upload.
pub(crate) fn prepare_unedited(
    unedited: UneditedSource,
    env: &RenderEnv<'_>,
) -> Result<PreparedExport, String> {
    prepare_export_render(
        &unedited.path,
        unedited.source,
        &unedited.adjustments,
        &unedited.versions,
        env,
        unedited.is_raw,
    )
}

/// The unedited photograph `prepared` at full size, as the app shows it
/// unedited (the export render of a new edit as a JPEG), all of it or only
/// `region` (x, y, width, height within `prepared.size()`), whose pixels
/// are those of the whole render there.
pub(crate) fn render_prepared_unedited(
    prepared: &PreparedExport,
    region: Option<[u32; 4]>,
    env: &RenderEnv<'_>,
) -> Result<DynamicImage, String> {
    let export_settings = unedited_export_settings()?;
    let image = render_prepared_export_region(
        prepared,
        env,
        "process_image_for_export",
        render_output_precision("jpeg", &export_settings),
        export_settings.color_space,
        region.map(|[x, y, width, height]| rawtonic_gpu::gpu_processing::Roi {
            x,
            y,
            width,
            height,
        }),
    )?;
    if region.is_some() {
        return Ok(image);
    }
    apply_export_geometry_and_watermark(image, &export_settings).map(|(image, _)| image)
}

/// Loads the AI Denoise models these photos' recipes use (each a recipe
/// and its photo's path, `?vc=` included), once each; photos that need it
/// fail one by one if it cannot be had. They stay loaded while the
/// returned guard lives (`ai_denoise::Keep`).
pub(crate) async fn prepare_ai_denoise<V: std::borrow::Borrow<Value>, P: AsRef<str>>(
    app_handle: &tauri::AppHandle,
    photos: impl IntoIterator<Item = (V, P)> + Send + 'static,
) -> crate::ai_denoise::Keep {
    let models = tauri::async_runtime::spawn_blocking(move || denoise_models(photos))
        .await
        .unwrap_or_default();
    load_denoise_models(app_handle, models, || false).await.0
}

/// The AI Denoise models `recipes` use.
/// (each a recipe and its photo's path, `?vc=` included): an X-Trans
/// photo's from version 6 is the X-Trans network (read from its tags,
/// `AiDenoiseSettings::models_for_source`).
pub(crate) fn denoise_models<V: std::borrow::Borrow<Value>, P: AsRef<str>>(
    photos: impl IntoIterator<Item = (V, P)>,
) -> BTreeSet<usize> {
    photos
        .into_iter()
        .filter_map(|(adjustments, path)| {
            let ai = rawtonic_engine::image_loader::ai_denoise_settings(adjustments.borrow())?;
            let source = crate::file_management::parse_virtual_path(path.as_ref()).0;
            Some(ai.models_for_source(&source))
        })
        .flatten()
        .collect()
}

/// Loads `models` (`denoise_models`), once each, and keeps them (only
/// them; an export without AI Denoise keeps none) loaded while the
/// returned guard lives: the photos take them from `AiState::denoisers`
/// (`load_export_base_image`), so an idle or memory-pressure unload must
/// not drop them under it. Stops loading when `cancelled`. Also returns the
/// models that did not load (`FailedModels`).
async fn load_denoise_models(
    app_handle: &tauri::AppHandle,
    models: BTreeSet<usize>,
    cancelled: impl Fn() -> bool + Sync,
) -> (crate::ai_denoise::Keep, FailedModels) {
    let keep = crate::ai_denoise::keep(&app_handle.state::<AiState>(), models.iter().copied());
    let mut failed = BTreeMap::new();
    for model in one_per_network(&models) {
        match crate::ai_denoise::denoiser_unless_cancelled(app_handle, model, &cancelled).await {
            None => break,
            Some(Err(e)) => {
                log::warn!("AI Denoise unavailable for this export: {e}");
                failed.insert(crate::ai_denoise::slot(model), false);
            }
            Some(Ok(_)) => {}
        }
    }
    (keep, FailedModels(Mutex::new(failed)))
}

/// The first of `models` for each network (`ai_denoise::slot`): model IDs
/// that share one are loaded, and tried again, once (G74/MEMUNL2 review r3).
fn one_per_network(models: &BTreeSet<usize>) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    models
        .iter()
        .copied()
        .filter(|&model| seen.insert(crate::ai_denoise::slot(model)))
        .collect()
}

/// The AI Denoise models that failed to load when an export run began (by
/// `ai_denoise::slot`: model IDs sharing a network count once), each with
/// whether a photo has tried it again since. A later photo tries one
/// again once per run (a download or a drive that was missing then), held
/// under the lock so that photos running side by side make one attempt, not
/// one each (G74/MEMUNL2 review r1).
#[derive(Default)]
pub(crate) struct FailedModels(Mutex<BTreeMap<usize, bool>>);

/// Keeps the AI Denoise models of one export photo (`pinned`, from `path`)
/// loaded while the guard lives, loading again those not loaded when it
/// starts: one an unload dropped since the run started, or one that failed
/// when the run began (`failed`: once per run). A run keeps only the models
/// of the photos it still exports (G74/MEMUNL1 review r2). Nothing is
/// loaded once `cancelled`.
fn keep_photo_denoisers(
    app_handle: &tauri::AppHandle,
    pinned: Option<&PinnedPhoto>,
    path: &str,
    failed: &FailedModels,
    cancelled: impl Fn() -> bool + Sync,
) -> crate::ai_denoise::Keep {
    let models = pinned
        .map(|p| denoise_models([(&p.adjustments, path)]))
        .unwrap_or_default();
    let cancelled = &cancelled;
    keep_models_loaded(
        &app_handle.state::<AiState>(),
        &models,
        path,
        failed,
        cancelled,
        // A blocking worker, not the async runtime: waiting here is fine;
        // Cancel ends the wait and the download.
        |model| match tauri::async_runtime::block_on(crate::ai_denoise::denoiser_unless_cancelled(
            app_handle, model, cancelled,
        )) {
            Some(loaded) => loaded.map(drop).map_err(|e| e.to_string()),
            None => Err("the export was cancelled".to_string()),
        },
    )
}

/// `keep_photo_denoisers` with the loading of a model (`load`) given.
fn keep_models_loaded(
    ai_state: &AiState,
    models: &BTreeSet<usize>,
    path: &str,
    failed: &FailedModels,
    cancelled: impl Fn() -> bool,
    load: impl Fn(usize) -> Result<(), String>,
) -> crate::ai_denoise::Keep {
    let (keep, missing) = crate::ai_denoise::keep_for_photo(ai_state, models);
    for model in missing {
        if cancelled() {
            break;
        }
        let slot = crate::ai_denoise::slot(model);
        let mut tried = lock_recover(&failed.0);
        match tried.get(&slot).copied() {
            // Tried again already: it stays unavailable for this run.
            Some(true) => {}
            // The first photo to find it tries it again, the others wait for
            // that attempt (held under the lock) and then find its result.
            Some(false) => {
                if cancelled() {
                    break;
                }
                match load(model) {
                    Ok(()) => {
                        tried.remove(&slot);
                    }
                    // Ended by Cancel: no attempt that failed.
                    Err(_) if cancelled() => break,
                    Err(e) => {
                        tried.insert(slot, true);
                        log::warn!("AI Denoise could not be loaded again for {path}: {e}");
                    }
                }
            }
            None => {
                drop(tried);
                match load(model) {
                    Err(_) if cancelled() => break,
                    Err(e) => {
                        log::warn!("AI Denoise could not be loaded again for {path}: {e}");
                    }
                    Ok(()) => {}
                }
            }
        }
    }
    keep
}

/// Use the Export dialog's downloader before headless exports. The workers
/// report failures per photo and recipe so other outputs can still be written.
async fn prepare_headless_super_resolution(
    app_handle: &tauri::AppHandle,
    targets: &[ExportTarget],
) {
    let mut sr_settings = targets
        .iter()
        .map(|target| &target.export_settings)
        .filter(|settings| settings.super_resolution);
    let Some(first) = sr_settings.next() else {
        return;
    };
    let needs_fast = !first.super_resolution_quality.is_full()
        || sr_settings.any(|settings| !settings.super_resolution_quality.is_full());
    match crate::super_resolution::prepare_super_resolution(app_handle.clone()).await {
        Err(error) => rawtonic_runtime::cli_eprintln!("{error}"),
        Ok(crate::super_resolution::Prepared {
            fast_error: Some(error),
            ..
        }) if needs_fast => {
            rawtonic_runtime::cli_eprintln!("Super Resolution Fast unavailable: {error}");
        }
        Ok(_) => {}
    }
}

/// Whether `path` (an exported photograph, `?vc=` included) is the one open in
/// the editor, whose unsaved recipe the export then uses. A virtual copy and
/// its master share a source file but not a recipe, so the whole path counts.
fn is_open_edit(path: &str, open_path: Option<&str>) -> bool {
    open_path == Some(path)
}

/// What one photo of an export renders and embeds, read once when the
/// export was submitted (`pin_photos`): a queued export renders this,
/// whichever library is open when it runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedPhoto {
    /// Its recipe (a virtual copy's own; the editor's for the open photo).
    pub adjustments: Value,
    /// The library metadata its files embed (a virtual copy's own rating,
    /// label and keywords); None outside a session or catalog.
    pub metadata: Option<rawtonic_metadata::Metadata>,
    /// The EXIF map its editor state held (sidecar or library): where the
    /// user's edits of the EXIF text fields live (`update_exif_of`). Its
    /// exports embed only those edits (`exif_edits`) over the EXIF they read
    /// from the original itself, so a cached or copied display map (rounded
    /// values, a shortened comment) never reaches a file, and a warm and a
    /// cold EXIF cache export the same bytes (EXF1). A job queued by an
    /// earlier build holds the cached map here, which counts the same way.
    #[serde(default)]
    pub exif: Option<std::collections::BTreeMap<String, String>>,
    /// The user's own EXIF its editor state holds (`exifOverrides`, SCW1),
    /// over `exif` or else the original's EXIF (`with_exif_overrides`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exif_overrides: Option<std::collections::BTreeMap<String, String>>,
    /// The original's EXIF as shown (`read_exif_data_from_bytes`), read once
    /// to tell the user's edits in `exif` from the camera's values.
    #[serde(skip)]
    pub from_original: std::sync::OnceLock<Option<std::collections::HashMap<String, String>>>,
    /// The session or catalog that owns it (None: no library), under which
    /// its export runs (`with_culling_owner`), never the library open then.
    #[serde(default)]
    pub owner: Option<String>,
    /// Its capture time as the library corrected it (Shift Capture Time),
    /// which its EXIF, names and file times take over the file's.
    #[serde(default)]
    pub capture: Option<rawtonic_catalog::capture_time::CaptureTime>,
    /// The original's file as the user saw it when the export was queued
    /// (`session_bridge::source_identity`): the export is refused when its
    /// file is another one by then. None for a job queued by an earlier
    /// build, which skips the check.
    #[serde(default)]
    pub source_identity: Option<String>,
    /// Its library marked it as a file Rawtonic rendered with generated
    /// areas (an Edit With render, `Library::has_generated_provenance`): its
    /// exports are marked as containing generated content.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generated_source: bool,
    /// Why its saved edits could not be read when it was queued (its
    /// sidecar unreadable, or on a drive not connected then): it is not
    /// exported as if it had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edits_unread: Option<String>,
}

impl PinnedPhoto {
    /// Whether an export of this snapshot with `settings` is marked as
    /// containing generated content: its recipe's generated areas, or its
    /// file's own provenance (`generated_source`).
    pub(crate) fn marks_generated(&self, settings: &ExportSettings) -> bool {
        rawtonic_export::export_processing::export_marks_generated(&self.adjustments, settings)
            || self.generated_source
    }

    /// What the user changed of `source`'s EXIF (`export_metadata_with`):
    /// its EXIF text edits and its corrected capture time; None without.
    pub(crate) fn exif(&self, source: &Path) -> Option<std::collections::HashMap<String, String>> {
        let mut edits = self.exif_edits(source);
        if let Some(time) = &self.capture {
            exif_processing::mark_corrected_capture(&mut edits, &time.exif_fields());
        }
        (!edits.is_empty()).then_some(edits)
    }

    /// The EXIF text fields of the editor state's map that differ from the
    /// original's (`exif_edits`). None without a map, or an original that
    /// cannot be read (noted, `source_reads`: its export fails then).
    fn exif_edits(&self, source: &Path) -> std::collections::HashMap<String, String> {
        if self.exif.is_none() && self.exif_overrides.is_none() {
            return Default::default();
        }
        let own = self.from_original.get_or_init(|| {
            let path = source.to_string_lossy();
            Some(match read_file_mapped(source) {
                Ok(bytes) => exif_processing::read_exif_data_from_bytes(&path, &bytes),
                Err(_) => exif_processing::read_exif_data_from_bytes(
                    &path,
                    &rawtonic_fs::source_reads::read(source).ok()?,
                ),
            })
        });
        let Some(own) = own else {
            return Default::default();
        };
        let map =
            |m: &std::collections::BTreeMap<String, String>| -> std::collections::HashMap<_, _> {
                m.clone().into_iter().collect()
            };
        exif_processing::exif_edits_of(
            self.exif.as_ref().map(map).as_ref(),
            self.exif_overrides.as_ref().map(map).as_ref(),
            own,
        )
    }

    /// The capture date of `source` (`exif`), for its files' times.
    pub(crate) fn capture_date(&self, source: &Path) -> jiff::Timestamp {
        exif_processing::capture_date_with(source, &|| self.exif(source))
    }

    /// The capture date of `source` before it is decoded, for its names:
    /// the corrected one, else the file's own (`capture_date_with`).
    pub(crate) fn naming_date(&self, source: &Path) -> jiff::Timestamp {
        exif_processing::capture_date_with(source, &|| {
            self.capture.as_ref().map(|time| {
                let mut map = std::collections::HashMap::new();
                exif_processing::mark_corrected_capture(&mut map, &time.exif_fields());
                map
            })
        })
    }
}

/// The photos of an export run (`paths`).
#[derive(Clone)]
pub(crate) struct ExportPhotos {
    /// The photo the editor showed, whose decoded source may be reused.
    pub open_path: Option<String>,
    /// The AI Denoise models their recipes use, loaded before the run.
    pub denoise_models: BTreeSet<usize>,
    /// What photo `i` (`paths[i]`) is exported with, read when its worker
    /// starts it, so a run holds only its photos in progress.
    pub read: Arc<dyn Fn(usize) -> Result<PinnedPhoto, String> + Send + Sync>,
}

/// What each of `paths` is exported with, read now and once (the point of
/// no return of a queued export): its recipe (the editor's `open_adjustments`
/// for `open_path`, else the saved one, a virtual copy's its own) and the
/// metadata its files embed, both through the library that owns the photo:
/// its own session, else `submitted_from`, the catalog the export was
/// submitted from (`culling_library_for`). Never the library open later.
/// Fails when an owning library cannot be read, rather than taking a
/// sidecar file or no metadata for what it holds.
pub(crate) fn pin_photos(
    paths: &[String],
    open_path: Option<&str>,
    open_adjustments: Option<&Value>,
    submitted_from: Option<&Path>,
) -> Result<Vec<PinnedPhoto>, String> {
    use rayon::prelude::*;
    // The library it was submitted from must be there: else its photos
    // would count as in no library and lose what it holds of them.
    if let Some(library) = submitted_from {
        rawtonic_catalog::Library::open(library)
            .map_err(|e| format!("The library {} cannot be read: {e:#}", library.display()))?;
    }
    paths
        .par_iter()
        .map(|path| {
            let (source, sidecar) = parse_virtual_path(path);
            let owner = crate::session_bridge::culling_library_for(&source, submitted_from);
            if let Some(owner) = &owner {
                library_readable(owner, &source)?;
            }
            let owner = owner.map(|dir| dir.to_string_lossy().into_owned());
            crate::session_bridge::with_culling_owner(owner.as_deref(), || {
                let (saved, mut edits_unread) = load_edits(&source, &sidecar, owner.is_some());
                let metadata = crate::session_bridge::catalog_metadata(&source);
                // A virtual copy is rated, labelled and tagged on its own.
                let metadata = if rawtonic_metadata::photo_ref::is_copy(path) {
                    metadata.map(|photo| {
                        rawtonic_catalog::copy_metadata(photo, saved.rating, saved.tags.as_deref())
                    })
                } else {
                    metadata
                };
                let adjustments = match open_adjustments {
                    Some(adjustments) if is_open_edit(path, open_path) => adjustments.clone(),
                    _ => saved.adjustments,
                };
                // The EXIF edits live in the photograph's own editor state
                // (a virtual copy's are its master's, `update_exif_of`).
                let primary = exif_processing::get_primary_sidecar_path(&source);
                let (exif, exif_overrides) = if primary == sidecar {
                    (saved.exif, saved.exif_overrides)
                } else {
                    let (primary, unread) = load_edits(&source, &primary, owner.is_some());
                    edits_unread = edits_unread.or(unread);
                    (primary.exif, primary.exif_overrides)
                };
                Ok(PinnedPhoto {
                    adjustments,
                    metadata,
                    exif: exif.map(|exif| exif.into_iter().collect()),
                    exif_overrides: exif_overrides.map(|exif| exif.into_iter().collect()),
                    owner: owner.clone(),
                    from_original: Default::default(),
                    capture: crate::session_bridge::capture_override(&source),
                    source_identity: require_local_tiff(&source)
                        .ok()
                        .and_then(|()| crate::session_bridge::source_identity(&source)),
                    generated_source: crate::session_bridge::generated_provenance(&source),
                    edits_unread,
                })
            })
        })
        .collect()
}

/// The editor state of `source` in its `sidecar` (or its library), and why
/// it could not be read, None when it could or there is none. A photo in a
/// library (`managed`) that is offline has it there; any other's went with
/// its drive.
fn load_edits(
    source: &Path,
    sidecar: &Path,
    managed: bool,
) -> (
    rawtonic_engine::image_processing::ImageMetadata,
    Option<String>,
) {
    let mut saved = Default::default();
    let read = rawtonic_fs::source_reads::complete(|| {
        saved = exif_processing::load_sidecar(sidecar);
    });
    let error = match read {
        Err(error) => error,
        Ok(()) if !managed && !source.exists() => "its drive was not connected".to_string(),
        Ok(()) => return (saved, None),
    };
    let unread = format!(
        "{}: the saved edits could not be read when this export was queued ({error}). Export the photo again",
        source.display()
    );
    (saved, Some(unread))
}

/// Whether the library `owner` reads what it holds of `source` (its
/// recipe and metadata) without an error.
fn library_readable(owner: &Path, source: &Path) -> Result<(), String> {
    let failed = |e: rawtonic_catalog::CatalogError| {
        format!(
            "The library {} cannot be read for {}: {e:#}",
            owner.display(),
            source.display()
        )
    };
    let lib = rawtonic_catalog::Library::open(owner).map_err(failed)?;
    if let Some(asset) = lib.asset_at(source).map_err(failed)? {
        lib.metadata(&asset.id).map_err(failed)?;
        lib.editor_state(&asset.id).map_err(failed)?;
    }
    Ok(())
}

/// Why a photo gone since its export was submitted cannot be exported; it
/// fails on its own (a cloud file not downloaded yet is there: reading it
/// downloads it).
pub(crate) fn missing_source(source: &Path) -> Option<String> {
    rawtonic_export::original::missing(source)
}

/// Whether the JPEG file size limit applies to an export in `format`.
fn size_limited(export_settings: &ExportSettings, format: &str) -> bool {
    rawtonic_export::size_limit::limit_bytes(export_settings.max_file_kb).is_some()
        && matches!(format.to_lowercase().as_str(), "jpg" | "jpeg")
}

/// The quality the size estimate encodes at: with a size limit the quality
/// is automatic, so the estimate starts from the best quality.
fn estimate_quality(export_settings: &ExportSettings, format: &str) -> u8 {
    if size_limited(export_settings, format) {
        100
    } else {
        export_settings.jpeg_quality
    }
}

/// A photo's estimated size under its JPEG size limit: what the best
/// quality would give, but never above the limit (a limit even the lowest
/// quality misses is reported when the file is written).
fn cap_estimate(bytes: usize, export_settings: &ExportSettings, format: &str) -> usize {
    match rawtonic_export::size_limit::limit_bytes(export_settings.max_file_kb) {
        Some(limit) if size_limited(export_settings, format) => {
            bytes.min(usize::try_from(limit).unwrap_or(usize::MAX))
        }
        _ => bytes,
    }
}

/// Reuse only bytes recorded for this queue item, even after a second
/// interruption. A missing member is always published with no clobber.
struct ExportParts<'a> {
    previous: Option<&'a PartialExport>,
    note: &'a dyn Fn(&Path, &str) -> std::io::Result<()>,
}

fn finish_main_file(
    path: &Path,
    published: bool,
    captured: Option<jiff::Timestamp>,
    write: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if !published {
        write()?;
    }
    if let Some(captured) = captured {
        set_capture_file_times(path, captured);
    }
    Ok(())
}

impl ExportParts<'_> {
    fn published(&self, path: &Path) -> Result<Option<Written>, String> {
        match self.previous {
            Some(parts) => parts.published(path).map_err(|e| format!("{e:#}")),
            None => Ok(None),
        }
    }

    fn alpha(&self, path: &Path, bytes: Vec<u8>) -> Result<(), String> {
        if self.published(path)?.is_none() {
            (self.note)(path, &rawtonic_fs::sha256_hex(&bytes)).map_err(|e| e.to_string())?;
            crate::session_bridge::write_new_output(path, bytes).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn save_image_with_metadata(
    image: DynamicImage,
    output_path: &std::path::Path,
    source_path_str: &str,
    export_settings: &ExportSettings,
    generated: bool,
    pinned: &PinnedPhoto,
    original: Option<&Original>,
    parts: &ExportParts<'_>,
    size_limit_missed: &dyn Fn(rawtonic_export::size_limit::SizeLimitNotice),
) -> Result<(), String> {
    let exif_sidecar = || pinned.exif(Path::new(source_path_str));
    let catalog = || pinned.metadata.clone();
    // A mask's image is a file of the export like the main one: the size
    // limit holds for it and a miss is reported.
    let write = |path: &Path,
                 _extension: &str,
                 encoded: rawtonic_export::export_processing::EncodedExport| {
        let miss = encoded.size_limit_miss();
        rawtonic_export::output::Publish::New
            .write_export_noting(path, encoded, |written| (parts.note)(path, &written.sha256))?;
        // Told once the file is on disk: a failed write left nothing above its limit.
        if let Some(miss) = miss {
            size_limit_missed(miss.for_file(path));
        }
        Ok(())
    };
    save_export_image(
        image,
        source_path_str,
        export_settings,
        generated,
        &ExportOutput {
            path: output_path,
            format: "",
            exif_sidecar: &exif_sidecar,
            catalog: &catalog,
            write: &write,
            enlarger: None,
            // Mask images carry no manifest.
            provenance: None,
            source_generated: pinned.generated_source,
            original,
        },
    )
}

/// How a recipe's file is published: new, over the recorded previous
/// export of `source` (Replace if changed), or over the file the user
/// confirmed replacing in Save As, never over a `protected` one. A previous
/// export that became a photo while this one rendered (`is_original`, the
/// guard planning used: `History::is_original`) is not replaced either.
fn publish_with<'a>(
    replacing: Option<&'a Replacing>,
    source: &'a str,
    is_original: &'a dyn Fn(&Path) -> bool,
    protected: &'a dyn Fn(&Path) -> bool,
    cancelled: &'a dyn Fn() -> bool,
) -> rawtonic_export::output::Publish<'a> {
    use rawtonic_export::output::Publish;
    match replacing {
        Some(Replacing::Previous(previous)) => Publish::Replace {
            previous,
            source,
            is_original,
        },
        Some(Replacing::Confirmed(confirmed)) => Publish::Confirmed {
            confirmed,
            protected,
            cancelled,
        },
        None => Publish::New,
    }
}

/// Whether Save As must not replace `path` even when the user confirmed it:
/// the photo `source` itself (by name without case, as on macOS and Windows
/// volumes, and by file identity, so a symlinked folder, a junction or a
/// hard link does not hide it), a file beside it named after it that no
/// export format names (a sidecar: `DSC_0001.xmp`, `DSC_0001.NEF.rrdata`),
/// a camera RAW (also one a camera wrote as `.TIF`, told by its content)
/// or a photo of a library (`is_original`: listed by one, or edited with a
/// sidecar).
pub(crate) fn save_as_protected(
    path: &Path,
    source: &Path,
    is_original: &dyn Fn(&Path) -> bool,
) -> bool {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    if lower(path) == lower(source) || rawtonic_fs::same_file(path, source) {
        return true;
    }
    let folder = |p: &Path| {
        p.parent().map(|parent| {
            lower(&rawtonic_fs::canonicalize(parent).unwrap_or_else(|_| parent.into()))
        })
    };
    let same_folder = folder(path) == folder(source);
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase());
    let source_name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase());
    let source_stem = source
        .file_stem()
        .map(|n| n.to_string_lossy().to_lowercase());
    let named_after = matches!((&name, &source_name, &source_stem), (Some(name), Some(full), Some(stem))
        if name.starts_with(&format!("{full}.")) || name.starts_with(&format!("{stem}.")));
    let image = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| {
            [
                "jpg", "jpeg", "tif", "tiff", "png", "webp", "jxl", "avif", "cube",
            ]
            .contains(&e.as_str())
        });
    (same_folder && named_after && !image) || camera_raw_or_unknown(path) || is_original(path)
}

/// Whether `path` may be a camera RAW: by its extension, or a TIFF whose
/// content is not positively an image (a camera RAW written as `.TIF`, or
/// one that cannot be read to tell: a cloud placeholder, an unreadable
/// file).
fn camera_raw_or_unknown(path: &Path) -> bool {
    let tiff = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(crate::formats::is_tiff_extension);
    if !tiff {
        return crate::formats::is_raw_file(path);
    }
    // Only an existing file can be a RAW (a name gone meanwhile is free).
    if path.symlink_metadata().is_err() {
        return false;
    }
    // Positively an image: not a cloud placeholder, read as a raster image
    // by the classifier (which also answers so for a file it cannot parse)
    // and its dimensions decoded as an image's.
    rawtonic_fs::is_cloud_placeholder(path)
        || rawtonic_rawdecode::raw_tiff::classify(path).is_raw()
        || image::ImageReader::open(path)
            .and_then(|reader| reader.with_guessed_format())
            .ok()
            .and_then(|reader| reader.into_dimensions().ok())
            .is_none()
}

/// What Save As never replaces: [`save_as_protected`] with the libraries
/// the app knows, asked for their photos and for the files they keep with
/// one (the camera JPEG of a RAW+JPEG pair).
pub(crate) fn save_as_protected_in(
    path: &Path,
    source: &Path,
    known: &[std::path::PathBuf],
) -> bool {
    save_as_protected(path, source, &|path| library_file(path, known))
}

/// A photo of a library the app knows, or a file one keeps with a photo
/// (the camera JPEG of a RAW+JPEG pair).
/// Whether `path` is a photo of a library or a file one keeps with a photo
/// (the camera JPEG of a RAW+JPEG pair): never replaced, by Save As nor by
/// Replace if changed (asked when it is planned and again right before the
/// swap).
pub(crate) fn library_file(path: &Path, known: &[std::path::PathBuf]) -> bool {
    crate::session_bridge::is_library_photo(path, known)
        || crate::session_bridge::is_library_companion(path, known)
}

/// The app's record of the files its exports wrote (for Replace if
/// changed); None when it cannot be opened (exports then go on without it:
/// Replace if changed keeps both).
pub(crate) fn open_export_records(app_handle: &tauri::AppHandle) -> Option<ExportRecords> {
    let dir = app_handle.path().app_data_dir().ok()?;
    match ExportRecords::open(&existing_files::records_path(&dir)) {
        Ok(records) => Some(records),
        Err(e) => {
            log::warn!("Export records: {e:#}");
            None
        }
    }
}

/// Writes an export to a new file (never over an existing one).
#[cfg(test)]
fn write_export_bytes(
    output_path: &std::path::Path,
    _extension: &str,
    encoded: rawtonic_export::export_processing::EncodedExport,
) -> Result<(), String> {
    rawtonic_export::output::write_new_export(output_path, encoded)
}

#[allow(clippy::too_many_arguments)]
fn export_masks_for_image(
    base_image: &DynamicImage,
    pristine_source: &DynamicImage,
    js_adjustments: &Value,
    export_settings: &ExportSettings,
    output_path_obj: &std::path::Path,
    source_path_str: &str,
    context: &Arc<GpuContext>,
    develop: &DevelopSession,
    is_raw: bool,
    gpu: &crate::state::gpu::GpuState,
    tm_override: Option<u32>,
    lut: Option<Arc<crate::lut_processing::Lut>>,
    enlarger: Option<&dyn rawtonic_export::export_processing::Enlarger>,
    pinned: &PinnedPhoto,
    original: &Original,
    captured: Option<jiff::Timestamp>,
    cancellation_token: &AtomicBool,
    parts: &ExportParts<'_>,
    size_limit_missed: &dyn Fn(rawtonic_export::size_limit::SizeLimitNotice),
) -> Result<(), String> {
    ensure_export_not_cancelled(cancellation_token)?;
    let (transformed_image, unscaled_crop_offset) =
        apply_all_transformations(Cow::Borrowed(base_image), js_adjustments, is_raw)?;
    ensure_export_not_cancelled(cancellation_token)?;
    let (img_w, img_h) = transformed_image.dimensions();
    let mask_definitions: Vec<MaskDefinition> = js_adjustments
        .get(masks::MASKS.name())
        .and_then(|m| serde_json::from_value(m.clone()).ok())
        .unwrap_or_default();

    let warped_image = mask_definitions
        .iter()
        .any(MaskDefinition::requires_warped_image)
        .then(|| prepare_parametric_mask_source(pristine_source, is_raw, 1.0, js_adjustments))
        .transpose()?;
    let mask_geometry = PhotoGeometry::from_adjustments(js_adjustments)
        .with_decoded_size(pristine_source.width(), pristine_source.height());
    let mut mask_bitmaps = Vec::with_capacity(mask_definitions.len());
    for definition in mask_definitions
        .iter()
        .filter(|definition| definition.produces_bitmap())
        .take(crate::image_processing::MAX_MASKS)
    {
        ensure_export_not_cancelled(cancellation_token)?;
        if let Some(bitmap) = generate_mask_bitmap(
            definition,
            img_w,
            img_h,
            1.0,
            unscaled_crop_offset,
            &mask_geometry,
            warped_image.as_ref(),
        ) {
            mask_bitmaps.push(bitmap);
        }
        ensure_export_not_cancelled(cancellation_token)?;
    }

    if !mask_bitmaps.is_empty() {
        let mut all_adjustments =
            get_all_adjustments_from_json(js_adjustments, is_raw, tm_override);
        // The layer images show a PQ/HLG photo's highlights as the main image does.
        original.read(|| {
            rawtonic_engine::hdr_source::apply(
                &mut all_adjustments.uniforms.global,
                source_path_str,
            )
        })?;
        let unique_hash = calculate_full_job_hash(source_path_str, js_adjustments);
        let extension = output_path_obj
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("jpg");

        for (i, _) in mask_bitmaps.iter().enumerate() {
            ensure_export_not_cancelled(cancellation_token)?;
            let single_adjustments = build_single_mask_adjustments(&all_adjustments, i);
            let full_white_mask = ImageBuffer::from_fn(img_w, img_h, |_, _| Luma([255u8]));
            let single_bitmaps: Vec<Arc<MaskBitmap>> = vec![Arc::new(full_white_mask.into())];

            let processed = process_and_get_dynamic_image_with_precision(
                context,
                gpu,
                develop,
                transformed_image.as_ref(),
                unique_hash,
                RenderRequest {
                    adjustments: single_adjustments,
                    mask_bitmaps: &single_bitmaps,
                    lut: lut.clone(),
                    roi: None,
                },
                "export_mask_image",
                render_output_precision(extension, export_settings),
            )?;
            ensure_export_not_cancelled(cancellation_token)?;

            // The same finishing as the main file (Super Resolution included),
            // so the layer's image and alpha match its size.
            let (with_options, geometry) =
                finish_rendered_export(processed, export_settings, enlarger, &|| {
                    ensure_export_not_cancelled(cancellation_token)
                })?;

            let alpha_scaled = imageops::resize(
                &mask_bitmaps[i],
                geometry.photo_w,
                geometry.photo_h,
                imageops::FilterType::Lanczos3,
            );

            let alpha_resized: GrayImage = if geometry.is_identity() {
                alpha_scaled
            } else {
                place_photo_on_canvas(&alpha_scaled, &geometry, Luma([0u8]), None)
            };
            ensure_export_not_cancelled(cancellation_token)?;

            let [mask_image_path, mask_alpha_path] = mask_file_paths(output_path_obj, i);

            if parts.published(&mask_image_path)?.is_none() {
                save_image_with_metadata(
                    with_options,
                    &mask_image_path,
                    source_path_str,
                    export_settings,
                    rawtonic_engine::image_loader::has_generated_areas(js_adjustments)
                        || pinned.generated_source,
                    pinned,
                    Some(original),
                    parts,
                    size_limit_missed,
                )?;
                ensure_export_not_cancelled(cancellation_token)?;

                if let Some(captured) = captured {
                    set_capture_file_times(&mask_image_path, captured);
                }
            }
            let alpha_bytes = encode_grayscale_to_png(&alpha_resized)?;
            ensure_export_not_cancelled(cancellation_token)?;

            parts.alpha(&mask_alpha_path, alpha_bytes)?;
            ensure_export_not_cancelled(cancellation_token)?;
        }
    }
    Ok(())
}

/// The separate files of mask layer `layer` beside a main export file:
/// the layer's rendered image and its alpha.
pub(crate) fn mask_file_paths(output_path: &Path, layer: usize) -> [std::path::PathBuf; 2] {
    let output_dir = output_path.parent().unwrap_or(output_path);
    let stem = output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("export");
    let extension = output_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("jpg");
    [
        output_dir.join(format!("{}_mask_{}_image.{}", stem, layer, extension)),
        output_dir.join(format!("{}_mask_{}_alpha.png", stem, layer)),
    ]
}

/// `tm_override`: the non-RAW tone-mapper override of the run's settings
/// snapshot (a LUT is the look on non-RAW pixels).
fn export_adjustments_as_lut(
    js_adjustments: &Value,
    source_path_str: &str,
    context: &Arc<GpuContext>,
    develop: &DevelopSession,
    app_handle: &tauri::AppHandle,
    cancellation_token: &AtomicBool,
    tm_override: Option<u32>,
) -> Result<Vec<u8>, String> {
    let gpu = app_handle.state::<crate::state::gpu::GpuState>();
    ensure_export_not_cancelled(cancellation_token)?;
    let lut_size = 33;
    let identity_image = generate_identity_lut_image(lut_size);

    let mut all_adjustments = get_all_adjustments_from_json(js_adjustments, false, tm_override);

    all_adjustments.global.show_clipping = 0;
    all_adjustments.global.vignette_amount = 0.0;
    all_adjustments.global.grain_amount = 0.0;
    all_adjustments.global.sharpness = 0.0;
    all_adjustments.global.clarity = 0.0;
    all_adjustments.global.dehaze = 0.0;
    all_adjustments.global.structure = 0.0;
    all_adjustments.global.centré = 0.0;
    all_adjustments.global.glow_amount = 0.0;
    all_adjustments.global.halation_amount = 0.0;
    all_adjustments.global.flare_amount = 0.0;
    all_adjustments.global.luma_noise_reduction = 0.0;
    all_adjustments.global.color_noise_reduction = 0.0;
    all_adjustments.global.chromatic_aberration_red_cyan = 0.0;
    all_adjustments.global.chromatic_aberration_blue_yellow = 0.0;

    let lut_path = js_adjustments[effects::LUT_PATH.into_name()].as_str();
    let lut = lut_path
        .and_then(|p| get_or_load_lut(&app_handle.state::<crate::state::luts::LutState>(), p).ok());
    let unique_hash = calculate_full_job_hash(source_path_str, js_adjustments);

    let processed_lut = process_and_get_dynamic_image(
        context,
        &gpu,
        develop,
        &identity_image,
        unique_hash,
        RenderRequest {
            adjustments: all_adjustments,
            mask_bitmaps: &[],
            lut,
            roi: None,
        },
        "export_lut",
    )?;
    ensure_export_not_cancelled(cancellation_token)?;

    let cube_lut = convert_image_to_cube_lut(&processed_lut, lut_size)?;
    ensure_export_not_cancelled(cancellation_token)?;
    Ok(cube_lut)
}

/// Exports keep their GPU processor (its textures and compiled pipelines)
/// between runs until the system runs short of memory (under a compile
/// limit not at all, `release_after_run`); one that a render holds stays,
/// and goes when its run ends.
pub(crate) fn release_processor_under_pressure(app_handle: &tauri::AppHandle) {
    let app_handle = app_handle.clone();
    crate::memory_pressure::watch(Arc::new(move |_| {
        if app_handle
            .state::<crate::state::gpu::GpuState>()
            .export_processor
            .take_if_idle()
            .is_some()
        {
            log::info!("Memory pressure: released the exports' GPU processor");
        }
    }));
}

/// Who makes the exports' processor (`make_export_processor`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ProcessorMaker {
    /// The run's prewarm: it waits for the slot.
    Prewarm,
    /// A photo before its render: a slot another holds is left as it is (a
    /// render uses the processor in it, or one is being made with its
    /// memory, which the photo's render then waits for), so the photo's
    /// work never waits for another photo's render here.
    Photo,
}

/// Makes the exports' GPU processor in `slot` unless it holds one, with its
/// memory held while it is made (`memory_broker::hold_export_processor`):
/// its textures count in the memory budget meanwhile, and beside a model
/// load the export passed they wait for their grant with the slot taken,
/// until `stop` (G74/AILP1b). The run's prewarm makes it ahead, beside the
/// decodes; a photo whose render comes first (the prewarm still waits for
/// compiles, or memory pressure released the processor between photos)
/// makes it the same way before it renders, instead of its render making it
/// without the grant (G74/AILPB2 review r1). Without a model load nothing
/// waits. The render still makes it itself when making it here failed, and
/// rebuilds it in place after a render ran out of graphics memory or the
/// device was lost.
///
/// It is made as a render makes its textures (`prepare_export_render`):
/// under a compile limit not beside a running shader compile, checked right
/// before it is made, after any wait for memory, during which a compile may
/// have started (G76/WCC8, WCC9; the prewarm also waits before it takes the
/// slot, so it does not hold the slot meanwhile). Its allocations are
/// checked as a render's are (`gpu_scoped`): a processor whose textures the
/// device could not allocate is not kept, the render makes it again and
/// reports the error, which the export's retry knows (G66).
fn make_export_processor(
    slot: &crate::gpu_processing::GpuProcessorSlot,
    context: &GpuContext,
    maker: ProcessorMaker,
    stop: impl Fn() -> bool,
) {
    make_with_memory(
        slot,
        maker,
        || crate::memory_broker::hold_export_processor(stop),
        || {
            rawtonic_gpu::gpu_processing::wait_for_running_compiles("export processor");
            crate::gpu_processing::gpu_scoped(&context.device, || {
                crate::gpu_processing::processor_ahead(slot, context)
            })
            .unwrap_or(None)
        },
    );
}

/// [`make_export_processor`] with the memory `hold` gives, taken once the
/// slot is found empty and held until what `make` made is in it; nothing is
/// made when `hold` gives nothing.
pub(crate) fn make_with_memory<T, M>(
    slot: &crate::gpu_processing::ProcessorSlot<Option<T>>,
    maker: ProcessorMaker,
    hold: impl FnOnce() -> Option<M>,
    make: impl FnOnce() -> Option<T>,
) {
    let mut memory = None;
    crate::gpu_processing::fill_slot_if(
        slot,
        maker == ProcessorMaker::Prewarm,
        || {
            memory = hold();
            memory.is_some()
        },
        make,
    );
    drop(memory);
}

/// At the end of an export run: pressure is reported once on entering it,
/// so pressure that came while a render held the processor would otherwise
/// leave it allocated for as long as memory stays short.
/// The run's prewarm goes first: while it builds the processor holds its
/// lock and looks in use, so a run that failed or was cancelled before the
/// prewarm finished would leave the processor it then stores. The prewarm
/// is told first that the run's photos ended (`photos_ended`): one still
/// waiting for its memory beside a model load stops waiting, so a job
/// paused before its first photo does not wait for the load (G74/AILPB1).
async fn release_after_run<T, E>(
    processor: &crate::gpu_processing::ProcessorSlot<Option<T>>,
    photos_ended: &AtomicBool,
    prewarm: impl std::future::Future<Output = Result<(), E>>,
    short_of_memory: impl FnOnce() -> bool,
) -> bool {
    photos_ended.store(true, Ordering::SeqCst);
    let _ = prewarm.await;
    short_of_memory() && processor.take_if_idle().is_some()
}

/// The thread pools an export's photos run in, one per export worker.
///
/// Exports ran their parallel work (decode, develop, encode) in the global
/// pool at normal priority, beside the Develop view's own work there: during
/// a batch export slider drags drew 1–2 frames a second (notes:
/// parity-gaps/G44). Here the system runs the editor first and the export
/// with the cores left over.
///
/// One pool per worker, never one shared: a pool thread holding the GPU
/// processor that waits for its parallel work may meanwhile run other jobs
/// of its pool, which would be another photo waiting for that processor.
/// So no job of a worker's pool waits for it, and its renders keep their
/// parallel work in it, off the pool the Develop view's frames use
/// (`mark_private_pool_thread`).
struct ExportLanes {
    pools: Vec<rayon::ThreadPool>,
    free: Mutex<Vec<usize>>,
    /// Their threads, on few CPUs while the user edits or an asked AI run
    /// computes.
    _cpus: Arc<crate::export_cpus::ExportCpus>,
}

/// An export worker's pool, given back when its photo is done.
struct Lane {
    lanes: Arc<ExportLanes>,
    index: usize,
}

impl ExportLanes {
    fn new(workers: usize, threads: usize) -> Arc<Self> {
        // Threads inherit their creator's priority: not from an export's.
        crate::gpu_processing::start_shared_pools();
        let cpus = crate::export_cpus::ExportCpus::new();
        let run = Arc::downgrade(&cpus);
        // The render stack, not the 2 MiB default: renders on RADV
        // overflowed it (`RENDER_STACK_SIZE`, gap G74).
        let pools = rawtonic_export::workers::lane_pools(workers, threads, "export", move || {
            below_editor_priority();
            if let Some(cpus) = run.upgrade() {
                cpus.add_current_thread();
            }
        });
        cpus.follow_editor();
        Arc::new(Self {
            free: Mutex::new((0..workers).rev().collect()),
            pools,
            _cpus: cpus,
        })
    }

    /// A free pool; there is one for each worker that may run.
    fn take(self: &Arc<Self>) -> Lane {
        let index = self
            .free
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop()
            .expect("an export pool for every worker");
        Lane {
            lanes: Arc::clone(self),
            index,
        }
    }
}

impl Lane {
    fn install<R: Send>(&self, work: impl FnOnce() -> R + Send) -> R {
        self.lanes.pools[self.index].install(work)
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.lanes
            .free
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(self.index);
    }
}

/// Lowers the calling thread's scheduling priority below the editor's.
/// Linux: `SCHED_IDLE`, which an unprivileged thread cannot undo, so only
/// for threads that do nothing else: they run on the time other threads
/// leave. At nice 10, slider drags during a 200-photo export on a 6-core
/// PC drew 32–34 frames a second with 200 photos selected, 44–48 with
/// this, export time unchanged (notes: parity-gaps/G44).
/// macOS keeps the default: its lower classes move threads to the
/// efficiency cores (see `proxy_worker`'s builds). Also the preview
/// proxies' prefetch and build threads (`proxy_worker`).
#[cfg(target_os = "linux")]
pub(crate) fn lower_thread_priority() {
    let param = libc::sched_param { sched_priority: 0 };
    // SAFETY: changes the calling thread's own policy (0 = this thread);
    // `param` outlives the call.
    if unsafe { libc::sched_setscheduler(0, libc::SCHED_IDLE, &param) } != 0 {
        // SAFETY: changes the calling thread's own nice value; no pointers.
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, 10);
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn lower_thread_priority() {}

/// Puts the calling thread below the editor's threads, on the same cores:
/// Linux as `lower_thread_priority`, Windows two steps below normal
/// (`THREAD_PRIORITY_LOWEST`). macOS keeps the default: its lower classes
/// move threads to the efficiency cores.
///
/// The export's workers: on Windows they ran at normal priority, and an AI
/// object click's CPU encoder beside two of them took 13–15 s to its
/// models and encoding against 6 s alone (Lenovo, SAM2.1 Tiny). On a
/// 12-thread PC the same encoder beside a 2-worker export of 8 RAWs took
/// 5.9 s at normal priority, 4.2 s on idle time, 2.6 s alone; the export
/// without the click took 11.6 and 11.8 s (notes:
/// benchmark-results/objw6-2026-12-06). Also the drag scopes' threads
/// (`editor_preview`).
pub(crate) fn below_editor_priority() {
    #[cfg(target_os = "linux")]
    lower_thread_priority();
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
        };
        // SAFETY: changes the calling thread's own priority; the
        // pseudo-handle needs no closing.
        if let Err(error) = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) }
        {
            log::warn!("Could not lower a thread's priority: {error}");
        }
    }
}

/// One recipe of an export run: its settings, where its files go and the
/// queued job that records its photos.
#[derive(Clone)]
pub(crate) struct ExportTarget {
    pub output_folder_or_file: String,
    pub is_explicit_file_path: bool,
    /// Save As over an existing file the user confirmed replacing: that
    /// file as it was then (`ExportRequest::confirmed_file`).
    pub confirmed: Option<rawtonic_fs::ConfirmedFile>,
    pub base_origin_folders: Vec<String>,
    pub export_settings: ExportSettings,
    pub output_format: String,
    pub tracking: Option<crate::export_queue::Tracking>,
}

/// Exports `paths` with every recipe in `targets`. Each photo is loaded,
/// transformed and uploaded once and every recipe renders, sizes, sharpens
/// and encodes its file from that (notes: parity-gaps/G43, F10); before, a
/// photo exported with two recipes was decoded and developed twice.
/// `completion_tx` is supplied by the headless exporter.
pub(crate) async fn export_images_impl(
    paths: Vec<String>,
    targets: Vec<ExportTarget>,
    photos: ExportPhotos,
    app_handle: tauri::AppHandle,
    completion_tx: Option<tokio::sync::oneshot::Sender<Result<(), usize>>>,
    max_jobs: Option<usize>,
) -> Result<(), String> {
    // No AI model's GPU verdict changes while the export runs (a check
    // finishing between two photos), so every photo of it uses the provider
    // the first one used, also after a model was unloaded and loaded again.
    // Moved into the export task below and held until its workers end.
    let same_ai_providers = rawtonic_onnx::hold_checks();
    let task_token = Arc::clone(&app_handle.state::<ExportState>().task_token);
    let cancellation_token = register_export_task(&task_token)?;
    let task_guard = ExportTaskGuard::with_app_handle(
        Arc::clone(&task_token),
        Arc::clone(&cancellation_token),
        app_handle.clone(),
    );
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;

    if cancellation_token.load(Ordering::SeqCst) {
        return Ok(());
    }

    #[cfg(feature = "performance-profiling")]
    let context_stage = crate::performance::PerformanceStage::new("export_gpu_context");
    let context = match get_or_init_gpu_context(
        &app_handle.state::<crate::state::gpu::GpuState>(),
        &app_handle,
    ) {
        Ok(context) => context,
        Err(_) if cancellation_token.load(Ordering::SeqCst) => return Ok(()),
        Err(error) => return Err(error),
    };

    if cancellation_token.load(Ordering::SeqCst) {
        return Ok(());
    }

    #[cfg(feature = "performance-profiling")]
    drop(context_stage);
    // Where masking computations and exports take turns (an integrated GPU
    // under a compile limit): not beside a mask computed ahead (the app
    // alone reached 7.6 GB with a JPEG export beside one on a Radeon 680M,
    // G76/WSMOKE20). Held until the export's workers end.
    let ai_turn = crate::ai_lifecycle::export_turn(&app_handle).await;
    if cancellation_token.load(Ordering::SeqCst) {
        return Ok(());
    }
    // Under a compile limit the export can wait for the shown photo's
    // display variant before allocating its textures.
    rawtonic_gpu::gpu_processing::export_of_shown_photo_starts();
    // Set once the run's photo workers ended (`release_after_run`).
    let photos_ended = Arc::new(AtomicBool::new(false));
    let prewarm = {
        let app_handle = app_handle.clone();
        let context = context.clone();
        let cancellation_token = Arc::clone(&cancellation_token);
        let photos_ended = Arc::clone(&photos_ended);
        tokio::task::spawn_blocking(move || {
            // Under a compile limit the processor's textures (~1 GB) are not
            // made beside a running compile: WGT21's Glow 30 export peaked
            // at 6.8 GB on a Radeon 680M, the Glow compile alone at 5.8 GB
            // (G76/WCC9).
            rawtonic_gpu::gpu_processing::wait_for_running_compiles("export processor");
            // Made now unless an earlier run kept it or a photo made it
            // first (`make_export_processor`).
            make_export_processor(
                &app_handle
                    .state::<crate::state::gpu::GpuState>()
                    .export_processor,
                &context,
                ProcessorMaker::Prewarm,
                || cancellation_token.load(Ordering::SeqCst) || photos_ended.load(Ordering::SeqCst),
            );
        })
    };
    let context = Arc::new(context);
    let total_paths = paths.len();
    // Progress counts the files of every recipe; a resumed job counts the
    // photos an earlier run exported.
    let total_outputs = total_paths * targets.len();
    let progress_counter = Arc::new(AtomicUsize::new(
        targets
            .iter()
            .filter_map(|target| target.tracking.as_ref())
            .map(|t| t.already_done)
            .sum(),
    ));

    let available_cores = rawtonic_export::workers::available_cores();

    let mut sys = sysinfo::System::new();
    sys.refresh_memory();

    let available_ram_gb = sys.available_memory() as f64 / 1024.0 / 1024.0 / 1024.0;
    // Work made ahead (a model load, a prefetch decode) holds memory now that
    // comes back when it ends or stops, seconds into the export: counted as
    // free, not to freeze the whole batch to one worker (G74/AILPB5: a
    // Subject load made ahead took ~2 GB on a 14 GB laptop at the start,
    // 4.7 GB free -> 1 worker, 71 s; the same export after the load 2
    // workers, 58 s). Each photo still starts only with its broker grant.
    let coming_back = crate::memory_broker::coming_back_from_speculative_work();
    let num_threads = rawtonic_export::workers::export_workers(
        paths.len(),
        available_cores,
        sys.available_memory().saturating_add(coming_back),
    )
    .min(max_jobs.unwrap_or(usize::MAX));

    log::info!(
        "Batch Export: {} cores, {:.1} GB free RAM (+{:.1} GB coming back from work made ahead) -> {} threads, {} recipes",
        available_cores,
        available_ram_gb,
        coming_back as f64 / 1024.0 / 1024.0 / 1024.0,
        num_threads,
        targets.len()
    );

    let _export_task = tokio::spawn(async move {
        let _task_guard = task_guard;
        let _same_ai_providers = same_ai_providers;
        let _ai_turn = ai_turn;
        if completion_tx.is_some() {
            // Start the GPU first so the model follows its provider policy.
            prepare_headless_super_resolution(&app_handle, &targets).await;
        }
        // Loaded once for the run (a missing model fails its photos one by
        // one); each photo keeps its own while it runs (`keep_photo_denoisers`).
        let (loaded_for_run, denoise_failed) =
            load_denoise_models(&app_handle, photos.denoise_models.clone(), || {
                cancellation_token.load(Ordering::SeqCst)
            })
            .await;
        drop(loaded_for_run);
        let denoise_failed = Arc::new(denoise_failed);
        let settings = crate::state::settings::current(&app_handle);
        let targets = Arc::new(targets);

        let export_items = rawtonic_export::sidecars::plan_export_items(paths);
        // Every export is recorded: the records file is set up once, before
        // photos run side by side and each opens it.
        drop(open_export_records(&app_handle));

        let used_paths = Arc::new(Mutex::new(UsedPaths::default()));
        let name_turns = Arc::new(NameTurns::default());
        let mut dispatched = 0;
        let memory_run = Arc::new(crate::memory_broker::ExportRun::default());
        let lanes = ExportLanes::new(num_threads, available_cores);
        let semaphore = Arc::new(tokio::sync::Semaphore::new(num_threads));
        let mut join_handles = Vec::new();

        for (global_index, image_path_str, appearance_count, explicit_vc) in export_items {
            if cancellation_token.load(Ordering::SeqCst) {
                break;
            }
            // The recipes still to export this photo (a paused job, or one
            // cancelled on its own, starts no further photo).
            let wanted: Vec<usize> = (0..targets.len())
                .filter(|&i| {
                    targets[i]
                        .tracking
                        .as_ref()
                        .is_none_or(|t| t.wants(global_index) && t.goes_on())
                })
                .collect();
            if wanted.is_empty() {
                continue;
            }
            let permit = semaphore.clone().acquire_owned().await.unwrap();
            if cancellation_token.load(Ordering::SeqCst) {
                drop(permit);
                break;
            }

            let app_handle_clone = app_handle.clone();
            let context_clone = Arc::clone(&context);
            let progress_counter_clone = Arc::clone(&progress_counter);
            let targets = Arc::clone(&targets);
            let settings = settings.clone();
            let cancellation_token_clone = Arc::clone(&cancellation_token);
            let photos = photos.clone();
            let used_paths_clone = Arc::clone(&used_paths);
            let lane = lanes.take();
            let denoise_failed = Arc::clone(&denoise_failed);
            let memory_run = Arc::clone(&memory_run);
            // Taken in dispatch order: the photos' names follow the batch.
            let name_turn = NameTurn::new(&name_turns, dispatched);
            dispatched += 1;

            let handle = tokio::task::spawn_blocking(move || {
                let results = lane.install(|| {
                    // Under the library the photo was submitted with: what
                    // its export still reads or stores (the EXIF its decode
                    // caches) goes there, never to the library open now.
                    let pinned = (photos.read)(global_index);
                    let _denoisers_kept = keep_photo_denoisers(
                        &app_handle_clone,
                        pinned.as_ref().ok(),
                        &image_path_str,
                        &denoise_failed,
                        || cancellation_token_clone.load(Ordering::SeqCst),
                    );
                    let (memory, denoise) = export_photo_memory(
                        &app_handle_clone,
                        &image_path_str,
                        pinned.as_ref().ok(),
                        &targets,
                        &wanted,
                    );
                    let admission = PhotoAdmission {
                        run: &memory_run,
                        memory,
                        denoise: denoise.as_ref(),
                        registered: std::cell::Cell::new(false),
                        ordinary: std::cell::RefCell::new(None),
                    };
                    let owner = pinned.as_ref().ok().and_then(|p| p.owner.clone());
                    crate::session_bridge::with_culling_owner(owner.as_deref(), || {
                        // A retry exports the same snapshot of the photo
                        // into the files the first attempt reserved.
                        let planned = PlannedFiles::default();
                        // After a lost device the photo goes once more on
                        // the new one the app starts (DVL2); later photos
                        // take the newest device (`export_context`).
                        let attempt = |context: &Arc<GpuContext>, wanted: &[usize]| {
                        rawtonic_runtime::gpu_memory::retry_out_of_memory(
                            wanted,
                            |wanted| {
                                export_photo(
                                    &app_handle_clone,
                                    context,
                                    &settings,
                                    &targets,
                                    wanted,
                                    photos.open_path.as_deref(),
                                    pinned.clone(),
                                    &used_paths_clone,
                                    &planned,
                                    &name_turn,
                                    &cancellation_token_clone,
                                    PhotoItem {
                                        global_index,
                                        image_path_str: &image_path_str,
                                        appearance_count,
                                        explicit_vc,
                                        total_paths,
                                    },
                                    &admission,
                                )
                            },
                            |target| planned.unpublished(target),
                            |again, wait| {
                                // A lost device is no memory shortage: it goes again
                                // on the new device (`retry_after_device_loss`).
                                if rawtonic_gpu::device_start::device_lost() {
                                    return false;
                                }
                                log::warn!(
                                    "Export: the graphics card ran out of memory for {} recipe(s) of {image_path_str}; again in {wait:?}",
                                    again.len()
                                );
                                release_gpu_memory(&app_handle_clone, context);
                                wait_unless_cancelled(wait, &cancellation_token_clone)
                            },
                        )
                        };
                        let results = rawtonic_runtime::gpu_memory::retry_after_device_loss(
                            &wanted,
                            export_context(
                                &app_handle_clone.state::<crate::state::gpu::GpuState>(),
                                &context_clone,
                            ),
                            attempt,
                            |target| planned.unpublished(target),
                            |context, error| {
                                lost_under(
                                    &app_handle_clone.state::<crate::state::gpu::GpuState>(),
                                    context,
                                    error,
                                )
                            },
                            |context| {
                                device_after_loss(
                                    &app_handle_clone.state::<crate::state::gpu::GpuState>(),
                                    context,
                                    &cancellation_token_clone,
                                    DEVICE_RECOVERY_WAIT,
                                )
                            },
                        );
                        name_turn.release_unclaimed(&planned, &used_paths_clone);
                        results
                    })
                });
                drop(lane);

                let cancelled = cancellation_token_clone.load(Ordering::SeqCst);
                if !cancelled {
                    for _ in &results {
                        let current_progress =
                            progress_counter_clone.fetch_add(1, Ordering::SeqCst) + 1;
                        let _ = app_handle_clone.emit(
                            "batch-export-progress",
                            serde_json::json!({
                                "current": current_progress,
                                "total": total_outputs,
                                "path": &image_path_str
                            }),
                        );
                    }
                }

                drop(permit);
                // A photo completed before the cancel is recorded as done;
                // an unfinished one stays for a resume.
                finish_target_results(results, cancelled, |target, result| {
                    if let Some(tracking) = &targets[target].tracking {
                        tracking.finished(global_index, result);
                    }
                })
            });

            join_handles.push(handle);
        }

        let mut results = Vec::new();
        for handle in join_handles {
            match handle.await {
                Ok(res) => results.extend(res),
                Err(e) => results.push(Err(crashed_export_error(
                    &e.to_string(),
                    rawtonic_gpu::device_start::device_lost(),
                ))),
            }
        }

        if release_after_run(
            &app_handle
                .state::<crate::state::gpu::GpuState>()
                .export_processor,
            &photos_ended,
            prewarm,
            // Under a compile limit the processor is not kept for the next
            // run: every later compile (4–6 GB there) would come on top of
            // its textures (G76/WCC9). The next run rebuilds it; its
            // pipelines come from the pipeline cache.
            || {
                crate::memory_pressure::under_pressure()
                    || rawtonic_gpu::gpu_processing::compiles_limited()
            },
        )
        .await
        {
            log::info!(
                "Released the exports' GPU processor after the run (memory pressure or compile limit)"
            );
        }
        *crate::state::lock::lock_recover(
            &app_handle
                .state::<crate::state::export::ExportState>()
                .last_run_end,
        ) = Some(std::time::Instant::now());
        // Render and encode buffers of the last exports.
        crate::allocator::release_freed_memory();
        let errors = run_errors(
            results,
            targets
                .iter()
                .filter_map(|target| target.tracking.as_ref())
                .flat_map(|t| t.blocked.iter().cloned()),
        );
        let error_count = errors.len();
        if cancellation_token.load(Ordering::SeqCst) {
            for tracking in targets.iter().filter_map(|target| target.tracking.as_ref()) {
                tracking.cancelled.store(true, Ordering::SeqCst);
            }
        }
        // A job paused or cancelled on its own leaves photos unexported:
        // the run did not complete.
        let paused = stopped_short(
            targets
                .iter()
                .filter_map(|target| target.tracking.as_ref())
                .map(|t| t.goes_on()),
        );
        let exports = app_handle.state::<ExportState>();
        let finalized = finish_export_task(&exports.task_token, &cancellation_token, |cancelled| {
            if cancelled {
                log::info!("Batch export cancelled and worker cleanup completed");
                let _ = app_handle.emit("export-cancelled", ());
                return;
            }
            // The queue panel lists the failures of a paused job.
            if paused {
                let _ = app_handle.emit("export-paused", ());
                return;
            }

            for error in &errors {
                log::error!("Export error: {}", error);
            }

            if let Some(message) = failed_run_message(&errors, total_outputs) {
                let _ = app_handle.emit("export-error", message);
            } else {
                let _ = app_handle.emit(
                        "batch-export-progress",
                        serde_json::json!({ "current": total_outputs, "total": total_outputs, "path": "" }),
                    );
                let _ = app_handle.emit("export-complete", ());
            }
        });

        if !finalized {
            log::warn!("Ignoring terminal events from a stale export task");
        }

        if let Some(tx) = completion_tx {
            if error_count > 0 {
                let _ = tx.send(Err(error_count));
            } else {
                let _ = tx.send(Ok(()));
            }
        }
    });

    Ok(())
}

/// What the memory budget counts for the photo at `image_path` (a virtual
/// copy's path names its source) exported with the recipes `wanted`
/// (`memory_broker::export_request`): its source's pixels from the header,
/// whether its decode runs AI Denoise (its pinned recipe; unknown when it
/// could not be read, then the export fails anyway) and whether a recipe
/// enlarges it; and the AI Denoise its decode takes (the budget looks
/// whether its network ran while the photo waits).
fn export_photo_memory(
    app_handle: &tauri::AppHandle,
    image_path: &str,
    pinned: Option<&PinnedPhoto>,
    targets: &[ExportTarget],
    wanted: &[usize],
) -> (
    crate::memory_broker::ExportPhoto,
    Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
) {
    use crate::memory_broker::ExportDenoise;
    let (source, _) = parse_virtual_path(image_path);
    let mut taken = None;
    let ai_denoise = match pinned
        .filter(|_| is_raw_file(&source))
        .and_then(|p| rawtonic_engine::image_loader::ai_denoise_settings(&p.adjustments))
    {
        None => ExportDenoise::None,
        Some(ai) => {
            // The denoiser its decode takes (`load_export_base_image`):
            // whether its estimate leaves the first run out (only once its
            // network ran this session). The sensor is
            // probed before the denoisers' lock is taken (a slow drive must
            // not hold Develop's look-ups).
            let sensor = ai.sensor_for_source(&source);
            let ai_state = app_handle.state::<AiState>();
            let models = lock_recover(&ai_state.denoisers);
            taken = ai.mosaic_denoise_for(sensor, |model| {
                models[crate::ai_denoise::slot(model)].clone()
            });
            let warm = taken
                .as_ref()
                .is_some_and(crate::memory_broker::ai_denoise_ran);
            // The X-Trans network alone for an X-Trans photo: its own
            // figure (the denoiser need not be loaded yet).
            let xtrans_only = ai.models_for_sensor(sensor)
                == [
                    Some(rawtonic_engine::image_loader::XTRANS_AI_DENOISE_MODEL),
                    None,
                ];
            let network = taken.as_ref().map_or_else(
                || crate::memory_broker::Network::of(xtrans_only, ai.fast),
                |denoise| crate::memory_broker::Network::for_loaded_denoiser(denoise, ai.fast),
            );
            match network {
                crate::memory_broker::Network::XTrans => ExportDenoise::XTrans,
                crate::memory_broker::Network::Fast => ExportDenoise::Fast { warm },
                crate::memory_broker::Network::Full => ExportDenoise::Full { warm },
                crate::memory_broker::Network::FullCuda => ExportDenoise::FullCuda,
            }
        }
    };
    (
        crate::memory_broker::ExportPhoto {
            pixels: crate::memory_broker::photo_pixels(&source),
            recipes: wanted.len().max(1),
            ai_denoise,
            super_resolution: wanted
                .iter()
                .any(|&target| targets[target].export_settings.super_resolution),
        },
        taken,
    )
}

/// The context a photo of an export runs on: the app's current one, which
/// is a new device after a loss (DVL2, `gpu_recovery`), else the run's.
fn export_context(gpu: &crate::state::gpu::GpuState, run: &Arc<GpuContext>) -> Arc<GpuContext> {
    match gpu.context() {
        Some(current) if !Arc::ptr_eq(&current.device, &run.device) => Arc::new(current),
        _ => Arc::clone(run),
    }
}

/// Whether an export on `context` failed with `error` because its device
/// was lost: the lost error, or any error once the app replaced the device
/// (its objects fail with whatever they meet first).
fn lost_under(gpu: &crate::state::gpu::GpuState, context: &GpuContext, error: &str) -> bool {
    error.contains(rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST)
        || rawtonic_gpu::device_start::device_lost()
        || gpu
            .context()
            .is_some_and(|current| !Arc::ptr_eq(&current.device, &context.device))
}

/// The new device's context once the app replaced the lost `context`'s
/// (`gpu_recovery`), waiting up to [`DEVICE_RECOVERY_WAIT`]; `None` when
/// none came (the recovery gave up) or the export was cancelled.
fn device_after_loss(
    gpu: &crate::state::gpu::GpuState,
    context: &Arc<GpuContext>,
    cancelled: &std::sync::atomic::AtomicBool,
    wait: std::time::Duration,
) -> Option<Arc<GpuContext>> {
    let started = std::time::Instant::now();
    log::warn!("Export: the graphics device was lost; waiting for the new one to export again");
    while started.elapsed() < wait {
        if cancelled.load(Ordering::SeqCst) {
            return None;
        }
        if let Some(current) = gpu.context()
            && !Arc::ptr_eq(&current.device, &context.device)
            && !rawtonic_gpu::device_start::device_lost()
        {
            log::info!(
                "Export: exporting again on the new graphics device after {:?}",
                started.elapsed()
            );
            // As at the export's start: the new device's idle compiles take
            // the shown photo's variant first, which the export waits for.
            rawtonic_gpu::gpu_processing::export_of_shown_photo_starts();
            return Some(Arc::new(current));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    log::warn!("Export: no new graphics device within {wait:?}");
    None
}

/// How long an export waits for the app's new device after a loss: the
/// recovery's back-off (10 s) and a device start, with room.
pub(crate) const DEVICE_RECOVERY_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// `render` on `context`, where a panic after the device was lost (wgpu
/// panics in `Device::poll` while reporting a driver reset during a
/// readback) is the lost error, so the retry classifies it; any other
/// panic goes on.
fn render_catching_loss<T>(
    gpu: &crate::state::gpu::GpuState,
    context: &Arc<GpuContext>,
    render: &mut impl FnMut(&Arc<GpuContext>) -> Result<T, String>,
) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(context))) {
        Ok(result) => result,
        // Lost for this attempt's device also when the app already started
        // a replacement (`lost_under`).
        Err(_) if lost_under(gpu, context, "") => {
            log::warn!("Export: a render panicked after the graphics device was lost");
            Err(rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST.to_string())
        }
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// One render of a single photo (a collage's cell) that goes once more on
/// the new device the app starts when the GPU device was lost under it
/// (DVL3; the queue export's retry, `retry_after_device_loss`, with the
/// same context, loss test and wait). `render` takes the context it
/// renders on and writes nothing until it succeeds.
pub(crate) fn render_after_device_loss<T>(
    gpu: &crate::state::gpu::GpuState,
    run: &Arc<GpuContext>,
    cancelled: &AtomicBool,
    wait: std::time::Duration,
    mut render: impl FnMut(&Arc<GpuContext>) -> Result<T, String>,
) -> Result<T, String> {
    let mut result = None;
    let mut results = rawtonic_runtime::gpu_memory::retry_after_device_loss(
        &[()],
        export_context(gpu, run),
        |context, _| {
            vec![(
                (),
                render_catching_loss(gpu, context, &mut render).map(|value| result = Some(value)),
            )]
        },
        |()| true,
        |context, error| lost_under(gpu, context, error),
        |context| device_after_loss(gpu, context, cancelled, wait),
    );
    match results.pop() {
        Some((_, Ok(()))) => result.ok_or_else(|| "the render gave nothing".to_string()),
        Some((_, Err(error))) => Err(error),
        None => Err("the render gave nothing".to_string()),
    }
}

/// What an export whose thread panicked reports: after a lost GPU device
/// the clear device-lost error (G76/WCC6: the panic named only an invalid
/// buffer), otherwise the panic.
fn crashed_export_error(panic: &str, device_lost: bool) -> String {
    if device_lost {
        rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST.to_string()
    } else {
        format!("Thread crashed: {panic}")
    }
}

/// The recipes of `wanted` whose jobs admit the photo.
fn admitted(wanted: Vec<usize>, mut admit: impl FnMut(usize) -> bool) -> Vec<usize> {
    wanted.into_iter().filter(|&i| admit(i)).collect()
}

/// Records each finished target (unless the whole run was cancelled with an
/// error, leaving unfinished items for resume) and maps errors on cancel.
fn finish_target_results(
    results: Vec<(usize, Result<(), String>)>,
    cancelled: bool,
    mut finish: impl FnMut(usize, &Result<(), String>),
) -> Vec<Result<(), String>> {
    results
        .into_iter()
        .map(|(target, result)| {
            if result.is_ok() || !cancelled {
                finish(target, &result);
            }
            if cancelled {
                Err("Export cancelled".to_string())
            } else {
                result
            }
        })
        .collect()
}

/// The failures of a run: those of the photos it exported and the photos it
/// had to leave out (`Tracking::blocked`), which are missing just the same.
fn run_errors(
    results: Vec<Result<(), String>>,
    blocked: impl IntoIterator<Item = String>,
) -> Vec<String> {
    results
        .into_iter()
        .filter_map(Result::err)
        .chain(blocked)
        .collect()
}

/// What the Export dialog shows for a run with failures; `None` when every
/// file is there, only then the export is complete.
fn failed_run_message(errors: &[String], total_outputs: usize) -> Option<String> {
    let first = errors.first()?;
    Some(if total_outputs == 1 {
        first.clone()
    } else {
        format!("{} of {total_outputs} exports failed", errors.len())
    })
}

/// Whether a run ended short of its photos without being cancelled as a
/// whole: some job was paused or cancelled on its own (not "complete").
fn stopped_short(jobs_going_on: impl IntoIterator<Item = bool>) -> bool {
    jobs_going_on.into_iter().any(|goes_on| !goes_on)
}

/// A photo of an export run and its place in it.
pub(crate) struct PhotoItem<'a> {
    pub(crate) global_index: usize,
    pub(crate) image_path_str: &'a str,
    pub(crate) appearance_count: usize,
    pub(crate) explicit_vc: Option<u32>,
    pub(crate) total_paths: usize,
}

/// The files a photo's recipes were given, by recipe: a retry of the
/// photo exports into the same ones instead of reserving new names (which
/// would be `_1` files, its own reservation taken).
#[derive(Default)]
struct PlannedFiles(Mutex<PlannedState>);

#[derive(Default)]
struct PlannedState {
    planned: std::collections::HashMap<usize, Planned>,
    /// Recipes whose file was published (a replaced file existed before).
    published: std::collections::HashSet<usize>,
    /// The names reserved in the photo's turn, before it waited for memory,
    /// by recipe (`NameTurn`).
    ahead: std::collections::HashMap<usize, Vec<std::path::PathBuf>>,
    /// Recipes whose plan was used to export them.
    claimed: std::collections::HashSet<usize>,
}

impl PlannedFiles {
    /// Notes the files whose names `target` reserved ahead of its export.
    fn reserved_ahead(&self, target: usize, files: Vec<std::path::PathBuf>) {
        self.0.lock().unwrap().ahead.entry(target).or_insert(files);
    }

    fn reserved_ahead_for(&self, target: usize) -> bool {
        self.0.lock().unwrap().ahead.contains_key(&target)
    }

    /// The plan `target` is exported with. The first time it is made again
    /// (`replan`, given the names it reserved ahead as its own), right
    /// before the file is written, as before names were reserved ahead: it
    /// sees what is on disk and in the library now (a folder an earlier
    /// recipe created, a file that became a library photo) and keeps its
    /// reserved name unless that changed. Names it no longer needs are
    /// given back; the rest stay reserved. A retry gets the same plan.
    fn claim(
        &self,
        target: usize,
        used_paths: &Mutex<UsedPaths>,
        replan: impl FnOnce(&[std::path::PathBuf]) -> Result<Planned, String>,
        files: impl Fn(&Planned) -> Vec<std::path::PathBuf>,
    ) -> Result<Planned, String> {
        let own = {
            let state = self.0.lock().unwrap();
            if state.claimed.contains(&target)
                && let Some(planned) = state.planned.get(&target)
            {
                return Ok(planned.clone());
            }
            state.ahead.get(&target).cloned().unwrap_or_default()
        };
        let planned = replan(&own)?;
        let kept = files(&planned);
        {
            let mut used = used_paths.lock().unwrap();
            for file in own.iter().filter(|file| !kept.contains(file)) {
                used.remove(file);
            }
        }
        let mut state = self.0.lock().unwrap();
        state.planned.insert(target, planned.clone());
        state.claimed.insert(target);
        Ok(planned)
    }

    /// Gives back the names reserved ahead for recipes that never got to
    /// their file (the photo failed before, stopped waiting for memory or
    /// was cancelled): as before, only a recipe that came to be written
    /// keeps a later photo from its name.
    fn release_unclaimed(&self, used_paths: &Mutex<UsedPaths>) {
        let state = self.0.lock().unwrap();
        let mut used = used_paths.lock().unwrap();
        for (target, files) in &state.ahead {
            if !state.claimed.contains(target) {
                for file in files {
                    used.remove(file);
                }
            }
        }
    }

    /// The plan of `target`: the one made before, or `plan`'s.
    fn once(
        &self,
        target: usize,
        plan: impl FnOnce() -> Result<Planned, String>,
    ) -> Result<Planned, String> {
        if let Some(planned) = self.0.lock().unwrap().planned.get(&target) {
            return Ok(planned.clone());
        }
        let planned = plan()?;
        self.0
            .lock()
            .unwrap()
            .planned
            .insert(target, planned.clone());
        Ok(planned)
    }

    fn get(&self, target: usize) -> Option<Planned> {
        self.0.lock().unwrap().planned.get(&target).cloned()
    }

    fn published(&self, target: usize) {
        self.0.lock().unwrap().published.insert(target);
    }

    /// Whether `target`'s file is not published (or not planned yet): only
    /// then can the recipe be exported again. Once its file is there its
    /// mask files may have failed; that stays a failure as before. A
    /// skipped recipe is never exported again.
    fn unpublished(&self, target: usize) -> bool {
        let state = self.0.lock().unwrap();
        if state.published.contains(&target) {
            return false;
        }
        match state.planned.get(&target) {
            None => true,
            Some(Planned::Skip { .. }) => false,
            Some(Planned::Write {
                replace: Some(_), ..
            }) => true,
            Some(Planned::Write { path, .. }) => !path.exists(),
        }
    }
}

/// Frees what the app itself holds on the graphics card and can rebuild:
/// the exports' processor when no render holds it (its textures and
/// pipelines), the scopes' uploads and the Develop view's upload of its
/// photo (the next frame uploads it again). Renders in progress keep
/// theirs. (A processor a render holds is rebuilt at its next use anyway:
/// the failed render marked it, `ProcessorSlot::scoped`.)
fn release_gpu_memory(app_handle: &tauri::AppHandle, context: &GpuContext) {
    let gpu = app_handle.state::<crate::state::gpu::GpuState>();
    let processor = gpu.export_processor.take_if_idle().is_some();
    let caches = std::iter::once(&gpu.scope_cache)
        .chain(&gpu.scope_extremes_cache)
        .chain(std::iter::once(
            &app_handle.state::<DevelopSession>().gpu_image_cache,
        ))
        .filter(|cache| {
            cache
                .try_lock()
                .is_ok_and(|mut cache| cache.take().is_some())
        })
        .count();
    // wgpu frees dropped resources once the device is polled.
    if let Err(error) =
        rawtonic_rawdecode::gpu_submit::wait_until_done(&context.device, &context.queue)
    {
        log::warn!("Export: waiting for the GPU before a retry: {error}");
    }
    log::info!(
        "Export: freed GPU memory before a retry (export processor: {processor}, uploads: {caches})"
    );
}

/// Sleeps `wait` unless the export is cancelled meanwhile (`false` then).
fn wait_unless_cancelled(wait: std::time::Duration, cancellation_token: &AtomicBool) -> bool {
    let step = std::time::Duration::from_millis(50);
    let start = std::time::Instant::now();
    while start.elapsed() < wait {
        if cancellation_token.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(step.min(wait.saturating_sub(start.elapsed())));
    }
    !cancellation_token.load(Ordering::SeqCst)
}

/// The libraries the app knows besides the one managing a folder: a file
/// any of them lists is a photo, never replaced.
pub(crate) fn known_libraries(
    settings: &crate::app_settings::AppSettings,
) -> Vec<std::path::PathBuf> {
    settings
        .recent_libraries
        .iter()
        .flatten()
        .map(std::path::PathBuf::from)
        .chain(crate::session_bridge::active_library_directory())
        .collect()
}

/// What decides a photo's exports besides each recipe, for Replace if
/// changed: the photo as queued (its recipe, library metadata, corrected
/// capture time and the original's file), the preferences the render reads
/// and the LUT file it reads besides the photo, and the user's EXIF edits
/// its files embed (`exif_edits`, only when there are any, so a photo
/// without one keeps its earlier key). Not the EXIF cache: it is the
/// original's own EXIF (the file is in `sourceIdentity`).
pub(crate) fn photo_inputs(
    pinned: &PinnedPhoto,
    settings: &crate::app_settings::AppSettings,
    source: &Path,
    is_raw: bool,
) -> Value {
    use rawtonic_engine::develop_defaults;
    // A saved, untouched photo still follows its camera's Develop defaults.
    // Include the resolved values the render uses, including a default LUT.
    let defaults = settings.develop_defaults.as_ref().and_then(|defaults| {
        if defaults.is_empty() || !develop_defaults::follows_defaults(&pinned.adjustments) {
            return None;
        }
        let camera = (!defaults.cameras.is_empty() && !rawtonic_fs::is_cloud_placeholder(source))
            .then(|| develop_defaults::camera_of(source))
            .flatten();
        develop_defaults::resolve(defaults, is_raw, camera.as_ref())
    });
    let lut_key = effects::LUT_PATH.into_name();
    let lut_file = defaults
        .as_ref()
        .and_then(|defaults| defaults.settings.get(lut_key))
        .unwrap_or(&pinned.adjustments[lut_key])
        .as_str()
        .filter(|path| !path.is_empty())
        .map(|path| existing_files::file_fingerprint(Path::new(path)));
    let mut parts = serde_json::json!({
        "metadata": &pinned.metadata,
        "capture": &pinned.capture,
        "sourceIdentity": &pinned.source_identity,
        "lutFile": lut_file,
        "decode": crate::image_loader::decode_preferences(settings),
        // The photo's own (RAW or not), and the non-RAW one a LUT export uses.
        "toneMapper": [
            crate::image_processing::resolve_tonemapper_override(settings, is_raw),
            crate::image_processing::resolve_tonemapper_override(settings, false),
        ],
    });
    parts["adjustments"] = existing_files::adjustments_for_hash(&pinned.adjustments, source);
    let edits = pinned.exif_edits(source);
    if !edits.is_empty() {
        parts["exifEdits"] = serde_json::to_value(
            edits
                .into_iter()
                .collect::<std::collections::BTreeMap<_, _>>(),
        )
        .unwrap_or_default();
    }
    if let Some(defaults) = defaults.filter(|defaults| !defaults.settings.is_empty()) {
        parts["developDefaults"] = Value::Object(defaults.settings);
    }
    parts
}

/// A recipe's inputs for one photo (`photo_inputs`): the recipe's settings
/// and format, the watermark image it reads, under the app's version.
pub(crate) fn target_inputs_hash(photo_inputs: &Value, target: &ExportTarget) -> String {
    let export_settings = &target.export_settings;
    let watermark_file = export_settings
        .watermark
        .as_ref()
        .filter(|watermark| watermark.text.is_none() && !watermark.path.is_empty())
        .map(|watermark| existing_files::file_fingerprint(Path::new(&watermark.path)));
    existing_files::inputs_hash(
        env!("CARGO_PKG_VERSION"),
        &serde_json::json!({
            "photo": photo_inputs,
            "format": target.output_format.to_lowercase(),
            "settings": existing_files::settings_for_hash(export_settings),
            "watermarkFile": watermark_file,
        }),
    )
}

/// What a recipe does for a photo, decided before anything is rendered
/// (the recipe's "If a file exists" choice, `rawtonic_export::existing_files`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Planned {
    /// Write the file at `path`: a new one, or over `replace` (the previous
    /// export of the photo, or the file confirmed in Save As). `kept`: why Replace if changed
    /// kept another file at the recipe's name and numbered this one
    /// ([`Outcome::KeptBoth`], [`Outcome::KeptOriginal`]).
    Write {
        path: std::path::PathBuf,
        slot: std::path::PathBuf,
        replace: Option<Replacing>,
        kept: Option<Outcome>,
    },
    /// Not exported: the file at `path` stays as it is.
    Skip {
        path: std::path::PathBuf,
        outcome: Outcome,
    },
}

/// The existing file a planned write replaces.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Replacing {
    /// The photo's previous export recorded so (Replace if changed).
    Previous(Recorded),
    /// The file the user confirmed replacing in Save As, as it was then.
    Confirmed(rawtonic_fs::ConfirmedFile),
}

impl Planned {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Planned::Write { path, .. } | Planned::Skip { path, .. } => path,
        }
    }
    /// How a successful export of this plan is reported.
    pub(crate) fn outcome(&self) -> Outcome {
        match self {
            Planned::Skip { outcome, .. } => *outcome,
            Planned::Write {
                replace: Some(_), ..
            } => Outcome::Replaced,
            Planned::Write {
                kept: Some(kept), ..
            } => *kept,
            Planned::Write { .. } => Outcome::Written,
        }
    }
}

/// The file a recipe writes for a photo: its name from the recipe's
/// template, in the recipe's folder, never over another output of this run
/// and over an existing file only as the recipe's "If a file exists"
/// choice allows (`History::decide`: by default a numbered name).
/// With separate mask files the name holds for its `mask_layers` layers'
/// files too, which are reserved with it: recipes of photos exported side
/// by side would otherwise take the name of a mask file not written yet.
/// `source` is the photo (a virtual copy's path), `inputs` this export's
/// `existing_files::inputs_hash`, and `history` reads previous exports.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_output_path<'a>(
    target: &ExportTarget,
    item: &PhotoItem,
    source_path: &Path,
    file_date: &jiff::Timestamp,
    capture: Option<&rawtonic_naming::Capture>,
    mask_layers: usize,
    used_paths: &Mutex<UsedPaths>,
    source: &str,
    inputs: impl Fn() -> &'a str,
    history: &History<'_>,
    create_folders: bool,
) -> Result<Planned, String> {
    plan_output_path_with_reservation(
        target,
        item,
        source_path,
        file_date,
        capture,
        mask_layers,
        used_paths,
        source,
        inputs,
        history,
        create_folders,
        true,
        &[],
    )
}

/// The files a recipe writes at `output_path`: the main file and, with
/// separate mask files, those of its `mask_layers` layers (a CUBE LUT is
/// written alone).
fn output_family(
    target: &ExportTarget,
    mask_layers: usize,
    output_path: &Path,
) -> Vec<std::path::PathBuf> {
    let settings = &target.export_settings;
    let mask_layers = if settings.export_masks && target.output_format.to_lowercase() != "cube" {
        mask_layers
    } else {
        0
    };
    std::iter::once(output_path.to_path_buf())
        .chain((0..mask_layers).flat_map(|layer| mask_file_paths(output_path, layer)))
        .collect()
}

fn resume_family(
    parts: &PartialExport,
    target: &ExportTarget,
    mask_layers: usize,
    used_paths: &Mutex<UsedPaths>,
    reserve_name: bool,
    own: &[std::path::PathBuf],
) -> Result<Planned, String> {
    // A receipt may precede the swap. Only retry the original approval,
    // never consult a more recent export record for that name.
    let replace = if let Some(previous) = &parts.previous
        && let Err(error) = parts.published(&parts.output)
    {
        if !previous.is_export_of(&parts.output, &previous.source) {
            return Err(format!("{error:#}"));
        }
        Some(Replacing::Previous(previous.clone()))
    } else {
        None
    };
    let family = output_family(target, mask_layers, &parts.output);
    let mut used = used_paths.lock().unwrap();
    if family.iter().any(|path| used.taken_by_others(path, own)) {
        return Err(format!("{} is already reserved", parts.output.display()));
    }
    if reserve_name {
        used.extend(family);
    }
    Ok(Planned::Write {
        path: parts.output.clone(),
        slot: parts.slot.clone(),
        kept: replace.is_none().then_some(parts.outcome),
        replace,
    })
}

/// The file names the outputs of an export run reserved, and with them the
/// folders those files lie in (G74 EXPN3): a recipe whose subfolder is
/// named like a file (a `{orig}` folder `client.jpg/`) holds that folder
/// from its photo's naming turn on, before the folder is created, so a
/// file of another recipe meets it as it would meet the folder on disk
/// (numbered past it in batch order with Keep both). A folder stays held
/// while any file reserved inside it does. A held folder whose name differs
/// from a path's by case alone holds that path only on a volume that
/// ignores case (macOS and Windows by default: `client.JPG/` holds
/// `client.jpg` there), as the folder on disk would. File names are
/// compared as named, as before.
#[derive(Default)]
pub(crate) struct UsedPaths {
    /// The reserved files, as named.
    files: std::collections::HashSet<std::path::PathBuf>,
    /// The folders reserved files lie in, as named, with how many.
    folders: std::collections::HashMap<std::path::PathBuf, usize>,
    /// The same folders without case, with how many.
    folders_without_case: std::collections::HashMap<std::path::PathBuf, usize>,
    /// The Ask preflight's planning: it meets what is on disk before the
    /// export, so it holds no folders.
    holds_no_folders: bool,
}

/// `path` without case, the key of [`UsedPaths::folders_without_case`].
fn without_case(path: &Path) -> std::path::PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

/// Whether the volume `path` lies on treats names alike but for case as
/// one name, probed at the nearest existing folder above it whose name has
/// letters: its name in swapped case finds the same folder.
fn ignores_case(path: &Path) -> bool {
    #[cfg(windows)]
    {
        let _ = path;
        true
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::MetadataExt;
        for folder in path.ancestors().skip(1) {
            let Some(name) = folder.file_name().map(|name| name.to_string_lossy()) else {
                continue;
            };
            let swapped: String = name
                .chars()
                .flat_map(|c| {
                    if c.is_lowercase() {
                        c.to_uppercase().collect::<Vec<_>>()
                    } else {
                        c.to_lowercase().collect()
                    }
                })
                .collect();
            if swapped == name {
                continue;
            }
            let Ok(folder_metadata) = folder.metadata() else {
                continue;
            };
            return folder
                .with_file_name(swapped)
                .metadata()
                .is_ok_and(|other| {
                    other.dev() == folder_metadata.dev() && other.ino() == folder_metadata.ino()
                });
        }
        false
    }
}

fn count_down(counts: &mut std::collections::HashMap<std::path::PathBuf, usize>, key: &Path) {
    if let Some(count) = counts.get_mut(key) {
        *count -= 1;
        if *count == 0 {
            counts.remove(key);
        }
    }
}

impl UsedPaths {
    /// For the Ask preflight: no folders are held.
    pub(crate) fn holding_no_folders() -> Self {
        Self {
            holds_no_folders: true,
            ..Self::default()
        }
    }

    /// Whether a file of `path`'s name is reserved.
    #[cfg(test)]
    fn contains(&self, path: &Path) -> bool {
        self.files.contains(path)
    }

    /// Whether a file of `path`'s name is reserved by another output than
    /// the one that reserved `own`.
    fn taken_by_others(&self, path: &Path, own: &[std::path::PathBuf]) -> bool {
        self.files.contains(path) && !own.iter().any(|own| own == path)
    }

    /// Whether a reserved file lies in a folder at `path` (the run creates
    /// that folder), on a volume that ignores case also in a folder named
    /// so but for case.
    fn holds_folder(&self, path: &Path) -> bool {
        !self.holds_no_folders
            && (self.folders.contains_key(path)
                || self.folders_without_case.contains_key(&without_case(path))
                    && ignores_case(path))
    }

    pub(crate) fn insert(&mut self, file: std::path::PathBuf) {
        if self.files.contains(&file) {
            return;
        }
        for folder in file.ancestors().skip(1) {
            *self.folders.entry(folder.to_path_buf()).or_default() += 1;
            *self
                .folders_without_case
                .entry(without_case(folder))
                .or_default() += 1;
        }
        self.files.insert(file);
    }

    pub(crate) fn remove(&mut self, file: &Path) {
        if !self.files.remove(file) {
            return;
        }
        for folder in file.ancestors().skip(1) {
            count_down(&mut self.folders, folder);
            count_down(&mut self.folders_without_case, &without_case(folder));
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.files.len()
    }

    #[cfg(test)]
    fn clear(&mut self) {
        *self = Self::default();
    }
}

impl Extend<std::path::PathBuf> for UsedPaths {
    fn extend<I: IntoIterator<Item = std::path::PathBuf>>(&mut self, files: I) {
        for file in files {
            self.insert(file);
        }
    }
}

/// The part of an export path that names a volume and must already exist.
fn export_mount_root(folder: &Path) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    let root = {
        let mut parts = folder.strip_prefix("/Volumes").ok()?.components();
        let std::path::Component::Normal(disk) = parts.next()? else {
            return None;
        };
        Path::new("/Volumes").join(disk)
    };
    #[cfg(target_os = "linux")]
    let root = {
        let (base, per_user) = if folder.starts_with("/run/media") {
            (Path::new("/run/media"), true)
        } else {
            (Path::new("/media"), false)
        };
        let mut parts = folder.strip_prefix(base).ok()?.components();
        let std::path::Component::Normal(first) = parts.next()? else {
            return None;
        };
        let root = base.join(first);
        // udisks uses /media/<user>/<disk> or /run/media/<user>/<disk>.
        // Other mounts can be directly under /media.
        if per_user || std::env::var_os("USER").as_deref() == Some(first) {
            let std::path::Component::Normal(disk) = parts.next()? else {
                return None;
            };
            root.join(disk)
        } else {
            root
        }
    };
    #[cfg(windows)]
    let root = {
        use std::path::{Component, Prefix};
        if !folder.is_absolute()
            || !matches!(
                folder.components().next(),
                Some(Component::Prefix(p)) if matches!(p.kind(),
                    Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _))
            )
        {
            return None;
        }
        rawtonic_catalog::folders::drive_root(folder)
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    return None;
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    Some(root)
}

fn mount_disconnected(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
        || cfg!(windows)
            && matches!(
                error.raw_os_error(),
                Some(15 | 21 | 53 | 67 | 1167 | 1201 | 1231)
            )
}

fn disconnected_export_drive(folder: &Path, drive: &Path) -> Option<String> {
    let error = drive.metadata().err()?;
    mount_disconnected(&error).then(|| {
        format!(
            "The drive with the export folder is not connected: {}\n{error}",
            folder.display()
        )
    })
}

/// Create only descendants of a named drive. If it disappears between the
/// check and a mkdir, the mkdir fails without recreating the drive's name.
fn create_export_directories(folder: &Path, drive: Option<&Path>) -> std::io::Result<()> {
    let Some(drive) = drive else {
        return std::fs::create_dir_all(folder);
    };
    let missing: Vec<_> = folder
        .ancestors()
        .take_while(|path| *path != drive && !path.is_dir())
        .collect();
    for path in missing.into_iter().rev() {
        match std::fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn prepare_export_directory(folder: &Path, create: bool) -> Result<(), String> {
    let drive = export_mount_root(folder);
    if let Some(message) = drive
        .as_deref()
        .and_then(|drive| disconnected_export_drive(folder, drive))
    {
        return Err(message);
    }
    if create {
        create_export_directories(folder, drive.as_deref()).map_err(|error| {
            if let Some(message) = drive
                .as_deref()
                .and_then(|drive| disconnected_export_drive(folder, drive))
            {
                return message;
            }
            if matches!(
                error.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
            ) {
                format!(
                    "Failed to create export subdirectory: {}\n{error}",
                    folder.display()
                )
            } else {
                format!(
                    "Failed to create export subdirectory '{}': {error}",
                    folder.display()
                )
            }
        })?;
    }
    Ok(())
}

/// Create recipe subfolders and check the destination drive, also for Save As.
fn create_export_folder(target: &ExportTarget, slot: &Path) -> Result<(), String> {
    let root = Path::new(&target.output_folder_or_file);
    if let Some(dir) = slot.parent() {
        prepare_export_directory(dir, slot != root && dir != root)?;
    }
    Ok(())
}

/// The turns in which the photos of an export run reserve their files'
/// names: in the order they were dispatched (batch order), whatever order
/// their workers reach it in, so two photos named alike get `_1`, `_2`
/// as with one worker. A photo takes its turn before it waits for memory
/// (a fast photo waits for an earlier one's naming only, holding nothing),
/// and a photo that ends before naming passes its turn without waiting.
#[derive(Default)]
struct NameTurns {
    state: Mutex<NameTurnState>,
    next_changed: std::sync::Condvar,
}

#[derive(Default)]
struct NameTurnState {
    /// The first turn not passed yet.
    next: usize,
    /// Whether the photo of turn `next` is naming its files now.
    naming: bool,
    /// Turns passed out of order, waiting for the ones before them.
    passed: BTreeSet<usize>,
}

impl NameTurns {
    /// Runs `release` (giving back names `turn` reserved) unless a later
    /// photo is naming or has named its files: one named after these names
    /// were taken must not be passed by an even later photo taking them.
    /// With one worker the next photo starts only after this one ended, so
    /// its names always come back, as when names were given right before
    /// each file.
    fn release_unless_overtaken(&self, turn: usize, release: impl FnOnce()) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.next == turn + 1 && !state.naming {
            release();
        }
    }

    fn pass(&self, turn: usize) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.next == turn {
            state.naming = false;
        }
        state.passed.insert(turn);
        let mut moved = false;
        while let Some(next) = state.passed.first().copied()
            && next == state.next
        {
            state.passed.remove(&next);
            state.next += 1;
            moved = true;
        }
        if moved {
            self.next_changed.notify_all();
        }
    }

    /// Waits until every turn before `turn` passed; `turn` is naming then.
    fn begin(&self, turn: usize) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self
            .next_changed
            .wait_while(state, |state| state.next < turn)
            .unwrap_or_else(|e| e.into_inner());
        state.naming = true;
    }
}

/// One photo's turn in [`NameTurns`]: taken once (a retry of the photo
/// reuses the names it reserved), passed when dropped at the latest.
struct NameTurn {
    turns: Arc<NameTurns>,
    index: usize,
    done: AtomicBool,
}

impl NameTurn {
    fn new(turns: &Arc<NameTurns>, index: usize) -> Self {
        Self {
            turns: Arc::clone(turns),
            index,
            done: AtomicBool::new(false),
        }
    }

    /// Runs `reserve` in this photo's turn the first time, after every
    /// photo dispatched before it reserved its names; later calls run it
    /// at once.
    fn in_turn<T>(&self, reserve: impl FnOnce() -> T) -> T {
        if self.done.load(Ordering::SeqCst) {
            return reserve();
        }
        self.turns.begin(self.index);
        let result = reserve();
        self.pass();
        result
    }

    /// Gives back the names the photo reserved for recipes that never got
    /// to their file, unless a later photo was named since
    /// (`NameTurns::release_unless_overtaken`). After the photo ended.
    fn release_unclaimed(&self, planned: &PlannedFiles, used_paths: &Mutex<UsedPaths>) {
        self.pass();
        self.turns
            .release_unless_overtaken(self.index, || planned.release_unclaimed(used_paths));
    }

    /// Ends the turn without reserving (or after it).
    fn pass(&self) {
        if !self.done.swap(true, Ordering::SeqCst) {
            self.turns.pass(self.index);
        }
    }
}

impl Drop for NameTurn {
    fn drop(&mut self) {
        self.pass();
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_output_path_with_reservation<'a>(
    target: &ExportTarget,
    item: &PhotoItem,
    source_path: &Path,
    file_date: &jiff::Timestamp,
    capture: Option<&rawtonic_naming::Capture>,
    mask_layers: usize,
    used_paths: &Mutex<UsedPaths>,
    source: &str,
    inputs: impl Fn() -> &'a str,
    history: &History<'_>,
    create_folders: bool,
    reserve_name: bool,
    own: &[std::path::PathBuf],
) -> Result<Planned, String> {
    let export_settings = &target.export_settings;
    let output_folder_path = Path::new(&target.output_folder_or_file);
    let total_paths = item.total_paths;
    let (sequence, last_sequence) =
        export_settings.filename_counter(item.global_index, total_paths);
    let naming = export_settings.naming_context(
        source_path,
        sequence,
        last_sequence,
        file_date,
        &target.output_format,
        capture,
    );
    let beside_original = export_settings.destination_type.as_deref() == Some("originalFolder");
    let explicit = target.is_explicit_file_path && total_paths == 1;
    // A file named in Save As is used as named: the template is not
    // expanded for it (one that cannot name this photo, e.g. a title
    // ending in a period, must not stop a valid chosen name).
    let named_file = !beside_original && explicit;
    let new_stem = if named_file {
        String::new()
    } else {
        rawtonic_export::sidecars::export_stem(
            &export_settings.naming_template(),
            &naming,
            item.appearance_count,
            item.explicit_vc,
        )?
    };

    let new_filename = format!("{}.{}", new_stem, target.output_format);

    let slot = if named_file {
        output_folder_path.to_path_buf()
    } else {
        let dir = export_directory(
            source_path,
            output_folder_path,
            export_settings,
            &target.base_origin_folders,
            &naming,
        )?;
        dir.join(&new_filename)
    };
    if create_folders {
        create_export_folder(target, &slot)?;
    }

    let extension = target.output_format.to_lowercase();
    let policy = export_settings.existing_files;
    // A CUBE LUT is written alone, without mask files.
    let mask_layers = if export_settings.export_masks && extension != "cube" {
        mask_layers
    } else {
        0
    };
    let family = |output_path: &Path| output_family(target, mask_layers, output_path);

    // Any directory entry, a dangling link included, which no-clobber
    // publication would refuse after the render.
    let occupied = |path: &Path| path.symlink_metadata().is_ok();
    let mut used = used_paths.lock().unwrap();
    // Taken by another output of the run: the names this recipe reserved
    // itself (`own`, in its photo's turn) are its own to plan again.
    let in_use = |used: &UsedPaths, path: &Path| used.taken_by_others(path, own);
    // On disk, or a folder the run will create there (a recipe's `{orig}`
    // subfolder named like a file, EXPN3): met as that folder on disk
    // would be, so the choice for existing files applies, as when it was
    // created first.
    let present = |used: &UsedPaths, path: &Path| occupied(path) || used.holds_folder(path);
    let taken = |path: &Path| family(path).iter().any(|path| in_use(&used, path));
    // Save As over a file the user confirmed replacing in the save panel:
    // that file, while it is still as it was then, is replaced whatever
    // "If a file exists" says (the panel asked). Never the photo, its
    // sidecar or a library's photo; with separate mask files only when
    // none of theirs is in the way (those were not asked about).
    if named_file
        && let Some(confirmed) = &target.confirmed
        && occupied(&slot)
    {
        if save_as_protected(&slot, source_path, history.is_original) {
            return Err(format!(
                "{} is a photo or one of its files; Save As does not replace it",
                slot.display()
            ));
        }
        let masks_free = family(&slot).iter().skip(1).all(|path| !occupied(path));
        if masks_free && confirmed.matches(&slot) {
            return Ok(Planned::Write {
                path: slot.clone(),
                slot,
                replace: Some(Replacing::Confirmed(confirmed.clone())),
                kept: None,
            });
        }
    }
    // Save As checks the file the user named and, with separate mask files,
    // their names beside it, as a folder export does: a mask image of
    // another export there numbers the whole family before anything is
    // written, instead of failing after the main file was published.
    let exists = family(&slot).iter().any(|path| present(&used, path));
    let (mut output_path, decision) = history.decide(
        policy,
        &slot,
        exists,
        !explicit && taken(&slot),
        mask_layers > 0,
        source,
        inputs,
        taken,
    );
    let (replace, kept) = match decision {
        Decision::Skip(outcome) => {
            if outcome == Outcome::SkippedUnchanged && output_path != slot {
                used.extend(family(&output_path));
            }
            return Ok(Planned::Skip {
                path: output_path,
                outcome,
            });
        }
        Decision::Write => (None, None),
        Decision::Replace(recorded) => (Some(Replacing::Previous(recorded)), None),
        Decision::Number { reported } => {
            let (stem, extension) = if explicit {
                (
                    slot.file_stem().unwrap_or_default().to_string_lossy(),
                    slot.extension()
                        .map_or_else(|| extension.as_str().into(), |ext| ext.to_string_lossy()),
                )
            } else {
                (new_stem.as_str().into(), extension.as_str().into())
            };
            let mut counter = 1;
            while family(&output_path)
                .iter()
                .any(|path| present(&used, path) || in_use(&used, path))
            {
                output_path = slot.with_file_name(format!("{stem}_{counter}.{extension}"));
                counter += 1;
            }
            (None, reported)
        }
    };
    if reserve_name && (!explicit || output_path != slot) {
        used.extend(family(&output_path));
    }
    Ok(Planned::Write {
        path: output_path,
        slot,
        replace,
        kept,
    })
}

/// Keeps the selections an export (or the selection queue) computed in the
/// photo's stored recipe, as opening it in Develop would
/// (`ai_selections::keep_detected`), so the next export or the editor uses
/// the same mask. Only components still as the export found them, in the
/// same geometry, take it. Returns whether the recipe changed. The photo open in Develop is left
/// to the editor, which computes and saves its own.
///
/// Only into a stored recipe that `accepts` (read in the same turn as the
/// write: a recipe changed since the detection began, e.g. given AI Denoise,
/// is checked as it is now).
pub(crate) fn keep_detected_selections(
    path: &str,
    detected: &[rawtonic_engine::ai_selections::Detected],
    accepts: impl Fn(&Value) -> bool,
) -> Result<bool, String> {
    if detected.is_empty() {
        return Ok(false);
    }
    let (source_path, sidecar_path) = parse_virtual_path(path);
    let _turn = crate::file_management::sidecar_field_edit();
    let (mut metadata, base) = crate::exif_processing::load_sidecar_to_change(&sidecar_path)?;
    if !accepts(&metadata.adjustments) {
        return Ok(false);
    }
    // An edit still to be moved from a camera TIFF's thumbnail to its full
    // frame (`recipe_frame::conform`, done when the user saves): a bitmap of
    // the full frame in it would read as made on the full frame, so nothing
    // is kept; its export computes the selections again.
    if needs_frame_migration(&metadata.adjustments, &source_path) {
        return Ok(false);
    }
    let frame = detection_frame(&metadata.adjustments, &source_path);
    let before = crate::file_management::recipe_revision(&metadata.adjustments);
    if !rawtonic_engine::ai_selections::keep_detected_in(
        &mut metadata.adjustments,
        &frame,
        detected,
    ) {
        return Ok(false);
    }
    crate::exif_processing::keep_own_exif(&mut metadata, &source_path);
    let json = serde_json::to_string_pretty(&metadata).map_err(|e| e.to_string())?;
    crate::session_bridge::write_editor_sidecar_observed(
        &sidecar_path,
        json,
        &base,
        Some(&mut metadata.adjustments),
    )
    .map_err(|e| format!("the selections could not be kept: {e}"))?;
    crate::file_management::selection_written(&sidecar_path, before, &metadata.adjustments);
    Ok(true)
}

/// Keeps an export's selections only while the saved recipe still asks for
/// the same effective AI Denoise settings as the decode used by the export.
pub(crate) fn keep_export_detected_selections(
    path: &str,
    detected: &[rawtonic_engine::ai_selections::Detected],
    exported_recipe: &Value,
) -> Result<bool, String> {
    use rawtonic_engine::image_loader::ai_denoise_settings;
    let denoise = ai_denoise_settings(exported_recipe);
    keep_detected_selections(path, detected, |now| ai_denoise_settings(now) == denoise)
}

/// The geometry of `adjustments` as a detection saw it: prepared for a
/// render as the export and the selection queue prepare it (version keys,
/// the resolved lens), which a never-opened recipe may not hold yet.
pub(crate) fn detection_frame(adjustments: &Value, source_path: &Path) -> Value {
    let mut frame = adjustments.clone();
    let _ = rawtonic_export::normalize::normalize(
        &mut frame,
        &rawtonic_export::normalize::RecipeSource::file(source_path),
        rawtonic_export::normalize::Bitmaps::None,
        rawtonic_export::normalize::Defaults::Render,
    );
    frame
}

/// Whether `adjustments` is an edit of a camera TIFF still made on its
/// thumbnail, which opening or rendering moves to the full frame
/// (`recipe_frame::conform`) without writing it.
pub(crate) fn needs_frame_migration(adjustments: &Value, source: &Path) -> bool {
    rawtonic_engine::recipe_frame::conform(&mut adjustments.clone(), source)
}

/// What the naming tokens read about `original` for its export and rename
/// names: its header's facts and its XMP sidecar's (`source_facts`, as an
/// import reads them), with the rating, label, title, creator and copyright
/// the library holds (`metadata`) over the file's.
pub(crate) fn naming_capture(
    original: &Path,
    metadata: Option<&rawtonic_metadata::Metadata>,
) -> rawtonic_naming::Capture {
    rawtonic_ingest::naming_capture(original, metadata)
}

/// A photo's render `groups` (their recipes consecutive in `images`, the
/// order the recipes are saved in) reordered so that a group whose first
/// TIFF is a full-size one (`full_size`) renders for it: that TIFF is saved
/// first, its file written while the group renders, so no TIFF render is
/// held whole beside a JPEG's (`streaming_tiff_first`; notes:
/// benchmark-results/mem15-2026-11-17). It passes only files of other
/// formats, so every name stays; only in a group whose recipes all have the
/// same destination (a file could otherwise take the name of another
/// recipe's subfolder), and never when a recipe writes separate mask files
/// (mask files of any recipe may take each other's names).
fn render_groups_for_streaming_tiffs(
    targets: &[ExportTarget],
    images: &mut [usize],
    groups: &mut [Vec<usize>],
    full_size: impl Fn(usize) -> bool,
) {
    if images
        .iter()
        .any(|&target| targets[target].export_settings.export_masks)
    {
        return;
    }
    let is_tiff = |target: usize| {
        matches!(
            targets[target].output_format.to_ascii_lowercase().as_str(),
            "tif" | "tiff"
        )
    };
    let destination = |target: usize| {
        let (t, settings) = (&targets[target], &targets[target].export_settings);
        (
            &t.output_folder_or_file,
            &t.base_origin_folders,
            &settings.destination_type,
            &settings.subfolder,
            settings.preserve_folders,
        )
    };
    for group in groups {
        if group
            .iter()
            .any(|&target| destination(target) != destination(group[0]))
        {
            continue;
        }
        let Some(start) = images.iter().position(|&target| target == group[0]) else {
            continue;
        };
        streaming_tiff_first(group, is_tiff, |target| {
            is_tiff(target) && full_size(target)
        });
        images[start..start + group.len()].copy_from_slice(group);
    }
}

/// Each of `targets` in turn: its file is planned right before it is
/// exported, so it sees the files the recipes before it wrote (their mask
/// files too), as when each recipe was an export of its own.
fn export_in_turn(
    targets: impl IntoIterator<Item = usize>,
    mut plan: impl FnMut(usize) -> Result<Option<std::path::PathBuf>, String>,
    mut export: impl FnMut(usize, &Path) -> Result<(), String>,
) -> Vec<(usize, Result<(), String>)> {
    targets
        .into_iter()
        .map(|target| {
            let result = plan(target).and_then(|path| match path {
                Some(path) => export(target, &path),
                // Skipped: nothing to write.
                None => Ok(()),
            });
            (target, result)
        })
        .collect()
}

struct PhotoAdmission<'a> {
    run: &'a Arc<crate::memory_broker::ExportRun>,
    memory: crate::memory_broker::ExportPhoto,
    denoise: Option<&'a rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    /// Jobs are registered once, even when a GPU failure retries the photo.
    registered: std::cell::Cell<bool>,
    /// Ordinary photos keep their grant across GPU retries. A retry that
    /// needs Subject asks for both costs again with no outstanding hold.
    ordinary: std::cell::RefCell<Option<crate::memory_broker::ExportAdmission>>,
}

struct AdmittedAttempt {
    wanted: Vec<usize>,
    results: Vec<(usize, Result<(), String>)>,
    budget: Option<crate::memory_broker::ExportAdmission>,
}

enum AttemptOutcome {
    Admitted(Box<AdmittedAttempt>),
    Stopped(Vec<(usize, Result<(), String>)>),
}

impl PhotoAdmission<'_> {
    /// Registers each target in `wanted` with its job on the first attempt,
    /// returning the admitted targets; retries reuse `wanted` without calling
    /// `admit` again.
    fn register(&self, wanted: &[usize], admit: impl FnMut(usize) -> bool) -> Vec<usize> {
        if self.registered.replace(true) {
            return wanted.to_vec();
        }
        admitted(wanted.to_vec(), admit)
    }

    /// Admits one attempt of `wanted` against the photo's memory budget and
    /// each target's job state. Returns `AttemptOutcome::Stopped(results)`
    /// when waiting for memory stopped (`Some(None)`): preflight skips are
    /// published and unstarted writes stay in the queue on the first attempt
    /// or fail as cancelled on a retry.
    #[allow(clippy::too_many_arguments)]
    fn admit_attempt(
        &self,
        wanted: &[usize],
        writes: &[usize],
        skipped: Vec<(usize, Result<(), String>)>,
        needs_memory: bool,
        needs_subject: bool,
        admit_job: impl FnMut(usize) -> bool,
        on_began: impl FnOnce(&[usize]),
        plan_skip: impl FnMut(usize) -> Result<(), String>,
        admit_memory: impl FnOnce() -> Option<crate::memory_broker::ExportAdmission>,
    ) -> AttemptOutcome {
        let previous = self.ordinary.borrow_mut().take();
        let previous = previous.filter(|_| !needs_subject);
        let budget = needs_memory.then(|| previous.or_else(admit_memory));
        if matches!(budget, Some(None)) {
            // Publish outcomes of preflight skips even when the remaining jobs
            // stopped waiting for memory. Unstarted writes stay in the queue.
            let retry = self.registered.get();
            let candidates: Vec<_> = skipped.iter().map(|(target, _)| *target).collect();
            let registered = self.register(&candidates, admit_job);
            let mut results = publish_skips(skipped, &registered, plan_skip);
            if retry {
                // These targets were registered on the first attempt.
                results.extend(
                    writes
                        .iter()
                        .copied()
                        .map(|target| (target, Err("Export cancelled".into()))),
                );
            }
            return AttemptOutcome::Stopped(results);
        }
        let wanted = self.register(wanted, admit_job);
        on_began(&wanted);
        let results = publish_skips(skipped, &wanted, plan_skip);
        AttemptOutcome::Admitted(Box::new(AdmittedAttempt {
            wanted,
            results,
            budget: budget.flatten(),
        }))
    }

    /// Keeps an ordinary photo's memory grant across GPU retries; a Subject
    /// photo leaves its grant in `budget` for the duration of the attempt.
    fn keep_ordinary(
        &self,
        needs_subject: bool,
        budget: &mut Option<crate::memory_broker::ExportAdmission>,
    ) {
        if !needs_subject {
            *self.ordinary.borrow_mut() = budget.take();
        }
    }
}

fn publish_skips(
    skipped: Vec<(usize, Result<(), String>)>,
    registered: &[usize],
    mut plan_skip: impl FnMut(usize) -> Result<(), String>,
) -> Vec<(usize, Result<(), String>)> {
    skipped
        .into_iter()
        .filter(|(target, _)| registered.contains(target))
        .map(|(target, result)| (target, result.and_then(|()| plan_skip(target))))
        .collect()
}

fn needs_export_subject(adjustments: &Value) -> bool {
    use rawtonic_engine::ai_selections::{AutoSelection, undetected};
    undetected(adjustments)
        .iter()
        .any(|&(_, _, selection)| selection == AutoSelection::Subject)
}

/// Exports one photo with the recipes `wanted` (indices into `targets`):
/// the source is loaded once and developed once per kind of main file (with
/// or without its mask layers), the recipes of each kind render together
/// (one main pass, encoded per recipe), then each recipe sizes, sharpens
/// and writes its file. Returns each recipe's result.
#[allow(clippy::too_many_arguments)]
fn export_photo(
    app_handle: &tauri::AppHandle,
    context: &Arc<GpuContext>,
    settings: &crate::app_settings::AppSettings,
    targets: &[ExportTarget],
    wanted: &[usize],
    open_path: Option<&str>,
    pinned: Result<PinnedPhoto, String>,
    used_paths: &Mutex<UsedPaths>,
    planned: &PlannedFiles,
    name_turn: &NameTurn,
    cancellation_token: &AtomicBool,
    item: PhotoItem,
    admission: &PhotoAdmission<'_>,
) -> Vec<(usize, Result<(), String>)> {
    let admit_job = |i: usize| targets[i].tracking.as_ref().is_none_or(|t| t.admit());
    let fail_all = |error: String| {
        // Nothing to name: later photos need not wait for this one.
        name_turn.pass();
        admission
            .register(wanted, admit_job)
            .into_iter()
            .map(|target| (target, Err(error.clone())))
            .collect::<Vec<_>>()
    };
    if let Err(e) = ensure_export_not_cancelled(cancellation_token) {
        return fail_all(e);
    }
    let state = app_handle.state::<AppState>();
    let gpu = app_handle.state::<crate::state::gpu::GpuState>();
    let develop = app_handle.state::<DevelopSession>();
    let image_path_str = item.image_path_str;
    let (source_path, _) = parse_virtual_path(image_path_str);
    let source_path_str = source_path.to_string_lossy().to_string();
    let is_current_edit = is_open_edit(image_path_str, open_path);
    // Only what the export was submitted with (`pin_photos`): no recipe or
    // metadata is read from a library now.
    let mut pinned = match pinned {
        Ok(pinned) => pinned,
        Err(e) => return fail_all(e),
    };
    let is_raw = is_raw_file(&source_path_str);
    let original_path = std::path::Path::new(&source_path_str);
    // Which file the whole export reads, from its name's capture date to its
    // last output. Gone or unreadable, it fails the recipes that write; a
    // photo every recipe skips does not need it.
    let mut original = Original::begin(original_path).map(Arc::new);

    // What decides each recipe's file, for Replace if changed: the photo as
    // queued (its recipe, library metadata, corrected capture time and the
    // original's file), the preferences the render reads, the files it
    // reads besides the photo (a LUT, a watermark image) and the recipe's
    // settings, under the app's version. Not the EXIF cache: it is the
    // original's own EXIF (the file is in `sourceIdentity`), cached only
    // after a first decode, which would count as a change.
    let pinned_inputs = photo_inputs(&pinned, settings, original_path, is_raw);
    // Once per recipe, before it renders: the render reads these inputs
    // (the watermark file included) after this, and its record names them.
    let hash_inputs = |target: usize| target_inputs_hash(&pinned_inputs, &targets[target]);
    let inputs_of: Vec<std::cell::OnceCell<String>> =
        targets.iter().map(|_| std::cell::OnceCell::new()).collect();
    let inputs = |target: usize| {
        inputs_of[target]
            .get_or_init(|| hash_inputs(target))
            .as_str()
    };
    // The photo as its exports are recorded: its path and its original's
    // file, so another photo put at the same path is never taken for it.
    let photo_key = existing_files::photo_key(image_path_str, pinned.source_identity.as_deref());
    // A replacement is planned only with a key (`plan_target`).
    let photo = photo_key.as_deref().unwrap_or_default();
    // The libraries the app knows besides the one managing a folder: a file
    // any of them lists is a photo (or kept with one), never replaced. Read
    // when asked, not when the export began: a library opened during a long
    // render counts at the swap (besides those known when it began).
    let known_at_start = known_libraries(settings);
    let known_now = || {
        let mut known = known_at_start.clone();
        if app_handle
            .try_state::<crate::state::settings::SettingsStore>()
            .is_some()
        {
            known.extend(known_libraries(&crate::state::settings::current(
                app_handle,
            )));
        }
        known
    };
    let records = std::cell::OnceCell::new();
    let records = || {
        records
            .get_or_init(|| open_export_records(app_handle))
            .as_ref()
    };
    // Asked when a replacement is planned and again right before the swap.
    let is_original = |path: &Path| library_file(path, &known_now());
    let history = History {
        records: &records,
        is_original: &is_original,
    };
    // What Save As never replaces, even confirmed (checked again right
    // before the file is swapped in).
    let protected = |path: &Path| save_as_protected_in(path, original_path, &known_now());
    // A confirmed replace asks right before the swap: a cancelled export
    // replaces nothing.
    let cancelled = || cancellation_token.load(Ordering::SeqCst);
    // Named as before for every choice: the name may need the capture date
    // or facts (read from the original when the snapshot has none).
    let mut named = None;
    let mut read_named = || {
        named = Some((
            pinned.naming_date(original_path),
            wanted
                .iter()
                .any(|&t| targets[t].export_settings.naming_needs_capture())
                .then(|| naming_capture(original_path, pinned.metadata.as_ref())),
        ));
    };
    let read = match &original {
        Ok(original) => original.read(read_named),
        Err(_) => {
            read_named();
            Ok(())
        }
    };
    if let Err(error) = read {
        original = Err(error);
    }
    let original = original;
    let (file_date, capture) = named.unwrap_or_else(|| {
        // The original was gone before it was asked: only for a skip's name.
        (pinned.naming_date(original_path), None)
    });

    // Each recipe's file is named in the photo's turn, in batch order
    // (`NameTurns`), and recorded right before it is written; its folder is
    // created then too.
    let mask_layers =
        rawtonic_engine::image_processing::mask_definitions_from_json(&pinned.adjustments)
            .iter()
            .filter(|definition| definition.produces_bitmap())
            .take(crate::image_processing::MAX_MASKS)
            .count();
    // Read the previous attempt before item_began clears its display path.
    let partials: Vec<_> = targets
        .iter()
        .map(|target| {
            if target.export_settings.export_masks
                && let Some(tracking) = &target.tracking
            {
                tracking.partial_export(item.global_index)
            } else {
                Ok(None)
            }
        })
        .collect();
    let partial = |target: usize| {
        partials[target]
            .as_ref()
            .map(Option::as_ref)
            .map_err(Clone::clone)
    };
    let compute_plan = |target, reserve_name, own: &[std::path::PathBuf]| {
        if let Some(parts) = partial(target)? {
            // A confirmed file still unchanged since Save As means the
            // crash preceded its replacement. Apply the usual guards again.
            let before_replace = targets[target]
                .confirmed
                .as_ref()
                .is_some_and(|stamp| stamp.matches(&parts.output));
            if !before_replace {
                return resume_family(
                    parts,
                    &targets[target],
                    mask_layers,
                    used_paths,
                    reserve_name,
                    own,
                );
            }
        }
        let inputs = inputs(target);
        plan_output_path_with_reservation(
            &targets[target],
            &item,
            original_path,
            &file_date,
            capture.as_ref(),
            mask_layers,
            used_paths,
            photo,
            || inputs,
            &history,
            false,
            reserve_name,
            own,
        )
    };
    let plan_target = |target| planned.once(target, || compute_plan(target, true, &[]));
    let report_outcome = |target: usize, outcome: Outcome, path: &Path| {
        if let Some(tracking) = &targets[target].tracking {
            tracking.outcome(item.global_index, outcome, path);
        } else {
            log::debug!("Export outcome {}: {}", outcome.as_str(), path.display());
        }
    };
    let plan = |target: usize| {
        let plan = if planned.reserved_ahead_for(target) {
            planned.claim(
                target,
                used_paths,
                |own| compute_plan(target, true, own),
                |plan| output_family(&targets[target], mask_layers, plan.path()),
            )?
        } else {
            plan_target(target)?
        };
        if let Planned::Write { slot, .. } = &plan {
            create_export_folder(&targets[target], slot)?;
        }
        let planned = plan;
        let tracking = targets[target].tracking.as_ref();
        match &planned {
            Planned::Skip { path, outcome } => {
                report_outcome(target, *outcome, path);
                return Ok(None);
            }
            // The queue records the file only once it is replaced: a
            // restart before that must not take the old file for this
            // export's (`ExportQueue::recover`).
            Planned::Write {
                replace: Some(_), ..
            } => {
                if let Some(tracking) = tracking {
                    tracking.stage(item.global_index, Stage::Rendering, None);
                }
            }
            Planned::Write { path, .. } => {
                if let Some(tracking) = tracking {
                    tracking.started(item.global_index, path);
                }
            }
        }
        Ok(Some(planned.path().to_path_buf()))
    };
    // The previous export a recipe's file replaces, as planned.
    let replacing = |target: usize| match planned.get(target) {
        Some(Planned::Write { replace, .. }) => replace,
        _ => None,
    };
    // After every file of a recipe is written (its mask files too): the
    // main file recorded for a later Replace if changed, and how it ended
    // reported.
    let published = |target: usize, output_path: &Path, written: Option<Written>| {
        planned.published(target);
        let plan = planned.get(target);
        if let Some(Planned::Write { slot, .. }) = &plan
            && let (Some(records), Some(photo), Some(written)) =
                (records(), photo_key.as_deref(), written.as_ref())
            && let Err(e) =
                records.record_written(output_path, slot, photo, inputs(target), written)
        {
            log::warn!(
                "Export records: recording {} failed: {e}",
                output_path.display()
            );
        }
        let outcome = plan.map_or(Outcome::Written, |planned| planned.outcome());
        if outcome != Outcome::Written {
            report_outcome(target, outcome, output_path);
        }
    };
    // Recipes that skip their photo are decided before its source is
    // checked or decoded: a photo every recipe skips is not decoded (an
    // offline drive does not fail it). Only its name may read the
    // original's capture date or facts, as before.
    // In the photo's turn, before it waits for memory: names are given in
    // batch order whatever order the photos' workers get here in. Each
    // recipe is planned again right before its file (`PlannedFiles::claim`);
    // what a recipe that never gets to its file reserved is given back when
    // the photo ends (`NameTurn::release_unclaimed`).
    let (mut writes, skipped) = name_turn.in_turn(|| {
        let (mut writes, mut skipped) = (Vec::new(), Vec::new());
        for &target in wanted {
            if matches!(
                targets[target].export_settings.existing_files,
                ExistingFiles::KeepBoth | ExistingFiles::Ask
            ) {
                writes.push(target);
                continue;
            }
            // Look up existing-file policies without holding paths or creating
            // directories for a photo that might stop while waiting for memory.
            let inspected = match planned.get(target) {
                Some(previous) => Ok(previous),
                None => compute_plan(target, false, &[]),
            };
            match inspected {
                Ok(skip @ Planned::Skip { .. }) => {
                    let result = planned.once(target, || Ok(skip)).map(|_| ());
                    skipped.push((target, result));
                }
                Ok(Planned::Write { .. }) => writes.push(target),
                Err(e) => skipped.push((target, Err(e))),
            }
        }
        // A plan that fails here fails again when its recipe is written.
        for &target in &writes {
            if let Ok(Planned::Write { path, .. }) = plan_target(target) {
                planned.reserved_ahead(target, output_family(&targets[target], mask_layers, &path));
            }
        }
        (writes, skipped)
    });
    let check_identity = || {
        // A queued recipe belongs to this original, even if a sync tool has
        // published another file at the same path.
        if let Some(identity) = &pinned.source_identity
            && !crate::session_bridge::file_is(&source_path, identity)
        {
            return Err(crate::session_bridge::FILE_REPLACED.to_string());
        }
        Ok(())
    };
    let recipe = || {
        if let Some(error) = missing_source(&source_path) {
            return Err(error);
        }
        require_local_tiff(&source_path)?;
        let original = original.as_ref().map_err(Clone::clone)?;
        check_identity()?;
        if let Some(error) = &pinned.edits_unread {
            return Err(error.clone());
        }
        let mut adjustments = std::mem::take(&mut pinned.adjustments);
        let normalized = original.read(|| {
            rawtonic_export::normalize::normalize(
                &mut adjustments,
                &rawtonic_export::normalize::RecipeSource::file(&source_path),
                rawtonic_export::normalize::Bitmaps::Queued(&develop.patch_cache),
                rawtonic_export::normalize::Defaults::Render,
            )
        })?;
        let versions = normalized.file_versions();
        normalized.lens?;
        Ok((adjustments, versions))
    };
    let is_cube = |target: usize| targets[target].output_format.to_lowercase() == "cube";
    let recipe = (!writes.is_empty()).then(recipe);
    let needs_subject = recipe.as_ref().is_some_and(|recipe| {
        recipe.as_ref().is_ok_and(|(adjustments, _)| {
            writes.iter().any(|&target| !is_cube(target)) && needs_export_subject(adjustments)
        })
    });
    let subject_request = || {
        crate::ai_commands::export_subject_request(
            app_handle,
            admission
                .memory
                .pixels
                .unwrap_or(crate::memory_broker::EXPORT_UNKNOWN_PIXELS),
        )
    };
    let mut trackings = Vec::new();
    let AdmittedAttempt {
        wanted,
        mut results,
        mut budget,
    } = match admission.admit_attempt(
        wanted,
        &writes,
        skipped,
        recipe.as_ref().is_some_and(Result::is_ok),
        needs_subject,
        admit_job,
        |wanted| {
            trackings = wanted
                .iter()
                .filter_map(|&target| targets[target].tracking.clone())
                .collect();
            for tracking in &trackings {
                tracking.began(item.global_index);
            }
        },
        |target| plan(target).map(|_| ()),
        || {
            crate::memory_broker::admit_export_photo(
                admission.run,
                admission.memory,
                admission.denoise,
                needs_subject.then_some(&subject_request as &dyn Fn() -> _),
                || {
                    cancelled()
                        || (!admission.registered.get()
                            && !writes.iter().any(|&target| {
                                targets[target]
                                    .tracking
                                    .as_ref()
                                    .is_none_or(|t| t.goes_on())
                            }))
                },
            )
        },
    ) {
        AttemptOutcome::Admitted(admitted) => *admitted,
        AttemptOutcome::Stopped(results) => return results,
    };
    writes.retain(|target| wanted.contains(target));
    if writes.is_empty() {
        return results;
    }
    let (mut js_adjustments, versions) = match recipe.expect("prepared for writes") {
        Ok(recipe) => recipe,
        Err(error) => {
            results.extend(
                writes
                    .into_iter()
                    .map(|target| (target, Err(error.clone()))),
            );
            return results;
        }
    };
    let first_run_counted = budget
        .as_ref()
        .expect("admitted for writes")
        .first_run_counted();
    admission.keep_ordinary(needs_subject, &mut budget);
    let original = match check_identity().and(original) {
        Ok(original) => original,
        Err(error) => {
            results.extend(
                writes
                    .into_iter()
                    .map(|target| (target, Err(error.clone()))),
            );
            return results;
        }
    };
    let wanted = writes;
    results.extend(export_in_turn(
        wanted.iter().copied().filter(|&t| is_cube(t)),
        plan,
        |target, output_path| {
            let cube_bytes = original.read(|| {
                export_adjustments_as_lut(
                    &js_adjustments,
                    &source_path_str,
                    context,
                    &develop,
                    app_handle,
                    cancellation_token,
                    crate::image_processing::resolve_tonemapper_override(settings, false),
                )
            })??;
            ensure_export_not_cancelled(cancellation_token)?;
            let previous = replacing(target);
            let written = publish_with(
                previous.as_ref(),
                photo,
                history.is_original,
                &protected,
                &cancelled,
            )
            .write_of(output_path, Some(&original), |file| {
                std::io::Write::write_all(file, &cube_bytes)
            })?;
            published(target, output_path, Some(written));
            Ok(())
        },
    ));
    let images: Vec<usize> = wanted.iter().copied().filter(|&t| !is_cube(t)).collect();
    if images.is_empty() {
        return results;
    }

    let source = (|| {
        ensure_export_not_cancelled(cancellation_token)?;
        original.check()?;
        // An offline RAW is shown from its preview proxy; exports
        // are made from the RAW only, never from preview data.
        // (A cloud file not downloaded yet is read, which
        // downloads it.)
        if is_raw && !crate::preview_proxy::source_readable(&source_path) {
            return Err(format!(
                "{} is offline: exporting needs the RAW file",
                source_path_str
            ));
        }
        // A queued export may outlive an editor image switch. Reuse
        // only the pristine pixels of this export's actual source
        // (not an offline photograph's 1:1 preview proxy).
        let offline_source = state
            .source
            .offline_source
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let cached_source = if is_current_edit {
            state
                .source
                .original_image
                .lock()
                .unwrap()
                .as_ref()
                .filter(|loaded| parse_virtual_path(&loaded.path).0 == source_path)
                .filter(|loaded| offline_source.as_deref() != Some(loaded.path.as_str()))
                // A RAW without measures may be a camera JPEG. Decode
                // it here to tell it from a successful Apple RAW decode.
                .filter(|loaded| !is_raw || loaded.measures.is_some())
                // Developed for the decode variant and the AI Denoise
                // exported: the open photograph's may have changed since
                // this export was queued.
                .filter(|loaded| {
                    reusable_for_export(loaded, &js_adjustments, &source_path_str, settings)
                })
                .map(|loaded| (Arc::clone(&loaded.image), loaded.measures))
        } else {
            None
        };
        #[cfg(feature = "performance-profiling")]
        let source_stage = crate::performance::PerformanceStage::new("export_load_source");
        let (pristine_source, measures) = if let Some(source) = cached_source {
            source
        } else {
            // AI Denoise takes up to a minute per photo without a
            // GPU; the Export button says what it waits for.
            if is_raw
                && rawtonic_engine::image_loader::ai_denoise_settings(&js_adjustments).is_some()
            {
                let _ = app_handle.emit("export-denoising", image_path_str);
            }
            let (image, measures) = original.read(|| {
                load_export_base_image(
                    &app_handle.state::<AiState>(),
                    &source_path_str,
                    is_raw,
                    &js_adjustments,
                    settings,
                    (!trackings.is_empty()).then(|| {
                        crate::export_queue::denoise_progress(trackings.clone(), item.global_index)
                    }),
                    if admission.memory.ai_denoise == crate::memory_broker::ExportDenoise::FullCuda
                    {
                        DenoiseAdmission::FullCuda
                    } else {
                        DenoiseAdmission::Standard { first_run_counted }
                    },
                )
            })??;
            (Arc::new(image), measures)
        };
        #[cfg(feature = "performance-profiling")]
        drop(source_stage);
        Ok((pristine_source, measures))
    })();
    // AI selections the photo holds without their bitmap (it was never
    // opened: an import, a preset, pasted settings) are computed as the
    // editor computes them when it opens, and kept in its recipe.
    let source = source.and_then(|(pristine_source, measures)| {
        ensure_export_not_cancelled(cancellation_token)?;
        let subject = budget
            .as_mut()
            .and_then(crate::memory_broker::ExportAdmission::take_subject);
        let detected = rawtonic_engine::ai_selections::detect_missing(
            &mut js_adjustments,
            &pristine_source,
            is_raw,
            Some(&crate::ai_commands::ExportSelections {
                app_handle,
                subject: subject.as_ref(),
            }),
            &mut || {
                for tracking in &trackings {
                    tracking.stage(
                        item.global_index,
                        crate::export_queue::Stage::Selecting,
                        None,
                    );
                }
                let _ = app_handle.emit("export-selecting", image_path_str);
            },
        );
        drop(subject);
        let detected = detected.map_err(|e| format!("{source_path_str}: not exported, {e}"))?;
        ensure_export_not_cancelled(cancellation_token)?;
        // Only into a recipe still developed with the AI Denoise the
        // selections were computed on (one pasted onto it while this export
        // waited detects again on its own decode).
        if !is_current_edit
            && let Err(e) =
                keep_export_detected_selections(image_path_str, &detected, &js_adjustments)
        {
            // The export stands; its next export computes them again.
            log::warn!("Export: keeping the AI selections of {image_path_str} failed: {e}");
        }
        let source =
            prepare_export_source(&source_path_str, pristine_source, measures, &js_adjustments)?
                .in_library(crate::photo_library::library_of_str(&source_path_str))
                .of_original(Arc::clone(&original));
        ensure_export_not_cancelled(cancellation_token)?;
        Ok(source)
    });
    // The processor the render takes: made here as the run's prewarm makes
    // it, with its memory, when this photo comes first.
    let source = source.and_then(|source| {
        rawtonic_gpu::gpu_processing::asked_for(true, || {
            make_export_processor(
                &gpu.export_processor,
                context,
                ProcessorMaker::Photo,
                || cancellation_token.load(Ordering::SeqCst),
            );
        });
        ensure_export_not_cancelled(cancellation_token)?;
        Ok(source)
    });
    let source = match source {
        Ok(source) => source,
        Err(e) => {
            results.extend(images.into_iter().map(|target| (target, Err(e.clone()))));
            return results;
        }
    };

    // The preferences of the run's snapshot (`settings`), which its records
    // name too, not ones changed while it runs.
    let tonemapper_override =
        |is_raw| crate::image_processing::resolve_tonemapper_override(settings, is_raw);
    let load_lut = |path: &str| {
        get_or_load_lut(&app_handle.state::<crate::state::luts::LutState>(), path).ok()
    };
    let env = RenderEnv {
        context,
        processor: &gpu.export_processor,
        image_cache: &develop.gpu_image_cache,
        tonemapper_override: &tonemapper_override,
        load_lut: &load_lut,
        render_inputs: None,
    };
    let enlarger = crate::super_resolution::ExportEnlarger { app_handle };
    // Loaded only when a recipe of this photo asks for a manifest.
    let provenance = targets
        .iter()
        .any(|target| target.export_settings.provenance.is_some())
        .then(|| crate::provenance::identity_for_export(app_handle))
        .flatten();
    // The develop of each kind of main file the recipes want: with its
    // mask layers, or without them when they go to separate files.
    let with_mask_files = |target: usize| targets[target].export_settings.export_masks;
    let mut prepared: [Option<Result<PreparedExport, String>>; 2] = [None, None];
    // Only separate mask files need source pixels after rendering; else the
    // last develop takes the source, so it is freed once on the GPU.
    let wants_mask_source = images.iter().any(|&target| with_mask_files(target));
    let first_of_kind = |index: usize| {
        images
            .iter()
            .position(|&other| with_mask_files(other) == with_mask_files(images[index]))
            == Some(index)
    };
    let last_develop = (0..images.len()).rev().find(|&index| first_of_kind(index));
    let mut source = Some(source);
    for (index, &target) in images.iter().enumerate() {
        let masks = with_mask_files(target);
        if prepared[masks as usize].is_none() {
            #[cfg(feature = "performance-profiling")]
            let _stage = crate::performance::PerformanceStage::new("export_prepare");
            let this_source = if !wants_mask_source && Some(index) == last_develop {
                source.take()
            } else {
                source.clone()
            }
            .expect("the source until the last develop");
            prepared[masks as usize] = Some(prepare_export_render(
                &source_path_str,
                this_source,
                &main_export_adjustments(&js_adjustments, &targets[target].export_settings),
                &versions,
                &env,
                is_raw,
            ));
        }
    }
    // Recipes of one develop render together: one main pass, encoded for
    // each recipe's colour space and precision (notes: parity-gaps/G43).
    // A file the user named takes its precision from its own extension,
    // known only once it is planned: it renders on its own. Groups are
    // consecutive in the order the recipes are saved and render right
    // before their first recipe is saved: a photo keeps at most one group
    // (`render_groups`, `GroupRenders`).
    let alone = |target: usize| targets[target].is_explicit_file_path && item.total_paths == 1;
    let together =
        |a: usize, b: usize| with_mask_files(a) == with_mask_files(b) && !alone(a) && !alone(b);
    let precision = |target: usize| {
        render_output_precision(
            &targets[target].output_format,
            &targets[target].export_settings,
        )
    };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for run in images.chunk_by(|&a, &b| together(a, b)) {
        let Some(Ok(prepared)) = &prepared[with_mask_files(run[0]) as usize] else {
            continue;
        };
        if alone(run[0]) {
            continue;
        }
        let precisions: Vec<_> = run.iter().map(|&target| precision(target)).collect();
        groups.extend(
            render_groups(prepared.size(), &precisions)
                .into_iter()
                .filter(|group| group.len() > 1)
                .map(|group| run[group].to_vec()),
        );
    }
    let mut images = images;
    render_groups_for_streaming_tiffs(targets, &mut images, &mut groups, |target| {
        matches!(
            &prepared[with_mask_files(target) as usize],
            Some(Ok(prepared))
                if render_is_file(&targets[target].export_settings, prepared.size())
        )
    });
    let mut rendered = GroupRenders::new(groups);
    let mask_source = source.filter(|_| wants_mask_source);

    let exif_sidecar = || pinned.exif(original_path);
    let catalog = || pinned.metadata.clone();
    results.extend(export_in_turn(images, plan, |target, output_path| {
        let export_settings = &targets[target].export_settings;
        let previous = replacing(target);
        let current = planned
            .get(target)
            .expect("output planned before publication");
        let note = |file: &Path, digest: &str| {
            if export_settings.export_masks
                && let Some(tracking) = &targets[target].tracking
                && let Planned::Write { slot, .. } = &current
            {
                tracking.note_part(
                    item.global_index,
                    output_path,
                    slot,
                    current.outcome(),
                    file,
                    digest,
                )?;
            }
            Ok(())
        };
        let parts = ExportParts {
            previous: if previous.is_none() {
                partial(target)?
            } else {
                None
            },
            note: &note,
        };
        if export_settings.export_masks
            && let Some(tracking) = &targets[target].tracking
            && let Planned::Write { slot, .. } = &current
        {
            let approved = match &previous {
                Some(Replacing::Previous(record)) => Some(record),
                _ => None, // Save As stores its confirmation in the request.
            };
            tracking.plan_family(
                item.global_index,
                &output_family(&targets[target], mask_layers, output_path),
                slot,
                current.outcome(),
                approved,
            )?;
        }
        let written = Mutex::new(parts.published(output_path)?);
        let write_export =
            |path: &Path,
             _extension: &str,
             encoded: rawtonic_export::export_processing::EncodedExport| {
                let miss = encoded.size_limit_miss();
                let file = publish_with(
                    previous.as_ref(),
                    photo,
                    history.is_original,
                    &protected,
                    &cancelled,
                )
                .write_export_noting(path, encoded, |file| note(path, &file.sha256))?;
                *lock_recover(&written) = Some(file);
                if let Some(miss) = miss {
                    let notice = miss.for_file(path);
                    match &targets[target].tracking {
                        Some(tracking) => tracking.size_limit_miss(item.global_index, notice),
                        None => log::warn!("{}", notice.describe()),
                    }
                }
                Ok(())
            };
        {
            let prepared = prepared[export_settings.export_masks as usize]
                .as_ref()
                .expect("prepared for every wanted recipe")
                .as_ref()
                .map_err(Clone::clone)?;
            ensure_export_not_cancelled(cancellation_token)?;
            #[cfg(feature = "qa-control")]
            crate::qa_crash::gpu_out_of_memory()?;
            // For the files' times once they are published: read before, so
            // an original gone by then changes nothing any more.
            let captured = export_settings
                .preserve_timestamps
                .then(|| original.read(|| pinned.capture_date(original_path)))
                .transpose()?;
            let already_published = lock_recover(&written).is_some();
            finish_main_file(output_path, already_published, captured, || {
                let output = ExportOutput {
                    path: output_path,
                    format: targets[target].output_format.as_str(),
                    exif_sidecar: &exif_sidecar,
                    catalog: &catalog,
                    write: &write_export,
                    enlarger: Some(&enlarger),
                    provenance: provenance.as_deref(),
                    source_generated: pinned.generated_source,
                    original: Some(&original),
                };
                let cancelled = || ensure_export_not_cancelled(cancellation_token);
                // A group renders at the first of its recipes still to be
                // saved (earlier ones may have been skipped), whose file is
                // then written while it renders when that file is a TIFF of the
                // render unchanged (`save_group_rendering`).
                let render = rendered.take(target, |group| {
                    let outputs: Vec<_> = group
                        .iter()
                        .map(|&target| {
                            (
                                precision(target),
                                targets[target].export_settings.color_space,
                            )
                        })
                        .collect();
                    #[cfg(feature = "performance-profiling")]
                    let _stage = crate::performance::PerformanceStage::new("export_render");
                    let own = group
                        .iter()
                        .position(|&member| member == target)
                        .unwrap_or(group.len());
                    save_group_rendering(
                        &source_path_str,
                        prepared,
                        &js_adjustments,
                        export_settings,
                        &env,
                        &output,
                        &cancelled,
                        "process_image_for_export",
                        &outputs,
                        own,
                    )
                });
                match render {
                    Some(processed) => match processed? {
                        GroupRender::Saved => {}
                        GroupRender::Failed(e) => return Err(e),
                        GroupRender::Image(processed) => save_rendered_export(
                            processed,
                            &source_path_str,
                            &js_adjustments,
                            export_settings,
                            &output,
                            &cancelled,
                        )?,
                    },
                    None => render_prepared_and_save(
                        &source_path_str,
                        prepared,
                        &js_adjustments,
                        export_settings,
                        &env,
                        &output,
                        &cancelled,
                    )?,
                }

                Ok(())
            })?;
            // Finish the family even if cancellation arrived during publication.
            let finish_photo = AtomicBool::new(false);
            if export_settings.export_masks
                && let Some(source) = mask_source.as_ref()
            {
                if let Some(tracking) = &targets[target].tracking {
                    tracking.stage(item.global_index, Stage::Masks, None);
                }
                export_masks_for_image(
                    source.base(),
                    &source.pristine,
                    &source.render_recipe(&js_adjustments),
                    export_settings,
                    output_path,
                    &source_path_str,
                    context,
                    &develop,
                    is_raw,
                    &app_handle.state::<crate::state::gpu::GpuState>(),
                    crate::image_processing::resolve_tonemapper_override(settings, is_raw),
                    js_adjustments[effects::LUT_PATH.into_name()]
                        .as_str()
                        .and_then(|path| {
                            get_or_load_lut(
                                &app_handle.state::<crate::state::luts::LutState>(),
                                path,
                            )
                            .ok()
                        }),
                    Some(&crate::super_resolution::ExportEnlarger { app_handle }),
                    &pinned,
                    &original,
                    captured,
                    &finish_photo,
                    &parts,
                    &|notice| match &targets[target].tracking {
                        Some(tracking) => tracking.size_limit_miss(item.global_index, notice),
                        None => log::warn!("{}", notice.describe()),
                    },
                )?;
            }
            // Recorded only now: a mask file that failed leaves no record,
            // so a retry never takes the photo for unchanged.
            published(target, output_path, lock_recover(&written).take());
            Ok(())
        }
    }));
    results
}

/// The installed font families for text watermarks.
#[tauri::command]
pub async fn list_font_families() -> Vec<String> {
    tauri::async_runtime::spawn_blocking(rawtonic_export::text_watermark::font_families)
        .await
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn export_images(
    paths: Vec<String>,
    output_folder_or_file: String,
    is_explicit_file_path: bool,
    base_origin_folders: Vec<String>,
    export_settings: ExportSettings,
    output_format: String,
    current_edit_path: Option<String>,
    current_edit_adjustments: Option<Value>,
    library: crate::export_queue::SubmittedFrom,
    app_handle: tauri::AppHandle,
) -> Result<String, String> {
    if paths.is_empty() {
        return Err("Nothing to export.".to_string());
    }
    // Queued behind a running export; persisted so it survives a restart.
    crate::export_queue::enqueue(
        &app_handle,
        crate::export_queue::ExportRequest {
            paths,
            display_label: None,
            output_folder_or_file,
            is_explicit_file_path,
            replace_confirmed: false,
            confirmed_file: None,
            panel_stamp: None,
            base_origin_folders,
            export_settings,
            output_format,
            current_edit_path,
            current_edit_adjustments,
            library,
            pinned: None,
            edit_with: None,
            edit_target: None,
            proof_sheet: None,
        },
    )
    .await
}

/// What a recipe's name and subfolder templates give `path` (the first of
/// `total` photos): the Export dialog's live example and a single photo's
/// file name. The photo is read as its export reads it (`pin_photos`
/// through `library`): its corrected capture date and the library's
/// rating, label, title, creator and copyright.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportNamePreview {
    /// The subfolder below the destination ("" for none), `/`-separated.
    pub folder: String,
    pub name: String,
}

#[tauri::command]
pub async fn export_naming_preview(
    path: String,
    export_settings: ExportSettings,
    output_format: String,
    total: usize,
    library: crate::export_queue::SubmittedFrom,
) -> Result<ExportNamePreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (source, _) = parse_virtual_path(&path);
        require_local_tiff(&source)?;
        let pinned =
            pin_photos(std::slice::from_ref(&path), None, None, library.directory())?.remove(0);
        let date = pinned.naming_date(&source);
        let capture = export_settings
            .naming_needs_capture()
            .then(|| naming_capture(&source, pinned.metadata.as_ref()));
        let (sequence, last) = export_settings.filename_counter(0, total.max(1));
        let naming = export_settings.naming_context(
            &source,
            sequence,
            last,
            &date,
            &output_format,
            capture.as_ref(),
        );
        let stem = rawtonic_export::sidecars::export_stem(
            &export_settings.naming_template(),
            &naming,
            1,
            None,
        )?;
        let folder = match export_settings.subfolder.as_deref() {
            Some(sub) => rawtonic_naming::render_folder(sub.trim(), &naming)
                .map_err(|e| e.to_string())?
                .iter()
                .map(|part| part.to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
            None => String::new(),
        };
        Ok(ExportNamePreview {
            folder,
            name: format!("{stem}.{output_format}"),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The exports of a photo set's ticked recipes, queued together so they run
/// as one: each photo is developed once for all of them.
#[tauri::command]
pub async fn export_images_batch(
    mut requests: Vec<crate::export_queue::ExportRequest>,
    app_handle: tauri::AppHandle,
) -> Result<Vec<String>, String> {
    if requests.iter().any(|request| request.paths.is_empty()) || requests.is_empty() {
        return Err("Nothing to export.".to_string());
    }
    for request in &mut requests {
        // Pinned here, from the library, never as the interface says.
        request.pinned = None;
    }
    let settings = crate::state::settings::current(&app_handle);
    let requests = tauri::async_runtime::spawn_blocking(move || {
        let known = known_libraries(&settings);
        let is_original = |path: &Path| library_file(path, &known);
        for request in &mut requests {
            confirm_replace(request, &is_original)?;
        }
        Ok::<_, String>(requests)
    })
    .await
    .map_err(|e| e.to_string())??;
    crate::export_queue::enqueue_all(&app_handle, requests).await
}

/// Save As: the file the save panel named, stamped the moment the panel
/// returned (`ExportRequest::panel_stamp`), when the system's panel had
/// asked whether to replace it. None for a free name or anything else; an
/// opaque token the interface hands back with the export.
#[tauri::command]
pub async fn save_as_target_stamp(path: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || stamp_save_target(path))
        .await
        .ok()
        .flatten()
}

pub(crate) fn stamp_save_target(path: String) -> Option<String> {
    let confirmed = rawtonic_fs::ConfirmedFile::read(Path::new(&path)).ok()?;
    serde_json::to_string(&confirmed).ok()
}

/// Save As: confirms replacing the file the user confirmed in the system's
/// save panel (`ExportRequest::confirmed_file`) only while it is still the
/// file stamped when the panel returned (`panel_stamp`), so the export
/// replaces only that file. A name that was free then confirms nothing, nor
/// a file changed or put there since (a sync client's): the recipe's "If a
/// file exists" decides for it. The photo, its sidecar, a camera RAW or a
/// library's photo is refused with a message before anything is queued.
/// Any other request confirms nothing.
pub(crate) fn confirm_replace(
    request: &mut crate::export_queue::ExportRequest,
    is_original: &dyn Fn(&Path) -> bool,
) -> Result<(), String> {
    request.confirmed_file = None;
    let panel_stamp = request.panel_stamp.take();
    if !(request.replace_confirmed && request.is_explicit_file_path && request.paths.len() == 1) {
        return Ok(());
    }
    let path = Path::new(&request.output_folder_or_file);
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        _ => {}
    }
    let (source, _) = parse_virtual_path(&request.paths[0]);
    if save_as_protected(path, &source, is_original) {
        return Err(format!(
            "{} is a photo or one of its files; Save As does not replace it",
            path.display()
        ));
    }
    request.confirmed_file = panel_stamp
        .and_then(|token| serde_json::from_str::<rawtonic_fs::ConfirmedFile>(&token).ok())
        .filter(|then| then.matches(path));
    Ok(())
}

/// Fails before any render when exports could not be written to `folder`
/// (permissions or a read-only volume such as an AppImage mount).
pub(crate) fn ensure_writable_folder(folder: &std::path::Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        let folder = if folder.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            folder
        };
        let path = rawtonic_fs::c_path(folder)
            .map_err(|_| format!("Invalid output folder: {}", folder.display()))?;
        // access() also reports a read-only file system (EROFS).
        if unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
            return Err(format!(
                "Output folder {} is not writable: {}",
                folder.display(),
                std::io::Error::last_os_error()
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
}

pub async fn run_headless_export(
    session: crate::launch_request::HeadlessExportSession,
    app_handle: tauri::AppHandle,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let _activity = crate::photo_activity::PhotoActivity::export();
    rawtonic_runtime::cli_println!("Starting headless export...");

    let source_path = std::path::Path::new(&session.source);
    if !source_path.exists() {
        return Err(format!("Source path does not exist: {}", session.source));
    }

    let mut paths = Vec::new();
    if source_path.is_dir() {
        let images = crate::file_management::list_images_recursive(
            session.source.clone(),
            app_handle.clone(),
        )?;
        paths = images.into_iter().map(|img| img.path).collect();
    } else {
        paths.push(session.source.clone());
    }

    if paths.is_empty() {
        return Err("No supported images found at the source path.".to_string());
    }

    let output_path = std::path::Path::new(&session.output);
    // Recipes write into the output folder (their subfolders).
    let is_explicit_file_path = session.recipes.is_none()
        && paths.len() == 1
        && output_path.extension().is_some()
        && !output_path.is_dir();

    let output_folder = if is_explicit_file_path {
        let parent = output_path.parent().unwrap_or(std::path::Path::new(""));
        prepare_export_directory(parent, true)?;
        parent
    } else {
        prepare_export_directory(output_path, true)?;
        output_path
    };
    // Recipes choose their own folders (subfolders, the originals' folder);
    // without them the output folder is where every file goes.
    if session.recipes.is_none() {
        ensure_writable_folder(output_folder)?;
    }

    rawtonic_runtime::cli_println!("Found {} images to export. Processing...", paths.len());

    let mut custom_adjustments = None;
    if let Some(adj_path) = &session.adjustments_override {
        let content = std::fs::read_to_string(adj_path)
            .map_err(|e| format!("Failed to read adjustments file: {}", e))?;
        let json: serde_json::Value = serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse adjustments JSON: {}", e))?;
        custom_adjustments = Some(json);
        rawtonic_runtime::cli_println!(
            "Loaded custom adjustments to override sidecars from: {}",
            adj_path
        );
    }

    let (tx, rx) = tokio::sync::oneshot::channel();

    // Each photo is read when it is exported, through the library open now.
    let library = crate::session_bridge::active_library_directory();
    let read = {
        let paths = paths.clone();
        Arc::new(move |index: usize| {
            let mut photo =
                pin_photos(&paths[index..=index], None, None, library.as_deref())?.remove(0);
            if let Some(adjustments) = &custom_adjustments {
                photo.adjustments = adjustments.clone();
                photo.edits_unread = None;
            }
            Ok(photo)
        })
    };
    let denoise_models = {
        let (read, count, paths) = (Arc::clone(&read), paths.len(), paths.clone());
        tauri::async_runtime::spawn_blocking(move || {
            denoise_models(
                (0..count).filter_map(|i| read(i).ok().map(|p| (p.adjustments, &paths[i]))),
            )
        })
        .await
        .map_err(|e| e.to_string())?
    };
    let photos = ExportPhotos {
        open_path: None,
        denoise_models,
        read,
    };

    let targets = headless_targets(&session, is_explicit_file_path)?;

    export_images_impl(
        paths,
        targets,
        photos,
        app_handle.clone(),
        Some(tx),
        session.max_jobs,
    )
    .await?;

    match rx.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(errors)) => Err(format!("Export completed with {} errors.", errors)),
        Err(_) => Err("Export task panicked or was cancelled.".to_string()),
    }
}

fn headless_targets(
    session: &crate::launch_request::HeadlessExportSession,
    is_explicit_file_path: bool,
) -> Result<Vec<ExportTarget>, String> {
    let export_settings = ExportSettings {
        jpeg_quality: session.quality,
        tiff_bit_depth: session.tiff_bit_depth,
        resize: None,
        border: None,
        pad: None,
        keep_metadata: session.keep_metadata,
        color_space: session.color_space,
        preserve_timestamps: true,
        strip_gps: false,
        keep_creator_contact: session.keep_creator_contact,
        filename_template: None,
        name_template: None,
        job_name: None,
        recipe_name: None,
        sequence_start: None,
        watermark: None,
        export_masks: false,
        preserve_folders: true,
        destination_type: None,
        subfolder: None,
        output_sharpening: None,
        super_resolution: session.super_resolution.is_some(),
        super_resolution_quality: session.super_resolution.unwrap_or_default(),
        provenance: None,
        existing_files: session.existing_files,
        max_file_kb: None,
    };

    let recipes = match &session.recipes {
        Some(file) => headless_recipes(file)?,
        None => vec![HeadlessRecipe {
            format: session.format.clone(),
            settings: export_settings,
        }],
    };
    Ok(recipes
        .into_iter()
        .map(|recipe| ExportTarget {
            output_folder_or_file: session.output.clone(),
            is_explicit_file_path,
            confirmed: None,
            base_origin_folders: vec![session.source.clone()],
            export_settings: recipe.settings,
            output_format: recipe.format,
            tracking: None,
        })
        .collect())
}

/// A recipe of a headless export with `--recipes`: the format and the
/// settings an export recipe saves (sizes, metadata, subfolder, …).
#[derive(serde::Deserialize)]
struct HeadlessRecipe {
    format: String,
    settings: ExportSettings,
}

/// The recipes of a `--recipes` file: a JSON array of `{format, settings}`.
fn headless_recipes(file: &str) -> Result<Vec<HeadlessRecipe>, String> {
    let content =
        std::fs::read_to_string(file).map_err(|e| format!("Failed to read recipes file: {}", e))?;
    let recipes: Vec<HeadlessRecipe> = serde_json::from_str(&content)
        .map_err(|e| format!("Failed to parse recipes file: {}", e))?;
    if recipes.is_empty() {
        return Err("The recipes file lists no recipe.".to_string());
    }
    Ok(recipes)
}

#[tauri::command]
pub fn cancel_export(app_handle: tauri::AppHandle) -> Result<(), String> {
    // The queue waits after a cancel until the next export or resume.
    crate::export_queue::hold(&app_handle.state::<ExportState>());
    cancel_running_export(&app_handle)
}

/// Stops the running export at the next checkpoint (the queue goes on).
pub(crate) fn cancel_running_export(app_handle: &tauri::AppHandle) -> Result<(), String> {
    let exports = app_handle.state::<ExportState>();
    match request_export_cancellation(&exports.task_token, || {
        let _ = app_handle.emit("export-cancelling", ());
    }) {
        ExportCancellationRequest::Requested => {
            log::info!("Export cancellation requested; workers will stop at the next checkpoint");
        }
        ExportCancellationRequest::AlreadyRequested => {
            log::info!("Export cancellation was already requested");
        }
        ExportCancellationRequest::NoActiveTask => {
            return Err("No export task is currently running.".to_string());
        }
    }
    Ok(())
}

/// The precision a size estimate renders at: always 8 bits. TIFF is written
/// uncompressed (`encode_image_to_bytes`), so a 16-bit TIFF's size does not
/// depend on its pixel values and an 8-bit render encoded at 16 bits has
/// the same byte count; every other format writes 8 bits.
const ESTIMATE_PRECISION: rawtonic_gpu::gpu_processing::RenderOutputPrecision =
    rawtonic_gpu::gpu_processing::RenderOutputPrecision::EightBit;

/// Renders the estimate on a blocking worker, not an async runtime thread.
#[tauri::command]
pub async fn estimate_export_sizes(
    paths: Vec<String>,
    export_settings: ExportSettings,
    output_format: String,
    current_edit_path: Option<String>,
    current_edit_adjustments: Option<Value>,
    app_handle: tauri::AppHandle,
) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let app = app_handle.clone();
        estimate_sizes(
            paths,
            export_settings,
            output_format,
            current_edit_path,
            current_edit_adjustments,
            app.state::<AppState>(),
            app_handle,
        )
    })
    .await
    .map_err(|e| format!("Export size estimate failed: {e}"))?
}

fn estimate_sizes(
    paths: Vec<String>,
    export_settings: ExportSettings,
    output_format: String,
    current_edit_path: Option<String>,
    current_edit_adjustments: Option<Value>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<usize, String> {
    let develop = tauri::Manager::state::<DevelopSession>(&app_handle);
    if output_format.to_lowercase() == "cube" {
        return Ok(1_050_000 * paths.len());
    }

    if paths.is_empty() {
        return Ok(0);
    }

    let first_path = &paths[0];
    let (source_path, sidecar_path) = parse_virtual_path(first_path);
    require_local_tiff(&source_path)?;
    let source_path_str = source_path.to_string_lossy().to_string();

    let gpu = app_handle.state::<crate::state::gpu::GpuState>();

    let context = get_or_init_gpu_context(&gpu, &app_handle)?;
    let is_current_edit = is_open_edit(first_path, current_edit_path.as_deref());
    let is_raw = is_raw_file(&source_path_str);
    let settings = crate::state::settings::current(&app_handle);

    let single_image_extrapolated_size: usize = if is_current_edit
        && current_edit_adjustments.is_some()
    {
        let loaded_image = state
            .source
            .original_image
            .lock()
            .unwrap()
            .clone()
            .ok_or("No original image loaded")?;
        let mut adjustments_clone = current_edit_adjustments.clone().unwrap();
        normalize_editor_recipe(&develop, &mut adjustments_clone);

        let new_transform_hash = calculate_transform_hash(&adjustments_clone);
        let cached_preview_lock = develop.cached_preview.lock().unwrap();
        let preview_dim = settings.editor_preview_resolution.unwrap_or(1920);

        let (preview_image, scale, unscaled_crop_offset) = if let Some(cached) =
            &*cached_preview_lock
        {
            if cached.source.ptr_eq(&Arc::downgrade(&loaded_image.image))
                && cached.transform_hash == new_transform_hash
                && cached.preview_dim == preview_dim
            {
                let img = Arc::clone(&cached.image);
                let s = cached.scale;
                let offset = cached.unscaled_crop_offset;
                drop(cached_preview_lock);
                let owned_img = Arc::try_unwrap(img).unwrap_or_else(|arc| (*arc).clone());
                (owned_img, s, offset)
            } else {
                drop(cached_preview_lock);
                generate_transformed_preview(
                    &develop,
                    &loaded_image,
                    &adjustments_clone,
                    preview_dim,
                )?
            }
        } else {
            drop(cached_preview_lock);
            generate_transformed_preview(&develop, &loaded_image, &adjustments_clone, preview_dim)?
        };

        let (img_w, img_h) = preview_image.dimensions();
        let mask_definitions: Vec<MaskDefinition> = adjustments_clone
            .get(masks::MASKS.name())
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();

        let scaled_crop_offset = (
            unscaled_crop_offset.0 * scale,
            unscaled_crop_offset.1 * scale,
        );

        let warped_image = resolve_warped_image_for_masks(
            &state,
            &develop,
            &loaded_image.image,
            loaded_image.is_raw,
            1.0,
            &adjustments_clone,
            &mask_definitions,
        )?;
        let mask_geometry = PhotoGeometry::from_adjustments(&adjustments_clone)
            .with_decoded_size(loaded_image.image.width(), loaded_image.image.height());
        let mask_bitmaps: Vec<Arc<MaskBitmap>> = mask_definitions
            .iter()
            .filter_map(|def| {
                get_cached_or_generate_mask(
                    &develop,
                    def,
                    img_w,
                    img_h,
                    scale,
                    scaled_crop_offset,
                    &mask_geometry,
                    warped_image.as_ref(),
                )
                .transpose()
            })
            .collect::<Result<_, _>>()?;

        let tm_override = resolve_tonemapper_override_from_handle(&app_handle, is_raw);
        let mut all_adjustments =
            get_all_adjustments_from_json(&adjustments_clone, is_raw, tm_override);
        let positive_measures = rawtonic_engine::negative::is_active(&adjustments_clone)
            .then(|| rawtonic_engine::negative::positive_measures_of_frame(&preview_image, is_raw));
        let measures = positive_measures.or(loaded_image.measures);
        crate::baseline_exposure::apply_base_look(
            &mut all_adjustments.global,
            &source_path_str,
            measures.as_ref(),
            crate::photo_library::library_of_str(&source_path_str).as_deref(),
        );
        all_adjustments.global.detail_scale = scale;
        all_adjustments.global.show_clipping = 0;

        let lut = adjustments_clone[effects::LUT_PATH.into_name()]
            .as_str()
            .and_then(|p| {
                get_or_load_lut(&app_handle.state::<crate::state::luts::LutState>(), p).ok()
            });
        let unique_hash =
            calculate_full_job_hash(&loaded_image.path, &adjustments_clone).wrapping_add(1);

        let processed_preview = process_and_get_dynamic_image_with_precision(
            &context,
            &gpu,
            &develop,
            &preview_image,
            unique_hash,
            RenderRequest {
                adjustments: all_adjustments,
                mask_bitmaps: &mask_bitmaps,
                lut,
                roi: None,
            },
            "estimate_export_size",
            ESTIMATE_PRECISION,
        )?;

        let preview_bytes = encode_image_to_bytes(
            &processed_preview,
            &output_format,
            estimate_quality(&export_settings, &output_format),
            export_settings.tiff_bit_depth,
            export_settings.color_space,
            None,
        )?;
        let preview_byte_size = preview_bytes.len();

        let (transformed_full_res, _) =
            apply_all_transformations(&loaded_image.image, &adjustments_clone, is_raw)?;
        let (full_w, full_h) = transformed_full_res.dimensions();

        let (final_full_w, final_full_h) =
            compute_export_output_size(full_w, full_h, &export_settings);

        let (processed_preview_w, processed_preview_h) = processed_preview.dimensions();
        let pixel_ratio = if processed_preview_w > 0 && processed_preview_h > 0 {
            (final_full_w as f64 * final_full_h as f64)
                / (processed_preview_w as f64 * processed_preview_h as f64)
        } else {
            1.0
        };

        cap_estimate(
            (preview_byte_size as f64 * pixel_ratio) as usize,
            &export_settings,
            &output_format,
        )
    } else {
        let metadata = crate::exif_processing::load_sidecar(&sidecar_path);
        let mut js_adjustments = metadata.adjustments;
        // An estimate: a lens that cannot be resolved yet only leaves it
        // without the correction.
        let _ = rawtonic_export::normalize::normalize(
            &mut js_adjustments,
            &rawtonic_export::normalize::RecipeSource::file(Path::new(&source_path_str)),
            rawtonic_export::normalize::Bitmaps::None,
            rawtonic_export::normalize::Defaults::Render,
        );

        const ESTIMATE_DIM: u32 = 1280;

        let file_slice: Vec<u8>;
        let mmap_guard;
        let file_data: &[u8] = match read_file_mapped(Path::new(&source_path_str)) {
            Ok(mmap) => {
                mmap_guard = Some(mmap);
                mmap_guard.as_ref().unwrap()
            }
            Err(_) => {
                file_slice = fs::read(&source_path_str).map_err(|io_err| io_err.to_string())?;
                &file_slice
            }
        };

        let negative = rawtonic_engine::negative::is_active(&js_adjustments);
        let original_image = crate::image_loader::load_base_image_for_recipe(
            file_data,
            &source_path_str,
            !negative,
            &settings,
            None,
            None,
            &js_adjustments,
        )
        .map_err(|e| e.to_string())?;

        let raw_scale_factor = if is_raw && !negative {
            crate::raw_processing::get_fast_demosaic_scale_factor(
                file_data,
                original_image.width(),
                original_image.height(),
                crate::image_loader::stored_decode_variant(&source_path_str).frame,
            )
        } else {
            1.0
        };

        if let Some(crop_val) = js_adjustments.get_mut(geometry::CROP.name())
            && let Ok(c) = serde_json::from_value::<Crop>(crop_val.clone())
        {
            *crop_val = serde_json::to_value(Crop {
                x: c.x * raw_scale_factor as f64,
                y: c.y * raw_scale_factor as f64,
                width: c.width * raw_scale_factor as f64,
                height: c.height * raw_scale_factor as f64,
            })
            .unwrap_or(serde_json::Value::Null);
        }

        let (transformed_shrunk_res, unscaled_crop_offset) =
            apply_all_transformations(Cow::Borrowed(&original_image), &js_adjustments, is_raw)?;
        let (shrunk_w, shrunk_h) = transformed_shrunk_res.dimensions();

        let preview_base = if shrunk_w > ESTIMATE_DIM || shrunk_h > ESTIMATE_DIM {
            downscale_f32_image(transformed_shrunk_res.as_ref(), ESTIMATE_DIM, ESTIMATE_DIM)
        } else {
            transformed_shrunk_res.into_owned()
        };

        let (preview_w, preview_h) = preview_base.dimensions();
        let gpu_scale = if shrunk_w > 0 {
            preview_w as f32 / shrunk_w as f32
        } else {
            1.0
        };
        let total_scale = gpu_scale * raw_scale_factor;

        let mask_definitions: Vec<MaskDefinition> = js_adjustments
            .get(masks::MASKS.name())
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        let scaled_crop_offset = (
            unscaled_crop_offset.0 * gpu_scale,
            unscaled_crop_offset.1 * gpu_scale,
        );

        let warped_image = mask_definitions
            .iter()
            .any(MaskDefinition::requires_warped_image)
            .then(|| {
                prepare_parametric_mask_source(
                    &original_image,
                    is_raw,
                    raw_scale_factor,
                    &js_adjustments,
                )
            })
            .transpose()?;
        let mask_geometry = PhotoGeometry::from_adjustments(&js_adjustments).with_photo_size(
            original_image.width() as f64 / raw_scale_factor as f64,
            original_image.height() as f64 / raw_scale_factor as f64,
        );
        let mask_bitmaps: Vec<Arc<MaskBitmap>> = mask_definitions
            .iter()
            .filter_map(|def| {
                get_cached_or_generate_mask(
                    &develop,
                    def,
                    preview_w,
                    preview_h,
                    total_scale,
                    scaled_crop_offset,
                    &mask_geometry,
                    warped_image.as_ref(),
                )
                .transpose()
            })
            .collect::<Result<_, _>>()?;

        let tm_override = resolve_tonemapper_override_from_handle(&app_handle, is_raw);
        let mut all_adjustments =
            get_all_adjustments_from_json(&js_adjustments, is_raw, tm_override);
        let positive_measures = negative
            .then(|| rawtonic_engine::negative::positive_measures_of_frame(&preview_base, is_raw));
        crate::baseline_exposure::apply_base_look(
            &mut all_adjustments.global,
            &source_path_str,
            positive_measures.as_ref(),
            crate::photo_library::library_of_str(&source_path_str).as_deref(),
        );
        all_adjustments.global.detail_scale = total_scale;
        all_adjustments.global.show_clipping = 0;

        let lut = js_adjustments[effects::LUT_PATH.into_name()]
            .as_str()
            .and_then(|p| {
                get_or_load_lut(&app_handle.state::<crate::state::luts::LutState>(), p).ok()
            });
        let unique_hash =
            calculate_full_job_hash(&source_path_str, &js_adjustments).wrapping_add(1);

        let processed_preview = process_and_get_dynamic_image_with_precision(
            &context,
            &gpu,
            &develop,
            &preview_base,
            unique_hash,
            RenderRequest {
                adjustments: all_adjustments,
                mask_bitmaps: &mask_bitmaps,
                lut,
                roi: None,
            },
            "estimate_batch_export_size",
            ESTIMATE_PRECISION,
        )?;

        let preview_bytes = encode_image_to_bytes(
            &processed_preview,
            &output_format,
            estimate_quality(&export_settings, &output_format),
            export_settings.tiff_bit_depth,
            export_settings.color_space,
            None,
        )?;
        let single_image_estimated_size = preview_bytes.len();

        let full_w = (shrunk_w as f32 / raw_scale_factor).round() as u32;
        let full_h = (shrunk_h as f32 / raw_scale_factor).round() as u32;

        let (final_full_w, final_full_h) =
            compute_export_output_size(full_w, full_h, &export_settings);

        let (processed_preview_w, processed_preview_h) = processed_preview.dimensions();
        let pixel_ratio = if processed_preview_w > 0 && processed_preview_h > 0 {
            (final_full_w as f64 * final_full_h as f64)
                / (processed_preview_w as f64 * processed_preview_h as f64)
        } else {
            1.0
        };

        cap_estimate(
            (single_image_estimated_size as f64 * pixel_ratio) as usize,
            &export_settings,
            &output_format,
        )
    };

    Ok(single_image_extrapolated_size * paths.len())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_an_undetected_subject_needs_export_admission() {
        use serde_json::json;
        let recipe = |kind, parameters| json!({"masks": [{"subMasks": [{"type": kind, "parameters": parameters}]}]});
        let subject =
            |parameters| super::needs_export_subject(&recipe("ai-foreground", parameters));
        assert!(subject(json!({"maskDataBase64": null})));
        assert!(!subject(
            json!({"maskDataBase64": "data:image/png;base64,AA=="})
        ));
        assert!(!super::needs_export_subject(&recipe("ai-sky", json!({}))));
    }

    /// G74/MEMUNL2 (review r1): a photo loads again every model of its
    /// recipe that is not loaded when it starts. One that failed when the
    /// run began (a download or a drive that was missing then) is tried once
    /// more for the whole run, photos side by side making one attempt; none
    /// is loaded after Cancel.
    #[test]
    fn a_model_that_failed_at_the_start_of_the_run_is_retried_once_and_not_after_cancel() {
        use std::collections::BTreeSet;
        use std::sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        let ai_state = crate::state::ai::AiState::default();
        let wanted: BTreeSet<usize> = [1, 2].into();
        let failed = |models: &[usize]| {
            super::FailedModels(Mutex::new(
                models
                    .iter()
                    .map(|&m| (crate::ai_denoise::slot(m), false))
                    .collect(),
            ))
        };
        let calls = AtomicUsize::new(0);
        let failing = |_: usize| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("not installed".to_string())
        };
        // Model 1 failed at the start, 2 loaded then and was unloaded since:
        // both are tried again by the first photo.
        let run = failed(&[1]);
        let photo = |run: &super::FailedModels, cancelled: bool| {
            drop(super::keep_models_loaded(
                &ai_state,
                &wanted,
                "a.RAF",
                run,
                || cancelled,
                failing,
            ))
        };
        photo(&run, false);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // The next photo: the unloaded one again, the failed one no more.
        photo(&run, false);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        // Cancelled: nothing is tried.
        photo(&failed(&[1, 2]), true);
        assert_eq!(calls.load(Ordering::SeqCst), 3, "no load after Cancel");
        // Four photos side by side find the failed model: one attempt.
        let (run, calls) = (failed(&[1, 2]), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    drop(super::keep_models_loaded(
                        &ai_state,
                        &wanted,
                        "a.RAF",
                        &run,
                        || false,
                        |_| {
                            calls.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(30));
                            Err("stalled".to_string())
                        },
                    ));
                });
            }
        });
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "one attempt per failed model"
        );
        // Model IDs that share a network (on Windows and Linux 0 and 1, on
        // macOS every ID above 1) are one failed model: one attempt.
        let (run, aliased) = (failed(&[1]), AtomicUsize::new(0));
        let both: BTreeSet<usize> = [1, 7].into();
        drop(super::keep_models_loaded(
            &ai_state,
            &both,
            "a.RAF",
            &run,
            || false,
            |_| {
                aliased.fetch_add(1, Ordering::SeqCst);
                Err("not installed".to_string())
            },
        ));
        assert_eq!(
            aliased.load(Ordering::SeqCst),
            1,
            "one attempt for aliased IDs"
        );
        // A retry that succeeds frees the model: it is an ordinary one again.
        let run = failed(&[1]);
        let ok = AtomicUsize::new(0);
        for _ in 0..2 {
            drop(super::keep_models_loaded(
                &ai_state,
                &[1].into(),
                "a.RAF",
                &run,
                || false,
                |_| {
                    ok.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                },
            ));
        }
        assert_eq!(ok.load(Ordering::SeqCst), 2);
    }

    /// G74/MEMUNL2 review r3: the preload tries a network once, whichever
    /// recipe IDs name it (on Windows and Linux 0 and 1 are one model).
    #[test]
    fn the_preload_tries_each_network_once() {
        use std::collections::BTreeSet;
        let ids =
            |ids: &[usize]| super::one_per_network(&ids.iter().copied().collect::<BTreeSet<_>>());
        #[cfg(not(target_os = "macos"))]
        assert_eq!(ids(&[0, 1]), [0], "legacy and current Full are one model");
        #[cfg(target_os = "macos")]
        assert_eq!(ids(&[0, 1]), [0, 1], "two Core ML packages");
        assert_eq!(ids(&[1, 7]), [1], "IDs that alias");
        assert_eq!(ids(&[1, 2, 3]), [1, 2, 3], "Fast and X-Trans are their own");
        assert_eq!(ids(&[]), Vec::<usize>::new());
    }

    #[test]
    fn the_size_estimate_follows_a_jpeg_size_limit() {
        let settings = |kb: Option<u32>| -> super::ExportSettings {
            serde_json::from_value(serde_json::json!({
                "jpegQuality": 100, "keepMetadata": false, "stripGps": false, "maxFileKb": kb,
            }))
            .unwrap()
        };
        // Limited: encoded at the best quality, then held to the limit.
        let limited = settings(Some(500));
        assert_eq!(super::estimate_quality(&limited, "jpg"), 100);
        assert_eq!(super::cap_estimate(4_000_000, &limited, "jpg"), 500_000);
        assert_eq!(super::cap_estimate(300_000, &limited, "jpeg"), 300_000);
        // Without a limit, or in another format, the estimate is as before.
        let mut manual = settings(None);
        manual.jpeg_quality = 72;
        assert_eq!(super::estimate_quality(&manual, "jpg"), 72);
        assert_eq!(super::cap_estimate(4_000_000, &manual, "jpg"), 4_000_000);
        assert_eq!(super::cap_estimate(4_000_000, &limited, "png"), 4_000_000);
        let mut other = limited.clone();
        other.jpeg_quality = 64;
        assert_eq!(super::estimate_quality(&other, "webp"), 64);
    }

    use super::{
        ExportTarget, History, PhotoItem, PlannedFiles, UsedPaths, crashed_export_error,
        export_in_turn, is_open_edit, render_groups_for_streaming_tiffs,
    };

    /// The file `plan_output_path` names for a recipe whose choice writes
    /// (Keep both, or nothing recorded).
    fn plan_output_path(
        target: &ExportTarget,
        item: &PhotoItem,
        source: &std::path::Path,
        date: &jiff::Timestamp,
        capture: Option<&rawtonic_naming::Capture>,
        mask_layers: usize,
        used: &std::sync::Mutex<UsedPaths>,
    ) -> Result<std::path::PathBuf, String> {
        super::plan_output_path(
            target,
            item,
            source,
            date,
            capture,
            mask_layers,
            used,
            item.image_path_str,
            || "inputs",
            &History {
                records: &|| None,
                is_original: &|_| false,
            },
            true,
        )
        .map(|planned| planned.path().to_path_buf())
    }

    // macOS also runs this with a real detached disk image. Linux uses its
    // own mount convention. Windows ACLs are not changed by this test.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn expmsg1_missing_mount_and_permission_are_distinct() {
        use std::os::unix::fs::PermissionsExt;
        use std::path::{Path, PathBuf};

        let mounts = if cfg!(target_os = "macos") {
            "/Volumes"
        } else {
            "/media"
        };
        let folder = std::env::var_os("RAWTONIC_TEST_DETACHED_EXPORT")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(mounts).join(uuid::Uuid::new_v4().to_string()));
        let local = tempfile::tempdir().unwrap();
        let mut target = ExportTarget {
            output_folder_or_file: local.path().to_string_lossy().into_owned(),
            output_format: "jpg".into(),
            export_settings: serde_json::from_value(
                serde_json::json!({"jpegQuality": 90, "keepMetadata": false, "stripGps": false}),
            )
            .unwrap(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            tracking: None,
        };
        std::fs::set_permissions(local.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = super::create_export_folder(&target, &local.path().join("sub/a.jpg"));
        std::fs::set_permissions(local.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = result.unwrap_err();
        assert!(
            error.starts_with("Failed to create export subdirectory:"),
            "{error}"
        );
        assert!(error.contains("Permission denied"), "{error}");

        target.output_folder_or_file = folder.to_string_lossy().into_owned();
        let error = super::create_export_folder(&target, &folder.join("sub/a.jpg")).unwrap_err();
        assert!(
            error.starts_with("The drive with the export folder is not connected"),
            "{error}"
        );
        assert!(error.contains(&*folder.to_string_lossy()));
        assert!(!folder.exists());
        let error = super::create_export_folder(&target, &folder.join("a.jpg")).unwrap_err();
        assert!(
            error.starts_with("The drive with the export folder is not connected"),
            "{error}"
        );

        // A mount can vanish after the check, even in a writable parent.
        let drive = local.path().join("gone");
        super::create_export_directories(&drive.join("sub"), Some(&drive)).unwrap_err();
        assert!(!drive.exists());
    }

    #[cfg(windows)]
    #[test]
    fn expmsg1_drive_letters_and_shares_are_checked_at_the_root() {
        use std::path::Path;
        for (output, drive) in [
            (r"X:\Export\folder", r"X:\"),
            (r"\\server\share\Export\folder", r"\\server\share\"),
        ] {
            assert_eq!(
                super::export_mount_root(Path::new(output)).as_deref(),
                Some(Path::new(drive))
            );
        }
        assert!(super::mount_disconnected(
            &std::io::Error::from_raw_os_error(53)
        ));
        assert!(!super::mount_disconnected(&std::io::Error::from(
            std::io::ErrorKind::PermissionDenied
        )));
    }

    #[test]
    fn export_refuses_preview_pixels_before_selection_when_mapping_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unreadable-sensor.RAF");
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(32, 32)
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let jpeg = jpeg.into_inner();
        let mut raf = vec![0; 148];
        raf[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
        raf[84..88].copy_from_slice(&148u32.to_be_bytes());
        raf[88..92].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
        raf.extend(jpeg);
        rawtonic_fs::atomic_write(&path, &raf).unwrap();
        let result = super::load_export_base_image_with_mapping(
            &crate::state::ai::AiState::default(),
            path.to_str().unwrap(),
            true,
            &serde_json::Value::Null,
            &crate::app_settings::AppSettings::default(),
            None,
            super::DenoiseAdmission::Standard {
                first_run_counted: false,
            },
            Err(rawtonic_engine::file_io::ReadFileError::Io(
                std::io::Error::from(std::io::ErrorKind::PermissionDenied),
            )),
        );
        assert!(matches!(result, Err(ref e) if e.contains("embedded camera preview")));
    }

    /// An export loads the model its recipe's AI Denoise quality names and
    /// nothing about the machine: Full recipes (with or without the key)
    /// MatchFilter's model of their version, Fast ones the Fast network.
    #[test]
    fn exports_load_the_recipe_models_including_an_offline_xtrans_photo() {
        use rawtonic_engine::image_loader::FAST_AI_DENOISE_MODEL;
        let models = |recipes: Vec<serde_json::Value>| {
            super::denoise_models(recipes.into_iter().map(|r| (r, "missing/photo.RAF")))
        };
        let full = serde_json::json!({ "aiDenoise": 50, "aiDenoiseVersion": 5 });
        let mut explicit = full.clone();
        explicit["aiDenoiseQuality"] = serde_json::json!("full");
        let mut fast = full.clone();
        fast["aiDenoiseQuality"] = serde_json::json!("fast");
        assert_eq!(models(vec![full.clone(), explicit]), [1].into());
        assert_eq!(models(vec![fast.clone()]), [FAST_AI_DENOISE_MODEL].into());
        assert_eq!(models(vec![full, fast]), [1, FAST_AI_DENOISE_MODEL].into());
        // With the source offline, Retry must have either network available.
        let six = serde_json::json!({ "aiDenoise": 50, "aiDenoiseVersion": 6 });
        assert_eq!(
            models(vec![six]),
            [1, rawtonic_engine::image_loader::XTRANS_AI_DENOISE_MODEL].into()
        );
        assert_eq!(
            crate::ai_denoise::slot(FAST_AI_DENOISE_MODEL),
            FAST_AI_DENOISE_MODEL
        );
    }

    /// A queued export of the open photograph reuses its pixels only when
    /// they were developed with the export's AI Denoise: after the user
    /// turned it off, moved the slider or changed its version, the export
    /// decodes afresh (an export queued at 50 is denoised at 50).
    #[test]
    fn open_source_is_reused_only_for_its_own_ai_denoise() {
        use super::reusable_for_export;
        use crate::state::source::LoadedImage;
        use rawtonic_engine::image_loader::{ai_denoise_settings, decode_variant};
        let source = "/no-such-dir/open.raf";
        let settings = crate::app_settings::AppSettings::default();
        let recipe = |amount: f64, version: u8| serde_json::json!({ "aiDenoise": amount, "aiDenoiseVersion": version });
        let open = |recipe: &serde_json::Value, is_raw: bool| LoadedImage {
            path: source.to_string(),
            image: std::sync::Arc::new(image::DynamicImage::new_rgb8(2, 1)),
            is_raw,
            decode: Some(decode_variant(recipe, source)),
            preview_decode: None,
            ai_denoise: ai_denoise_settings(recipe).filter(|_| is_raw),
            decoder: Some(crate::image_loader::decode_preferences(&settings)),
            measures: None,
        };
        let queued = recipe(50.0, 4);
        assert!(reusable_for_export(
            &open(&queued, true),
            &queued,
            source,
            &settings
        ));
        let mut fast = recipe(50.0, 4);
        fast["aiDenoiseQuality"] = serde_json::json!("fast");
        for changed in [
            recipe(0.0, 4),
            recipe(30.0, 4),
            recipe(50.0, 3),
            recipe(50.0, 1),
            fast,
        ] {
            assert!(
                !reusable_for_export(&open(&changed, true), &queued, source, &settings),
                "open at {changed}, export queued at {queued}"
            );
            assert!(!reusable_for_export(
                &open(&queued, true),
                &changed,
                source,
                &settings
            ));
        }
        // An export develops the stored amount whether the photograph is
        // open or not: an old fine drag's 50.4 is not the open 50.
        assert!(!reusable_for_export(
            &open(&queued, true),
            &recipe(50.4, 4),
            source,
            &settings
        ));
        // The model could not be had when the photograph opened: its
        // pixels are undenoised, so an export with AI Denoise decodes.
        let undenoised = LoadedImage {
            ai_denoise: None,
            decoder: None,
            ..open(&queued, true)
        };
        assert!(!reusable_for_export(
            &undenoised,
            &queued,
            source,
            &settings
        ));
        // Without AI Denoise either way the pixels are the same.
        let off = recipe(0.0, 4);
        assert!(reusable_for_export(
            &open(&off, true),
            &off,
            source,
            &settings
        ));
        // Other formats never run it: the slider does not matter.
        let tiff = LoadedImage {
            path: "/no-such-dir/open.tif".to_string(),
            decode: Some(decode_variant(&queued, "/no-such-dir/open.tif")),
            ..open(&queued, false)
        };
        assert!(reusable_for_export(
            &tiff,
            &queued,
            "/no-such-dir/open.tif",
            &settings
        ));
        // The open pixels were decoded under other preferences (linear RAW
        // mode, preprocessing, Apple RAW 9): the export decodes afresh.
        let open_now = open(&queued, true);
        for changed in [
            crate::app_settings::AppSettings {
                linear_raw_mode: "linear".to_string(),
                ..settings.clone()
            },
            crate::app_settings::AppSettings {
                raw_preprocessing_sharpening: Some(0.9),
                ..settings.clone()
            },
            crate::app_settings::AppSettings {
                use_apple_raw9: Some(true),
                ..settings.clone()
            },
        ] {
            assert!(!reusable_for_export(&open_now, &queued, source, &changed));
            // Of every format: the export never depends on which photo is open.
            let tiff_open = LoadedImage {
                path: "/no-such-dir/open.tif".to_string(),
                decode: Some(decode_variant(&queued, "/no-such-dir/open.tif")),
                ..open(&queued, false)
            };
            assert!(!reusable_for_export(
                &tiff_open,
                &queued,
                "/no-such-dir/open.tif",
                &changed
            ));
        }
        // Preview data carries no preferences.
        let preview = LoadedImage {
            decoder: None,
            ..open(&queued, true)
        };
        assert!(!reusable_for_export(&preview, &queued, source, &settings));
    }

    #[test]
    fn resumed_main_recovers_capture_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.png");
        rawtonic_fs::atomic_write(&path, b"published").unwrap();
        let modified = || std::fs::metadata(&path).unwrap().modified().unwrap();
        let before = modified();
        super::finish_main_file(&path, true, None, || panic!("already published")).unwrap();
        assert_eq!(modified(), before);
        let capture = jiff::Timestamp::from_second(1234567890).unwrap();
        super::finish_main_file(&path, true, Some(capture), || panic!("already published"))
            .unwrap();
        assert_eq!(
            modified(),
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1234567890)
        );
    }

    #[test]
    fn keep_both_replans_an_unwritten_family_then_keeps_its_first_receipt() {
        use super::{Outcome, output_family, resume_family};
        use rawtonic_export::output::write_new_output;
        use rawtonic_export::queue::{ExportQueue, RunEnd};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("queue.sqlite");
        let source = dir.path().join("photo.NEF");
        let main = dir.path().join("photo.tif");
        let numbered = dir.path().join("photo_1.tif");
        let request = serde_json::json!({"exportSettings":{
            "exportMasks":true, "jpegQuality":90, "keepMetadata":false, "stripGps":false,
            "nameTemplate":"{orig_base}", "destinationType":"originalFolder","existingFiles":"keepBoth"
        }});
        let target = ExportTarget {
            output_folder_or_file: dir.path().to_string_lossy().into_owned(),
            output_format: "tif".into(),
            export_settings: serde_json::from_value(request["exportSettings"].clone()).unwrap(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            tracking: None,
        };
        let item = PhotoItem {
            global_index: 0,
            image_path_str: source.to_str().unwrap(),
            appearance_count: 1,
            explicit_vc: None,
            total_paths: 1,
        };
        let plan = |q: &ExportQueue, id: &str| {
            let used = Default::default();
            if let Some(parts) = q.partial_export(id, 0).unwrap() {
                resume_family(&parts, &target, 1, &used, true, &[])
                    .unwrap()
                    .path()
                    .to_owned()
            } else {
                plan_output_path(
                    &target,
                    &item,
                    &source,
                    &jiff::Timestamp::now(),
                    None,
                    1,
                    &used,
                )
                .unwrap()
            }
        };
        let q = ExportQueue::open(&db).unwrap();
        let enqueue = |name| {
            q.enqueue(name, &request, &[item.image_path_str.into()])
                .unwrap()
        };
        let a = enqueue("A");
        q.start_next().unwrap();
        assert_eq!(plan(&q, &a), main);
        q.item_started(&a, 0, &main).unwrap();
        q.plan_family(
            &a,
            0,
            &output_family(&target, 1, &main),
            &main,
            Outcome::Written,
            None,
        )
        .unwrap();
        let temp =
            |path: &std::path::Path| rawtonic_fs::temp::file_for(path).unwrap().keep().unwrap().1;
        let unfinished = temp(&output_family(&target, 1, &main)[1]);
        let other = temp(&output_family(&target, 1, &numbered)[1]);
        q.recover().unwrap();
        assert!(!unfinished.exists() && other.exists());
        let b = enqueue("B");
        q.start_next().unwrap();
        assert_eq!(plan(&q, &b), main);
        q.item_started(&b, 0, &main).unwrap();
        write_new_output(&main, b"B").unwrap();
        q.item_done(&b, 0).unwrap();
        q.finish(&b, RunEnd::Completed).unwrap();
        q.retry(&a).unwrap();
        q.start_next().unwrap();
        q.item_began(&a, 0).unwrap();
        let path = plan(&q, &a);
        assert_eq!(path, numbered);
        q.item_started(&a, 0, &path).unwrap();
        let family = output_family(&target, 1, &path);
        q.plan_family(&a, 0, &family, &main, Outcome::Written, None)
            .unwrap();
        q.note_part(
            &a,
            0,
            &path,
            &main,
            Outcome::Written,
            &path,
            &rawtonic_fs::sha256_hex(b"A"),
        )
        .unwrap();
        write_new_output(&path, b"A").unwrap();
        drop(q);
        let q = ExportQueue::open(&db).unwrap();
        q.recover().unwrap();
        q.retry(&a).unwrap();
        q.start_next().unwrap();
        q.item_began(&a, 0).unwrap();
        assert_eq!(plan(&q, &a), numbered);
        let prior = q.partial_export(&a, 0).unwrap().unwrap();
        assert!(prior.published(&path).unwrap().is_some());
        for mask in &family[1..] {
            q.note_part(
                &a,
                0,
                &path,
                &main,
                Outcome::Written,
                mask,
                &rawtonic_fs::sha256_hex(b"mask"),
            )
            .unwrap();
            write_new_output(mask, b"mask").unwrap();
        }
        q.item_done(&a, 0).unwrap();
        q.finish(&a, RunEnd::Completed).unwrap();
        assert_eq!(std::fs::read(main).unwrap(), b"B");
        assert_eq!(std::fs::read(numbered).unwrap(), b"A");
    }

    #[test]
    fn resume_writes_only_missing_mask_files_at_the_original_export_name() {
        use super::*;
        use rawtonic_export::queue::{ExportQueue, JobState, RunEnd};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("queue.sqlite");
        let main = dir.path().join("photo.png");
        let [image, alpha] = mask_file_paths(&main, 0);
        let request = serde_json::json!({"exportSettings":{
            "exportMasks":true, "jpegQuality":90, "keepMetadata":false, "stripGps":false
        }});
        let target = ExportTarget {
            output_folder_or_file: dir.path().to_string_lossy().into_owned(),
            output_format: "png".into(),
            export_settings: serde_json::from_value(request["exportSettings"].clone()).unwrap(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            tracking: None,
        };
        let q = ExportQueue::open(&db).unwrap();
        let id = q
            .enqueue("Masks", &request, &["source.png".into()])
            .unwrap();
        q.start_next().unwrap().unwrap();
        q.item_started(&id, 0, &main).unwrap();
        let pinned: PinnedPhoto =
            serde_json::from_value(serde_json::json!({"adjustments": {}, "metadata": null}))
                .unwrap();
        let save = |path: &Path, parts: &ExportParts<'_>| {
            save_image_with_metadata(
                DynamicImage::new_rgb8(2, 2),
                path,
                "source.png",
                &target.export_settings,
                false,
                &pinned,
                None,
                parts,
                &|_| {},
            )
        };
        let record = |queue: &ExportQueue, file: &Path, digest: &str| {
            queue
                .note_part(&id, 0, &main, &main, Outcome::Written, file, digest)
                .map_err(std::io::Error::other)
        };
        save(
            &main,
            &ExportParts {
                previous: None,
                note: &|p, d| record(&q, p, d),
            },
        )
        .unwrap();
        let stamp = rawtonic_fs::ConfirmedFile::read(&main).unwrap();
        drop(q);
        // First restart after the main file, second after the layer image.
        for pass in 0..2 {
            let q = ExportQueue::open(&db).unwrap();
            assert_eq!(q.recover().unwrap().len(), 1);
            assert_eq!(q.retry(&id).unwrap(), 1);
            q.start_next().unwrap().unwrap();
            q.item_began(&id, 0).unwrap();
            let prior = q.partial_export(&id, 0).unwrap().unwrap();
            let plan = resume_family(&prior, &target, 1, &Mutex::default(), true, &[]).unwrap();
            assert_eq!(plan.path(), main);
            q.item_started(&id, 0, plan.path()).unwrap();
            let parts = ExportParts {
                previous: Some(&prior),
                note: &|p, d| record(&q, p, d),
            };
            assert!(parts.published(plan.path()).unwrap().is_some());
            if pass == 0 {
                save(&image, &parts).unwrap();
                continue;
            }
            assert!(parts.published(&image).unwrap().is_some());
            let bytes = encode_grayscale_to_png(&GrayImage::new(2, 2)).unwrap();
            rawtonic_export::output::write_new_output(&alpha, b"another file").unwrap();
            assert!(parts.alpha(&alpha, bytes.clone()).is_err());
            assert_eq!(fs::read(&alpha).unwrap(), b"another file");
            rawtonic_fs::rename_no_clobber(&alpha, &dir.path().join("other.png")).unwrap();
            parts.alpha(&alpha, bytes).unwrap();
            q.item_done(&id, 0).unwrap();
            assert_eq!(
                q.finish(&id, RunEnd::Completed).unwrap().state,
                JobState::Done
            );
        }
        assert!(stamp.matches(&main));
        assert!(!dir.path().join("photo_1.png").exists());
        assert_eq!(image::open(image).unwrap().dimensions(), (2, 2));
        assert_eq!(image::open(alpha).unwrap().dimensions(), (2, 2));
    }

    /// Exercise the app's layer export, including real PNG encoding and
    /// no-clobber file publication, with an upscaler accepted by production.
    #[test]
    #[ignore = "requires a GPU; run explicitly on native QA hosts"]
    fn super_resolution_main_mask_and_alpha_files_share_dimensions() {
        use super::*;
        use rawtonic_export::export_processing::Enlarger;
        struct Doubler;
        impl Enlarger for Doubler {
            fn enlarge_2x(
                &self,
                image: DynamicImage,
                _quality: rawtonic_export::export_processing::SuperResolutionQuality,
                cancelled: &dyn Fn() -> Result<(), String>,
            ) -> Result<DynamicImage, String> {
                cancelled()?;
                Ok(image.resize_exact(
                    image.width() * 2,
                    image.height() * 2,
                    imageops::FilterType::Nearest,
                ))
            }
        }
        let context = Arc::new(GpuContext::headless().expect("native QA requires a GPU"));
        let gpu = crate::state::gpu::GpuState::default();
        let develop = DevelopSession::default();
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.png");
        let photo =
            DynamicImage::ImageRgb8(ImageBuffer::from_pixel(30, 20, image::Rgb([80, 100, 120])));
        let mut bytes = std::io::Cursor::new(Vec::new());
        photo.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        crate::session_bridge::write_new_output(&source, bytes.into_inner()).unwrap();
        let original = std::fs::read(&source).unwrap();
        let held = Original::begin(&source).unwrap();
        let adjustments = serde_json::json!({"masks": [{
            "id": "layer", "name": "Gradient", "visible": true, "invert": false,
            "adjustments": {"exposure": 0.5}, "subMasks": [{
                "id": "linear", "type": "linear", "visible": true, "mode": "additive",
                "parameters": {"startX": 0, "startY": 10, "endX": 30, "endY": 10, "range": 10}
            }]
        }]});
        let pinned: PinnedPhoto = serde_json::from_value(
            serde_json::json!({"adjustments": adjustments, "metadata": null}),
        )
        .unwrap();
        for enabled in [false, true] {
            let mut settings: ExportSettings = serde_json::from_value(serde_json::json!({
                "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                "filenameTemplate": null, "watermark": null, "resize": null
            }))
            .unwrap();
            settings.super_resolution = enabled;
            settings.export_masks = true;
            let output = temp.path().join(format!("main-{enabled}.png"));
            let (main, _) =
                finish_rendered_export(photo.clone(), &settings, Some(&Doubler), &|| Ok(()))
                    .unwrap();
            let parts = ExportParts {
                previous: None,
                note: &|_, _| Ok(()),
            };
            save_image_with_metadata(
                main,
                &output,
                source.to_str().unwrap(),
                &settings,
                false,
                &pinned,
                Some(&held),
                &parts,
                &|_| {},
            )
            .unwrap();
            export_masks_for_image(
                &photo,
                &photo,
                &adjustments,
                &settings,
                &output,
                source.to_str().unwrap(),
                &context,
                &develop,
                false,
                &gpu,
                None,
                None,
                Some(&Doubler),
                &pinned,
                &held,
                None,
                &AtomicBool::new(false),
                &parts,
                &|_| {},
            )
            .unwrap();
            let main = image::open(&output).unwrap();
            let [layer, alpha] = mask_file_paths(&output, 0);
            let layer = image::open(layer).unwrap();
            let alpha = image::open(alpha).unwrap();
            let expected = if enabled { (60, 40) } else { (30, 20) };
            assert_eq!(main.dimensions(), expected);
            assert_eq!(layer.dimensions(), main.dimensions());
            assert_eq!(alpha.dimensions(), main.dimensions());
        }
        assert_eq!(std::fs::read(source).unwrap(), original);
    }

    /// A photo without saved edits is queued as such; one whose edits are
    /// there but unreadable, or went with its drive, says so (EXPSRC1).
    #[test]
    fn edits_that_cannot_be_read_are_not_queued_as_none() {
        let temp = tempfile::tempdir().unwrap();
        let photo = temp.path().join("photo.jpg");
        let sidecar = temp.path().join("photo.jpg.rrdata");
        let unread = |managed| super::load_edits(&photo, &sidecar, managed).1;
        std::fs::write(&photo, b"any").unwrap();
        assert_eq!(unread(false), None, "no sidecar");
        // A folder in the sidecar's place: it exists, and reading it fails.
        std::fs::create_dir(&sidecar).unwrap();
        assert!(unread(false).unwrap().contains("could not be read"));
        std::fs::remove_dir(&sidecar).unwrap();
        std::fs::remove_file(&photo).unwrap();
        assert!(unread(false).unwrap().contains("not connected"));
        assert_eq!(unread(true), None, "its library holds the edits");
    }

    /// The exact full-size RAW render used by the import dialog, including
    /// normalization, decode and GPU processing, must not write beside a card.
    #[test]
    #[ignore = "requires a GPU; run explicitly on native QA hosts"]
    fn import_full_size_render_keeps_source_and_all_sidecars_unchanged() {
        use super::{RenderEnv, render_unedited_full_size_with_env};
        use rawtonic_gpu::gpu_processing::{GpuContext, GpuProcessorSlot};
        use std::collections::BTreeMap;
        use std::sync::Mutex;
        let context = GpuContext::headless().expect("native QA requires a GPU");
        let processor = GpuProcessorSlot::new(None);
        let cache = Mutex::new(None);
        let env = RenderEnv {
            context: &context,
            processor: &processor,
            image_cache: &cache,
            tonemapper_override: &|_| None,
            load_lut: &|_| None,
            render_inputs: None,
        };
        let pixels = image::Rgb32FImage::from_fn(64, 48, |x, y| {
            image::Rgb([0.05 + x as f32 / 256.0, 0.1 + y as f32 / 192.0, 0.15])
        });
        let bytes = rawtonic_merge::dng::encode_linear_dng(
            &pixels,
            &rawtonic_merge::dng::DngMeta {
                color: None,
                metadata: None,
                keep_lens: false,
                baseline_exposure: None,
                preview: None,
                software: "Rawtonic test",
            },
        )
        .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let photo = temp.path().join("source.DNG");
        std::fs::write(&photo, &bytes).unwrap();
        let snapshot = || -> BTreeMap<_, _> {
            std::fs::read_dir(temp.path())
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    (entry.file_name(), std::fs::read(entry.path()).unwrap())
                })
                .collect()
        };
        // Both clean media and media with existing edits/metadata: also
        // catch unexpected sidecar names, and preserve the RAW byte for byte.
        for existing in [false, true] {
            if existing {
                for name in [
                    "source.DNG.rrdata",
                    "source.DNG.rrexif",
                    "source.xmp",
                    "source.DNG.extra",
                ] {
                    let contents: &[u8] = match name {
                        "source.DNG.rrdata" => {
                            br#"{"rating":4,"tags":["keep"],"adjustments":{"exposure":0.75}}"#
                        }
                        "source.DNG.rrexif" => {
                            br#"{"Make":"Keep this metadata","Model":"Unchanged"}"#
                        }
                        "source.xmp" => {
                            br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><keep/></x:xmpmeta>"#
                        }
                        _ => b"existing private metadata\0\xff",
                    };
                    std::fs::write(temp.path().join(name), contents).unwrap();
                }
            }
            let before = snapshot();
            let full = crate::file_management::source_full_size_jpeg(&photo, &|bytes| {
                Some(
                    render_unedited_full_size_with_env(
                        photo.to_str().unwrap(),
                        bytes,
                        &crate::app_settings::AppSettings::default(),
                        &env,
                    )
                    .unwrap(),
                )
            })
            .expect("full-size RAW must render");
            assert_eq!(full.1, crate::file_management::FullSizeSource::Decoded);
            assert_eq!(image::load_from_memory(&full.0).unwrap().width(), 64);
            assert_eq!(image::load_from_memory(&full.0).unwrap().height(), 48);
            assert_eq!(
                snapshot(),
                before,
                "the original and every sidecar stay unchanged; none created"
            );
        }
        // Use a fresh path that has never existed, so path-keyed render
        // caches cannot hide a reopen after normalization. The full render
        // must use the same bytes, and leave adjacent sidecars absent.
        let detached = temp.path().join("never-written.DNG");
        let before_detached = snapshot();
        let full = render_unedited_full_size_with_env(
            detached.to_str().unwrap(),
            &bytes,
            &crate::app_settings::AppSettings::default(),
            &env,
        )
        .unwrap();
        assert_eq!((full.width(), full.height()), (64, 48));
        assert_eq!(snapshot(), before_detached);
    }

    /// Measurement for the import dialog's 100 % view (notes:
    /// benchmark-results/impd4-import-zoom): decode, whole render and a
    /// viewport-sized region render of each RAW in
    /// `RAWTONIC_IMPORT_REGION_FILES` (`:`-separated), and how the region's
    /// pixels compare with the whole render's.
    #[test]
    #[ignore = "requires a GPU and private RAW copies"]
    fn import_region_render_timings() {
        use super::{RenderEnv, decode_unedited, prepare_unedited, render_prepared_unedited};
        use rawtonic_gpu::gpu_processing::{GpuContext, GpuProcessorSlot};
        use std::sync::Mutex;
        use std::time::Instant;
        let Ok(files) = std::env::var("RAWTONIC_IMPORT_REGION_FILES") else {
            eprintln!("SKIP: RAWTONIC_IMPORT_REGION_FILES not set");
            return;
        };
        let context = GpuContext::headless().expect("requires a GPU");
        let processor = GpuProcessorSlot::new(None);
        let cache = Mutex::new(None);
        let env = RenderEnv {
            context: &context,
            processor: &processor,
            image_cache: &cache,
            tonemapper_override: &|_| None,
            load_lut: &|_| None,
            render_inputs: None,
        };
        let settings = crate::app_settings::AppSettings::default();
        let (vw, vh) = (1920u32, 1200u32);
        let ms = |started: Instant| started.elapsed().as_millis();
        for (round, path) in files.split(':').enumerate().flat_map(|(i, p)| {
            // The first file twice: its first render warms the pipelines.
            if i == 0 {
                vec![(0, p), (1, p)]
            } else {
                vec![(1, p)]
            }
        }) {
            let bytes = std::fs::read(path).unwrap();
            let started = Instant::now();
            let unedited = decode_unedited(path, &bytes, &settings).unwrap();
            let decode = ms(started);
            let started = Instant::now();
            let prepared = prepare_unedited(unedited, &env).unwrap();
            let prepare = ms(started);
            let (w, h) = prepared.size();
            let shared: rawtonic_engine::image_loader::SharedBytes =
                std::sync::Arc::new(bytes.clone());
            assert_eq!(super::unedited_size(path, &shared), Some((w, h)), "{path}");
            let (rw, rh) = (vw.min(w), vh.min(h));
            let (rx, ry) = ((w - rw) / 2, (h - rh) / 2);
            let started = Instant::now();
            let region = render_prepared_unedited(&prepared, Some([rx, ry, rw, rh]), &env)
                .unwrap()
                .to_rgb8();
            let region_ms = ms(started);
            let started = Instant::now();
            let full = render_prepared_unedited(&prepared, None, &env)
                .unwrap()
                .to_rgb8();
            let full_ms = ms(started);
            let started = Instant::now();
            let whole = super::render_unedited_full_size_with_env(path, &bytes, &settings, &env)
                .unwrap()
                .to_rgb8();
            let whole_ms = ms(started);
            assert_eq!(full.dimensions(), (w, h));
            assert!(whole == full, "the same render either way");
            let (mut max, mut differing) = (0u8, 0usize);
            for y in 0..rh {
                for x in 0..rw {
                    let a = full.get_pixel(rx + x, ry + y).0;
                    let b = region.get_pixel(x, y).0;
                    let d = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                    max = max.max(d);
                    differing += usize::from(d > 0);
                }
            }
            println!(
                "IMPD4 round={round} file={} out={w}x{h} decode_ms={decode} prepare_ms={prepare} \
                 region_ms={region_ms} full_after_region_ms={full_ms} whole_ms={whole_ms} \
                 region_max={max} region_diff={differing}",
                path.rsplit('/').next().unwrap(),
            );
        }
    }

    /// The size the import dialog's large view enlarges its preview to is
    /// that of the 100 % view that replaces it, for each file in
    /// `RAWTONIC_IMPORT_REGION_FILES` (renders and camera JPEGs alike).
    #[test]
    #[ignore = "requires a GPU and private RAW copies"]
    fn import_full_size_dimensions_are_those_of_the_full_size_view() {
        use super::{RenderEnv, render_unedited_full_size_with_env, unedited_size};
        use rawtonic_gpu::gpu_processing::{GpuContext, GpuProcessorSlot};
        use std::sync::Mutex;
        let Ok(files) = std::env::var("RAWTONIC_IMPORT_REGION_FILES") else {
            eprintln!("SKIP: RAWTONIC_IMPORT_REGION_FILES not set");
            return;
        };
        let context = GpuContext::headless().expect("requires a GPU");
        let processor = GpuProcessorSlot::new(None);
        let cache = Mutex::new(None);
        let env = RenderEnv {
            context: &context,
            processor: &processor,
            image_cache: &cache,
            tonemapper_override: &|_| None,
            load_lut: &|_| None,
            render_inputs: None,
        };
        let settings = crate::app_settings::AppSettings::default();
        for path in files.split(':') {
            let file = std::path::Path::new(path);
            let predicted = crate::file_management::source_full_size_dimensions(file, &|bytes| {
                unedited_size(path, bytes)
            });
            let (jpeg, source) = crate::file_management::source_full_size_jpeg(file, &|bytes| {
                render_unedited_full_size_with_env(path, bytes, &settings, &env).ok()
            })
            .unwrap();
            let view = image::load_from_memory(&jpeg).unwrap();
            println!(
                "IMPD4 size file={} source={source:?} predicted={predicted:?} view={}x{}",
                path.rsplit('/').next().unwrap(),
                view.width(),
                view.height()
            );
            assert_eq!(predicted, Some((view.width(), view.height())), "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_exports_cannot_be_written_to_fails_before_rendering() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rawtonic-readonly-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(super::ensure_writable_folder(&dir), Ok(()));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = super::ensure_writable_folder(&dir);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        let error = result.expect_err("a read-only folder");
        assert!(
            error.contains("not writable") && error.contains(&*dir.to_string_lossy()),
            "{error}"
        );
    }

    #[test]
    fn a_recipes_file_lists_each_recipes_format_and_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("recipes.json");
        std::fs::write(
            &file,
            r#"[
              {"format": "jpg", "settings": {"jpegQuality": 80, "resize": {"mode": "width", "value": 2048, "dontEnlarge": true}, "keepMetadata": false, "stripGps": true, "filenameTemplate": "{original_filename}_web", "subfolder": "web"}},
              {"format": "tiff", "settings": {"jpegQuality": 90, "tiffBitDepth": 16, "keepMetadata": true, "stripGps": false, "colorSpace": "adobeRgb", "subfolder": "print"}}
            ]"#,
        )
        .unwrap();
        let recipes = super::headless_recipes(file.to_str().unwrap()).unwrap();
        assert_eq!(recipes.len(), 2);
        assert_eq!(recipes[0].format, "jpg");
        assert_eq!(recipes[0].settings.subfolder.as_deref(), Some("web"));
        assert_eq!(
            recipes[1].settings.tiff_bit_depth,
            super::TiffBitDepth::Sixteen
        );
        std::fs::write(&file, "[]").unwrap();
        assert!(super::headless_recipes(file.to_str().unwrap()).is_err());
    }

    #[test]
    fn headless_targets_use_each_saved_policy_instead_of_the_command_line() {
        use crate::launch_request::{LaunchRequest, parse_launch_args};
        use rawtonic_export::existing_files::ExistingFiles;

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("recipes.json");
        std::fs::write(
            &file,
            r#"[
              {"format": "jpg", "settings": {"jpegQuality": 80, "keepMetadata": false, "stripGps": true}},
              {"format": "tiff", "settings": {"jpegQuality": 90, "keepMetadata": true, "stripGps": false, "existingFiles": "replaceIfChanged"}}
            ]"#,
        )
        .unwrap();
        let args = [
            "export",
            "photo.png",
            "--output",
            "out",
            "--on-conflict",
            "skip",
            "--recipes",
            file.to_str().unwrap(),
        ]
        .map(str::to_owned);
        let LaunchRequest::HeadlessExport(mut session) = parse_launch_args(&args, None) else {
            panic!("expected a headless export");
        };
        let policies = |session: &crate::launch_request::HeadlessExportSession| {
            super::headless_targets(session, false)
                .unwrap()
                .into_iter()
                .map(|target| target.export_settings.existing_files)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            policies(&session),
            [ExistingFiles::KeepBoth, ExistingFiles::ReplaceIfChanged]
        );
        session.recipes = None;
        assert_eq!(policies(&session), [ExistingFiles::Skip]);
    }

    #[test]
    fn a_job_paused_or_cancelled_while_its_photo_waited_does_not_start_it() {
        // Recipes 0 and 2 were wanted when the photo began to wait; job 2
        // was paused meanwhile.
        let going_on = [true, true, false];
        assert_eq!(super::admitted(vec![0, 2], |i| going_on[i]), vec![0]);
        assert!(super::admitted(vec![2], |i| going_on[i]).is_empty());
    }

    /// Pressure reported while a render held the exports' processor left
    /// it; the end of the run frees it if memory is still short.
    #[tokio::test]
    async fn the_end_of_a_run_frees_a_processor_pressure_found_in_use() {
        use crate::gpu_processing::ProcessorSlot;
        let processor = ProcessorSlot::background(Some("processor"));
        let render = processor.lock().unwrap();
        assert_eq!(processor.take_if_idle(), None, "the watch leaves it");
        drop(render);
        let prewarmed = || std::future::ready(Ok::<(), ()>(()));
        assert!(
            !super::release_after_run(
                &processor,
                &std::sync::atomic::AtomicBool::new(false),
                prewarmed(),
                || false
            )
            .await
        );
        assert!(
            processor.lock().unwrap().is_some(),
            "kept with memory to spare"
        );
        assert!(
            super::release_after_run(
                &processor,
                &std::sync::atomic::AtomicBool::new(false),
                prewarmed(),
                || true
            )
            .await
        );
        assert!(processor.lock().unwrap().is_none());
    }

    /// A run that fails or is cancelled while its prewarm still builds the
    /// processor: the prewarm holds the lock, so the end of the run waits
    /// for it and then frees what it stored.
    #[tokio::test]
    async fn the_end_of_a_run_frees_a_processor_its_prewarm_was_still_building() {
        use crate::gpu_processing::ProcessorSlot;
        use std::future::Future;
        use std::task::{Context, Poll, Waker};
        let processor = std::sync::Arc::new(ProcessorSlot::background(None::<&str>));
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (built_tx, built_rx) = std::sync::mpsc::channel::<()>();
        let prewarm = {
            let processor = processor.clone();
            tokio::task::spawn_blocking(move || {
                let mut slot = processor.lock().unwrap();
                locked_tx.send(()).unwrap();
                built_rx.recv().unwrap();
                *slot = Some("processor");
            })
        };
        locked_rx.recv().unwrap();
        let photos_ended = std::sync::atomic::AtomicBool::new(false);
        let mut end = Box::pin(super::release_after_run(
            &processor,
            &photos_ended,
            prewarm,
            || true,
        ));
        assert_eq!(
            end.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending,
            "waits for the prewarm"
        );
        built_tx.send(()).unwrap();
        assert!(end.await);
        assert!(processor.lock().unwrap().is_none());
    }

    /// AILPB2 review r1: a prewarm that waits for its memory beside a model
    /// load (`memory_broker::hold_export_processor`, which stops when told
    /// to) is told that the run's photos ended before the end of the run
    /// waits for it: a job paused before its first photo got memory does
    /// not wait for the load.
    #[tokio::test]
    async fn the_end_of_a_run_stops_a_prewarm_waiting_for_its_memory() {
        use crate::gpu_processing::ProcessorSlot;
        use std::sync::atomic::{AtomicBool, Ordering};
        let processor = ProcessorSlot::background(None::<&str>);
        let photos_ended = std::sync::Arc::new(AtomicBool::new(false));
        let prewarm = {
            let photos_ended = photos_ended.clone();
            // Waits as the memory hold does until it is stopped.
            tokio::task::spawn_blocking(move || {
                while !photos_ended.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            })
        };
        let ended = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            super::release_after_run(&processor, &photos_ended, prewarm, || false),
        )
        .await;
        // Lets a prewarm left waiting end, so the runtime can shut down.
        photos_ended.store(true, Ordering::SeqCst);
        assert!(ended.is_ok(), "the end of the run waited for the prewarm");
    }

    #[test]
    fn an_export_crashed_after_a_lost_gpu_device_says_so() {
        assert_eq!(
            crashed_export_error("task 840 panicked", true),
            rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST
        );
        assert_eq!(
            crashed_export_error("task 840 panicked", false),
            "Thread crashed: task 840 panicked"
        );
    }

    /// Export threads run only on the time the editor's threads leave.
    #[cfg(target_os = "linux")]
    #[test]
    fn export_threads_run_on_idle_time() {
        let policy = std::thread::spawn(|| {
            super::lower_thread_priority();
            // SAFETY: reads the calling thread's own policy.
            unsafe { libc::sched_getscheduler(0) }
        })
        .join()
        .unwrap();
        assert_eq!(policy, libc::SCHED_IDLE);
        // SAFETY: as above, for this thread, which keeps its policy.
        assert_eq!(unsafe { libc::sched_getscheduler(0) }, libc::SCHED_OTHER);
    }

    /// The calling thread's priority as `below_editor_priority` sets it
    /// (Linux the policy, Windows the priority level).
    #[cfg(target_os = "linux")]
    fn thread_priority() -> i32 {
        // SAFETY: reads the calling thread's own policy.
        unsafe { libc::sched_getscheduler(0) }
    }

    #[cfg(windows)]
    fn thread_priority() -> i32 {
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
        // SAFETY: reads the calling thread's own priority; the
        // pseudo-handle needs no closing.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }

    /// An export's workers run below the editor's threads, so an AI object
    /// click beside a batch export gets the cores first (G74/OBJW6); the
    /// thread that starts the run keeps its priority.
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn export_workers_run_below_the_editor() {
        #[cfg(target_os = "linux")]
        let (normal, below) = (libc::SCHED_OTHER, libc::SCHED_IDLE);
        #[cfg(windows)]
        let (normal, below) = {
            use windows::Win32::System::Threading::{
                THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL,
            };
            (THREAD_PRIORITY_NORMAL.0, THREAD_PRIORITY_LOWEST.0)
        };
        let lanes = super::ExportLanes::new(2, 2);
        let (first, second) = (lanes.take(), lanes.take());
        assert_eq!(first.install(thread_priority), below);
        assert_eq!(second.install(thread_priority), below);
        assert_eq!(thread_priority(), normal);
    }

    /// EXFATPUB1 review r3: a photo left out because an empty file has its
    /// name is missing, though every photo the run did export succeeded. The
    /// Export dialog said "Export complete."
    #[test]
    fn a_run_that_left_a_photo_out_is_not_complete() {
        use rawtonic_export::queue::{ExportQueue, run_start};
        let dir = tempfile::tempdir().unwrap();
        let q = ExportQueue::open(&dir.path().join("queue.sqlite")).unwrap();
        let photos = ["/a.nef".to_string(), "/b.nef".to_string()];
        let job = q
            .enqueue("Export 1", &serde_json::json!({}), &photos)
            .unwrap();
        q.start_next().unwrap();
        let empty = dir.path().join("a.jpg");
        std::fs::write(&empty, "").unwrap();
        q.item_started(&job, 0, &empty).unwrap();
        q.recover().unwrap();
        q.retry(&job).unwrap();
        let started = q.start_next().unwrap().unwrap();
        let start = run_start(&started, &q.items(&job).unwrap());

        let errors = super::run_errors(vec![Ok(()); start.pending.len()], start.blocked);
        assert_eq!(
            super::failed_run_message(&errors, photos.len()).as_deref(),
            Some("1 of 2 exports failed")
        );
        // Nothing else to export: still not complete, and the only photo's
        // own reason is shown.
        let message = super::failed_run_message(&errors, 1).unwrap();
        assert!(message.contains("a.jpg"), "{message}");
        assert_eq!(super::failed_run_message(&[], 2), None);
    }

    #[test]
    fn a_run_with_a_job_stopped_on_its_own_is_not_complete() {
        assert!(!super::stopped_short([true, true]));
        assert!(
            super::stopped_short([true, false]),
            "one recipe cancelled alone"
        );
        assert!(!super::stopped_short([]));
    }
    use std::path::Path;

    /// A photo's full-size TIFF is saved first within its render group
    /// (it then streams), but never where that could change a file's name
    /// or folder (MEM15 review round 3): a JPEG whose subfolder `{orig}` is
    /// `Photo.tiff/` before a TIFF named `{orig_base}` keeps today's order,
    /// so the JPEG makes its folder and the TIFF becomes `Photo_1.tiff`.
    #[test]
    fn a_full_size_tiff_goes_first_only_where_names_and_folders_stay() {
        let dir = tempfile::tempdir().unwrap();
        let target = |format: &str, settings: serde_json::Value| ExportTarget {
            output_folder_or_file: dir.path().to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: serde_json::from_value(settings).unwrap(),
            output_format: format.to_string(),
            tracking: None,
        };
        let settings = |extra: serde_json::Value| {
            let mut settings = serde_json::json!({
                "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                "tiffBitDepth": 16,
            });
            settings
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            settings
        };
        let order = |targets: &[ExportTarget]| {
            let mut images = vec![0, 1];
            let mut groups = vec![vec![0, 1]];
            render_groups_for_streaming_tiffs(targets, &mut images, &mut groups, |_| true);
            assert_eq!(groups[0], images, "the group renders in the saved order");
            images
        };

        // Same folder: the TIFF goes first.
        let same = [
            target("jpg", settings(serde_json::json!({}))),
            target("tiff", settings(serde_json::json!({}))),
        ];
        assert_eq!(order(&same), [1, 0]);
        // Mask files: the asked order.
        let masks = [
            target("jpg", settings(serde_json::json!({"exportMasks": true}))),
            target("tiff", settings(serde_json::json!({}))),
        ];
        assert_eq!(order(&masks), [0, 1]);

        // Round 3's case: today's order and today's names.
        let r3 = [
            target("jpg", settings(serde_json::json!({"subfolder": "{orig}"}))),
            target(
                "tiff",
                settings(serde_json::json!({"filenameTemplate": "{orig_base}"})),
            ),
        ];
        let saved = order(&r3);
        assert_eq!(saved, [0, 1]);
        let item = PhotoItem {
            global_index: 0,
            image_path_str: "/photos/Photo.tiff",
            appearance_count: 1,
            explicit_vc: None,
            total_paths: 2,
        };
        let used = std::sync::Mutex::new(UsedPaths::default());
        let date = jiff::Timestamp::now();
        let mut written = Vec::new();
        let results = export_in_turn(
            saved,
            |t| {
                plan_output_path(
                    &r3[t],
                    &item,
                    Path::new("/photos/Photo.tiff"),
                    &date,
                    None,
                    0,
                    &used,
                )
                .map(Some)
            },
            |_, path| {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                written.push(path.strip_prefix(dir.path()).unwrap().to_path_buf());
                Ok(())
            },
        );
        assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
        assert_eq!(written[0].parent().unwrap(), Path::new("Photo.tiff"));
        assert_eq!(written[1], Path::new("Photo_1.tiff"));
    }

    /// A later recipe of the same photo names its file after the earlier
    /// ones wrote theirs, mask files included (UT batch export, F10 review):
    /// planned all at once, the second recipe took the name of the first
    /// one's mask file and failed its no-clobber write.
    #[test]
    fn each_recipe_is_named_after_the_files_of_the_recipes_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let target = |template: &str| ExportTarget {
            output_folder_or_file: dir.path().to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: serde_json::from_value(serde_json::json!({
                "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                "filenameTemplate": template, "exportMasks": true,
            }))
            .unwrap(),
            output_format: "jpg".to_string(),
            tracking: None,
        };
        let targets = [
            target("{original_filename}"),
            target("{original_filename}_mask_0_image"),
        ];
        let item = PhotoItem {
            global_index: 0,
            image_path_str: "/photos/foo.NEF",
            appearance_count: 1,
            explicit_vc: None,
            total_paths: 2,
        };
        let used = std::sync::Mutex::new(UsedPaths::default());
        let date = jiff::Timestamp::now();
        let mut written = Vec::new();
        let results = export_in_turn(
            [0, 1],
            |t| {
                plan_output_path(
                    &targets[t],
                    &item,
                    Path::new("/photos/foo.NEF"),
                    &date,
                    None,
                    1,
                    &used,
                )
                .map(Some)
            },
            |t, path| {
                let mut files = vec![path.to_path_buf()];
                if t == 0 {
                    files.push(dir.path().join("foo_mask_0_image.jpg"));
                }
                for file in files {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&file)
                        .map_err(|e| format!("{}: {e}", file.display()))?;
                    written.push(file.file_name().unwrap().to_string_lossy().into_owned());
                }
                Ok(())
            },
        );
        assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
        assert_eq!(
            written,
            ["foo.jpg", "foo_mask_0_image.jpg", "foo_mask_0_image_1.jpg"]
        );
    }

    /// A photo of [`export_side_by_side`].
    struct SideBySidePhoto {
        /// Before the photo reaches its naming (loading, its denoise model).
        before_naming: std::time::Duration,
        /// Its render.
        render: std::time::Duration,
        fails_before_writing: bool,
    }

    /// Exports `photos`, each an original named `source_name` on its own
    /// card, with one Keep both recipe per entry of `subfolders` (`{orig_base}`
    /// into the export folder `out`), at most `workers` photos at once.
    /// Each photo goes through what `export_photo` does with its names:
    /// reserved in its turn, each recipe claimed and its folder created
    /// right before its file is written, the unclaimed given back at its
    /// end. Returns each photo's files by recipe, relative to `out`.
    fn export_side_by_side(
        workers: usize,
        photos: &[SideBySidePhoto],
        source_name: &str,
        subfolders: &[Option<&str>],
    ) -> Vec<Vec<Option<String>>> {
        use super::{NameTurn, NameTurns, Planned, create_export_folder, output_family};

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let targets: Vec<_> = subfolders
            .iter()
            .map(|subfolder| ExportTarget {
                output_folder_or_file: out.to_string_lossy().into_owned(),
                is_explicit_file_path: false,
                confirmed: None,
                base_origin_folders: Vec::new(),
                export_settings: serde_json::from_value(serde_json::json!({
                    "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                    "existingFiles": "keepBoth", "nameTemplate": "{orig_base}",
                    "subfolder": subfolder,
                }))
                .unwrap(),
                output_format: "jpg".to_string(),
                tracking: None,
            })
            .collect();
        let used = std::sync::Mutex::new(UsedPaths::default());
        let turns = std::sync::Arc::new(NameTurns::default());
        let sources: Vec<_> = (0..photos.len())
            .map(|i| dir.path().join(format!("card{i}")).join(source_name))
            .collect();
        let date = jiff::Timestamp::now();
        let export = |index: usize, turn: NameTurn| {
            let photo = &photos[index];
            let source = &sources[index];
            let item = PhotoItem {
                global_index: index,
                image_path_str: source.to_str().unwrap(),
                appearance_count: 1,
                explicit_vc: None,
                total_paths: photos.len(),
            };
            let planned = PlannedFiles::default();
            let compute = |recipe: usize, own: &[std::path::PathBuf]| {
                super::plan_output_path_with_reservation(
                    &targets[recipe],
                    &item,
                    source,
                    &date,
                    None,
                    0,
                    &used,
                    "",
                    || "inputs",
                    &History {
                        records: &|| None,
                        is_original: &|_| false,
                    },
                    false,
                    true,
                    own,
                )
            };
            std::thread::sleep(photo.before_naming);
            turn.in_turn(|| {
                for (recipe, target) in targets.iter().enumerate() {
                    if let Ok(Planned::Write { path, .. }) =
                        planned.once(recipe, || compute(recipe, &[]))
                    {
                        planned.reserved_ahead(recipe, output_family(target, 0, &path));
                    }
                }
            });
            std::thread::sleep(photo.render);
            let written = targets
                .iter()
                .enumerate()
                .map(|(recipe, target)| {
                    (!photo.fails_before_writing).then(|| {
                        let plan = planned
                            .claim(
                                recipe,
                                &used,
                                |own| compute(recipe, own),
                                |plan| output_family(target, 0, plan.path()),
                            )
                            .unwrap();
                        let Planned::Write { path, slot, .. } = plan else {
                            panic!("Keep both writes");
                        };
                        create_export_folder(target, &slot).unwrap();
                        std::fs::write(&path, format!("photo {index}")).unwrap();
                        path.strip_prefix(&out)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned()
                    })
                })
                .collect();
            turn.release_unclaimed(&planned, &used);
            written
        };
        // As the dispatch loop: photos start in batch order, at most
        // `workers` at once, each taking its turn as it is dispatched.
        let slots = std::sync::Mutex::new(workers);
        let freed = std::sync::Condvar::new();
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..photos.len())
                .map(|index| {
                    *freed
                        .wait_while(slots.lock().unwrap(), |free| *free == 0)
                        .unwrap() -= 1;
                    let turn = NameTurn::new(&turns, index);
                    let (export, slots, freed) = (&export, &slots, &freed);
                    scope.spawn(move || {
                        let written = export(index, turn);
                        *slots.lock().unwrap() += 1;
                        freed.notify_all();
                        written
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        })
    }

    /// Photos of one batch named alike (`x.CR3` from two folders, Keep
    /// both) get their `_1` in batch order whatever the number of workers
    /// and whichever photo reaches its naming or finishes first; a photo
    /// that fails before its file gives its name back, as with one worker
    /// (G74 EXPN1).
    #[test]
    fn photos_named_alike_are_numbered_in_batch_order_with_any_number_of_workers() {
        use SideBySidePhoto as Photo;
        use std::time::Duration;

        let run = |workers: usize, photos: &[Photo]| -> Vec<Option<String>> {
            export_side_by_side(workers, photos, "x.CR3", &[Some("web")])
                .into_iter()
                .map(|mut recipes| recipes.remove(0))
                .collect()
        };
        let quick = Duration::from_millis(0);
        let slow = Duration::from_millis(150);
        // The first photo reaches its naming and finishes after the second.
        let first_slow = [
            Photo {
                before_naming: slow,
                render: slow,
                fails_before_writing: false,
            },
            Photo {
                before_naming: quick,
                render: quick,
                fails_before_writing: false,
            },
        ];
        let in_batch_order = [
            Some("web/x.jpg".to_string()),
            Some("web/x_1.jpg".to_string()),
        ];
        for workers in [1, 2] {
            assert_eq!(
                run(workers, &first_slow),
                in_batch_order,
                "{workers} worker(s)"
            );
        }
        // The first fails before its file: with one worker the second
        // takes the free name, as before.
        let first_fails = [
            Photo {
                before_naming: quick,
                render: quick,
                fails_before_writing: true,
            },
            Photo {
                before_naming: quick,
                render: quick,
                fails_before_writing: false,
            },
        ];
        assert_eq!(run(1, &first_fails), [None, Some("web/x.jpg".to_string())]);
        // With two workers the first fails while the second, named after
        // it, still renders: the third must not take the first's name and
        // come before the second.
        let first_fails_beside_second = [
            Photo {
                before_naming: quick,
                render: slow,
                fails_before_writing: true,
            },
            Photo {
                before_naming: quick,
                render: slow * 3,
                fails_before_writing: false,
            },
            Photo {
                before_naming: quick,
                render: quick,
                fails_before_writing: false,
            },
        ];
        assert_eq!(
            run(2, &first_fails_beside_second),
            [
                None,
                Some("web/x_1.jpg".to_string()),
                Some("web/x_2.jpg".to_string())
            ]
        );
    }

    /// A recipe whose subfolder is named like a file (`{orig}` of
    /// `client.jpg`: a folder `client.jpg/`) reserves that folder with its
    /// file's name, so a second recipe writing `client.jpg` to the export
    /// folder is numbered past it in batch order, with two workers as with
    /// one, also when the first photo reaches its naming and finishes after
    /// the second (G74 EXPN3).
    #[test]
    fn folders_a_recipe_creates_are_reserved_with_its_names_with_any_number_of_workers() {
        use std::time::Duration;

        let slow = Duration::from_millis(150);
        let quick = Duration::from_millis(0);
        let first_slow = [
            SideBySidePhoto {
                before_naming: slow,
                render: slow,
                fails_before_writing: false,
            },
            SideBySidePhoto {
                before_naming: quick,
                render: quick,
                fails_before_writing: false,
            },
        ];
        let named = |files: [&str; 2]| files.map(|file| Some(file.to_string())).to_vec();
        // A camera's upper-case extension: the folder `client.JPG/` holds
        // `client.jpg` where they are one name (macOS and Windows volumes);
        // on a case-sensitive volume the second photo's root file is
        // numbered past the first one's alone.
        let probe = tempfile::tempdir().unwrap();
        let one_name = super::ignores_case(&probe.path().join("x"));
        for original in ["client.jpg", "client.JPG"] {
            let roots = if original == "client.JPG" && !one_name {
                ["client.jpg", "client_1.jpg"]
            } else {
                ["client_1.jpg", "client_2.jpg"]
            };
            let in_batch_order = vec![
                named([&format!("{original}/client.jpg"), roots[0]]),
                named([&format!("{original}/client_1.jpg"), roots[1]]),
            ];
            for workers in [1, 2] {
                assert_eq!(
                    export_side_by_side(workers, &first_slow, original, &[Some("{orig}"), None]),
                    in_batch_order,
                    "{original}, {workers} worker(s)"
                );
            }
        }
    }

    /// A folder the run will create is met as that folder on disk would
    /// be, not as a name another photo of the run took (review of EXPN3):
    /// the choice for existing files applies to it, and a file already on
    /// disk at its name is still reported to the Ask preflight as existing.
    #[test]
    fn a_folder_the_run_creates_is_met_as_one_on_disk() {
        use super::{ExistingFiles, Outcome, Planned};
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let source = dir.path().join("card").join("client.jpg");
        let item = PhotoItem {
            global_index: 0,
            image_path_str: source.to_str().unwrap(),
            appearance_count: 1,
            explicit_vc: None,
            total_paths: 1,
        };
        let date = jiff::Timestamp::now();
        let target = |subfolder: Option<&str>, policy: ExistingFiles| ExportTarget {
            output_folder_or_file: out.to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: {
                let mut settings: rawtonic_export::export_processing::ExportSettings =
                    serde_json::from_value(serde_json::json!({
                        "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                        "nameTemplate": "{orig_base}", "subfolder": subfolder,
                    }))
                    .unwrap();
                settings.existing_files = policy;
                settings
            },
            output_format: "jpg".to_string(),
            tracking: None,
        };
        // Recipe `{orig}` (folder `client.jpg/`), then one at the root.
        let plan_root = |policy: ExistingFiles, used: UsedPaths| {
            let used = std::sync::Mutex::new(used);
            let plan = |target: &ExportTarget| {
                super::plan_output_path(
                    target,
                    &item,
                    &source,
                    &date,
                    None,
                    0,
                    &used,
                    "",
                    || "inputs",
                    &History {
                        records: &|| None,
                        is_original: &|_| false,
                    },
                    false,
                )
                .unwrap()
            };
            plan(&target(Some("{orig}"), policy));
            plan(&target(None, policy))
        };
        // Only the folder: Skip skips the root recipe, as when the folder
        // was created first; Keep both numbers it.
        assert!(matches!(
            plan_root(ExistingFiles::Skip, UsedPaths::default()),
            Planned::Skip {
                outcome: Outcome::SkippedExists,
                ..
            }
        ));
        assert_eq!(
            plan_root(ExistingFiles::KeepBoth, UsedPaths::default()).path(),
            out.join("client_1.jpg")
        );
        // The Ask preflight meets what is on disk before the export: no
        // folder yet, nothing to ask about (review r2 of EXPN3).
        let Planned::Write { kept, path, .. } = plan_root(
            ExistingFiles::ReplaceIfChanged,
            UsedPaths::holding_no_folders(),
        ) else {
            panic!("a free name is written");
        };
        assert_eq!((kept, path), (None, out.join("client.jpg")));
        // An earlier export's `client.jpg` on disk (the folder cannot be
        // created): it is met as an existing file, in the run and in the
        // preflight, so Ask asks about it.
        std::fs::write(out.join("client.jpg"), b"earlier").unwrap();
        for used in [UsedPaths::default(), UsedPaths::holding_no_folders()] {
            let Planned::Write { kept, path, .. } =
                plan_root(ExistingFiles::ReplaceIfChanged, used)
            else {
                panic!("an unknown file is kept");
            };
            assert_eq!(kept, Some(Outcome::KeptBoth));
            assert_eq!(path, out.join("client_1.jpg"));
        }
        assert!(matches!(
            plan_root(ExistingFiles::Skip, UsedPaths::default()),
            Planned::Skip {
                outcome: Outcome::SkippedExists,
                ..
            }
        ));
    }

    /// A folder stays reserved while any file reserved inside it does.
    #[test]
    fn used_paths_reserve_the_folders_of_their_files() {
        let mut used = UsedPaths::default();
        let (a, b) = (Path::new("/out/f/a.jpg"), Path::new("/out/f/b.jpg"));
        used.insert(a.to_path_buf());
        used.insert(a.to_path_buf());
        used.insert(b.to_path_buf());
        assert!(used.holds_folder(Path::new("/out/f")));
        assert!(!used.contains(Path::new("/out/f")), "a folder, not a file");
        assert!(
            !UsedPaths::holding_no_folders().holds_folder(Path::new("/out/f")),
            "the preflight holds no folders"
        );
        used.remove(a);
        assert!(used.holds_folder(Path::new("/out/f")), "b is still inside");
        used.remove(a);
        assert!(
            used.holds_folder(Path::new("/out/f")),
            "a was given back once"
        );
        used.remove(b);
        assert!(!used.holds_folder(Path::new("/out/f")));
        assert!(!used.holds_folder(Path::new("/out")));
        assert_eq!(used.len(), 0);
        // Alike but for case: held as the folder on disk would hold it.
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("Out");
        std::fs::create_dir(&out).unwrap();
        used.insert(out.join("client.JPG").join("client.jpg"));
        let folder_on_disk = {
            std::fs::create_dir(out.join("client.JPG")).unwrap();
            let met = out.join("client.jpg").symlink_metadata().is_ok();
            std::fs::remove_dir(out.join("client.JPG")).unwrap();
            met
        };
        assert_eq!(super::ignores_case(&out.join("client.jpg")), folder_on_disk);
        assert_eq!(used.holds_folder(&out.join("client.jpg")), folder_on_disk);
        // File names are compared as named.
        assert!(!used.contains(&out.join("client.JPG").join("CLIENT.jpg")));
    }

    /// Names reserved ahead are planned again right before the file is
    /// written (review of EXPN1): a folder created at a recipe's reserved
    /// name since it was reserved (by another program; the run's own
    /// folders are reserved with their files, EXPN3) numbers that recipe,
    /// as when names were given right before each file, instead of failing
    /// its publication; a reserved name nothing else took is kept.
    #[test]
    fn a_name_reserved_ahead_is_planned_again_before_its_file_is_written() {
        use super::{Planned, create_export_folder, output_family};
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let target = |subfolder: Option<&str>| ExportTarget {
            output_folder_or_file: out.to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: serde_json::from_value(serde_json::json!({
                "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                "existingFiles": "keepBoth", "nameTemplate": "{orig_base}",
                "subfolder": subfolder,
            }))
            .unwrap(),
            output_format: "jpg".to_string(),
            tracking: None,
        };
        let targets = [target(Some("{orig}")), target(None)];
        let source = dir.path().join("client.jpg");
        let item = PhotoItem {
            global_index: 0,
            image_path_str: source.to_str().unwrap(),
            appearance_count: 1,
            explicit_vc: None,
            total_paths: 1,
        };
        let used = std::sync::Mutex::new(UsedPaths::default());
        let date = jiff::Timestamp::now();
        let planned = PlannedFiles::default();
        let compute = |recipe: usize, own: &[std::path::PathBuf]| {
            super::plan_output_path_with_reservation(
                &targets[recipe],
                &item,
                &source,
                &date,
                None,
                0,
                &used,
                "",
                || "inputs",
                &History {
                    records: &|| None,
                    is_original: &|_| false,
                },
                false,
                true,
                own,
            )
        };
        for (recipe, target) in targets.iter().enumerate() {
            let plan = planned.once(recipe, || compute(recipe, &[])).unwrap();
            planned.reserved_ahead(recipe, output_family(target, 0, plan.path()));
        }
        assert_eq!(
            planned.get(1).unwrap().path(),
            out.join("client_1.jpg"),
            "the folder recipe 0 will create is reserved with its file"
        );
        let claim = |recipe: usize| {
            planned
                .claim(
                    recipe,
                    &used,
                    |own| compute(recipe, own),
                    |plan| output_family(&targets[recipe], 0, plan.path()),
                )
                .unwrap()
        };
        let Planned::Write { path, slot, .. } = claim(0) else {
            panic!("Keep both writes");
        };
        assert_eq!(path, out.join("client.jpg").join("client.jpg"));
        create_export_folder(&targets[0], &slot).unwrap();
        std::fs::write(&path, b"first").unwrap();
        // Another program creates a folder at recipe 1's reserved name.
        std::fs::create_dir(out.join("client_1.jpg")).unwrap();
        assert_eq!(claim(1).path(), out.join("client_2.jpg"));
        assert!(
            !used.lock().unwrap().contains(&out.join("client_1.jpg")),
            "the name it no longer needs is given back"
        );
        assert_eq!(claim(1).path(), out.join("client_2.jpg"), "a retry");
    }

    /// Photos export side by side: a recipe of a later photo may be named
    /// before an earlier photo's recipe wrote its mask files. Their names are
    /// reserved with the main file, so neither takes the other's (review of
    /// F10: recipe B's `Photo_2_mask_0_image` against recipe A's `Photo_2`
    /// with separate masks).
    #[test]
    fn a_retry_exports_into_the_file_its_first_attempt_reserved() {
        let dir = tempfile::tempdir().unwrap();
        let used = std::sync::Mutex::new(UsedPaths::default());
        let target = ExportTarget {
            output_folder_or_file: dir.path().to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: serde_json::from_value(serde_json::json!({
                "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
            }))
            .unwrap(),
            output_format: "jpg".to_string(),
            tracking: None,
        };
        let source = dir.path().join("a.CR3");
        let item = PhotoItem {
            global_index: 0,
            image_path_str: "a.CR3",
            appearance_count: 1,
            explicit_vc: None,
            total_paths: 2,
        };
        let date = jiff::Timestamp::now();
        let planned = PlannedFiles::default();
        let plan = || {
            super::plan_output_path(
                &target,
                &item,
                &source,
                &date,
                None,
                0,
                &used,
                "a.CR3",
                || "inputs",
                &History {
                    records: &|| None,
                    is_original: &|_| false,
                },
                true,
            )
        };
        let first = planned.once(0, plan).unwrap();
        let again = planned.once(0, plan).unwrap();
        assert_eq!(first, again, "no _1 name for the retry");
        let first = first.path().to_path_buf();
        assert_eq!(first.file_name().unwrap(), "a_edited.jpg");
        assert!(planned.unpublished(0) && planned.unpublished(1));
        std::fs::write(&first, b"published").unwrap();
        assert!(!planned.unpublished(0), "its file is there: not again");
        let other = plan_output_path(&target, &item, &source, &date, None, 0, &used).unwrap();
        assert_ne!(other, first, "the reservation still holds for others");
    }

    /// Save As from the Export dialog (one photo, `customFolder`, no
    /// subfolder) goes to the named file through the same no-clobber
    /// publication as a folder export: a file that appears there after
    /// planning is never written over, and the bytes equal the folder
    /// export's with the same settings.
    /// Save As over a file the user confirmed replacing in the save panel:
    /// that file, still as it was, is replaced atomically whatever "If a
    /// file exists" says, by the same bytes a folder export writes; one
    /// changed since is not; the photo, its sidecar and a library's photo
    /// are refused; a folder export ignores any confirmation.
    #[test]
    fn save_as_replaces_only_the_file_the_user_confirmed() {
        use super::{Planned, Replacing, confirm_replace};
        use rawtonic_export::existing_files::Outcome;
        use rawtonic_export::export_processing::encode_export;

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("a.CR3");
        rawtonic_fs::atomic_write(&raw, b"original RAW").unwrap();
        let sidecar = dir.path().join("a.xmp");
        rawtonic_fs::atomic_write(&sidecar, b"<xmp/>").unwrap();
        let library_photo = dir.path().join("b.jpg");
        rawtonic_fs::atomic_write(&library_photo, b"a library's JPEG").unwrap();
        let delivery = dir.path().join("delivery");
        std::fs::create_dir(&delivery).unwrap();
        let print = delivery.join("print.jpg");
        std::fs::write(&print, b"another program's print").unwrap();
        let is_original = |path: &std::path::Path| path == library_photo;
        let request = |file: &std::path::Path,
                       confirmed: bool|
         -> crate::export_queue::ExportRequest {
            serde_json::from_value(serde_json::json!({
                "paths": [raw.to_str().unwrap()], "outputFolderOrFile": file.to_str().unwrap(),
                "isExplicitFilePath": true, "replaceConfirmed": confirmed,
                "baseOriginFolders": [], "exportSettings": {"jpegQuality": 83, "keepMetadata": false, "stripGps": false},
                "outputFormat": "jpg", "currentEditPath": null, "currentEditAdjustments": null,
                "library": "noLibrary",
            }))
            .unwrap()
        };
        // Submitted with the stamp the panel's return gave (the interface
        // asks `save_as_target_stamp` right then).
        let submit = |file: &std::path::Path, panel: Option<String>| {
            let mut asked = request(file, true);
            asked.panel_stamp = panel;
            confirm_replace(&mut asked, &is_original).map(|()| asked.confirmed_file)
        };
        let stamp_of = |file: &std::path::Path| {
            submit(
                file,
                super::stamp_save_target(file.to_string_lossy().into_owned()),
            )
        };
        let settings = |choice: &str| {
            serde_json::from_value(serde_json::json!({
                "jpegQuality": 83, "keepMetadata": false, "stripGps": false,
                "nameTemplate": "{orig_base}", "destinationType": "customFolder",
                "preserveFolders": false, "subfolder": "", "existingFiles": choice,
            }))
            .unwrap()
        };
        let target = |file: &std::path::Path, choice: &str, confirmed| ExportTarget {
            output_folder_or_file: file.to_string_lossy().into_owned(),
            is_explicit_file_path: true,
            confirmed,
            base_origin_folders: Vec::new(),
            export_settings: settings(choice),
            output_format: "jpg".to_string(),
            tracking: None,
        };
        let date = jiff::Timestamp::now();
        let plan = |target: &ExportTarget, masks: usize| {
            let used = std::sync::Mutex::new(UsedPaths::default());
            let item = PhotoItem {
                global_index: 0,
                image_path_str: raw.to_str().unwrap(),
                appearance_count: 1,
                explicit_vc: None,
                total_paths: 1,
            };
            super::plan_output_path(
                target,
                &item,
                &raw,
                &date,
                None,
                masks,
                &used,
                "a.CR3\nkey",
                || "inputs",
                &History {
                    records: &|| None,
                    is_original: &is_original,
                },
                true,
            )
        };
        let encode = |target: &ExportTarget| {
            let mut image = image::RgbImage::new(16, 8);
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                *pixel = image::Rgb([(x * 15) as u8, (y * 30) as u8, 128]);
            }
            encode_export(
                image::DynamicImage::ImageRgb8(image),
                &target.output_format,
                &target.export_settings,
                None,
            )
            .unwrap()
        };
        let protected = |path: &std::path::Path| super::save_as_protected(path, &raw, &is_original);

        // Without the panel's confirmation, or at a free name, nothing is
        // confirmed; a stamp the interface sends is dropped.
        let mut unconfirmed = request(&print, false);
        unconfirmed.confirmed_file = Some(rawtonic_fs::ConfirmedFile::read(&print).unwrap());
        unconfirmed.panel_stamp = super::stamp_save_target(print.to_string_lossy().into_owned());
        confirm_replace(&mut unconfirmed, &is_original).unwrap();
        assert_eq!(unconfirmed.confirmed_file, None);
        assert_eq!(stamp_of(&delivery.join("free.jpg")).unwrap(), None);
        // A free name when the panel returned, taken before submission (a
        // sync client): the panel asked about nothing, nothing is confirmed.
        assert_eq!(submit(&print, None).unwrap(), None);
        // Changed between the panel's return and submission: not confirmed.
        let panel = super::stamp_save_target(print.to_string_lossy().into_owned());
        std::fs::write(&print, b"another program's print, synced").unwrap();
        assert_eq!(submit(&print, panel).unwrap(), None);
        assert_eq!(submit(&print, Some("not a stamp".into())).unwrap(), None);

        // Confirmed: replaced whatever the recipe's choice, reported so.
        let confirmed = stamp_of(&print).unwrap();
        assert!(confirmed.is_some());
        for choice in ["keepBoth", "skip", "replaceIfChanged", "ask"] {
            let planned = plan(&target(&print, choice, confirmed.clone()), 0).unwrap();
            assert_eq!(planned.path(), print, "{choice}");
            assert_eq!(planned.outcome(), Outcome::Replaced, "{choice}");
        }
        let save_as = target(&print, "keepBoth", confirmed);
        let Planned::Write { replace, .. } = plan(&save_as, 0).unwrap() else {
            unreachable!()
        };
        assert!(matches!(replace, Some(Replacing::Confirmed(_))));
        // Changed between planning and the swap (a sync client): refused,
        // the file stays as it is and no temporary file is left.
        std::fs::write(&print, b"retouched meanwhile, longer").unwrap();
        assert!(
            super::publish_with(
                replace.as_ref(),
                "a.CR3\nkey",
                &|_| false,
                &protected,
                &|| false
            )
            .write_export(&print, encode(&save_as))
            .is_err()
        );
        assert_eq!(
            std::fs::read(&print).unwrap(),
            b"retouched meanwhile, longer"
        );
        // Changed since it was confirmed: not replaced; the recipe's choice
        // applies as to any file found there (Keep both numbers it).
        assert_eq!(
            plan(&save_as, 0).unwrap().path(),
            delivery.join("print_1.jpg")
        );

        // Confirmed again and swapped in: the folder export's bytes.
        let save_as = target(&print, "keepBoth", stamp_of(&print).unwrap());
        let planned = plan(&save_as, 0).unwrap();
        let Planned::Write { replace, .. } = &planned else {
            unreachable!()
        };
        super::publish_with(
            replace.as_ref(),
            "a.CR3\nkey",
            &|_| false,
            &protected,
            &|| false,
        )
        .write_export(&print, encode(&save_as))
        .unwrap();
        let folder = ExportTarget {
            output_folder_or_file: delivery.to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            ..target(&print, "keepBoth", None)
        };
        let folder_output = plan(&folder, 0).unwrap();
        assert_eq!(folder_output.path(), delivery.join("a.jpg"));
        super::publish_with(None, "a.CR3\nkey", &|_| false, &|_| false, &|| false)
            .write_export(folder_output.path(), encode(&folder))
            .unwrap();
        assert_eq!(
            std::fs::read(&print).unwrap(),
            std::fs::read(delivery.join("a.jpg")).unwrap()
        );
        let mut names: Vec<_> = std::fs::read_dir(&delivery)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["a.jpg", "print.jpg"]);

        // A folder export ignores a confirmation: its file is numbered.
        let stamp = rawtonic_fs::ConfirmedFile::read(&delivery.join("a.jpg")).unwrap();
        for (choice, outcome) in [
            ("keepBoth", Outcome::Written),
            ("skip", Outcome::SkippedExists),
            ("replaceIfChanged", Outcome::KeptBoth),
        ] {
            let folder = ExportTarget {
                confirmed: Some(stamp.clone()),
                ..ExportTarget {
                    export_settings: settings(choice),
                    ..folder.clone()
                }
            };
            assert_eq!(plan(&folder, 0).unwrap().outcome(), outcome, "{choice}");
        }

        // With separate mask files, a mask file in the way was not asked
        // about: the whole family is numbered instead.
        std::fs::write(delivery.join("print_mask_0_alpha.png"), b"mask").unwrap();
        let masked = ExportTarget {
            export_settings: rawtonic_export::export_processing::ExportSettings {
                export_masks: true,
                ..settings("keepBoth")
            },
            ..target(&print, "keepBoth", stamp_of(&print).unwrap())
        };
        assert_eq!(
            plan(&masked, 1).unwrap().path(),
            delivery.join("print_1.jpg")
        );

        // The photo (also through a symlinked folder or a hard link), its
        // sidecar, a camera RAW written as `.TIF` and a library's photo:
        // refused at submission, when planned and when published.
        let camera_tif = delivery.join("CF000123.TIF");
        let mut iiq = b"II*\0\x08\0\0\0IIII".to_vec();
        iiq.resize(512, 0);
        std::fs::write(&camera_tif, &iiq).unwrap();
        assert!(crate::formats::is_raw_file(&camera_tif));
        let hard_link = delivery.join("a copy.jpg");
        let unmanaged = dir.path().join("scan.jpg");
        std::fs::write(&unmanaged, b"an unmanaged JPEG").unwrap();
        std::fs::hard_link(&raw, &hard_link).unwrap();
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut own_files = vec![
            raw.clone(),
            sidecar.clone(),
            library_photo.clone(),
            camera_tif.clone(),
            hard_link.clone(),
        ];
        #[cfg(unix)]
        {
            let folder_link = dir.path().join("linked folder");
            std::os::unix::fs::symlink(dir.path(), &folder_link).unwrap();
            own_files.push(folder_link.join("a.CR3"));
            // An unmanaged JPEG opened directly and named through the link.
            assert!(super::save_as_protected(
                &folder_link.join("scan.jpg"),
                &unmanaged,
                &|_| false
            ));
            assert!(super::save_as_protected(
                &folder_link.join("scan.xmp"),
                &unmanaged,
                &|_| false
            ));
        }
        for own in &own_files {
            let error = stamp_of(own).unwrap_err();
            assert!(error.contains("does not replace"), "{error}");
            let stamp = rawtonic_fs::ConfirmedFile::read(own).unwrap();
            assert!(plan(&target(own, "keepBoth", Some(stamp.clone())), 0).is_err());
            assert!(
                super::publish_with(
                    Some(&Replacing::Confirmed(stamp)),
                    "a.CR3\nkey",
                    &|_| false,
                    &protected,
                    &|| false
                )
                .write_with(own, |file| std::io::Write::write_all(file, b"jpeg"))
                .is_err()
            );
        }
        assert_eq!(std::fs::read(&raw).unwrap(), b"original RAW");
        assert_eq!(std::fs::read(&camera_tif).unwrap(), iiq);
        // A TIFF that cannot be read to tell an image from a camera RAW is
        // not replaced either; one that is positively an image is.
        let rgb_tif = delivery.join("print.tif");
        image::RgbImage::new(4, 4).save(&rgb_tif).unwrap();
        assert!(!super::save_as_protected(&rgb_tif, &raw, &|_| false));
        // A TIFF whose directory cannot be read (damaged, sensor data
        // perhaps still there): not positively an image, not replaced.
        let damaged = delivery.join("damaged.tif");
        let mut bytes = b"II*\0\xff\xff\xff\x7f".to_vec();
        bytes.resize(256, 0xAB);
        std::fs::write(&damaged, &bytes).unwrap();
        assert!(super::save_as_protected(&damaged, &raw, &|_| false));
        // A confirmed TIFF moved away before the export ran: its name is
        // free and written as any free name (no false refusal).
        let moved = delivery.join("moved.tif");
        image::RgbImage::new(4, 4).save(&moved).unwrap();
        let mut tif_target = target(&moved, "keepBoth", stamp_of(&moved).unwrap());
        tif_target.output_format = "tiff".into();
        std::fs::remove_file(&moved).unwrap();
        let planned = plan(&tif_target, 0).unwrap();
        assert_eq!(planned.path(), moved);
        assert_eq!(planned.outcome(), Outcome::Written);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&rgb_tif, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::File::open(&rgb_tif).is_err() {
                assert!(super::save_as_protected(&rgb_tif, &raw, &|_| false));
            }
            std::fs::set_permissions(&rgb_tif, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        assert_eq!(std::fs::read(&sidecar).unwrap(), b"<xmp/>");
        assert_eq!(std::fs::read(&library_photo).unwrap(), b"a library's JPEG");
    }

    #[test]
    fn save_as_publishes_the_named_file_without_clobbering_like_a_folder_export() {
        use rawtonic_export::export_processing::encode_export;

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("a.CR3");
        rawtonic_fs::atomic_write(&raw, b"original RAW").unwrap();
        let delivery = dir.path().join("delivery");
        std::fs::create_dir(&delivery).unwrap();
        let settings = serde_json::json!({
            "jpegQuality": 83, "keepMetadata": false, "stripGps": false,
            "nameTemplate": "{orig_base}", "destinationType": "customFolder",
            "preserveFolders": false, "subfolder": "",
        });
        let folder_target = ExportTarget {
            output_folder_or_file: delivery.to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: serde_json::from_value(settings).unwrap(),
            output_format: "jpg".to_string(),
            tracking: None,
        };
        let named = delivery.join("client a.jpg");
        let save_as = ExportTarget {
            output_folder_or_file: named.to_string_lossy().into_owned(),
            is_explicit_file_path: true,
            confirmed: None,
            ..folder_target.clone()
        };
        let date = jiff::Timestamp::now();
        let plan = |target: &ExportTarget| {
            let used = std::sync::Mutex::new(UsedPaths::default());
            let item = PhotoItem {
                global_index: 0,
                image_path_str: raw.to_str().unwrap(),
                appearance_count: 1,
                explicit_vc: None,
                total_paths: 1,
            };
            plan_output_path(target, &item, &raw, &date, None, 0, &used).unwrap()
        };
        let encode = |target: &ExportTarget| {
            let mut image = image::RgbImage::new(16, 8);
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                *pixel = image::Rgb([(x * 15) as u8, (y * 30) as u8, 128]);
            }
            encode_export(
                image::DynamicImage::ImageRgb8(image),
                &target.output_format,
                &target.export_settings,
                None,
            )
            .unwrap()
        };
        let key = "a.CR3\nkey";

        // The named file is the planned output, as the dialog named it.
        let output = plan(&save_as);
        assert_eq!(output, named);
        // Another program creates that file between planning and writing:
        // the worker's publication refuses it and leaves it as it is.
        std::fs::write(&named, b"other program").unwrap();
        assert!(
            super::publish_with(None, key, &|_| false, &|_| false, &|| false)
                .write_export(&output, encode(&save_as))
                .is_err()
        );
        assert_eq!(std::fs::read(&named).unwrap(), b"other program");
        std::fs::remove_file(&named).unwrap();

        // Free again: written, byte for byte the folder export's file.
        super::publish_with(None, key, &|_| false, &|_| false, &|| false)
            .write_export(&plan(&save_as), encode(&save_as))
            .unwrap();
        let folder_output = plan(&folder_target);
        assert_eq!(folder_output, delivery.join("a.jpg"));
        super::publish_with(None, key, &|_| false, &|_| false, &|| false)
            .write_export(&folder_output, encode(&folder_target))
            .unwrap();
        assert_eq!(
            std::fs::read(&named).unwrap(),
            std::fs::read(&folder_output).unwrap()
        );
        // No temporary or staging file is left beside them.
        let mut names: Vec<_> = std::fs::read_dir(&delivery)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["a.jpg", "client a.jpg"]);

        // With separate mask files, a mask image of another export at the
        // named file's mask names numbers the whole family before anything
        // is written (it used to publish the main file, then fail).
        let mut masked = save_as.clone();
        masked.export_settings.export_masks = true;
        masked.output_folder_or_file = delivery.join("client b.jpg").to_string_lossy().into_owned();
        let foreign_alpha = delivery.join("client b_mask_0_alpha.png");
        std::fs::write(&foreign_alpha, b"other export's mask").unwrap();
        let used = std::sync::Mutex::new(UsedPaths::default());
        let item = PhotoItem {
            global_index: 0,
            image_path_str: raw.to_str().unwrap(),
            appearance_count: 1,
            explicit_vc: None,
            total_paths: 1,
        };
        let output = plan_output_path(&masked, &item, &raw, &date, None, 1, &used).unwrap();
        assert_eq!(output, delivery.join("client b_1.jpg"));
        assert_eq!(
            std::fs::read(&foreign_alpha).unwrap(),
            b"other export's mask"
        );
        // A dangling link at a mask name is taken too (publication would
        // refuse it after the render).
        #[cfg(unix)]
        {
            let link = delivery.join("client c_mask_0_alpha.png");
            std::os::unix::fs::symlink(delivery.join("gone.png"), &link).unwrap();
            masked.output_folder_or_file =
                delivery.join("client c.jpg").to_string_lossy().into_owned();
            let used = std::sync::Mutex::new(UsedPaths::default());
            let output = plan_output_path(&masked, &item, &raw, &date, None, 1, &used).unwrap();
            assert_eq!(output, delivery.join("client c_1.jpg"));
        }
        // A CUBE LUT writes no mask files: their names do not collide.
        let mut lut = masked.clone();
        lut.output_format = "cube".into();
        lut.output_folder_or_file = delivery
            .join("client b.cube")
            .to_string_lossy()
            .into_owned();
        let used = std::sync::Mutex::new(UsedPaths::default());
        let output = plan_output_path(&lut, &item, &raw, &date, None, 1, &used).unwrap();
        assert_eq!(output, delivery.join("client b.cube"));
        // The template only proposes the name: one that cannot name this
        // photo does not stop the file named in the dialog.
        let mut untitled = save_as.clone();
        untitled.export_settings.name_template = Some("still life.".into());
        untitled.output_folder_or_file =
            delivery.join("client d.jpg").to_string_lossy().into_owned();
        assert!(
            rawtonic_export::sidecars::export_stem(
                &untitled.export_settings.naming_template(),
                &untitled
                    .export_settings
                    .naming_context(&raw, 1, 1, &date, "jpg", None),
                1,
                None
            )
            .is_err(),
            "the template cannot name the photo"
        );
        assert_eq!(plan(&untitled), delivery.join("client d.jpg"));
        assert_eq!(std::fs::read(&raw).unwrap(), b"original RAW");
    }

    #[test]
    fn exports_with_colliding_templates_preserve_other_originals_and_raw_jpeg_partners() {
        use rawtonic_export::export_processing::encode_export;

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("a.CR3");
        let partner = dir.path().join("a.jpg");
        let other = dir.path().join("b.jpg");
        let originals: [(&Path, &[u8]); 3] = [
            (&raw, b"original RAW"),
            (&partner, b"camera JPEG"),
            (&other, b"another JPEG"),
        ];
        for (path, contents) in originals {
            rawtonic_fs::atomic_write(path, contents).unwrap();
        }

        let mut target = ExportTarget {
            output_folder_or_file: dir.path().to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: serde_json::from_value(serde_json::json!({
                "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                "filenameTemplate": "b", "destinationType": "originalFolder",
            }))
            .unwrap(),
            output_format: "jpg".to_string(),
            tracking: None,
        };
        let used = std::sync::Mutex::new(UsedPaths::default());
        let date = jiff::Timestamp::now();
        let plan = |target: &ExportTarget, source: &Path, global_index, total_paths| {
            let item = PhotoItem {
                global_index,
                image_path_str: source.to_str().unwrap(),
                appearance_count: 1,
                explicit_vc: None,
                total_paths,
            };
            plan_output_path(target, &item, source, &date, None, 0, &used).unwrap()
        };
        let write = |target: &ExportTarget, path: &Path| {
            let image = image::DynamicImage::new_rgb8(2, 2);
            let encoded = encode_export(image, "jpg", &target.export_settings, None).unwrap();
            super::write_export_bytes(path, "jpg", encoded)
        };
        for (index, (source, expected)) in [(&raw, "b_1.jpg"), (&other, "b_2.jpg")]
            .into_iter()
            .enumerate()
        {
            let output = plan(&target, source, index, 2);
            assert_eq!(output, dir.path().join(expected));
            write(&target, &output).unwrap();
        }

        // With only the RAW selected, the camera JPEG in the same folder is also protected.
        target.export_settings = serde_json::from_value(serde_json::json!({
            "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
            "filenameTemplate": "a", "destinationType": "originalFolder",
        }))
        .unwrap();
        let output = plan(&target, &raw, 0, 1);
        assert_eq!(output, dir.path().join("a_1.jpg"));
        write(&target, &output).unwrap();

        // An explicit single-file destination on an original is numbered
        // beside it before rendering (never written over, never a failure
        // at publication).
        target.is_explicit_file_path = true;
        target.export_settings.destination_type = None;
        for (original, expected) in [(&partner, "a_2.jpg"), (&other, "b_3.jpg")] {
            target.output_folder_or_file = original.to_str().unwrap().to_owned();
            let output = plan(&target, &raw, 0, 1);
            assert_eq!(output, dir.path().join(expected));
            write(&target, &output).unwrap();
        }
        for (path, contents) in originals {
            assert_eq!(std::fs::read(path).unwrap(), contents);
        }
    }

    /// Replace if changed asks planning's library-photo guard again right
    /// before the swap: a previous export opened in Develop and given a
    /// saved edit while the new export rendered (its bytes unchanged) is
    /// not replaced, and the next export keeps both (G74 EXPN2).
    #[test]
    fn a_previous_export_edited_while_rendering_is_not_replaced() {
        use super::{Planned, plan_output_path as plan_with};
        use rawtonic_export::existing_files::{ExportRecords, Outcome};

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("a.CR3");
        rawtonic_fs::atomic_write(&raw, b"original RAW").unwrap();
        let own = dir.path().join("a-edited.jpg");
        rawtonic_fs::atomic_write(&own, b"export v1").unwrap();
        let raw_key = raw.to_str().unwrap();
        let records = ExportRecords::open(&dir.path().join("records.sqlite")).unwrap();
        records.record(&own, raw_key, "v1").unwrap();
        let target = ExportTarget {
            output_folder_or_file: dir.path().to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: serde_json::from_value(serde_json::json!({
                "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                "nameTemplate": "{orig_base}-edited", "destinationType": "originalFolder",
                "existingFiles": "replaceIfChanged",
            }))
            .unwrap(),
            output_format: "jpg".to_string(),
            tracking: None,
        };
        // The guard the export uses (`History::is_original` in the run).
        let is_original = |path: &Path| super::library_file(path, &[]);
        let date = jiff::Timestamp::now();
        let plan = || {
            let used = std::sync::Mutex::new(UsedPaths::default());
            let item = PhotoItem {
                global_index: 0,
                image_path_str: raw_key,
                appearance_count: 1,
                explicit_vc: None,
                total_paths: 1,
            };
            let history = History {
                records: &|| Some(&records),
                is_original: &is_original,
            };
            plan_with(
                &target,
                &item,
                &raw,
                &date,
                None,
                0,
                &used,
                raw_key,
                || "v2",
                &history,
                true,
            )
            .unwrap()
        };
        // While it renders: the old JPEG is opened in Develop and an edit
        // saved (its sidecar written, the JPEG's bytes unchanged), on the
        // photo itself or on a virtual copy of it.
        for sidecar in ["a-edited.jpg.rrdata", "a-edited.jpg.0f1e2d.rrdata"] {
            let planned = plan();
            assert_eq!(planned.outcome(), Outcome::Replaced, "{sidecar}");
            let Planned::Write {
                replace: Some(previous),
                ..
            } = &planned
            else {
                unreachable!()
            };
            let sidecar = dir.path().join(sidecar);
            rawtonic_fs::atomic_write(&sidecar, b"{\"adjustments\":{\"exposure\":1}}").unwrap();
            let error =
                super::publish_with(Some(previous), raw_key, &is_original, &|_| false, &|| false)
                    .write_with(&own, |file| std::io::Write::write_all(file, b"export v2"))
                    .unwrap_err();
            assert!(error.to_string().contains("not replaced"), "{error}");
            assert_eq!(std::fs::read(&own).unwrap(), b"export v1");
            let temps: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .filter(|name| rawtonic_fs::temp::is_temp_name(name))
                .collect();
            assert!(temps.is_empty(), "{temps:?}");
            // Exported again: planning keeps both, as for any photo.
            let again = plan();
            assert_eq!(again.outcome(), Outcome::KeptOriginal);
            assert_eq!(again.path(), dir.path().join("a-edited_1.jpg"));
            std::fs::remove_file(&sidecar).unwrap();
        }
        assert_eq!(std::fs::read(&raw).unwrap(), b"original RAW");
    }

    /// "If a file exists": Skip is decided from the folder alone; Replace
    /// if changed replaces only the recorded, unchanged export of the same
    /// photo, and never an original, its camera JPEG or another file.
    #[test]
    fn existing_files_skip_or_replace_only_the_photos_own_previous_export() {
        use super::{Planned, plan_output_path as plan_with};
        use rawtonic_export::existing_files::{ExistingFiles, ExportRecords, Outcome};

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("a.CR3");
        let partner = dir.path().join("a.jpg");
        let other_raw = dir.path().join("b.CR3");
        for (path, contents) in [
            (&raw, &b"original RAW"[..]),
            (&partner, b"camera JPEG"),
            (&other_raw, b"other RAW"),
        ] {
            rawtonic_fs::atomic_write(path, contents).unwrap();
        }
        let records = ExportRecords::open(&dir.path().join("records.sqlite")).unwrap();
        let target = |choice: &str, template: &str| ExportTarget {
            output_folder_or_file: dir.path().to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: serde_json::from_value(serde_json::json!({
                "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                "nameTemplate": template, "destinationType": "originalFolder",
                "existingFiles": choice,
            }))
            .unwrap(),
            output_format: "jpg".to_string(),
            tracking: None,
        };
        let date = jiff::Timestamp::now();
        let plan = |target: &ExportTarget, source: &Path, inputs: &str| {
            let used = std::sync::Mutex::new(UsedPaths::default());
            let item = PhotoItem {
                global_index: 0,
                image_path_str: source.to_str().unwrap(),
                appearance_count: 1,
                explicit_vc: None,
                total_paths: 1,
            };
            let history = History {
                records: &|| Some(&records),
                is_original: &|_| false,
            };
            plan_with(
                target,
                &item,
                source,
                &date,
                None,
                0,
                &used,
                item.image_path_str,
                || inputs,
                &history,
                true,
            )
            .unwrap()
        };
        let raw_key = raw.to_str().unwrap();

        // Skip: the camera JPEG at the name is left alone, nothing rendered.
        assert_eq!(
            plan(&target("skip", "{orig_base}"), &raw, "v1"),
            Planned::Skip {
                path: partner.clone(),
                outcome: Outcome::SkippedExists
            }
        );
        // Replace if changed: the camera JPEG is no export of ours.
        let replace = target("replaceIfChanged", "{orig_base}");
        let planned = plan(&replace, &raw, "v1");
        assert_eq!(planned.outcome(), Outcome::KeptBoth);
        assert_eq!(planned.path(), dir.path().join("a_1.jpg"));
        let numbered = planned.path().to_path_buf();
        rawtonic_fs::atomic_write(&numbered, b"numbered v1").unwrap();
        records
            .record_written(
                &numbered,
                &partner,
                raw_key,
                "v1",
                &super::Written {
                    size: b"numbered v1".len() as u64,
                    sha256: rawtonic_fs::sha256_hex(b"numbered v1"),
                },
            )
            .unwrap();
        assert_eq!(
            plan(&replace, &raw, "v1"),
            Planned::Skip {
                path: numbered.clone(),
                outcome: Outcome::SkippedUnchanged,
            }
        );
        let changed = plan(&replace, &raw, "v2");
        assert_eq!(changed.outcome(), Outcome::Replaced);
        assert_eq!(changed.path(), numbered);

        // Our own export, recorded: unchanged → skipped, changed → replaced.
        let mut export = target("replaceIfChanged", "{orig_base}-edited");
        export.export_settings.export_masks = true;
        let own = dir.path().join("a-edited.jpg");
        assert_eq!(
            plan(&export, &raw, "v1"),
            Planned::Write {
                path: own.clone(),
                slot: own.clone(),
                replace: None,
                kept: None
            }
        );
        rawtonic_fs::atomic_write(&own, b"export v1").unwrap();
        records.record(&own, raw_key, "v1").unwrap();
        assert_eq!(
            plan(&export, &raw, "v1"),
            Planned::Skip {
                path: own.clone(),
                outcome: Outcome::SkippedUnchanged
            }
        );
        let planned = plan(&export, &raw, "v2");
        assert_eq!(planned.outcome(), Outcome::Replaced);
        assert_eq!(planned.path(), own);
        // Published as the export publishes it, with the key it was planned
        // with, and recorded as written: the next run finds it unchanged.
        let Planned::Write {
            replace: Some(previous),
            ..
        } = &planned
        else {
            unreachable!()
        };
        // Masks enabled but no bitmap layers: the main file alone can be replaced.
        let db = dir.path().join("queue.sqlite");
        let q = rawtonic_export::queue::ExportQueue::open(&db).unwrap();
        let id = q
            .enqueue(
                "Replace",
                &serde_json::json!({"exportSettings":{"exportMasks":true}}),
                &[raw_key.into()],
            )
            .unwrap();
        q.start_next().unwrap();
        q.item_began(&id, 0).unwrap();
        let super::Replacing::Previous(record) = previous else {
            panic!()
        };
        q.plan_family(
            &id,
            0,
            std::slice::from_ref(&own),
            &own,
            Outcome::Replaced,
            Some(record),
        )
        .unwrap();
        q.note_part(
            &id,
            0,
            &own,
            &own,
            Outcome::Replaced,
            &own,
            &rawtonic_fs::sha256_hex(b"export v2"),
        )
        .unwrap();
        drop(q);
        let q = rawtonic_export::queue::ExportQueue::open(&db).unwrap();
        q.recover().unwrap();
        let prior = q.partial_export(&id, 0).unwrap().unwrap();
        let resume = || super::resume_family(&prior, &export, 0, &Default::default(), true, &[]);
        assert_eq!(resume().unwrap(), planned);
        rawtonic_fs::atomic_write(&own, b"edited").unwrap();
        assert!(resume().is_err());
        rawtonic_fs::atomic_write(&own, b"export v1").unwrap();
        let written =
            super::publish_with(Some(previous), raw_key, &|_| false, &|_| false, &|| false)
                .write_with(&own, |file| std::io::Write::write_all(file, b"export v2"))
                .unwrap();
        assert_eq!(std::fs::read(&own).unwrap(), b"export v2");
        records
            .record_written(&own, &own, raw_key, "v2", &written)
            .unwrap();
        assert_eq!(
            plan(&export, &raw, "v2").outcome(),
            Outcome::SkippedUnchanged
        );
        // A key of another photo at that path publishes nothing.
        assert!(
            super::publish_with(
                Some(&super::Replacing::Previous(
                    records.get(&own).unwrap().unwrap()
                )),
                "other\nkey",
                &|_| false,
                &|_| false,
                &|| false
            )
            .write_with(&own, |file| std::io::Write::write_all(file, b"x"))
            .is_err()
        );
        assert_eq!(std::fs::read(&own).unwrap(), b"export v2");
        // Another photo named onto it: kept both.
        let planned = plan(&target("replaceIfChanged", "a-edited"), &other_raw, "v2");
        assert_eq!(planned.outcome(), Outcome::KeptBoth);
        assert_eq!(planned.path(), dir.path().join("a-edited_1.jpg"));
        // Retouched in another program since: kept both.
        rawtonic_fs::atomic_write(&own, b"retouched").unwrap();
        assert_eq!(plan(&export, &raw, "v2").outcome(), Outcome::KeptBoth);
        // Keep both (the default) as before: numbered, never read records.
        let keep = target("keepBoth", "{orig_base}-edited");
        assert_eq!(
            plan(&keep, &raw, "v2").path(),
            dir.path().join("a-edited_1.jpg")
        );
        // Save As onto another program's file: numbered beside it, as the
        // choice promises; Skip leaves it.
        let mut save_as = target("replaceIfChanged", "{orig_base}");
        save_as.is_explicit_file_path = true;
        save_as.export_settings.destination_type = None;
        save_as.output_folder_or_file = partner.to_string_lossy().into_owned();
        let planned = plan(&save_as, &raw, "v1");
        assert_eq!(planned.outcome(), Outcome::SkippedUnchanged);
        assert_eq!(planned.path(), dir.path().join("a_1.jpg"));
        save_as.export_settings.existing_files = ExistingFiles::Skip;
        assert_eq!(plan(&save_as, &raw, "v1").outcome(), Outcome::SkippedExists);
        // Keep both (and Ask, which reaches an export as Keep both) on a
        // taken Save As name numbers a free sibling before anything renders,
        // instead of failing at the write after the render.
        for choice in [ExistingFiles::KeepBoth, ExistingFiles::Ask] {
            save_as.export_settings.existing_files = choice;
            let planned = plan(&save_as, &raw, "v1");
            assert_eq!(planned.path(), dir.path().join("a_2.jpg"), "{choice:?}");
            assert_eq!(planned.outcome(), Outcome::Written);
        }
        // A free Save As name is used as it is.
        save_as.output_folder_or_file = dir.path().join("new.jpg").to_string_lossy().into_owned();
        assert_eq!(
            plan(&save_as, &raw, "v1").path(),
            dir.path().join("new.jpg")
        );
        assert_eq!(std::fs::read(&raw).unwrap(), b"original RAW");
        assert_eq!(std::fs::read(&partner).unwrap(), b"camera JPEG");
    }

    #[test]
    fn mask_file_names_are_reserved_with_their_main_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = |template: &str, start: u32, masks: bool| ExportTarget {
            output_folder_or_file: dir.path().to_string_lossy().into_owned(),
            is_explicit_file_path: false,
            confirmed: None,
            base_origin_folders: Vec::new(),
            export_settings: serde_json::from_value(serde_json::json!({
                "jpegQuality": 90, "keepMetadata": false, "stripGps": false,
                "filenameTemplate": template, "sequenceStart": start, "exportMasks": masks,
            }))
            .unwrap(),
            output_format: "jpg".to_string(),
            tracking: None,
        };
        let a = target("Photo_{sequence}", 2, true);
        let b = target("Photo_{sequence}_mask_0_image", 1, false);
        fn item(global_index: usize, path: &str) -> PhotoItem<'_> {
            PhotoItem {
                global_index,
                image_path_str: path,
                appearance_count: 1,
                explicit_vc: None,
                total_paths: 2,
            }
        }
        let used = std::sync::Mutex::new(UsedPaths::default());
        let date = jiff::Timestamp::now();
        let plan = |t: &ExportTarget, index, path: &str| {
            let planned = plan_output_path(
                t,
                &item(index, path),
                Path::new(path),
                &date,
                None,
                2,
                &used,
            )
            .unwrap();
            planned.file_name().unwrap().to_string_lossy().into_owned()
        };
        // Photo 2 reaches recipe B first; then photo 1, recipe A (2 layers).
        assert_eq!(plan(&b, 1, "/p/2.NEF"), "Photo_2_mask_0_image.jpg");
        assert_eq!(plan(&a, 0, "/p/1.NEF"), "Photo_2_1.jpg");
        assert_eq!(
            used.lock().unwrap().len(),
            6,
            "B's file, A's file and A's 2 × 2 mask files"
        );
        // The other way round: A's mask files are reserved before B names.
        used.lock().unwrap().clear();
        assert_eq!(plan(&a, 0, "/p/1.NEF"), "Photo_2.jpg");
        assert_eq!(plan(&b, 1, "/p/2.NEF"), "Photo_2_mask_0_image_1.jpg");
        assert!(
            used.lock()
                .unwrap()
                .contains(&dir.path().join("Photo_2_mask_1_alpha.png"))
        );
    }

    #[test]
    fn a_virtual_copy_is_not_its_open_master_nor_the_reverse() {
        assert!(is_open_edit("/p/a.RAF", Some("/p/a.RAF")));
        assert!(is_open_edit(
            "/p/a.RAF?vc=1a2b3c",
            Some("/p/a.RAF?vc=1a2b3c")
        ));
        assert!(!is_open_edit("/p/a.RAF?vc=1a2b3c", Some("/p/a.RAF")));
        assert!(!is_open_edit("/p/a.RAF", Some("/p/a.RAF?vc=1a2b3c")));
        assert!(!is_open_edit("/p/a.RAF", None));
    }

    fn test_photo_admission(
        run: &std::sync::Arc<crate::memory_broker::ExportRun>,
    ) -> super::PhotoAdmission<'_> {
        super::PhotoAdmission {
            run,
            memory: crate::memory_broker::ExportPhoto {
                pixels: None,
                recipes: 1,
                ai_denoise: crate::memory_broker::ExportDenoise::None,
                super_resolution: false,
            },
            denoise: None,
            registered: std::cell::Cell::new(false),
            ordinary: std::cell::RefCell::new(None),
        }
    }

    #[test]
    fn photo_admission_registers_jobs_once_across_oom_and_device_loss_retries() {
        let run = std::sync::Arc::new(crate::memory_broker::ExportRun::default());
        let admission = test_photo_admission(&run);
        let admits = std::cell::RefCell::new([0usize; 2]);
        let finishes = std::cell::RefCell::new([0usize; 2]);
        let attempt_num = std::cell::Cell::new(0usize);

        let attempt = |ctx: &usize, wanted: &[usize]| -> Vec<(usize, Result<(), String>)> {
            let n = attempt_num.get();
            attempt_num.set(n + 1);
            let super::AdmittedAttempt {
                wanted: admitted,
                mut results,
                ..
            } = match admission.admit_attempt(
                wanted,
                wanted,
                Vec::new(),
                true,
                false,
                |i| {
                    admits.borrow_mut()[i] += 1;
                    true
                },
                |_| {},
                |_| Ok(()),
                || Some(crate::memory_broker::test_export_admission(&run)),
            ) {
                super::AttemptOutcome::Admitted(admitted) => *admitted,
                super::AttemptOutcome::Stopped(_) => panic!("admitted"),
            };
            for target in admitted {
                let res = match (ctx, n, target) {
                    (0, 0, 1) => Err(rawtonic_runtime::gpu_memory::GPU_OUT_OF_MEMORY.to_string()),
                    (0, 1, 1) => Err(rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST.to_string()),
                    _ => Ok(()),
                };
                results.push((target, res));
            }
            results
        };

        let raw = rawtonic_runtime::gpu_memory::retry_after_device_loss(
            &[0, 1],
            0usize,
            |ctx, wanted| {
                rawtonic_runtime::gpu_memory::retry_out_of_memory(
                    wanted,
                    |w| attempt(ctx, w),
                    |_| true,
                    |_, _| true,
                )
            },
            |_| true,
            |ctx, err| *ctx == 0 && err == rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST,
            |_| Some(1usize),
        );
        let final_results = super::finish_target_results(raw, false, |target, _| {
            finishes.borrow_mut()[target] += 1;
        });

        assert_eq!(
            attempt_num.get(),
            3,
            "initial + OOM retry + device-loss retry"
        );
        assert_eq!(*admits.borrow(), [1, 1], "each job admitted exactly once");
        assert_eq!(*finishes.borrow(), [1, 1], "each job finished exactly once");
        assert!(final_results.iter().all(Result::is_ok));
    }

    #[test]
    fn photo_admission_some_none_handles_skips_and_unstarted_writes() {
        let run = std::sync::Arc::new(crate::memory_broker::ExportRun::default());

        // First attempt stops waiting for memory (`Some(None)`):
        // skip outcomes are published and finished, unstarted writes are not
        // registered and stay out of results.
        let admission = test_photo_admission(&run);
        let admits = std::cell::RefCell::new([0usize; 2]);
        let finishes = std::cell::RefCell::new([0usize; 2]);
        let planned_skips = std::cell::RefCell::new(Vec::new());
        let results = match admission.admit_attempt(
            &[0, 1],
            &[0],
            vec![(1, Ok(()))],
            true,
            false,
            |i| {
                admits.borrow_mut()[i] += 1;
                true
            },
            |_| panic!("began must not run on Some(None)"),
            |target| {
                planned_skips.borrow_mut().push(target);
                Ok(())
            },
            || None,
        ) {
            super::AttemptOutcome::Stopped(results) => results,
            super::AttemptOutcome::Admitted(_) => panic!("Some(None) returns Stopped(results)"),
        };

        assert_eq!(results, vec![(1, Ok(()))]);
        assert_eq!(*planned_skips.borrow(), vec![1]);
        assert_eq!(*admits.borrow(), [0, 1], "unstarted write not registered");
        let _ = super::finish_target_results(results, false, |target, _| {
            finishes.borrow_mut()[target] += 1;
        });
        assert_eq!(*finishes.borrow(), [0, 1], "skip finished, write untouched");

        // Retry after the first attempt already registered all targets:
        // skips are not admitted again and registered writes become
        // "Export cancelled" so they are finished once.
        let admission = test_photo_admission(&run);
        admission.registered.set(true);
        let admits = std::cell::RefCell::new([1usize; 2]);
        let finishes = std::cell::RefCell::new([0usize; 2]);
        let results = match admission.admit_attempt(
            &[0, 1],
            &[0],
            vec![(1, Ok(()))],
            true,
            false,
            |i| {
                admits.borrow_mut()[i] += 1;
                true
            },
            |_| panic!("began must not run on Some(None)"),
            |_| Ok(()),
            || None,
        ) {
            super::AttemptOutcome::Stopped(results) => results,
            super::AttemptOutcome::Admitted(_) => panic!("Some(None) returns Stopped(results)"),
        };

        assert_eq!(
            results,
            vec![(1, Ok(())), (0, Err("Export cancelled".to_string()))]
        );
        assert_eq!(*admits.borrow(), [1, 1], "no extra admit on retry");
        let _ = super::finish_target_results(results, false, |target, _| {
            finishes.borrow_mut()[target] += 1;
        });
        assert_eq!(
            *finishes.borrow(),
            [1, 1],
            "both registered targets finished"
        );
    }

    #[test]
    fn photo_admission_reuses_ordinary_grant_across_retries_unless_subject_needed() {
        let broker = crate::memory_broker::test_broker();
        let run = std::sync::Arc::new(crate::memory_broker::ExportRun::default());
        let admission = test_photo_admission(&run);
        let memory_calls = std::cell::Cell::new(0usize);

        // Ordinary attempt: acquires grant and keeps it via `keep_ordinary`.
        let mut budget = match admission.admit_attempt(
            &[0],
            &[0],
            Vec::new(),
            true,
            false,
            |_| true,
            |_| {},
            |_| Ok(()),
            || {
                assert!(broker.held().is_empty(), "no prior hold before first admit");
                memory_calls.set(memory_calls.get() + 1);
                Some(crate::memory_broker::test_export_admission_on(broker, &run))
            },
        ) {
            super::AttemptOutcome::Admitted(admitted) => admitted.budget,
            super::AttemptOutcome::Stopped(_) => panic!("admitted"),
        };
        assert!(budget.is_some());
        assert_eq!(memory_calls.get(), 1);
        assert_eq!(broker.held().len(), 1);
        admission.keep_ordinary(false, &mut budget);
        assert!(budget.is_none(), "ordinary grant moved into admission");
        assert_eq!(broker.held().len(), 1, "grant stays held in ordinary");

        // Ordinary retry: reuses `admission.ordinary` without calling `admit_memory`.
        let mut budget = match admission.admit_attempt(
            &[0],
            &[0],
            Vec::new(),
            true,
            false,
            |_| true,
            |_| {},
            |_| Ok(()),
            || {
                memory_calls.set(memory_calls.get() + 1);
                Some(crate::memory_broker::test_export_admission_on(broker, &run))
            },
        ) {
            super::AttemptOutcome::Admitted(admitted) => admitted.budget,
            super::AttemptOutcome::Stopped(_) => panic!("reused ordinary grant"),
        };
        assert!(budget.is_some());
        assert_eq!(memory_calls.get(), 1, "ordinary grant reused on retry");
        assert_eq!(broker.held().len(), 1);

        // Subject attempt: drops the prior ordinary grant BEFORE asking again,
        // and keeps the new two-part grant local in `budget` until the attempt
        // ends.
        admission.keep_ordinary(false, &mut budget);
        assert_eq!(broker.held().len(), 1);
        let mut budget = match admission.admit_attempt(
            &[0],
            &[0],
            Vec::new(),
            true,
            true,
            |_| true,
            |_| {},
            |_| Ok(()),
            || {
                assert!(
                    broker.held().is_empty(),
                    "prior ordinary grant released before requesting Subject memory"
                );
                memory_calls.set(memory_calls.get() + 1);
                Some(crate::memory_broker::test_export_admission_on_with_subject(
                    broker, &run,
                ))
            },
        ) {
            super::AttemptOutcome::Admitted(admitted) => admitted.budget,
            super::AttemptOutcome::Stopped(_) => panic!("admitted for subject"),
        };
        assert!(budget.is_some());
        assert_eq!(
            broker.held().len(),
            2,
            "a Subject attempt holds the photo part and the Subject part"
        );
        admission.keep_ordinary(true, &mut budget);
        assert!(
            budget.is_some(),
            "subject photo keeps its grant local for the attempt"
        );
        assert!(
            admission.ordinary.borrow().is_none(),
            "subject photo does not keep ordinary grant"
        );
        assert_eq!(
            broker.held().len(),
            2,
            "both parts stay held while the attempt runs"
        );
        // `take_subject` (the call the export path makes on the photo) hands
        // only the Subject part over to detection; the photo part stays in
        // `budget` until the photo's files are written and the attempt ends.
        let subject = budget
            .as_mut()
            .and_then(crate::memory_broker::ExportAdmission::take_subject)
            .expect("two-part grant hands its Subject part over");
        assert_eq!(
            broker.held().len(),
            2,
            "the Subject part stays reserved while detection runs"
        );
        drop(subject);
        assert_eq!(
            broker.held().len(),
            1,
            "Subject released before render, photo part still held"
        );
        drop(budget);
        assert!(
            broker.held().is_empty(),
            "photo part dropped at end of attempt"
        );
        assert_eq!(memory_calls.get(), 2, "subject photo asks for memory again");
    }

    #[test]
    fn finish_target_results_records_only_completed_targets_when_run_cancelled() {
        let mut finished = Vec::new();
        let results = super::finish_target_results(
            vec![(0, Ok(())), (1, Err("interrupted".to_string()))],
            true,
            |target, _| finished.push(target),
        );
        assert_eq!(
            finished,
            vec![0],
            "unfinished target stays pending for resume"
        );
        assert_eq!(
            results,
            vec![
                Err("Export cancelled".to_string()),
                Err("Export cancelled".to_string()),
            ]
        );
    }
}
