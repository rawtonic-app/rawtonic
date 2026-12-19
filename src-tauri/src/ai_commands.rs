use crate::state::ai::AiState;
use crate::state::lock::lock_recover;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use base64::Engine as _;
use image::GrayImage;
use tauri::{Emitter, Manager};

use crate::ai_processing::{
    AI_MASKS_KEPT, AiDepthMaskParameters, AiForegroundMaskParameters, AiSkyMaskParameters,
    AiSubjectMaskParameters, CachedDepthMap, CachedLandscape, CachedMask, ImageEmbeddings,
    SamModels, SamPrompt, generate_image_embeddings, get_or_init_depth_model,
    get_or_init_sky_model, mask_model_installed, run_depth_anything_model, run_sam_decoder,
    run_sam_decoder_prompts, run_sky_seg_model, subject_selection,
};
use crate::app_state::{AiTaskGuard, AiTaskToken, AppState};
use crate::cache_utils::GEOMETRY_KEYS;
use crate::ipc::{CommandError, ErrorCode};

#[tauri::command]
pub fn cancel_ai_task(task_id: String, ai_state: tauri::State<'_, AiState>) -> Result<(), String> {
    let tasks = lock_recover(&ai_state.tasks);
    if let Some(token) = tasks.get(&task_id) {
        token.cancel();
    }
    Ok(())
}

/// The error of a mask asked for one photo while another is loaded (the
/// editor switched photos meanwhile); the editor asks again once its photo
/// is open (`useAiMasking.ts`).
/// The message of an AI task its token stopped (`cancel_ai_task`).
pub(crate) const TASK_CANCELLED: &str = "Task cancelled";

pub(crate) fn task_cancelled() -> CommandError {
    CommandError::cancelled(TASK_CANCELLED)
}

pub(crate) const PHOTO_CHANGED: &str = "The photo changed while its mask was asked for";

/// Whether `loaded` (the photo the backend holds) is the photo `asked` for.
pub(crate) fn ensure_photo(loaded: &str, asked: &str) -> Result<(), CommandError> {
    if loaded == asked {
        Ok(())
    } else {
        Err(CommandError::new(ErrorCode::Stale, PHOTO_CHANGED))
    }
}

fn encode_to_base64_png(image: &GrayImage) -> Result<String, String> {
    rawtonic_segment::mask_data_url(image)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn generate_ai_foreground_mask(
    js_adjustments: serde_json::Value,
    path: String,
    rotation: f32,
    flip_horizontal: bool,
    flip_vertical: bool,
    orientation_steps: u8,
    subject_version: Option<u32>,
    task_id: Option<String>,
    download: Option<bool>,
    pending: Option<bool>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<AiForegroundMaskParameters, CommandError> {
    let ai_state = app_handle.state::<AiState>();
    let _guard = task_id
        .as_ref()
        .map(|id| AiTaskGuard::new(&ai_state.tasks, id.clone()));
    let cancel_flag = _guard.as_ref().map(|g| &g.token);

    if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }

    ai_state.lifecycle.touch();
    let started = std::time::Instant::now();
    // The component's `subjectVersion` (absent: 1, a selection saved before
    // version 2).
    let version = subject_version.unwrap_or(1);
    let mask = subject_mask(
        &state,
        &ai_state,
        &app_handle,
        &js_adjustments,
        version,
        &path,
        download.unwrap_or(true),
        Origin::asked(pending),
        cancel_flag,
    )
    .await?
    .ok_or_else(|| "The subject model is not available".to_string())?;
    log::info!(
        "AI subject mask: answered after {} ms",
        started.elapsed().as_millis()
    );

    Ok(AiForegroundMaskParameters {
        mask_data_base64: Some(mask.as_ref().clone()),
        rotation: Some(rotation),
        flip_horizontal: Some(flip_horizontal),
        flip_vertical: Some(flip_vertical),
        orientation_steps: Some(orientation_steps),
        warp: Some(crate::mask_generation::mask_warp(&js_adjustments)),
    })
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn generate_ai_sky_mask(
    js_adjustments: serde_json::Value,
    path: String,
    rotation: f32,
    flip_horizontal: bool,
    flip_vertical: bool,
    orientation_steps: u8,
    sky_version: Option<u32>,
    task_id: Option<String>,
    download: Option<bool>,
    pending: Option<bool>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<AiSkyMaskParameters, CommandError> {
    let ai_state = app_handle.state::<AiState>();
    let _guard = task_id
        .as_ref()
        .map(|id| AiTaskGuard::new(&ai_state.tasks, id.clone()));
    let cancel_flag = _guard.as_ref().map(|g| &g.token);

    if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }

    ai_state.lifecycle.touch();
    let started = std::time::Instant::now();
    // The component's `skyVersion` (absent: 1, a selection saved before
    // version 2).
    let version = sky_version.unwrap_or(1);
    let mask = sky_mask(
        &state,
        &ai_state,
        &app_handle,
        &js_adjustments,
        version,
        &path,
        download.unwrap_or(true),
        Origin::asked(pending),
        cancel_flag,
    )
    .await?
    .ok_or_else(|| "The sky model is not available".to_string())?;
    log::info!(
        "AI sky mask: answered after {} ms",
        started.elapsed().as_millis()
    );
    let base64_data = mask.as_ref().clone();

    Ok(AiSkyMaskParameters {
        mask_data_base64: Some(base64_data),
        rotation: Some(rotation),
        flip_horizontal: Some(flip_horizontal),
        flip_vertical: Some(flip_vertical),
        orientation_steps: Some(orientation_steps),
        warp: Some(crate::mask_generation::mask_warp(&js_adjustments)),
        bitmap_grid_of: None,
    })
}

/// Parts of the landscape (`parts`: `rawtonic_segment::LandscapePart` keys)
/// of the open photo with the caller's geometry, as one mask. Every part of
/// a photo comes from one run of the landscape model, kept per photo and
/// geometry (`AiModels::landscape_runs`): other parts answer without the
/// network. Downloads the model only with `download` (the editor's
/// automatic detection does not: `ModelsMissing` without it; opening a
/// Landscape mask's settings downloads it, `detect_landscape_parts`).
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn generate_ai_landscape_mask(
    js_adjustments: serde_json::Value,
    path: String,
    parts: Vec<String>,
    version: Option<u32>,
    download: Option<bool>,
    rotation: f32,
    flip_horizontal: bool,
    flip_vertical: bool,
    orientation_steps: u8,
    task_id: Option<String>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<AiSkyMaskParameters, CommandError> {
    let parts = rawtonic_segment::landscape_parts(&parts).map_err(|e| e.to_string())?;
    let ai_state = app_handle.state::<AiState>();
    let _guard = task_id
        .as_ref()
        .map(|id| AiTaskGuard::new(&ai_state.tasks, id.clone()));
    let cancel = _guard.as_ref().map(|g| &g.token);
    let cancelled = || cancel.is_some_and(|t| t.is_cancelled());
    if cancelled() {
        return Err(task_cancelled());
    }
    ai_state.lifecycle.touch();
    let started = std::time::Instant::now();
    let run = landscape_run(
        &state,
        &ai_state,
        &app_handle,
        &js_adjustments,
        &path,
        download.unwrap_or(false),
        cancel,
    )
    .await?;
    if cancelled() {
        return Err(task_cancelled());
    }
    // The network's grid with the photo's size: placing it reads the grid
    // (`mask_generation::BITMAP_GRID_OF`), a 36 MP photo's full-size mask
    // took ~50 ms to make and ~80 ms to decode for each part.
    let size = run.size;
    let data = tokio::task::spawn_blocking(move || {
        // Absent: version 1, as a component without `landscapeVersion`.
        let mask =
            rawtonic_segment::landscape_mask_grid(&run.probabilities, &parts, version.unwrap_or(1));
        encode_to_base64_png(&mask)
    })
    .await
    .map_err(|e| e.to_string())??;
    log::info!(
        "AI landscape mask: answered after {} ms",
        started.elapsed().as_millis()
    );
    // Its run reserves nothing: what follows the answer is held as any AI
    // mask's (G74/BRK4).
    crate::memory_broker::after_answer(&app_handle, Some(&path), None, "AI landscape selection");
    Ok(AiSkyMaskParameters {
        mask_data_base64: Some(data),
        rotation: Some(rotation),
        flip_horizontal: Some(flip_horizontal),
        flip_vertical: Some(flip_vertical),
        orientation_steps: Some(orientation_steps),
        warp: Some(crate::mask_generation::mask_warp(&js_adjustments)),
        bitmap_grid_of: Some(serde_json::json!({"width": size.0, "height": size.1})),
    })
}

/// The share of the open photo (0 … 1) each landscape part covers, by part
/// key, so the editor offers the parts the photo has (as Lightroom lists
/// only the parts it found). Runs the landscape model (downloading it on
/// first use: the user opened a Landscape mask's settings) or answers from
/// its cached run.
#[tauri::command]
pub async fn detect_landscape_parts(
    js_adjustments: serde_json::Value,
    path: String,
    task_id: Option<String>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<Vec<(String, f32)>, CommandError> {
    let ai_state = app_handle.state::<AiState>();
    let _guard = task_id
        .as_ref()
        .map(|id| AiTaskGuard::new(&ai_state.tasks, id.clone()));
    let cancel = _guard.as_ref().map(|g| &g.token);
    ai_state.lifecycle.touch();
    let run = landscape_run(
        &state,
        &ai_state,
        &app_handle,
        &js_adjustments,
        &path,
        true,
        cancel,
    )
    .await?;
    Ok(rawtonic_segment::LandscapePart::ALL
        .into_iter()
        .zip(rawtonic_segment::landscape_shares(&run.probabilities))
        .map(|(part, share)| (part.key().to_string(), share))
        .collect())
}

/// The landscape model's run on the open photo (`asked`) with the caller's
/// geometry: cached, else computed (downloading the model on first use) and
/// cached. Cancelling `cancel` stops a run of ONNX Runtime at once.
async fn landscape_run(
    state: &tauri::State<'_, AppState>,
    ai_state: &AiState,
    app_handle: &tauri::AppHandle,
    js_adjustments: &serde_json::Value,
    asked: &str,
    download: bool,
    cancel: Option<&Arc<AiTaskToken>>,
) -> Result<CachedLandscape, CommandError> {
    let cancelled = || cancel.is_some_and(|t| t.is_cancelled());
    let _running = ai_state.lifecycle.run();
    let mut _run = ai_state.landscape_lock.lock().await;
    let loaded = crate::image_loader::original_image(&state.source).await?;
    ensure_photo(&loaded.path, asked)?;
    let key = geometry_key(&loaded, js_adjustments);
    let cached = |ai_state: &AiState| {
        lock_recover(&ai_state.models)
            .as_ref()
            .and_then(|ai| ai.landscape_runs.iter().find(|r| r.key == key).cloned())
    };
    if let Some(run) = cached(ai_state) {
        return Ok(run);
    }
    if cancelled() {
        return Err(task_cancelled());
    }
    // As `auto_mask`: not beside an idle shader compile or an export where
    // they take turns, waited for without this kind's lock. Always a run
    // the photographer asked for (a Landscape mask added, pasted or shown),
    // whether or not it may download: a compile a frame waits for starts
    // beside a run made ahead only (`memory_turns`, DVL5 review r1).
    let _turn = if rawtonic_gpu::memory_turns::takes_turns() {
        drop(_run);
        let turn = crate::ai_lifecycle::turn(true).await;
        _run = ai_state.landscape_lock.lock().await;
        if let Some(run) = cached(ai_state) {
            return Ok(run);
        }
        if cancelled() {
            return Err(task_cancelled());
        }
        Some(turn)
    } else {
        None
    };
    let warp = async {
        crate::editor_preview::cached_full_warped_image(
            app_handle,
            loaded.image.clone(),
            loaded.is_raw,
            js_adjustments.clone(),
        )
        .await
    };
    let (model, warped) = tokio::join!(
        crate::ai_processing::get_or_init_landscape_model(app_handle, ai_state, download),
        warp
    );
    let model = model.map_err(CommandError::from)?.ok_or_else(|| {
        CommandError::new(
            ErrorCode::ModelsMissing,
            "The Landscape model is not installed: open a Landscape mask's settings to download it",
        )
    })?;
    let warped = warped?;
    if cancelled() {
        return Err(task_cancelled());
    }
    let options = Arc::new(ort::session::RunOptions::new().map_err(|e| e.to_string())?);
    let watcher = cancel.map(|token| {
        let (token, options) = (token.clone(), options.clone());
        tokio::spawn(async move {
            token.wait_for_cancel().await;
            let _ = options.terminate();
        })
    });
    let size = (warped.width(), warped.height());
    let is_raw = loaded.is_raw;
    let start = std::time::Instant::now();
    let result = tokio::task::spawn_blocking(move || {
        rawtonic_segment::landscape_probabilities(warped.as_ref(), &model, is_raw, Some(&options))
            .map_err(|e| e.to_string())
    })
    .await;
    if let Some(watcher) = watcher {
        watcher.abort();
    }
    if cancelled() {
        return Err(task_cancelled());
    }
    let probabilities = result.map_err(|e| e.to_string())??;
    log::info!(
        "AI landscape: {} {}x{} (raw {is_raw}) in {} ms",
        loaded.path,
        size.0,
        size.1,
        start.elapsed().as_millis()
    );
    let run = CachedLandscape {
        key,
        size,
        probabilities: Arc::new(probabilities),
    };
    let mut ai = lock_recover(&ai_state.models);
    let runs = &mut ai.get_or_insert_with(Default::default).landscape_runs;
    runs.retain(|r| r.key != run.key);
    if runs.len() >= AI_MASKS_KEPT {
        runs.remove(0);
    }
    runs.push(run.clone());
    Ok(run)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn generate_ai_depth_mask(
    js_adjustments: serde_json::Value,
    path: String,
    min_depth: f32,
    max_depth: f32,
    min_fade: f32,
    max_fade: f32,
    feather: f32,
    rotation: f32,
    flip_horizontal: bool,
    flip_vertical: bool,
    orientation_steps: u8,
    task_id: Option<String>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<AiDepthMaskParameters, CommandError> {
    let ai_state = app_handle.state::<AiState>();
    let _guard = task_id
        .as_ref()
        .map(|id| AiTaskGuard::new(&ai_state.tasks, id.clone()));
    let cancel_flag = _guard.as_ref().map(|g| &g.token);

    if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }

    ai_state.lifecycle.touch();
    let _running = ai_state.lifecycle.run();
    // Keyed by the photo actually loaded, taken before the model loads: a
    // photo switch meanwhile cannot file one photo's depth under another.
    let loaded = crate::image_loader::original_image(&state.source).await?;
    ensure_photo(&loaded.path, &path)?;
    let path_hash = geometry_key(&loaded, &js_adjustments);
    let cached = lock_recover(&ai_state.models)
        .as_ref()
        .and_then(|ai| ai.depth_map.clone())
        .filter(|cached| cached.path_hash == path_hash);
    // A depth map to compute: not beside an idle shader compile or an
    // export where they take turns, the model's load included.
    let _turn = match cached {
        Some(_) => None,
        None => Some(crate::ai_lifecycle::turn(true).await),
    };
    let depth_model = get_or_init_depth_model(&app_handle, &ai_state)
        .await
        .map_err(CommandError::from)?;

    if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }

    let cached_depth = match cached {
        Some(cached) => cached,
        None => {
            let warped_image = crate::editor_preview::cached_full_warped_image(
                &app_handle,
                loaded.image.clone(),
                loaded.is_raw,
                js_adjustments.clone(),
            )
            .await?;

            if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
                return Err(task_cancelled());
            }

            let is_raw = loaded.is_raw;
            let model_input = warped_image.clone();
            let depth_img = tokio::task::spawn_blocking(move || {
                run_depth_anything_model(model_input.as_ref(), &depth_model, is_raw)
                    .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())??;

            let new_cache = CachedDepthMap {
                path_hash,
                depth_image: depth_img,
                original_size: (warped_image.width(), warped_image.height()),
            };
            // The state may be empty: an unload while the model loaded.
            lock_recover(&ai_state.models)
                .get_or_insert_with(Default::default)
                .depth_map = Some(new_cache.clone());
            new_cache
        }
    };

    if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }

    let base64_data = tokio::task::spawn_blocking(move || {
        let raw_depth_fullres = image::imageops::resize(
            &cached_depth.depth_image,
            cached_depth.original_size.0,
            cached_depth.original_size.1,
            image::imageops::FilterType::Triangle,
        );
        encode_to_base64_png(&raw_depth_fullres)
    })
    .await
    .map_err(|e| e.to_string())??;

    Ok(AiDepthMaskParameters {
        min_depth,
        max_depth,
        min_fade,
        max_fade,
        feather,
        mask_data_base64: Some(base64_data),
        rotation: Some(rotation),
        flip_horizontal: Some(flip_horizontal),
        flip_vertical: Some(flip_vertical),
        orientation_steps: Some(orientation_steps),
        warp: Some(crate::mask_generation::mask_warp(&js_adjustments)),
    })
}

/// One prompt of an Object selection as the canvas made it (the recipe's
/// `prompts`, in the turned photo's pixels): a click or a box; `exclude`
/// takes it out.
#[derive(serde::Deserialize, Debug, Clone, Copy)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ObjectPrompt {
    Point {
        x: f64,
        y: f64,
        #[serde(default)]
        exclude: bool,
    },
    #[serde(rename_all = "camelCase")]
    Box {
        start_x: f64,
        start_y: f64,
        end_x: f64,
        end_y: f64,
        #[serde(default)]
        exclude: bool,
    },
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn generate_ai_subject_mask(
    js_adjustments: serde_json::Value,
    path: String,
    start_point: (f64, f64),
    end_point: (f64, f64),
    // Several prompts (Shift adds, Alt excludes); without them the box or
    // click of `start_point`/`end_point`, as recipes always had it.
    prompts: Option<Vec<ObjectPrompt>>,
    rotation: f32,
    flip_horizontal: bool,
    flip_vertical: bool,
    orientation_steps: u8,
    task_id: Option<String>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<AiSubjectMaskParameters, CommandError> {
    let ai_state = app_handle.state::<AiState>();
    let _guard = task_id
        .as_ref()
        .map(|id| AiTaskGuard::new(&ai_state.tasks, id.clone()));
    let cancel_flag = _guard.as_ref().map(|g| &g.token);

    if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }

    ai_state.lifecycle.touch();
    // A click or box that may download the object model: the low-peak
    // Subject file is fetched in the background where it is missing
    // (`starts_low_peak_fetch`).
    crate::ai_processing::fetch_low_peak_subject_in_background(&app_handle);
    let _running = ai_state.lifecycle.run();
    let generation = ai_state.lifecycle.generation();
    let started = std::time::Instant::now();
    // The photo's full decode first, before any turn is held: the estimate
    // counts its warped image, unknown before it (G74 AIOBJ1; as
    // `precompute_ai_subject_mask`).
    let loaded = crate::image_loader::original_image(&state.source).await?;
    ensure_photo(&loaded.path, &path)?;
    // A click or box of the photographer: the encoder's load and run
    // reserve their peak in the memory budget, or only the warped image
    // when the photo's encoding is cached (the decoder alone is small).
    // It starts only when that fits, telling the photographer while it
    // waits (G74 OBJW1, as Subject and Sky), and takes the models' load
    // turn only once granted (a wait for memory holds no turn).
    // The inputs it was granted on stay held through their use (OBJW2).
    let (_reservation, _load_turn, held) = admit_object_click(
        &app_handle,
        &state,
        &ai_state,
        &loaded,
        &js_adjustments,
        "AI object selection",
        &|| cancel_flag.is_some_and(|t| t.is_cancelled()),
    )
    .await?;
    let models = crate::ai_processing::sam_models_held(&app_handle, &ai_state, held.models.clone())
        .await
        .map_err(CommandError::from)?;

    if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }

    let (embeddings, warped_image, source_is_raw) = sam_embeddings(
        &state,
        &ai_state,
        &app_handle,
        &models,
        &js_adjustments,
        generation,
        cancel_flag,
        Some(&path),
        rawtonic_gpu::memory_turns::AiRun::Asked,
        Some(held),
    )
    .await?;
    let ready = started.elapsed().as_millis();

    if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }

    let (img_w, img_h) = embeddings.original_size;

    let (coarse_rotated_w, coarse_rotated_h) = if orientation_steps % 2 == 1 {
        (img_h as f64, img_w as f64)
    } else {
        (img_w as f64, img_h as f64)
    };

    let center = (coarse_rotated_w / 2.0, coarse_rotated_h / 2.0);

    let angle_rad = (rotation as f64).to_radians();
    let cos_a = angle_rad.cos();
    let sin_a = angle_rad.sin();

    let unrotate = |p: (f64, f64)| {
        let px = p.0 - center.0;
        let py = p.1 - center.1;
        let new_px = px * cos_a + py * sin_a + center.0;
        let new_py = -px * sin_a + py * cos_a + center.1;
        (new_px, new_py)
    };

    let unflip = |p: (f64, f64)| {
        let mut new_px = p.0;
        let mut new_py = p.1;
        if flip_horizontal {
            new_px = coarse_rotated_w - p.0;
        }
        if flip_vertical {
            new_py = coarse_rotated_h - p.1;
        }
        (new_px, new_py)
    };

    let un_coarse_rotate = |p: (f64, f64)| -> (f64, f64) {
        match orientation_steps {
            0 => p,
            1 => (p.1, img_h as f64 - p.0),
            2 => (img_w as f64 - p.0, img_h as f64 - p.1),
            3 => (img_w as f64 - p.1, p.0),
            _ => p,
        }
    };

    // From the turned photo to the decoded one's pixels.
    let to_photo = |p: (f64, f64)| un_coarse_rotate(unflip(unrotate(p)));
    // A box's corners there: the turned box's four corners' bounds.
    let photo_box = |start: (f64, f64), end: (f64, f64)| {
        let ucrp1 = to_photo(start);
        let ucrp2 = to_photo((start.0, end.1));
        let ucrp3 = to_photo(end);
        let ucrp4 = to_photo((end.0, start.1));
        let min_x = ucrp1.0.min(ucrp2.0).min(ucrp3.0).min(ucrp4.0);
        let min_y = ucrp1.1.min(ucrp2.1).min(ucrp3.1).min(ucrp4.1);
        let max_x = ucrp1.0.max(ucrp2.0).max(ucrp3.0).max(ucrp4.0);
        let max_y = ucrp1.1.max(ucrp2.1).max(ucrp3.1).max(ucrp4.1);
        ((min_x, min_y), (max_x, max_y))
    };

    let decode_start = std::time::Instant::now();
    let mask_bitmap = match prompts.as_deref() {
        Some(prompts) if !prompts.is_empty() => {
            let prompts: Vec<SamPrompt> = prompts
                .iter()
                .map(|prompt| match *prompt {
                    ObjectPrompt::Point { x, y, exclude } => SamPrompt::Point {
                        at: to_photo((x, y)),
                        exclude,
                    },
                    ObjectPrompt::Box {
                        start_x,
                        start_y,
                        end_x,
                        end_y,
                        exclude,
                    } => {
                        let (min, max) = photo_box((start_x, start_y), (end_x, end_y));
                        SamPrompt::Box { min, max, exclude }
                    }
                })
                .collect();
            run_sam_decoder_prompts(
                &models.decoder,
                &embeddings,
                &prompts,
                Some(warped_image.as_ref()),
                source_is_raw,
            )
        }
        _ => {
            let (unrotated_start_point, unrotated_end_point) = photo_box(start_point, end_point);
            run_sam_decoder(
                &models.decoder,
                &embeddings,
                unrotated_start_point,
                unrotated_end_point,
                Some(warped_image.as_ref()),
                source_is_raw,
            )
        }
    }
    .map_err(|e| e.to_string())?;
    let mask_ms = decode_start.elapsed().as_millis();

    if cancel_flag.as_ref().is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }

    let png_start = std::time::Instant::now();
    let base64_data = encode_to_base64_png(&mask_bitmap)?;
    log::info!(
        "AI object mask: {path} {img_w}x{img_h} (raw {source_is_raw}), {} prompts: models and embedding ready after {ready} ms, mask {mask_ms} ms, PNG {} ms, total {} ms",
        prompts.as_ref().map_or(1, Vec::len),
        png_start.elapsed().as_millis(),
        started.elapsed().as_millis()
    );
    // The frame with the selection follows under its grant (G74/BRK4).
    crate::memory_broker::after_answer(
        &app_handle,
        Some(&path),
        _reservation,
        "AI object selection",
    );

    Ok(AiSubjectMaskParameters {
        start_x: start_point.0,
        start_y: start_point.1,
        end_x: end_point.0,
        end_y: end_point.1,
        mask_data_base64: Some(base64_data),
        rotation: Some(rotation),
        flip_horizontal: Some(flip_horizontal),
        flip_vertical: Some(flip_vertical),
        orientation_steps: Some(orientation_steps),
        warp: Some(crate::mask_generation::mask_warp(&js_adjustments)),
    })
}

/// Key of a photo's development with its geometry (the adjustments that
/// move pixels): what is computed for one is not used for another, nor for
/// the photo developed again (`LoadedImage::source_generation`).
pub(crate) fn geometry_key(
    loaded: &crate::state::source::LoadedImage,
    js_adjustments: &serde_json::Value,
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(loaded.path.as_bytes());
    hasher.update(&loaded.source_generation().to_le_bytes());
    let mut geo_hasher = DefaultHasher::new();
    for key in GEOMETRY_KEYS {
        if let Some(val) = js_adjustments.get(key) {
            key.hash(&mut geo_hasher);
            val.to_string().hash(&mut geo_hasher);
        }
    }
    // AI inputs read a film negative's positive (`negative::apply_for_recipe`).
    if let Some(negative) = rawtonic_engine::negative::settings(js_adjustments) {
        "negative".hash(&mut geo_hasher);
        serde_json::to_string(&negative)
            .unwrap_or_default()
            .hash(&mut geo_hasher);
    }
    hasher.update(&geo_hasher.finish().to_le_bytes());
    hasher.finalize().to_hex().to_string()
}

/// Waits for `lock`; a request cancelled while it waited does not start.
async fn wait_turn<'a>(
    lock: &'a tokio::sync::Mutex<()>,
    cancel: Option<&Arc<AiTaskToken>>,
) -> Result<tokio::sync::MutexGuard<'a, ()>, CommandError> {
    let turn = lock.lock().await;
    if cancel.is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }
    Ok(turn)
}

/// SAM's embedding of the current photo with its geometry (cached per photo
/// and geometry), the warped image it was computed from and whether that is
/// a linear RAW decode. `generation` is `AiState::lifecycle`'s generation from the
/// start of the request: an embedding whose request overlapped an unload
/// is used once, not kept. Cancelling `cancel` stops a queued request and
/// the encoder's ONNX Runtime run.
/// The turn the SAM models' load takes beside idle shader compiles and
/// exports (`ai_lifecycle::turn`), held by the caller through its run;
/// `None` when they are loaded (the embedding's run takes its own). `kind`:
/// asked for, made ahead, or made ahead holding the photographer's grant
/// (`AiRun::Pending`).
async fn sam_load_turn(
    ai_state: &AiState,
    kind: rawtonic_gpu::memory_turns::AiRun,
) -> Option<rawtonic_gpu::memory_turns::AiRunTurn> {
    let loaded = lock_recover(&ai_state.models)
        .as_ref()
        .is_some_and(|ai| ai.sam_models.is_some());
    if loaded {
        None
    } else {
        Some(crate::ai_lifecycle::turn_of(kind).await)
    }
}

/// `kind`: `AiRun::Ahead` or `AiRun::Pending` when computed ahead of a click
/// (a photo opened, the masking tools), so it waits for an idle shader
/// compile where they take turns instead of stopping it; `Pending` when it
/// holds the photographer's grant in the memory budget (AISUB1). `held`: the
/// inputs a click holds (`ObjectClickInputs`), used before the caches; held
/// for a decode that was replaced since, the click is stale.
#[allow(clippy::too_many_arguments)]
async fn sam_embeddings(
    state: &tauri::State<'_, AppState>,
    ai_state: &AiState,
    app_handle: &tauri::AppHandle,
    models: &Arc<SamModels>,
    js_adjustments: &serde_json::Value,
    generation: u64,
    cancel: Option<&Arc<AiTaskToken>>,
    asked: Option<&str>,
    kind: rawtonic_gpu::memory_turns::AiRun,
    held: Option<ObjectClickInputs>,
) -> Result<(Arc<ImageEmbeddings>, Arc<image::DynamicImage>, bool), CommandError> {
    let mut _encode = wait_turn(&ai_state.sam_encode_lock, cancel).await?;
    // Keyed by the photo actually loaded, not the caller's path: a
    // background encode that outlives a photo switch cannot file the new
    // photo's embedding under the old one. A selection asked for one photo
    // is never made on another (`PHOTO_CHANGED`).
    let loaded = crate::image_loader::original_image(&state.source).await?;
    if let Some(asked) = asked {
        ensure_photo(&loaded.path, asked)?;
    }
    let path_hash = geometry_key(&loaded, js_adjustments);
    // Held for another decode of the photo (AI Denoise replaced it since):
    // what this one needs was not granted, so it is asked for again
    // (`PHOTO_CHANGED`, as a click whose wait sees the decode replaced).
    if held
        .as_ref()
        .is_some_and(|held| !Arc::ptr_eq(&held.image, &loaded.image))
    {
        return Err(CommandError::new(ErrorCode::Stale, PHOTO_CHANGED));
    }
    let (held_embeddings, held_warped) =
        held.map_or((None, None), |held| (held.embeddings, held.warped));
    let (mask_source, source_is_raw) = (loaded.image, loaded.is_raw);
    let cached = || kept_encoding(lock_recover(&ai_state.models).as_ref(), &path_hash);
    let warped_image = match held_warped {
        Some(warped) => warped,
        None => {
            crate::editor_preview::cached_full_warped_image(
                app_handle,
                mask_source,
                source_is_raw,
                js_adjustments.clone(),
            )
            .await?
        }
    };
    if let Some(embeddings) = held_embeddings
        .filter(|e| e.path_hash == path_hash)
        .or_else(cached)
    {
        return Ok((embeddings, warped_image, source_is_raw));
    }
    if cancel.is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }
    // As `auto_mask`: the wait for a turn is without the encode lock.
    let _turn = if rawtonic_gpu::memory_turns::takes_turns() {
        drop(_encode);
        let turn = crate::ai_lifecycle::turn_of(kind).await;
        _encode = wait_turn(&ai_state.sam_encode_lock, cancel).await?;
        if let Some(embeddings) = cached() {
            return Ok((embeddings, warped_image, source_is_raw));
        }
        if cancel.is_some_and(|t| t.is_cancelled()) {
            return Err(task_cancelled());
        }
        Some(turn)
    } else {
        None
    };
    let options = Arc::new(ort::session::RunOptions::new().map_err(|e| e.to_string())?);
    let watcher = cancel.map(|token| {
        let (token, options) = (token.clone(), options.clone());
        tokio::spawn(async move {
            token.wait_for_cancel().await;
            let _ = options.terminate();
        })
    });
    let encode = |models: Arc<SamModels>| {
        let image = warped_image.clone();
        let run_options = options.clone();
        async move {
            tokio::task::spawn_blocking(move || {
                generate_image_embeddings(
                    image.as_ref(),
                    &models.encoder,
                    source_is_raw,
                    Some(&run_options),
                )
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
        }
    };
    // A failed run of the Core ML program repeats on the ONNX encoder,
    // which then serves this process (an encoding ahead downloads nothing).
    let download = kind == rawtonic_gpu::memory_turns::AiRun::Asked;
    let fallback = |failed: Arc<SamModels>| {
        let app = app_handle.clone();
        async move {
            let ai_state = app.state::<AiState>();
            crate::ai_processing::sam_models_on_onnx(&app, &ai_state, &failed, download, generation)
                .await
                .map_err(|e| e.to_string())
        }
    };
    let result = crate::ai_processing::retry_on_onnx(
        models.clone(),
        |models| models.encoder.on_core_ml(),
        encode,
        fallback,
    )
    .await;
    if let Some(watcher) = watcher {
        watcher.abort();
    }
    if cancel.is_some_and(|t| t.is_cancelled()) {
        return Err(task_cancelled());
    }
    let mut embeddings = result?;
    embeddings.path_hash = path_hash;
    let embeddings = Arc::new(embeddings);
    // An encoding whose request overlapped an unload is used once, not kept.
    let mut ai = lock_recover(&ai_state.models);
    if ai_state.lifecycle.keep(generation) {
        ai.get_or_insert_with(Default::default).embeddings = Some(embeddings.clone());
    }
    drop(ai);
    Ok((embeddings, warped_image, source_is_raw))
}

/// Whether the loaded photo's SAM encoding with `js_adjustments`' geometry
/// is kept (`sam_embeddings` answers it without a run).
fn sam_encoding_cached(
    state: &AppState,
    ai_state: &AiState,
    js_adjustments: &serde_json::Value,
) -> bool {
    lock_recover(&state.source.original_image)
        .clone()
        .is_some_and(|loaded| sam_encoding_cached_for(ai_state, &loaded, js_adjustments))
}

/// `sam_encoding_cached` for the decoded photo `loaded`.
fn sam_encoding_cached_for(
    ai_state: &AiState,
    loaded: &crate::state::source::LoadedImage,
    js_adjustments: &serde_json::Value,
) -> bool {
    let path_hash = geometry_key(loaded, js_adjustments);
    kept_encoding(lock_recover(&ai_state.models).as_ref(), &path_hash).is_some()
}

/// The kept SAM encoding of the photo and geometry `path_hash`, shared with
/// the cache (not copied): a click holding it holds no second copy (G74
/// OBJW3).
fn kept_encoding(
    ai: Option<&crate::ai_processing::AiModels>,
    path_hash: &str,
) -> Option<Arc<ImageEmbeddings>> {
    ai.and_then(|ai| ai.embeddings.as_ref())
        .filter(|e| e.path_hash == path_hash)
        .map(Arc::clone)
}

/// SAM's encoding of the open photo for object clicks, computed before the
/// click. `background`: asked for by opening a photo or the masking tools
/// (`asked`), not by an object selection shown; what it came to
/// (`AheadMask`): a dropped one is asked for again when the masking tools
/// open.
#[tauri::command]
pub async fn precompute_ai_subject_mask(
    js_adjustments: serde_json::Value,
    path: String,
    background: Option<bool>,
    task_id: Option<String>,
    asked: Option<bool>,
    state: tauri::State<'_, AppState>,
    app_handle: tauri::AppHandle,
) -> Result<AheadMask, CommandError> {
    // Before any wait: opening the masking tools meanwhile starts it.
    let asked_at = crate::ai_ahead::asked_count();
    let ai_state = app_handle.state::<AiState>();
    let _running = ai_state.lifecycle.run();
    let generation = ai_state.lifecycle.generation();
    // `task_id` cancels it (a photo switch, the Library, memory pressure,
    // an export's turn).
    let _guard = task_id
        .as_ref()
        .map(|id| AiTaskGuard::new(&ai_state.tasks, id.clone()));
    let cancelled = || _guard.as_ref().is_some_and(|g| g.token.is_cancelled());
    // The photo's full decode first: the estimate counts its warped image
    // (`object_encoding_need`), unknown before it (review r2: an Object
    // layer chosen on a photo still decoding was granted without it).
    let current = crate::image_loader::original_image(&state.source)
        .await
        .ok()
        .map(|l| l.path);
    if let Some(reason) = ahead_photo_skip(current.as_deref(), &path) {
        log::info!("AI object mask: not encoded ahead, {reason}");
        // Still decoding: asked for again when the tools open.
        return Ok(if current.is_none() {
            AheadMask::Dropped
        } else {
            AheadMask::Unavailable
        });
    }
    // Encoded already with the models loaded: nothing to do. `sam_embeddings`
    // would build the photo's warped image again when the caches let it go,
    // outside any reservation (review r1).
    let models_loaded = || {
        lock_recover(&ai_state.models)
            .as_ref()
            .is_some_and(|ai| ai.sam_models.is_some())
    };
    if models_loaded() && sam_encoding_cached(&state, &ai_state, &js_adjustments) {
        return Ok(AheadMask::Ready);
    }
    // The models' load takes a turn as their run does (`sam_load_turn`).
    let mut load_turn = None;
    // An encoding made ahead's reservation in the memory budget, or one of
    // the photographer's (the masking tools), taken before the models load.
    let mut _ahead = None;
    let mut _asked = None;
    // `background`: asked for by opening a photo or the masking tools, not
    // by a click: only with a model that is already installed (no
    // download), and while the system is not short of memory (as
    // `precompute`).
    if background == Some(true) {
        // Memory: as Subject and Sky, the warning level stops only what
        // nobody asked for; asked for by opening the masking tools, it
        // starts only when the room covers its estimate
        // (`admit_tools_encoding`, MEMOE1).
        let asked_now = asked_by_now(asked == Some(true), asked_at, task_id.as_deref());
        if let Some(reason) = not_ahead_for_memory(asked_now, crate::memory_pressure::level_now())
            .or_else(|| not_ahead_for_energy(asked_now, crate::ai_processing::low_power_mode()))
        {
            log::info!("AI object mask: not encoded ahead, {reason}");
            return Ok(AheadMask::Dropped);
        }
        if cancelled() {
            log::info!("AI object mask: not encoded ahead, the task was cancelled");
            return Ok(AheadMask::Unavailable);
        }
        // Before any reservation: without its model installed nothing is
        // loaded, so nothing waits for memory or holds an export back.
        let loaded = lock_recover(&ai_state.models)
            .as_ref()
            .is_some_and(|ai| ai.sam_models.is_some());
        if !loaded && !crate::ai_processing::sam_model_installed(&app_handle) {
            log::info!("AI object mask: not encoded ahead, its model is not installed");
            return Ok(AheadMask::Unavailable);
        }
        // As Subject and Sky made ahead (`ai_ahead`): after the decodes,
        // with memory for the encoder and its run, unless the photographer
        // opened the masking tools. Opened while it waits, it stops waiting
        // and goes on as their request (`ASKED_MEANWHILE`): a request made
        // ahead turned P1 would hold exports back for up to `ADMIT_WAIT`.
        if !asked_now && !sam_encoding_cached(&state, &ai_state, &js_adjustments) {
            let job = crate::ai_ahead::AheadJob::ObjectEncoding;
            let need = object_encoding_need(&app_handle, &state, &ai_state, &js_adjustments);
            let admitted = crate::ai_ahead::admit(
                &app_handle,
                job,
                || false,
                need,
                || {
                    if cancelled() {
                        return Some("the task was cancelled");
                    }
                    if crate::ai_ahead::asked_since(asked_at, task_id.as_deref()) {
                        return Some(ASKED_MEANWHILE);
                    }
                    // Low Power Mode turned on while it waited.
                    not_ahead_for_energy(false, crate::ai_processing::low_power_mode()).or_else(
                        || ahead_photo_skip(current_photo(&state.source).as_deref(), &path),
                    )
                },
            )
            .await;
            match admitted {
                Ok(run) => _ahead = Some(run),
                Err(crate::ai_ahead::NotStarted::GaveUp(ASKED_MEANWHILE)) => {}
                Err(why) => {
                    log::info!("AI object mask: not encoded ahead, {why:?}");
                    return Ok(ahead_not_started(why));
                }
            }
        }
        // Asked for by the masking tools: a request of the photographer,
        // reserved before the encoder's models load, that starts only when
        // it fits.
        if _ahead.is_none() {
            match admit_tools_encoding(&app_handle, &state, &ai_state, &js_adjustments, &cancelled)
                .await
            {
                // Encoded meanwhile (another request): nothing to build, not
                // even the warped image `sam_embeddings` would look up (review
                // r2).
                ToolsEncoding::Cached => return Ok(encoded_for(&state, &path)),
                ToolsEncoding::Granted(reservation) => _asked = Some(reservation),
                ToolsEncoding::NoRoom => {
                    log::info!(
                        "AI object mask: not encoded ahead, no room for its estimate; an object click encodes the photo"
                    );
                    return Ok(AheadMask::Dropped);
                }
                ToolsEncoding::Cancelled => {
                    log::info!("AI object mask: not encoded ahead, the task was cancelled");
                    return Ok(AheadMask::Unavailable);
                }
            }
        }
        load_turn = sam_load_turn(
            &ai_state,
            if _asked.is_some() {
                rawtonic_gpu::memory_turns::AiRun::Pending
            } else {
                rawtonic_gpu::memory_turns::AiRun::Ahead
            },
        )
        .await;
        crate::ai_processing::preload_sam_models(&app_handle, &ai_state)
            .await
            .map_err(|e| e.to_string())?;
        let loaded = lock_recover(&ai_state.models)
            .as_ref()
            .is_some_and(|ai| ai.sam_models.is_some());
        if !loaded {
            return Ok(AheadMask::Unavailable);
        }
    }
    if load_turn.is_none() {
        load_turn = sam_load_turn(&ai_state, rawtonic_gpu::memory_turns::AiRun::Asked).await;
    }
    let _load_turn = load_turn;
    // Not made ahead (an Object layer or Remove's Detect objects active,
    // without `background`): the same bounded admission before the encoder
    // loads, unless one is held already or the encoding is cached. Nobody
    // waits on it either: the click or box on the photo encodes it with its
    // own admission (`generate_ai_subject_mask`; review r1).
    if _ahead.is_none() && _asked.is_none() {
        match admit_tools_encoding(&app_handle, &state, &ai_state, &js_adjustments, &cancelled)
            .await
        {
            // Encoded meanwhile (another request): nothing to build, not
            // even the warped image `sam_embeddings` would look up (review
            // r2).
            ToolsEncoding::Cached => return Ok(encoded_for(&state, &path)),
            ToolsEncoding::Granted(reservation) => _asked = Some(reservation),
            ToolsEncoding::NoRoom => {
                log::info!(
                    "AI object mask: not encoded ahead, no room for its estimate; an object click encodes the photo"
                );
                return Ok(AheadMask::Dropped);
            }
            ToolsEncoding::Cancelled => {
                log::info!("AI object mask: not encoded ahead, the task was cancelled");
                return Ok(AheadMask::Unavailable);
            }
        }
    }
    // An encoding ahead of a photo opened downloads nothing, not even the
    // encoder's Core ML program prepared beside the loaded models.
    // Nor does one asked for by the masking tools (an existing object
    // selection shown): the Core ML program's files are fetched only for a
    // click or box (`generate_ai_subject_mask`).
    let models =
        crate::ai_processing::sam_models(&app_handle, &ai_state, background != Some(true), false)
            .await
            .map_err(CommandError::from)?;
    // A request for a photo that is no longer open is dropped.
    let current = crate::image_loader::original_image(&state.source)
        .await
        .ok()
        .map(|l| l.path);
    if let Some(reason) = ahead_photo_skip(current.as_deref(), &path) {
        log::info!("AI object mask: not encoded ahead, {reason}");
        return Ok(AheadMask::Unavailable);
    }
    if cancelled() {
        log::info!("AI object mask: not encoded ahead, the task was cancelled");
        return Ok(AheadMask::Unavailable);
    }
    let start = std::time::Instant::now();
    let cancel = _guard.as_ref().map(|g| &g.token);
    match sam_embeddings(
        &state,
        &ai_state,
        &app_handle,
        &models,
        &js_adjustments,
        generation,
        cancel,
        Some(&path),
        match (background == Some(true), _asked.is_some()) {
            (false, _) => rawtonic_gpu::memory_turns::AiRun::Asked,
            (true, true) => rawtonic_gpu::memory_turns::AiRun::Pending,
            (true, false) => rawtonic_gpu::memory_turns::AiRun::Ahead,
        },
        None,
    )
    .await
    {
        Ok(_) => {
            log::info!(
                "AI object mask: background embedding of {path} ready after {} ms",
                start.elapsed().as_millis()
            );
            Ok(AheadMask::Ready)
        }
        Err(_) if cancelled() => {
            log::info!(
                "AI object mask: background encoding of {path} cancelled after {} ms",
                start.elapsed().as_millis()
            );
            Ok(AheadMask::Unavailable)
        }
        Err(e) => Err(e),
    }
}

/// The automatic selections that are computed ahead and cached per photo
/// and geometry: Subject/Background (BiRefNet) and Sky (UperNet).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AutoMask {
    Subject,
    Sky,
}

impl AutoMask {
    fn name(self) -> &'static str {
        match self {
            Self::Subject => "subject",
            Self::Sky => "sky",
        }
    }

    /// Serialises this kind's runs (`AiState::subject_lock`/`sky_lock`).
    fn lock(self, ai_state: &AiState) -> &tokio::sync::Mutex<()> {
        match self {
            Self::Subject => &ai_state.subject_lock,
            Self::Sky => &ai_state.sky_lock,
        }
    }

    fn cache(self, ai: &mut crate::ai_processing::AiModels) -> &mut Vec<CachedMask> {
        match self {
            Self::Subject => &mut ai.subject_masks,
            Self::Sky => &mut ai.sky_masks,
        }
    }
}

fn cached_mask(ai_state: &AiState, kind: AutoMask, key: &str) -> Option<Arc<String>> {
    let mut ai = lock_recover(&ai_state.models);
    kind.cache(ai.as_mut()?)
        .iter()
        .find(|m| m.key == key)
        .map(|m| m.mask_data_base64.clone())
}

fn store_mask(ai_state: &AiState, kind: AutoMask, key: String, data: Arc<String>) {
    let mut ai = lock_recover(&ai_state.models);
    let masks = kind.cache(ai.get_or_insert_with(Default::default));
    masks.retain(|m| m.key != key);
    if masks.len() >= AI_MASKS_KEPT {
        masks.remove(0);
    }
    masks.push(CachedMask {
        key,
        mask_data_base64: data,
    });
}

#[derive(Clone)]
enum Network {
    Subject(Arc<crate::ai_processing::SubjectModel>),
    Sky(Arc<crate::ai_processing::SkyModel>),
}

impl Network {
    /// Subject's low-peak graph without its arena: the reduced memory plan,
    /// ~30 % slower (G74/BRK1).
    fn runs_reduced_plan(&self) -> bool {
        matches!(self, Self::Subject(model)
            if model.memory_plan() == Some(rawtonic_onnx::MemoryPlan::LowPeakNoArena))
    }

    fn on_onnx(&self) -> bool {
        match self {
            Self::Subject(model) => model.on_onnx(),
            Self::Sky(model) => model.on_onnx(),
        }
    }

    /// One run on a constant input (Core ML only); `false` when not run.
    fn warm_up(&self) -> anyhow::Result<bool> {
        match self {
            Self::Subject(model) => model.warm_up(),
            Self::Sky(model) => model.warm_up(),
        }
    }
}

/// Whether the network for `kind` is loaded. Not a usual Subject model the
/// fetched low-peak file supersedes: the run's load replaces it (G74/FET1),
/// so its estimate counts that load.
fn model_loaded(ai_state: &AiState, kind: AutoMask) -> bool {
    lock_recover(&ai_state.models)
        .as_ref()
        .is_some_and(|ai| match kind {
            AutoMask::Subject => ai
                .subject_model
                .as_deref()
                .is_some_and(|model| !crate::ai_processing::subject_superseded(model)),
            AutoMask::Sky => ai.sky_model.is_some(),
        })
}

/// The loaded network for `kind`; with `download` false only an installed
/// model (`None` without one).
async fn network(
    ai_state: &AiState,
    app_handle: &tauri::AppHandle,
    kind: AutoMask,
    download: bool,
) -> Result<Option<Network>, CommandError> {
    network_planned(ai_state, app_handle, kind, download, false).await
}

/// `network`; `reduced`: Subject's low-peak graph with the reduced memory
/// plan (`memory_budget::Plan::Reduced`, `get_or_init_subject_model_planned`).
async fn network_planned(
    ai_state: &AiState,
    app_handle: &tauri::AppHandle,
    kind: AutoMask,
    download: bool,
    reduced: bool,
) -> Result<Option<Network>, CommandError> {
    Ok(match kind {
        AutoMask::Subject => crate::ai_processing::get_or_init_subject_model_planned(
            app_handle, ai_state, download, reduced,
        )
        .await
        .map_err(CommandError::from)?
        .map(Network::Subject),
        AutoMask::Sky => get_or_init_sky_model(app_handle, ai_state, download)
            .await
            .map_err(CommandError::from)?
            .map(Network::Sky),
    })
}

/// The Subject and Sky runs under way, by kind and mask key (the photo
/// and its geometry, `auto_mask_attempt`): from the run's turn to its end.
static RUNS_UNDER_WAY: std::sync::Mutex<Vec<(AutoMask, String)>> =
    std::sync::Mutex::new(Vec::new());

/// One entry of `RUNS_UNDER_WAY`, removed when dropped.
struct RunUnderWay {
    kind: AutoMask,
    key: String,
}

impl RunUnderWay {
    fn new(kind: AutoMask, key: &str) -> Self {
        lock_recover(&RUNS_UNDER_WAY).push((kind, key.to_string()));
        Self {
            kind,
            key: key.to_string(),
        }
    }
}

impl Drop for RunUnderWay {
    fn drop(&mut self) {
        let mut runs = lock_recover(&RUNS_UNDER_WAY);
        if let Some(i) = runs
            .iter()
            .position(|(kind, key)| *kind == self.kind && *key == self.key)
        {
            runs.swap_remove(i);
        }
    }
}

fn run_under_way(kind: AutoMask, key: &str) -> bool {
    lock_recover(&RUNS_UNDER_WAY)
        .iter()
        .any(|(k, run_key)| *k == kind && run_key == key)
}

/// How often a click that joined a run under way looks for its mask.
const JOIN_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// Waits for a run of the `kind` mask `key` under way (`RunUnderWay`) and
/// answers with its mask; `None` at once when none runs, or when it ended
/// without one (stopped for memory or cancelled) or `cancelled` holds: the
/// caller then computes it.
async fn join_run_under_way(
    ai_state: &AiState,
    kind: AutoMask,
    key: &str,
    cancelled: &impl Fn() -> bool,
) -> Option<Arc<String>> {
    let found = wait_for_run_under_way(
        || run_under_way(kind, key),
        || cached_mask(ai_state, kind, key),
        cancelled,
        JOIN_POLL,
    )
    .await;
    match &found {
        Joined::Mask(_, waited) => log::info!(
            "AI {} mask: answered from the run under way after waiting {} ms for it",
            kind.name(),
            waited.as_millis()
        ),
        Joined::Ended(waited) => log::info!(
            "AI {} mask: the run under way ended without a mask after {} ms; this click computes it",
            kind.name(),
            waited.as_millis()
        ),
        Joined::NoRun => {}
    }
    match found {
        Joined::Mask(mask, _) => Some(mask),
        _ => None,
    }
}

/// What `wait_for_run_under_way` found.
#[derive(Debug, PartialEq)]
enum Joined<M> {
    /// No run under way.
    NoRun,
    /// The run's mask, after this wait.
    Mask(M, std::time::Duration),
    /// The run ended without a mask, or the wait was cancelled.
    Ended(std::time::Duration),
}

/// While `under_way`, looks every `poll` for the mask (`cached`): the mask
/// as soon as it is there (also right after the run ended), `Ended` when
/// the run ended without it or `cancelled` holds.
async fn wait_for_run_under_way<M>(
    under_way: impl Fn() -> bool,
    cached: impl Fn() -> Option<M>,
    cancelled: &impl Fn() -> bool,
    poll: std::time::Duration,
) -> Joined<M> {
    if !under_way() {
        return Joined::NoRun;
    }
    let start = std::time::Instant::now();
    loop {
        // Before `under_way`: a run caches its mask, then ends.
        let running = under_way();
        if let Some(mask) = cached() {
            return Joined::Mask(mask, start.elapsed());
        }
        if !running || cancelled() {
            return Joined::Ended(start.elapsed());
        }
        tokio::time::sleep(poll).await;
    }
}

/// The Subject or Sky mask (PNG data URL at the photo's size) of the photo
/// that is loaded, with the caller's geometry: cached per photo and
/// geometry, else computed and cached. `asked`: the photo a click asked
/// for (`PHOTO_CHANGED` when another is loaded); `None` for background
/// requests. `download`: the model may be downloaded (a click); otherwise
/// only an installed model is used (`Ok(None)` without one: background
/// requests, a camera TIFF's migrated selection computed again on opening).
/// Cancelling `cancel` stops a run of ONNX Runtime at once. A run the
/// photographer asked for that the run-time guard stops near the memory
/// floor (`memory_broker::RunGuard`, G74/BRK5) waits for memory and runs
/// again.
#[allow(clippy::too_many_arguments)]
async fn auto_mask(
    state: &tauri::State<'_, AppState>,
    ai_state: &AiState,
    app_handle: &tauri::AppHandle,
    js_adjustments: &serde_json::Value,
    kind: AutoMask,
    version: u32,
    asked: Option<&str>,
    download: bool,
    origin: Option<Origin>,
    cancel: Option<&Arc<AiTaskToken>>,
) -> Result<Option<Arc<String>>, CommandError> {
    // What the retries of a run the guard stopped need beyond their own
    // estimates (`memory_budget::Broker::stopped_short`), for this request
    // only.
    let mut more = 0u64;
    loop {
        let mut stopped_short = None;
        let mask = auto_mask_attempt(
            state,
            ai_state,
            app_handle,
            js_adjustments,
            kind,
            version,
            asked,
            download,
            origin,
            cancel,
            more,
            &mut stopped_short,
        )
        .await?;
        match stopped_short {
            Some(short) => more = more.saturating_add(short),
            None => return Ok(mask),
        }
    }
}

/// One attempt of `auto_mask`, its asked request needing `more` bytes than
/// its estimate; `stopped_short` is set to what its retry needs beyond its
/// estimate when the run-time guard stopped its run (then `Ok(None)`, and
/// it is asked again).
#[allow(clippy::too_many_arguments)]
async fn auto_mask_attempt(
    state: &tauri::State<'_, AppState>,
    ai_state: &AiState,
    app_handle: &tauri::AppHandle,
    js_adjustments: &serde_json::Value,
    kind: AutoMask,
    version: u32,
    asked: Option<&str>,
    download: bool,
    origin: Option<Origin>,
    cancel: Option<&Arc<AiTaskToken>>,
    more: u64,
    stopped_short: &mut Option<u64>,
) -> Result<Option<Arc<String>>, CommandError> {
    let cancelled = || cancel.is_some_and(|t| t.is_cancelled());
    // Counts as running from here, so an idle unload waits for the load too.
    let _running = ai_state.lifecycle.run();
    // Keyed by the photo actually loaded, not the caller's path: a run that
    // outlives a photo switch cannot file one photo's mask under another.
    let loaded = crate::image_loader::original_image(&state.source).await?;
    if let Some(asked) = asked {
        ensure_photo(&loaded.path, asked)?;
    }
    // Each Select Subject or Select Sky version is its own mask.
    let key = format!("{}:v{version}", geometry_key(&loaded, js_adjustments));
    // Also for a mask computed ahead: a Subject request that may download,
    // or a click on Sky that may download its model, fetches the low-peak
    // Subject file in the background where it is missing.
    if starts_low_peak_fetch(kind, download, origin) {
        crate::ai_processing::fetch_low_peak_subject_in_background(app_handle);
    }
    if let Some(mask) = cached_mask(ai_state, kind, &key) {
        settle_after_answer(app_handle, &loaded.path, kind, origin, None);
        return Ok(Some(mask));
    }
    if cancelled() {
        return Err(task_cancelled());
    }
    // A run of this mask under way (made ahead when the "+" was pointed at
    // or the photo opened) is joined, not cancelled: reserving the click's
    // peak beside it made the memory budget stop that speculative run for
    // room, and the click computed the same mask from the start (3.1–3.5 s
    // of a 17 s CPU run lost on the 680M laptop, AIMW1).
    if origin.is_some()
        && let Some(mask) = join_run_under_way(ai_state, kind, &key, &cancelled).await
    {
        settle_after_answer(app_handle, &loaded.path, kind, origin, None);
        return Ok(Some(mask));
    }
    if cancelled() {
        return Err(task_cancelled());
    }
    // A request of the photographer (`origin`) reserves its peak in the
    // memory budget here, after the cache (a cached mask needs none) and
    // before the turn (a run waiting for memory must not hold back an export
    // or a compile, G74/BRK2): speculative work yields to it, caches are let
    // go for it, on a machine short of memory Subject runs its reduced plan
    // (G74/BRK1), and when no plan fits it waits (BRK2).
    // One made ahead holds its reservation already (`precompute`).
    let reservation = match origin {
        Some(origin) => {
            // Made again each attempt: a model loaded or a warped image
            // cached meanwhile lowers it.
            let request = || {
                // The low-peak Subject file is this run's prerequisite on
                // small CPU machines: its fetch is asked again while the run
                // waits (it runs beside the wait, `serves_asked`; a fetch not
                // admitted in time ends, and this starts it again).
                if download && kind == AutoMask::Subject {
                    crate::ai_processing::fetch_low_peak_subject_in_background(app_handle);
                }
                // A usual model the fetched low-peak file supersedes goes
                // first when no run holds it: its memory is room for the
                // low-peak load this run counts (G74/FET1).
                if kind == AutoMask::Subject {
                    crate::ai_processing::settle_superseded_subject(app_handle, ai_state);
                }
                asked_request(&AskedEstimate {
                    kind,
                    origin,
                    low_peak: kind == AutoMask::Subject
                        && crate::ai_processing::subject_low_peak_ready(
                            app_handle, ai_state, download,
                        ),
                    on_cpu: rawtonic_onnx::models_run_on_cpu_only(),
                    loaded: model_loaded(ai_state, kind),
                    load_ahead: kind == AutoMask::Subject
                        && crate::ai_ahead::subject_load_ahead_running(),
                    pixels: u64::from(loaded.image.width()) * u64::from(loaded.image.height()),
                    warp_shared: crate::editor_preview::full_warped_image_shared(
                        &app_handle.state::<crate::state::develop::DevelopSession>(),
                        &loaded,
                        js_adjustments,
                    ),
                    frame_rebuilds: frame_rebuilds_after_answer(download),
                })
                .more(more)
            };
            // Not started while no plan fits: the photographer is told once
            // and the run starts when memory is free; told again when the
            // wait ends, however it ends (G74/BRK2).
            let notice = MemoryWait {
                path: loaded.path.clone(),
                kind: kind.name(),
            };
            let mut told = false;
            let mut tell = |wait| {
                if let rawtonic_runtime::memory_budget::Wait::Memory { .. } = wait
                    && !told
                {
                    told = true;
                    let _ = app_handle.emit(MEMORY_WAIT_EVENT, notice.clone());
                }
            };
            // A request whose photo is no longer the one loaded (a step to
            // the next photo) stops waiting: it would keep that decode alive
            // and hold speculative work back for nothing.
            let gone = || {
                cancelled()
                    || !lock_recover(&state.source.original_image)
                        .as_ref()
                        .is_some_and(|now| {
                            // A virtual copy shares the decode: its path
                            // (with the copy's suffix) tells them apart.
                            now.path == loaded.path && Arc::ptr_eq(&now.image, &loaded.image)
                        })
            };
            let waited_since = std::time::Instant::now();
            // The mask cached meanwhile (the masking tools' run of this
            // photo answered while this click waited for its turn behind
            // that run's Sky and object encoding, 3.5 s in AIMF1) ends the
            // wait: the click answers with it.
            // The mask found is kept: the cache may let it go before this
            // answers (memory pressure).
            let found: std::sync::Mutex<Option<Arc<String>>> = std::sync::Mutex::new(None);
            let ready = || match cached_mask(ai_state, kind, &key) {
                Some(mask) => {
                    *lock_recover(&found) = Some(mask);
                    true
                }
                None => false,
            };
            let admitted = admit_asked(request, &|| gone() || ready(), &mut tell).await;
            if told {
                let _ = app_handle.emit(MEMORY_WAIT_END_EVENT, notice.clone());
            }
            let found = found.into_inner().unwrap_or_else(|e| e.into_inner());
            if admitted.is_err()
                && !cancelled()
                && let Some(mask) = found
            {
                log::info!(
                    "AI {} mask: answered from the mask computed meanwhile after waiting {} ms for its turn",
                    kind.name(),
                    waited_since.elapsed().as_millis()
                );
                settle_after_answer(app_handle, &loaded.path, kind, Some(origin), None);
                return Ok(Some(mask));
            }
            match admitted {
                Ok(reservation) => {
                    if told {
                        // It waited for memory (a pending layer at ~7 GB
                        // available, a run the guard stopped): the room is
                        // there now (G74/BRK5).
                        log::info!(
                            "AI {} mask: memory is free now after waiting {} ms for it; the run starts",
                            kind.name(),
                            waited_since.elapsed().as_millis()
                        );
                    }
                    log::info!(
                        "AI {} mask: granted {} MB; the frame after its answer {}",
                        kind.name(),
                        reservation.estimate() / MB,
                        if frame_rebuilds_after_answer(download) {
                            "builds the photo's frame caches again (counted)"
                        } else {
                            "reuses the photo's frame caches"
                        }
                    );
                    Some(reservation)
                }
                Err(_) if !cancelled() && asked.is_some() => {
                    return Err(CommandError::new(ErrorCode::Stale, PHOTO_CHANGED));
                }
                Err(e) => return Err(e),
            }
        }
        None => None,
    };
    // This kind's runs one at a time, taken after the memory: a request
    // waiting for memory must not hold back a run of its kind made ahead
    // that holds memory already (it would never end, G74/BRK2).
    let mut _run = kind.lock(ai_state).lock().await;
    if let Some(mask) = cached_mask(ai_state, kind, &key) {
        settle_after_answer(app_handle, &loaded.path, kind, origin, reservation);
        return Ok(Some(mask));
    }
    if cancelled() {
        return Err(task_cancelled());
    }
    if let Some(asked) = asked {
        let now = crate::image_loader::original_image(&state.source).await?;
        ensure_photo(&now.path, asked)?;
    }
    // Not beside an idle shader compile or an export where they take turns
    // (model load included); a cached mask above needs none. The wait is
    // without this kind's lock: a click must not queue behind a run made
    // ahead that waits for a compile (the click stops that compile).
    // Asked for is a request for the open photo (`asked`), whether or not
    // it may download (a pasted mask uses only an installed model); only
    // background requests are runs made ahead, which a compile a frame
    // waits for does not wait for (`memory_turns`, DVL5 review r1). One of
    // them that holds the photographer's grant (a pending layer, `origin`)
    // does not wait with it for a whole export (`AiRun::Pending`, AISUB1).
    let _turn = if rawtonic_gpu::memory_turns::takes_turns() {
        drop(_run);
        use rawtonic_gpu::memory_turns::AiRun;
        let turn = crate::ai_lifecycle::turn_of(match (&asked, &reservation) {
            (Some(_), _) => AiRun::Asked,
            (None, Some(_)) => AiRun::Pending,
            (None, None) => AiRun::Ahead,
        })
        .await;
        _run = kind.lock(ai_state).lock().await;
        if let Some(mask) = cached_mask(ai_state, kind, &key) {
            settle_after_answer(app_handle, &loaded.path, kind, origin, reservation);
            return Ok(Some(mask));
        }
        if cancelled() {
            return Err(task_cancelled());
        }
        Some(turn)
    } else {
        None
    };
    // From here to its end a click for the same mask joins it.
    let _under_way = RunUnderWay::new(kind, &key);
    let reduced = reservation
        .as_ref()
        .is_some_and(|r| r.plan() == rawtonic_runtime::memory_budget::Plan::Reduced);
    // The reduced plan takes longer (36–42 s for 51 MP on a Radeon 680M
    // laptop, WBRK2): the layer says why while it computes (G74/BRK3).
    let mut _slow = reduced.then(|| SlowMode::tell(app_handle, &loaded.path, kind));
    // The model's first run on this Mac waits for its GPU kernels (20-30 s
    // on a fresh install when the warm-up has not built them yet, AIMF1):
    // the layer computing says so. Asked for only; Core ML only.
    // From the start when the click downloads the model: the files, the
    // program's compile on its first load (5-9 s) and the first run all
    // come before the mask (review AIMF1 r2).
    let first_run_pending = || {
        origin.is_some()
            && !ai_state
                .warm_up_fell_back
                .load(std::sync::atomic::Ordering::Relaxed)
            && (crate::ai_processing::core_ml_first_run_pending(app_handle, kind == AutoMask::Sky)
                || download
                    && !model_loaded(ai_state, kind)
                    && crate::ai_processing::core_ml_never_run(app_handle, kind == AutoMask::Sky))
    };
    let mut _first_use =
        first_run_pending().then(|| FirstUse::tell(app_handle, &loaded.path, kind));
    let _stage = crate::memory_broker::Stage::new(format!("AI {} mask run", kind.name()));
    // The photo's warped image is made while a model that is not loaded yet
    // loads (Core ML loads on a worker thread): a first click waits for the
    // longer of the two instead of both. Only when the model will be there:
    // asked for, or installed.
    let warp = || async {
        let start = std::time::Instant::now();
        let image = crate::editor_preview::cached_full_warped_image(
            app_handle,
            loaded.image.clone(),
            loaded.is_raw,
            js_adjustments.clone(),
        )
        .await?;
        Ok::<_, String>((image, start.elapsed().as_millis()))
    };
    let (network, warped) = if !model_loaded(ai_state, kind)
        && (download || mask_model_installed(app_handle, kind == AutoMask::Sky))
    {
        let (network, warped) = tokio::join!(
            network_planned(ai_state, app_handle, kind, download, reduced),
            warp()
        );
        (network?, Some(warped?))
    } else {
        (
            network_planned(ai_state, app_handle, kind, download, reduced).await?,
            None,
        )
    };
    log::info!(
        "Develop memory: AI {} mask model ready; {}",
        kind.name(),
        crate::memory_pressure::memory_line()
    );
    let during_load = if warped.is_some() {
        " (while the model loaded)"
    } else {
        ""
    };
    let Some(network) = network else {
        return Ok(None);
    };
    // Not on ONNX Runtime (no Core ML program here, or it failed): nothing
    // waits for Core ML's kernels (review AIMF1 r1).
    if network.on_onnx() {
        _first_use = None;
    } else if _first_use.is_none() && first_run_pending() {
        _first_use = Some(FirstUse::tell(app_handle, &loaded.path, kind));
    }
    // A model loaded for the reduced plan serves a full grant too: the
    // run is as slow then, and says so (review r1).
    if _slow.is_none() && network.runs_reduced_plan() {
        _slow = Some(SlowMode::tell(app_handle, &loaded.path, kind));
    }
    if cancelled() {
        return Err(task_cancelled());
    }
    let start = std::time::Instant::now();
    let (warped_image, warped_ms) = match warped {
        Some(warped) => warped,
        None => warp().await?,
    };
    let (width, height) = (warped_image.width(), warped_image.height());
    log::info!(
        "Develop memory: AI {} mask warped image {width}x{height} ready; {}",
        kind.name(),
        crate::memory_pressure::memory_line()
    );
    // A background run on the CPU peaks 2.2-2.5 GB above the model: what
    // rebuilds on demand goes first (AIMEM: 5699 -> 5580 MB on a Mac mini).
    // A click's run keeps the caches the next edit uses; so does this one for
    // the warped image: the run holds it anyway, so releasing the cache's
    // reference saves nothing, and the next mask (Sky, SAM) rebuilds it.
    if !download && rawtonic_onnx::models_run_on_cpu_only() {
        crate::memory_pressure::release_rebuildable_memory_keeping(app_handle, true);
    }
    // Only an ONNX Runtime run can be stopped; Core ML needs no ONNX Runtime
    // at all (without one, creating run options would fail). Subject's carry
    // its memory plan's (the low-peak plan gives its arena back after the run).
    let options = match &network {
        Network::Subject(model) => model
            .run_options()
            .map_err(|e| e.to_string())?
            .map(Arc::new),
        Network::Sky(_) if network.on_onnx() => Some(Arc::new(
            ort::session::RunOptions::new().map_err(|e| e.to_string())?,
        )),
        Network::Sky(_) => None,
    };
    let watcher = cancel.zip(options.clone()).map(|(token, options)| {
        let token = token.clone();
        tokio::spawn(async move {
            token.wait_for_cancel().await;
            let _ = options.terminate();
        })
    });
    // A granted run of the photographer's stops before it takes the system
    // below the memory floor (G74/BRK5): speculative work is cancelled and
    // the run waits for memory to run again.
    let guard = reservation
        .as_ref()
        .zip(options.clone())
        .map(|(reservation, options)| {
            crate::memory_broker::RunGuard::start(reservation.label(), move || {
                let _ = options.terminate();
            })
        });
    let is_raw = loaded.is_raw;
    let run_options = options.clone();
    // The run ended because its options were terminated (the guard's stop,
    // or a cancel), not for another error.
    let terminated = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let run_terminated = terminated.clone();
    let result = tokio::task::spawn_blocking(move || {
        let run = std::time::Instant::now();
        let qos = crate::ai_processing::thread_qos();
        let (mask, backend) = match &network {
            Network::Subject(model) => (
                subject_selection(
                    warped_image.as_ref(),
                    model,
                    is_raw,
                    run_options.as_deref(),
                    version,
                ),
                model.backend_name(),
            ),
            Network::Sky(model) => (
                run_sky_seg_model(
                    warped_image.as_ref(),
                    model,
                    is_raw,
                    run_options.as_deref(),
                    version,
                ),
                model.backend_name(),
            ),
        };
        if mask.as_ref().is_err_and(rawtonic_onnx::is_termination) {
            run_terminated.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let mask = mask.map_err(|e| e.to_string())?;
        let model_ms = run.elapsed().as_millis();
        let png = std::time::Instant::now();
        let data = encode_to_base64_png(&mask)?;
        log::info!(
            "AI {} mask: PNG {} ms",
            kind.name(),
            png.elapsed().as_millis()
        );
        Ok::<_, String>((data, model_ms, format!("{backend}, QoS {qos}")))
    })
    .await;
    if let Some(watcher) = watcher {
        watcher.abort();
    }
    let tripped = guard.and_then(|guard| guard.finish());
    if cancelled() {
        return Err(task_cancelled());
    }
    // Only a run the guard's stop ended waits and runs again; any other
    // error stays the answer.
    if let (Some(at), Some(reservation)) = (tripped, reservation.as_ref())
        && terminated.load(std::sync::atomic::Ordering::SeqCst)
    {
        // The larger of the guard's sample and now: what the run freed
        // while it stopped still counts (review r2).
        let app_now = crate::memory_pressure::reading().app.max(at.app);
        let short = crate::memory_broker::BROKER.stopped_short(reservation, app_now);
        log::info!(
            "AI {} mask: run stopped with {} MB available, {} MB is kept for the system; it runs again when there is room for {} MB more than its estimate; {}",
            kind.name(),
            at.available / MB,
            rawtonic_runtime::memory_budget::floor(at.total) / MB,
            short / MB,
            crate::memory_pressure::memory_line()
        );
        *stopped_short = Some(short);
        return Ok(None);
    }
    let (data, model_ms, backend) = result.map_err(|e| e.to_string())??;
    log::info!(
        "AI {} mask: {} {width}x{height} (raw {is_raw}) on {backend}: warped image {warped_ms} ms{during_load}, model {model_ms} ms, total {} ms",
        kind.name(),
        loaded.path,
        start.elapsed().as_millis()
    );
    let data = Arc::new(data);
    store_mask(ai_state, kind, key, data.clone());
    // Not under the AI turn after the answer: a compile the frame with the
    // mask waits for would wait for it.
    drop(_turn);
    settle_after_answer(app_handle, &loaded.path, kind, origin, reservation);
    Ok(Some(data))
}

/// Whether the frame with an asked run's mask builds the open photo's frame
/// caches again after its answer (`AskedEstimate::frame_rebuilds`): they
/// were let go and no frame built them since (`memory_broker::
/// frame_caches_dropped`), or this run lets them go itself (an installed
/// model on the CPU, BRK3 review r1); not when an answer held for its frame
/// counts that frame already (a migrated photo's Subject and Sky).
fn frame_rebuilds_after_answer(download: bool) -> bool {
    (crate::memory_broker::frame_caches_dropped()
        || (!download && rawtonic_onnx::models_run_on_cpu_only()))
        && !crate::memory_broker::frame_counted_by_an_answer()
}

/// What follows the answer of a click or a pending layer (the webview puts
/// the mask in its layer: the frame with the mask, the saved thumbnail)
/// stays under the run's grant, or a hold of what is still to come when the
/// mask was cached, until that frame settled (`memory_broker::after_answer`,
/// G74/BRK3, BRK4). Not for the masking tools' run: its mask is kept for a
/// click, no frame follows it.
fn settle_after_answer(
    app_handle: &tauri::AppHandle,
    path: &str,
    kind: AutoMask,
    origin: Option<Origin>,
    reservation: Option<rawtonic_runtime::memory_budget::Reservation>,
) {
    let Some(origin) = origin.filter(|origin| answer_goes_into_a_layer(*origin)) else {
        return;
    };
    crate::memory_broker::after_answer(
        app_handle,
        Some(path),
        reservation,
        asked_label(kind, origin),
    );
}

/// Whether the webview puts the answer of a request from `origin` into a
/// layer at once (a frame with the mask follows it).
fn answer_goes_into_a_layer(origin: Origin) -> bool {
    matches!(origin, Origin::Click | Origin::Pending)
}

/// Told when an AI mask run the photographer asked for runs its reduced
/// plan (`SlowMode`): it takes longer, and the layer computing says so.
pub(crate) const SLOW_MODE_EVENT: &str = "ai-mask-slow-mode";
/// Told when that run ends, however it ends, with the same `MemoryWait`.
pub(crate) const SLOW_MODE_END_EVENT: &str = "ai-mask-slow-mode-end";

/// A run on the reduced plan while it lives: `SLOW_MODE_EVENT`, then
/// `SLOW_MODE_END_EVENT` when it is dropped.
struct SlowMode {
    app: tauri::AppHandle,
    notice: MemoryWait,
}

impl SlowMode {
    fn tell(app: &tauri::AppHandle, path: &str, kind: AutoMask) -> Self {
        let notice = MemoryWait {
            path: path.to_string(),
            kind: kind.name(),
        };
        let _ = app.emit(SLOW_MODE_EVENT, notice.clone());
        Self {
            app: app.clone(),
            notice,
        }
    }
}

impl Drop for SlowMode {
    fn drop(&mut self) {
        let _ = self.app.emit(SLOW_MODE_END_EVENT, self.notice.clone());
    }
}

/// Told when an AI mask run the photographer asked for is its model's first
/// run on this Mac (`FirstUse`): it waits for Core ML to build the model's
/// GPU kernels, and the layer computing says so.
pub(crate) const FIRST_USE_EVENT: &str = "ai-mask-first-use";
/// Told when that run ends, however it ends, with the same `MemoryWait`.
pub(crate) const FIRST_USE_END_EVENT: &str = "ai-mask-first-use-end";

/// A model's first run on this Mac while it lives: `FIRST_USE_EVENT`, then
/// `FIRST_USE_END_EVENT` when it is dropped.
struct FirstUse {
    app: tauri::AppHandle,
    notice: MemoryWait,
}

impl FirstUse {
    fn tell(app: &tauri::AppHandle, path: &str, kind: AutoMask) -> Self {
        let notice = MemoryWait {
            path: path.to_string(),
            kind: kind.name(),
        };
        let _ = app.emit(FIRST_USE_EVENT, notice.clone());
        Self {
            app: app.clone(),
            notice,
        }
    }
}

impl Drop for FirstUse {
    fn drop(&mut self) {
        let _ = self.app.emit(FIRST_USE_END_EVENT, self.notice.clone());
    }
}

/// The automatic selections an export, a collage or the selection queue
/// computes for a photo that was never opened (`ai_selections::
/// detect_missing`), with the app's models as the editor runs them: an
/// installed model only (nothing is downloaded; one that is not installed
/// fails that photo, naming the way to get it), one run of each kind at a
/// time, kept from an idle unload while it runs. Called from worker
/// threads, outside the async runtime.
pub(crate) struct ExportSelections<'a> {
    pub app_handle: &'a tauri::AppHandle,
    pub subject: Option<&'a crate::memory_broker::ExportSubject>,
}

/// The error of a model that is not installed for a selection.
fn not_installed(what: &str) -> String {
    format!(
        "the {what} model is not installed (open the photo in Develop once to download it, then try again)"
    )
}

impl rawtonic_engine::ai_selections::SelectionDetector for ExportSelections<'_> {
    fn detect(
        &self,
        selection: rawtonic_engine::ai_selections::AutoSelection,
        parameters: &serde_json::Value,
        warped: &image::DynamicImage,
        linear: bool,
    ) -> Result<String, String> {
        use rawtonic_engine::ai_selections::{self as sel, AutoSelection};
        let ai_state = self.app_handle.state::<AiState>();
        ai_state.lifecycle.touch();
        let _running = ai_state.lifecycle.run();
        let started = std::time::Instant::now();
        let logged = |data: String| {
            log::info!(
                "AI {} mask for a closed photo: {}x{} in {} ms",
                selection.name(),
                warped.width(),
                warped.height(),
                started.elapsed().as_millis()
            );
            Ok(data)
        };
        let kind = match selection {
            AutoSelection::Sky => AutoMask::Sky,
            AutoSelection::Subject => AutoMask::Subject,
            AutoSelection::People => {
                let models =
                    tauri::async_runtime::block_on(crate::ai_faces::models(self.app_handle, false))
                        .map_err(|e| {
                            if e.message == crate::ai_faces::FACE_MODELS_MISSING {
                                not_installed("face")
                            } else {
                                e.message
                            }
                        })?;
                let mask = rawtonic_faces::recipe::people_selection(
                    warped,
                    linear,
                    &models,
                    &sel::people_parts(parameters),
                    sel::people_person(parameters),
                )?;
                return encode_to_base64_png(&mask).and_then(logged);
            }
            AutoSelection::Depth => {
                if !crate::ai_processing::depth_model_installed(self.app_handle) {
                    return Err(not_installed("Depth"));
                }
                let model = tauri::async_runtime::block_on(
                    crate::ai_processing::get_or_init_depth_model(self.app_handle, &ai_state),
                )
                .map_err(|e| e.to_string())?;
                // As the editor stores it (`generate_ai_depth_mask`): the
                // network's depth at the warped photo's size.
                let depth =
                    run_depth_anything_model(warped, &model, linear).map_err(|e| e.to_string())?;
                let full = image::imageops::resize(
                    &depth,
                    warped.width(),
                    warped.height(),
                    image::imageops::FilterType::Triangle,
                );
                return encode_to_base64_png(&full).and_then(logged);
            }
            AutoSelection::Landscape => {
                let parts = sel::landscape_parts(parameters)
                    .ok_or_else(|| "a Landscape selection without known parts".to_string())?;
                return self
                    .detect_landscape(&[parts], warped, linear)
                    .map(|mut masks| masks.remove(0));
            }
        };
        let _run = kind.lock(&ai_state).blocking_lock();
        let subject = self.subject.filter(|_| kind == AutoMask::Subject);
        let kept = subject.and_then(crate::memory_broker::ExportSubject::kept_model);
        let network = match kept {
            Some(model) => Network::Subject(model),
            None => {
                tauri::async_runtime::block_on(network(&ai_state, self.app_handle, kind, false))?
                    .ok_or_else(|| not_installed(selection.name()))?
            }
        };
        if let (Some(subject), Network::Subject(model)) = (subject, &network) {
            subject.keep_model(model);
        }
        let mask = match &network {
            Network::Subject(model) => subject_selection(
                warped,
                model,
                linear,
                None,
                sel::subject_version(parameters),
            ),
            Network::Sky(model) => {
                run_sky_seg_model(warped, model, linear, None, sel::sky_version(parameters))
            }
        }
        .map_err(|e| e.to_string())?;
        encode_to_base64_png(&mask).and_then(logged)
    }

    fn detect_landscape(
        &self,
        sets: &[rawtonic_engine::ai_selections::LandscapeParts],
        warped: &image::DynamicImage,
        linear: bool,
    ) -> Result<Vec<String>, String> {
        let ai_state = self.app_handle.state::<AiState>();
        let sets = sets
            .iter()
            .map(|set| {
                rawtonic_segment::landscape_parts(&set.keys()).map(|parts| (parts, set.version))
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        ai_state.lifecycle.touch();
        let _running = ai_state.lifecycle.run();
        let _run = ai_state.landscape_lock.blocking_lock();
        let model = tauri::async_runtime::block_on(
            crate::ai_processing::get_or_init_landscape_model(self.app_handle, &ai_state, false),
        )
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            "the Landscape model is not installed (open a Landscape mask's settings in Develop once to download it, then export again)".to_string()
        })?;
        let started = std::time::Instant::now();
        let probabilities = rawtonic_segment::landscape_probabilities(warped, &model, linear, None)
            .map_err(|e| e.to_string())?;
        log::info!(
            "AI landscape for an export: {}x{} in {} ms",
            warped.width(),
            warped.height(),
            started.elapsed().as_millis()
        );
        sets.iter()
            .map(|(parts, version)| {
                encode_to_base64_png(&rawtonic_segment::landscape_mask_grid(
                    &probabilities,
                    parts,
                    *version,
                ))
            })
            .collect()
    }
}

#[allow(clippy::too_many_arguments)]
async fn subject_mask(
    state: &tauri::State<'_, AppState>,
    ai_state: &AiState,
    app_handle: &tauri::AppHandle,
    js_adjustments: &serde_json::Value,
    version: u32,
    asked: &str,
    download: bool,
    origin: Origin,
    cancel: Option<&Arc<AiTaskToken>>,
) -> Result<Option<Arc<String>>, CommandError> {
    auto_mask(
        state,
        ai_state,
        app_handle,
        js_adjustments,
        AutoMask::Subject,
        version,
        Some(asked),
        download,
        Some(origin),
        cancel,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn sky_mask(
    state: &tauri::State<'_, AppState>,
    ai_state: &AiState,
    app_handle: &tauri::AppHandle,
    js_adjustments: &serde_json::Value,
    version: u32,
    asked: &str,
    download: bool,
    origin: Origin,
    cancel: Option<&Arc<AiTaskToken>>,
) -> Result<Option<Arc<String>>, CommandError> {
    auto_mask(
        state,
        ai_state,
        app_handle,
        js_adjustments,
        AutoMask::Sky,
        version,
        Some(asked),
        download,
        Some(origin),
        cancel,
    )
    .await
}

/// `precompute`'s admission gave up: the photographer opened the masking
/// tools meanwhile, so it runs as their request.
const ASKED_MEANWHILE: &str = "asked for meanwhile";

/// Which request of the photographer an AI mask run serves (the memory
/// budget's `Class::Asked`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// A click (a new Subject or Sky layer, a component added).
    Click,
    /// The masking tools opened (`precompute` asked for).
    Tools,
    /// A pending layer of the open photo (no mask data yet: pasted or synced
    /// settings, a preset, a crash before the mask was saved), computed as
    /// the photo opens (`useAiMasking`). MEMB1: these ran past every memory
    /// check and started a model load and run at Develop open.
    Pending,
}

impl Origin {
    /// The webview's `pending` flag of a mask command.
    pub(crate) fn asked(pending: Option<bool>) -> Self {
        if pending == Some(true) {
            Origin::Pending
        } else {
            Origin::Click
        }
    }
}

/// Whether an AI mask request of `kind` starts the background fetch of the
/// low-peak Subject file (`ai_processing::fetch_low_peak_subject_in_background`,
/// which fetches only where that file is preferred and only the usual one
/// is installed): a Subject request that may download (`download`; the
/// file is its run's prerequisite), and the photographer's click on Sky
/// that may download its model, as an object selection does
/// (`generate_ai_subject_mask`). So an install from before the low-peak
/// file has it, and its graph built ahead, before the first Subject click
/// when another AI mask tool was used first (G74/AILP1: the first-session
/// click under an export waited 61-67 s for that fetch and the graph's
/// build, about 31 s with both done). Never for a Sky mask made ahead or a
/// pending one from opening a photo, applying a preset or pasting/syncing
/// settings. An explicit tool opening uses `prefetch_low_peak_subject`.
/// After the fetch, later Subject masks (also a pending one at export)
/// run the low-peak graph, as after a
/// Subject request's fetch before: which file is installed decides the
/// graph, and the same installed files give the same masks and exports;
/// the two graphs' full-size selections differ in 0-37 pixels by at most
/// 1/255 (MEM21, docs/MODELS.md). Accepted by the coordinator
/// (2026-12-04, AILP1 review r2): not visible in an export; pinning the
/// graph per recipe is a design task of its own (should_fix, notes:
/// parity-gaps/G74).
fn starts_low_peak_fetch(kind: AutoMask, download: bool, origin: Option<Origin>) -> bool {
    download
        && match kind {
            AutoMask::Subject => true,
            AutoMask::Sky => origin == Some(Origin::Click),
        }
}

/// What an asked AI mask run's estimate depends on (`asked_request`).
#[derive(Clone, Copy, Debug)]
struct AskedEstimate {
    kind: AutoMask,
    origin: Origin,
    /// Subject runs the low-peak graph on the CPU (≤ 16 GB, file installed).
    low_peak: bool,
    /// Every model runs on the CPU.
    on_cpu: bool,
    /// The model is loaded already.
    loaded: bool,
    /// A load of the model made ahead runs now
    /// (`ai_ahead::subject_load_ahead_running`): the run cannot start before
    /// it ends and takes the loaded model then (G74/AILPB3).
    load_ahead: bool,
    /// The open photo's full-resolution pixels.
    pixels: u64,
    /// The photo's full-resolution warped image is cached or being built
    /// (`editor_preview::full_warped_image_shared`): the run adds none.
    warp_shared: bool,
    /// The open photo's frame caches were let go since its last settled
    /// frame (`memory_broker::frame_caches_dropped`): the frame with the
    /// new mask builds them again after the answer, beside what the run
    /// keeps (G74/BRK3).
    frame_rebuilds: bool,
}

/// Told when an AI mask run the photographer asked for does not start for
/// want of memory (`MemoryWait`); the webview shows a notice and the run
/// starts by itself when memory is free.
pub(crate) const MEMORY_WAIT_EVENT: &str = "ai-mask-memory-wait";
/// Told when such a wait ends (started, cancelled or the photo changed),
/// with the same `MemoryWait`.
pub(crate) const MEMORY_WAIT_END_EVENT: &str = "ai-mask-memory-wait-end";

#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct MemoryWait {
    /// The photo the mask is for.
    path: String,
    /// "subject" or "sky"; "object" for a click or box on an object, which
    /// only waits for memory (OBJW1).
    kind: &'static str,
}

const MB: u64 = 1_000_000;

/// The low-peak Subject model's weights on x86 (MEM21: 2.50 GB resident
/// after the first run with +1.36 GB of it the run → ≈ 1.0 GB model, as
/// AIMEM measured the usual graph's).
const LOW_PEAK_MODEL: u64 = 1000 * MB;
/// Its run with the shipped plan (`MemoryPlan::LowPeak`, arena shrunk after
/// the run). The arena is committed at once and touched as the network
/// walks it, so the system's available memory, not the app's Private
/// Bytes, is what it takes: the largest fall of the available memory from
/// the grant to the answer in the 7 granted full-plan Subject runs of WBRK5
/// on the Lenovo (Ryzen 5 PRO 6650U, 14 GB, Windows, ONNX Runtime CPU;
/// 51 MP, model not loaded, warp not shared; 1 s samples) was 3754 MB over
/// model and warp of 1604 MB → 2150 MB for the run (G74/BRK6; notes:
/// benchmark-results/brk6-2026-11-27 §1). MEM21 measured +1362 MB on x86
/// in a process of its own.
const LOW_PEAK_RUN: u64 = 2200 * MB;
/// What a run that loaded the low-peak model keeps in the app at its answer
/// beyond the model and the warped image: 1600–1988 MB over the app at the
/// grant with 604 MB of warp in the 4 full-plan pending layers of WBRK5
/// (1604 counted) → up to 384 MB. The frame with the mask builds the
/// photo's caches beside it (G74/BRK6). A loaded model's is in the app
/// already.
const LOW_PEAK_KEPT_AT_ANSWER: u64 = 400 * MB;
/// The reduced plan's run (`MemoryPlan::LowPeakNoArena`, MEM21 option B):
/// +643 MB on x86 alone (MEM21), but in the app on the Lenovo the whole
/// reduced plan grew its Private Bytes by up to 2686 MB over model and
/// warped image of 1613 MB, i.e. +1073 MB for the run: the largest peak
/// growth from the grant to the answer (1 s samples of the app's Private
/// Bytes) in the 16 reduced-plan runs from the saved optimized graph of
/// WBRK2 and WBRK3 at 7–8.5 GB available (51 MP; notes: benchmark-results/
/// brk5-2026-11-27 §1). The 950 MB before (WBRK2 alone) was below one of
/// them (G74/BRK5).
const LOW_PEAK_RUN_REDUCED: u64 = 1100 * MB;
/// A first session of the low-peak graph optimizes and saves it
/// (`rawtonic_onnx`'s optimized graph cache), then loads the saved graph:
/// 1898 MB peak resident on x86 against 1999 MB for that session's first
/// run (BRK5, VmHWM): below the model and either plan's run, so the
/// estimates hold for a first session too (WBRK4: before the reload such
/// a session's run took the app 1.3 GB past its grant).
const LOW_PEAK_FIRST_SESSION: u64 = 1900 * MB;
const _: () = assert!(LOW_PEAK_FIRST_SESSION <= LOW_PEAK_MODEL + LOW_PEAK_RUN_REDUCED);
/// The photo's warped full-resolution image the network reads: 12 bytes
/// per pixel (8-bit RGB working copy and its float input; MEMB1 §4,
/// ≈ 0.6 GB for the 51 MP RAF).
const WARP_BYTES_PER_PIXEL: u64 = 12;

/// Quotes the full plan used by closed-photo exports. A warm quote pins the
/// very model it counts as resident, even if memory pressure evicts the cache
/// before the export finishes decoding.
pub(crate) fn export_subject_request(
    app: &tauri::AppHandle,
    pixels: u64,
) -> crate::memory_broker::ExportSubjectRequest {
    let ai = app.state::<AiState>();
    crate::ai_processing::settle_superseded_subject(app, &ai);
    let model = lock_recover(&ai.models)
        .as_ref()
        .and_then(|models| models.subject_model.clone())
        .filter(|model| !crate::ai_processing::subject_superseded(model));
    let loaded = model.is_some();
    let low_peak = model.as_ref().map_or_else(
        || crate::ai_processing::subject_low_peak_ready(app, &ai, false),
        |model| model.low_peak(),
    );
    let bytes = if low_peak {
        low_peak_ahead_need(loaded, pixels)
    } else {
        crate::ai_ahead::estimated_peak(
            crate::ai_ahead::AheadJob::Subject,
            rawtonic_onnx::models_run_on_cpu_only(),
            loaded,
        )
        .saturating_add(pixels.saturating_mul(WARP_BYTES_PER_PIXEL))
    };
    crate::memory_broker::ExportSubjectRequest { bytes, model }
}

/// The memory budget's request for an AI mask run the photographer asked
/// for: one at a time, started only when one of its plans fits (G74/BRK2;
/// until then it waits and the photographer is told). Subject on the
/// low-peak CPU graph (the 14–16 GB machines where memory runs short): the
/// model (unless loaded), the run and the warped image (unless cached or
/// being built: the run shares it), with the reduced plan's run as its
/// fallback;
/// elsewhere MEM18's measured peaks (`ai_ahead::estimated_peak`), no
/// fallback. A pending layer waits longer for the open photo's frames.
fn asked_request(e: &AskedEstimate) -> rawtonic_runtime::memory_budget::Request {
    use rawtonic_runtime::memory_budget::{
        ASKED_WAITS_FOR_VISIBLE, Class, PENDING_WAITS_FOR_VISIBLE, Request,
    };
    let label = asked_label(e.kind, e.origin);
    let wait = if e.origin == Origin::Pending {
        PENDING_WAITS_FOR_VISIBLE
    } else {
        ASKED_WAITS_FOR_VISIBLE
    };
    // After the answer the frame with the mask renders under the same grant
    // (`memory_broker::after_answer`): when the photo's frame caches
    // are gone it builds them again (`FRAME_BYTES_PER_PIXEL`) beside what
    // the run keeps — the model and the warped image it cached. The run's
    // own memory is free by then, so the grant covers the larger of the two
    // (WBRK2: +2.96 GB within 1 s of a pending layer's answer at 7 GB).
    let after = if e.frame_rebuilds {
        e.pixels
            .saturating_mul(crate::memory_broker::FRAME_BYTES_PER_PIXEL)
    } else {
        0
    };
    let request = if e.kind == AutoMask::Subject && e.low_peak {
        let warp = if e.warp_shared {
            0
        } else {
            e.pixels * WARP_BYTES_PER_PIXEL
        };
        let base = if e.loaded { 0 } else { LOW_PEAK_MODEL } + warp;
        let kept = if e.loaded { 0 } else { LOW_PEAK_KEPT_AT_ANSWER };
        let after = if after > 0 { base + kept + after } else { 0 };
        Request::new(Class::Asked, label, (base + LOW_PEAK_RUN).max(after))
            .reduced((base + LOW_PEAK_RUN_REDUCED).max(after))
            .after_load_ahead(e.load_ahead && !e.loaded)
    } else {
        let job = match e.kind {
            AutoMask::Subject => crate::ai_ahead::AheadJob::Subject,
            AutoMask::Sky => crate::ai_ahead::AheadJob::Sky,
        };
        Request::new(
            Class::Asked,
            label,
            crate::ai_ahead::estimated_peak(job, e.on_cpu, e.loaded).max(after),
        )
    };
    request.exclusive().visible_wait(wait).only_when_it_fits()
}

/// The peak of a Subject mask made ahead on the low-peak CPU graph: the
/// full plan of a click's request (`asked_request`: the model unless
/// loaded, the warped image, the run), without the frame a click's answer
/// may rebuild (a run made ahead holds no grant past its mask). The warped
/// image always counts: one cached when the estimate is made may be let
/// go (an idle compile) while it waits for admission, and the run then
/// builds it again. On the Lenovo (6650U, 14 GB) runs made ahead with the model
/// loaded peaked at +2.1–2.55 GB when nothing ran beside them (AIMW1,
/// WAIMW1 runs A and C), under the 2.2 GB run plus warp counted here.
fn low_peak_ahead_need(loaded: bool, pixels: u64) -> u64 {
    let model = if loaded { 0 } else { LOW_PEAK_MODEL };
    model
        .saturating_add(pixels.saturating_mul(WARP_BYTES_PER_PIXEL))
        .saturating_add(LOW_PEAK_RUN)
}

/// The memory budget's label of an AI mask run asked for.
fn asked_label(kind: AutoMask, origin: Origin) -> &'static str {
    match (kind, origin) {
        (AutoMask::Subject, Origin::Click) => "AI subject click",
        (AutoMask::Subject, Origin::Tools) => "AI subject for the masking tools",
        (AutoMask::Subject, Origin::Pending) => "AI subject pending layer",
        (AutoMask::Sky, Origin::Click) => "AI sky click",
        (AutoMask::Sky, Origin::Tools) => "AI sky for the masking tools",
        (AutoMask::Sky, Origin::Pending) => "AI sky pending layer",
    }
}

/// The object encoding's estimated peak for the loaded photo: the encoder
/// (`ai_ahead::estimated_peak`, model unless loaded, and its run) and the
/// photo's full-resolution warped image the encoding builds unless it is
/// cached or being built (`object_encoding_peak`).
fn object_encoding_need(
    app_handle: &tauri::AppHandle,
    state: &AppState,
    ai_state: &AiState,
    js_adjustments: &serde_json::Value,
) -> u64 {
    let photo = lock_recover(&state.source.original_image).clone();
    let warp = photo.map_or(WarpBuild::SHARED, |loaded| {
        warp_build(app_handle, &loaded, js_adjustments)
    });
    object_encoding_peak(sam_models_loaded(ai_state), warp)
}

fn sam_models_loaded(ai_state: &AiState) -> bool {
    lock_recover(&ai_state.models)
        .as_ref()
        .is_some_and(|ai| ai.sam_models.is_some())
}

/// What building the photo's full-resolution warped image adds to memory
/// (`mask_generation::prepare_shared_warped_mask_image`), by the sizes of
/// its buffers (`mask_generation::warped_mask_image_bytes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WarpBuild {
    /// While it builds: a RAW whose geometry warps holds its processed copy
    /// beside the warp's output, two buffers (G74 OBJW2, AIOBJ1 should_fix),
    /// and the warp's buffers in system memory where it runs on the GPU
    /// (OBJW3).
    peak: u64,
    /// Its result, kept while the image is used.
    kept: u64,
}

impl WarpBuild {
    /// Cached or being built: nothing to build.
    const SHARED: Self = Self { peak: 0, kept: 0 };

    /// The build that allocates `bytes`.
    fn of(bytes: crate::mask_generation::WarpedMaskBytes) -> Self {
        Self {
            peak: bytes.peak,
            kept: bytes.kept,
        }
    }
}

/// The build of the decoded photo `loaded`'s full-resolution warped image
/// with `js_adjustments`' geometry (`WarpBuild::of`), built from scratch:
/// its host buffers and, where the warp runs on the GPU, its buffers in system
/// memory (G74 OBJW3).
fn warp_build_unshared(
    loaded: &crate::state::source::LoadedImage,
    js_adjustments: &serde_json::Value,
) -> WarpBuild {
    WarpBuild::of(crate::mask_generation::warped_mask_image_bytes(
        &loaded.image,
        loaded.is_raw,
        js_adjustments,
    ))
}

/// `warp_build_unshared`, or nothing when that warped image is shared
/// (cached or being built).
fn warp_build(
    app_handle: &tauri::AppHandle,
    loaded: &crate::state::source::LoadedImage,
    js_adjustments: &serde_json::Value,
) -> WarpBuild {
    let shared = crate::editor_preview::full_warped_image_shared(
        &app_handle.state::<crate::state::develop::DevelopSession>(),
        loaded,
        js_adjustments,
    );
    if shared {
        WarpBuild::SHARED
    } else {
        warp_build_unshared(loaded, js_adjustments)
    }
}

/// `object_encoding_need` from whether the model is loaded and the warped
/// image's build (`WarpBuild`). The warped image counts as for Subject
/// (`WARP_BYTES_PER_PIXEL`): with Subject and Sky absent or not run yet the
/// encoding builds it, and it was not counted (MEMOE1: 24 MP CR3, ONNX
/// Runtime CPU encoder on a Mac mini M4 Pro, +1.26–1.87 GB cold beside
/// nothing else, against 1.0 GB estimated). It is built before the encoder
/// runs, beside the model: the peak is the larger of the build and the run
/// with the image it keeps.
fn object_encoding_peak(model_loaded: bool, warp: WarpBuild) -> u64 {
    let run = object_encoding_estimate(true);
    let model = if model_loaded {
        0
    } else {
        object_models_load()
    };
    model.saturating_add(run.saturating_add(warp.kept).max(warp.peak))
}

/// `ai_ahead::estimated_peak` of the object encoding, its models `loaded`
/// or not.
fn object_encoding_estimate(loaded: bool) -> u64 {
    crate::ai_ahead::estimated_peak(
        crate::ai_ahead::AheadJob::ObjectEncoding,
        rawtonic_onnx::models_run_on_cpu_only(),
        loaded,
    )
}

/// What loading the SAM models adds (`object_encoding_estimate` cold over
/// loaded).
fn object_models_load() -> u64 {
    object_encoding_estimate(false).saturating_sub(object_encoding_estimate(true))
}

/// The memory budget's label of the warped-image rebuild a click or box on
/// a photo whose encoding is cached reserves (`object_click_request`); the
/// decoder's own full-resolution guide and mask, and the PNG, stay
/// unreserved as on main (not estimated here).
const OBJECT_CLICK_WARP_LABEL: &str = "AI object selection warped image";

/// The memory budget's label of the same click whose SAM models are not
/// loaded either: it loads them beside the rebuild (an encoding kept while
/// the models were let go, e.g. by a Core ML fallback).
const OBJECT_CLICK_MODELS_LABEL: &str = "AI object selection models and warped image";

/// The memory budget's request of a click or box on the photo
/// (`admit_object_click`) whose warped image takes `warp` to build (nothing
/// when it is shared): the encoding's peak (`object_encoding_peak`), one
/// heavy run at a time; with the photo's encoding `cached` the rebuild of
/// the full-resolution warped image the decoder refines with, which
/// `sam_embeddings` builds again once the caches let it go (G74 AIOBJ1), at
/// its build's peak (two buffers for a RAW whose geometry warps, OBJW2)
/// and the SAM models' load unless they are loaded (review r1), and nothing
/// when both are there (the warped image shared or the photo itself).
/// The warped image alone has its own label (`OBJECT_CLICK_WARP_LABEL`):
/// the broker corrects an estimate by the peak last measured for its label,
/// and an encoder run's must not raise it (review r1).
/// Either starts only when it fits the room (after the open photo's frames,
/// speculative work stopped and caches let go) and waits until then, as a
/// Subject or Sky click (G74/BRK2, OBJW1): main's never refused it and an
/// encoding started without room above macOS's warning level (MEMOE1).
fn object_click_request(
    label: &'static str,
    cached: bool,
    model_loaded: bool,
    warp: WarpBuild,
) -> Option<rawtonic_runtime::memory_budget::Request> {
    use rawtonic_runtime::memory_budget::{ASKED_WAITS_FOR_VISIBLE, Class, Request};
    let request = if cached {
        if model_loaded && warp.peak == 0 {
            return None;
        }
        if model_loaded {
            Request::new(Class::Asked, OBJECT_CLICK_WARP_LABEL, warp.peak)
        } else {
            Request::new(
                Class::Asked,
                OBJECT_CLICK_MODELS_LABEL,
                object_models_load().saturating_add(warp.peak),
            )
        }
    } else {
        Request::new(
            Class::Asked,
            label,
            object_encoding_peak(model_loaded, warp),
        )
        .exclusive()
    };
    Some(
        request
            .visible_wait(ASKED_WAITS_FOR_VISIBLE)
            .only_when_it_fits(),
    )
}

/// Whether a click granted `granted` (None: it reserved nothing) must ask
/// again because the photo's caches changed since: `now`
/// (`object_click_request` from what it holds) needs more, or is an
/// encoder run (exclusive) where the grant was only the warped image. The
/// SAM encoding, the models or the warped image let go while the click
/// waited would otherwise be built under the smaller grant (G74 OBJW1,
/// AIOBJ1 should_fix); nothing to reserve any more, or less, keeps it.
fn object_click_needs_more(
    granted: Option<&rawtonic_runtime::memory_budget::Request>,
    now: Option<&rawtonic_runtime::memory_budget::Request>,
) -> bool {
    match (granted, now) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(granted), Some(now)) => {
            now.need > granted.need || (now.exclusive && !granted.exclusive)
        }
    }
}

/// The open photo's object-selection inputs a click checked once granted,
/// held from then through their use (`generate_ai_subject_mask`): the cache
/// letting one go meanwhile frees nothing and builds nothing beyond the
/// click's grant (G74 OBJW2, OBJW1 should_fix).
struct ObjectClickInputs {
    /// The decoded photo they were read for.
    image: Arc<image::DynamicImage>,
    models: Option<Arc<SamModels>>,
    /// The photo's SAM encoding with the click's geometry, shared with the
    /// cache (OBJW3).
    embeddings: Option<Arc<ImageEmbeddings>>,
    /// The photo's full-resolution warped image with the click's geometry.
    warped: Option<Arc<image::DynamicImage>>,
}

impl ObjectClickInputs {
    /// Holds what the caches keep now for `loaded` and `js_adjustments`; a
    /// warped image being built is waited for (`shared_full_warped_image`).
    async fn hold(
        app_handle: &tauri::AppHandle,
        ai_state: &AiState,
        loaded: &crate::state::source::LoadedImage,
        js_adjustments: &serde_json::Value,
    ) -> Self {
        let warped =
            crate::editor_preview::shared_full_warped_image(app_handle, loaded, js_adjustments)
                .await;
        let path_hash = geometry_key(loaded, js_adjustments);
        let ai = lock_recover(&ai_state.models);
        let models = ai.as_ref().and_then(|ai| ai.sam_models.clone());
        let embeddings = kept_encoding(ai.as_ref(), &path_hash);
        drop(ai);
        Self {
            image: loaded.image.clone(),
            models,
            embeddings,
            warped,
        }
    }

    /// The click's request with only these inputs (`object_click_request`);
    /// `warp`: the warped image's build when it is not held.
    fn request(
        &self,
        label: &'static str,
        warp: WarpBuild,
    ) -> Option<rawtonic_runtime::memory_budget::Request> {
        object_click_request(
            label,
            self.embeddings.is_some(),
            self.models.is_some(),
            if self.warped.is_some() {
                WarpBuild::SHARED
            } else {
                warp
            },
        )
    }
}

/// Admits a click's request (`request_now`, None: nothing to reserve) with
/// `admit`, which returns its grant and the request it was granted on, or
/// None when it stopped waiting because the request came to need nothing
/// (the masking tools' encoding cached the photo's inputs meanwhile, review
/// r1). Granted (or with nothing to reserve) it holds the inputs (`hold`,
/// with the request they need): while that needs more
/// (`object_click_needs_more`) inputs and grant go and it asks again with
/// what the caches hold now; otherwise it returns both, so nothing it was
/// granted on can go before it runs.
async fn admit_object_click_checked<G, H, Admitted, Held>(
    request_now: impl Fn() -> Option<rawtonic_runtime::memory_budget::Request>,
    mut admit: impl FnMut(rawtonic_runtime::memory_budget::Request) -> Admitted,
    mut hold: impl FnMut() -> Held,
) -> Result<(Option<G>, H), CommandError>
where
    Admitted: std::future::Future<
            Output = Result<Option<(G, rawtonic_runtime::memory_budget::Request)>, CommandError>,
        >,
    Held: std::future::Future<Output = (H, Option<rawtonic_runtime::memory_budget::Request>)>,
{
    loop {
        let granted = match request_now() {
            None => None,
            // Nothing needed any more: read again.
            Some(first) => match admit(first).await? {
                None => continue,
                granted => granted,
            },
        };
        let (held, now) = hold().await;
        let asked = granted.as_ref().map(|(_, asked)| *asked);
        if !object_click_needs_more(asked.as_ref(), now.as_ref()) {
            return Ok((granted.map(|(granted, _)| granted), held));
        }
        log::info!(
            "AI object selection: the photo's caches were let go while it waited ({} MB granted, {} MB needed now); asks again",
            asked.map_or(0, |asked| asked.need) / MB,
            now.map_or(0, |now| now.need) / MB
        );
        drop((held, granted));
    }
}

/// Reserves a click or box on the decoded photo `loaded`
/// (`object_click_request`, made again each attempt: a model loaded or a
/// warped image cached meanwhile lowers it, one let go raises it), None
/// when it builds nothing, then takes the SAM models' load turn
/// (`sam_load_turn`). It waits until it fits, telling the photographer
/// (`MEMORY_WAIT_EVENT`, kind "object") and again when the wait ends; a
/// cancel or a step to another photo stops the wait (`PHOTO_CHANGED`). Once
/// granted and holding its turn it holds the inputs the caches keep and
/// asks again when they were let go meanwhile
/// (`admit_object_click_checked`); the caller uses those inputs. The
/// encoding computed before the click takes `admit_tools_encoding`.
async fn admit_object_click(
    app_handle: &tauri::AppHandle,
    state: &AppState,
    ai_state: &AiState,
    loaded: &crate::state::source::LoadedImage,
    js_adjustments: &serde_json::Value,
    label: &'static str,
    cancelled: &(impl Fn() -> bool + Sync),
) -> Result<
    (
        Option<rawtonic_runtime::memory_budget::Reservation>,
        Option<rawtonic_gpu::memory_turns::AiRunTurn>,
        ObjectClickInputs,
    ),
    CommandError,
> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let request_now = || {
        object_click_request(
            label,
            sam_encoding_cached_for(ai_state, loaded, js_adjustments),
            sam_models_loaded(ai_state),
            warp_build(app_handle, loaded, js_adjustments),
        )
    };
    let hold = || async {
        let inputs = ObjectClickInputs::hold(app_handle, ai_state, loaded, js_adjustments).await;
        let now = inputs.request(label, warp_build_unshared(loaded, js_adjustments));
        (inputs, now)
    };
    let notice = MemoryWait {
        path: loaded.path.clone(),
        kind: "object",
    };
    let told = AtomicBool::new(false);
    let tell = |wait| {
        if let rawtonic_runtime::memory_budget::Wait::Memory { .. } = wait
            && !told.swap(true, Ordering::SeqCst)
        {
            let _ = app_handle.emit(MEMORY_WAIT_EVENT, notice.clone());
        }
    };
    // A click whose photo is no longer the one loaded stops waiting (as a
    // Subject click): it would keep that decode alive for nothing.
    let photo_gone = || {
        !lock_recover(&state.source.original_image)
            .as_ref()
            .is_some_and(|now| now.path == loaded.path && Arc::ptr_eq(&now.image, &loaded.image))
    };
    // The wait also ends once the caches came to need nothing (the masking
    // tools' encoding of this photo finished meanwhile): no run waits for
    // room it does not use (review r1).
    let stop = || cancelled() || photo_gone() || request_now().is_none();
    let waited_since = std::time::Instant::now();
    let (request_now, photo_gone, stop) = (&request_now, &photo_gone, &stop);
    let admitted = admit_object_click_checked(
        request_now,
        |first| async move {
            // The request granted: the last one made (the one before when the
            // caches came to need nothing meanwhile).
            let last = std::sync::Mutex::new(first);
            let mut tell = tell;
            let reservation = admit_asked(
                || {
                    let request = request_now().unwrap_or(*lock_recover(&last));
                    *lock_recover(&last) = request;
                    request
                },
                stop,
                &mut tell,
            )
            .await;
            let reservation = match reservation {
                Ok(reservation) => reservation,
                Err(e) if cancelled() => return Err(e),
                Err(_) if photo_gone() => {
                    return Err(CommandError::new(ErrorCode::Stale, PHOTO_CHANGED));
                }
                Err(_) => return Ok(None),
            };
            let turn = sam_load_turn(ai_state, rawtonic_gpu::memory_turns::AiRun::Asked).await;
            let granted = *lock_recover(&last);
            Ok(Some(((reservation, turn), granted)))
        },
        hold,
    )
    .await;
    if told.load(Ordering::SeqCst) {
        let _ = app_handle.emit(MEMORY_WAIT_END_EVENT, notice.clone());
        if admitted.is_ok() {
            log::info!(
                "AI object selection: memory is free now after waiting {} ms for it; the run starts",
                waited_since.elapsed().as_millis()
            );
        }
    }
    let (granted, inputs) = admitted?;
    Ok(match granted {
        Some((reservation, turn)) => (Some(reservation), turn, inputs),
        // Nothing to reserve: the models' load turn still, as before.
        None => (
            None,
            sam_load_turn(ai_state, rawtonic_gpu::memory_turns::AiRun::Asked).await,
            inputs,
        ),
    })
}

/// What the object encoding the masking tools ask for came to in the memory
/// budget (`admit_tools_encoding`).
enum ToolsEncoding {
    /// The photo's encoding is kept: nothing to reserve.
    Cached,
    Granted(rawtonic_runtime::memory_budget::Reservation),
    /// The room stayed below its estimate (`TOOLS_ENCODING_MEMORY_WAIT`).
    NoRoom,
    Cancelled,
}

/// The memory budget's label of the object encoding the masking tools ask
/// for.
const TOOLS_ENCODING_LABEL: &str = "AI object encoding for the masking tools";

/// How long the object encoding the masking tools ask for waits at most
/// once the broker says no plan fits the room (after the open photo's
/// frames, speculative work stopped and caches let go). While it waits it
/// is a request of the photographer (P1), which holds exports and the saved
/// thumbnails' refresh back, and nobody waits on it: a click on an object
/// encodes the photo itself. The wait only bridges a reservation that ends
/// a moment later (Sky's answer settling, MEMOE1; AIMF2 r3: an indefinite
/// wait held the thumbnail's refresh back while the photographer edited).
const TOOLS_ENCODING_MEMORY_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The memory budget's request for the object encoding the masking tools
/// ask for, of estimated peak `need`: as Subject and Sky asked for by them
/// (`asked_request`), one heavy run at a time that starts only when it fits
/// (G74/BRK2), not beyond the room as a click (`admit_object_encoding`).
fn tools_encoding_request(need: u64) -> rawtonic_runtime::memory_budget::Request {
    use rawtonic_runtime::memory_budget::{Class, Request};
    Request::new(Class::Asked, TOOLS_ENCODING_LABEL, need)
        .exclusive()
        .only_when_it_fits()
}

/// Since when a request has waited for memory, from the broker's reasons
/// (`note`, told on each new reason): `expired` once that wait reaches
/// `limit` without another reason between.
#[derive(Debug)]
struct MemoryWaitSince {
    since: Option<std::time::Instant>,
    limit: std::time::Duration,
}

impl MemoryWaitSince {
    fn new(limit: std::time::Duration) -> Self {
        Self { since: None, limit }
    }

    fn note(&mut self, wait: rawtonic_runtime::memory_budget::Wait, now: std::time::Instant) {
        self.since = match wait {
            rawtonic_runtime::memory_budget::Wait::Memory { .. } => Some(self.since.unwrap_or(now)),
            _ => None,
        };
    }

    fn expired(&self, now: std::time::Instant) -> bool {
        self.since
            .is_some_and(|since| now.saturating_duration_since(since) >= self.limit)
    }
}

/// Reserves the object encoder's load and run for the masking tools
/// (`tools_encoding_request`; MEM18's measured peak with its margin,
/// `ai_ahead::estimated_peak`): at once when the room covers it, else
/// after the broker stopped speculative work and let caches go, and not at
/// all when the room still misses it after `TOOLS_ENCODING_MEMORY_WAIT`
/// (MEMOE1: main's request started without room above the warning level).
async fn admit_tools_encoding(
    app_handle: &tauri::AppHandle,
    state: &AppState,
    ai_state: &AiState,
    js_adjustments: &serde_json::Value,
    cancelled: &(impl Fn() -> bool + Sync),
) -> ToolsEncoding {
    use rawtonic_runtime::memory_budget::Class;
    if sam_encoding_cached(state, ai_state, js_adjustments) {
        return ToolsEncoding::Cached;
    }
    let memory = std::sync::Mutex::new(MemoryWaitSince::new(TOOLS_ENCODING_MEMORY_WAIT));
    const NO_ROOM: &str = "no room";
    let admitted = crate::memory_broker::reserve_telling(
        // Made again each attempt: the model loaded or the warped image
        // built meanwhile lowers it.
        || {
            tools_encoding_request(object_encoding_need(
                app_handle,
                state,
                ai_state,
                js_adjustments,
            ))
        },
        || Class::Asked,
        || {
            if cancelled() {
                Some("cancelled")
            } else if lock_recover(&memory).expired(std::time::Instant::now()) {
                Some(NO_ROOM)
            } else {
                None
            }
        },
        None,
        None,
        &mut |wait| lock_recover(&memory).note(wait, std::time::Instant::now()),
    )
    .await;
    match admitted {
        Ok(granted) => ToolsEncoding::Granted(granted.reservation),
        Err(crate::ai_ahead::NotStarted::GaveUp(NO_ROOM)) => ToolsEncoding::NoRoom,
        Err(_) => ToolsEncoding::Cancelled,
    }
}

/// Reserves an asked run's peak (`request` makes it each attempt): waits
/// for another asked run, briefly for the open photo's frames and, for an AI
/// mask run, until one of its plans fits (`on_wait` is told why it waits);
/// `cancelled` stops the wait.
async fn admit_asked(
    request: impl FnMut() -> rawtonic_runtime::memory_budget::Request,
    cancelled: &impl Fn() -> bool,
    on_wait: &mut (dyn FnMut(rawtonic_runtime::memory_budget::Wait) + Send),
) -> Result<rawtonic_runtime::memory_budget::Reservation, CommandError> {
    use rawtonic_runtime::memory_budget::Class;
    match crate::memory_broker::reserve_telling(
        request,
        || Class::Asked,
        || cancelled().then_some("cancelled"),
        None,
        None,
        on_wait,
    )
    .await
    {
        Ok(granted) => Ok(granted.reservation),
        Err(_) => Err(task_cancelled()),
    }
}

fn ahead_photo_skip(current: Option<&str>, requested: &str) -> Option<&'static str> {
    match current {
        None => Some("the photo is not ready"),
        Some(current) if current != requested => Some("the photo has changed"),
        Some(_) => None,
    }
}

/// What a mask made ahead (`precompute`) came to, for the webview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AheadMask {
    /// The mask is there (computed or cached).
    Ready,
    /// Not computed, and asking again for this photo would not change that:
    /// its model is not installed, the photo changed, the run was cancelled.
    Unavailable,
    /// Not computed for now: held too long for the photo's decodes or the
    /// memory, or the system was short of memory. Opening the masking tools
    /// asks for it again.
    Dropped,
}

/// The path of the photo whose full decode is loaded, without waiting.
fn current_photo(source: &crate::state::source::SourceState) -> Option<String> {
    lock_recover(&source.original_image)
        .as_ref()
        .map(|loaded| loaded.path.clone())
}

/// What an encoding found cached comes to: `Ready` for the requested photo
/// (`path`), `Unavailable` when another photo is loaded by now.
fn encoded_for(state: &AppState, path: &str) -> AheadMask {
    match ahead_photo_skip(current_photo(&state.source).as_deref(), path) {
        None => AheadMask::Ready,
        Some(_) => AheadMask::Unavailable,
    }
}

/// Whether the loaded photo's `kind` mask with `js_adjustments`' geometry is
/// cached (`auto_mask` answers it without a model).
fn auto_mask_cached(
    state: &AppState,
    ai_state: &AiState,
    kind: AutoMask,
    js_adjustments: &serde_json::Value,
    version: u32,
) -> bool {
    let Some(loaded) = lock_recover(&state.source.original_image).clone() else {
        return false;
    };
    let key = format!("{}:v{version}", geometry_key(&loaded, js_adjustments));
    cached_mask(ai_state, kind, &key).is_some()
}

/// The photographer opened the masking tools while the masks made ahead for
/// the open photo wait for their start (`ai_ahead`): they start now, also
/// `task_id` (the run's current task) if its command has not reached its
/// admission yet.
#[tauri::command]
pub async fn admit_ai_ahead_work(task_id: Option<String>) {
    crate::ai_ahead::ask_now(task_id);
}

/// Computes the open photo's Subject or Sky mask in the background, so the
/// selection answers at once. Only with a model that is already installed
/// (nothing is downloaded) and while the system is not short of memory;
/// dropped when the photo is no longer open; `task_id` cancels it (a photo
/// switch).
#[allow(clippy::too_many_arguments)]
async fn precompute(
    kind: AutoMask,
    js_adjustments: serde_json::Value,
    path: String,
    task_id: Option<String>,
    asked: bool,
    state: tauri::State<'_, AppState>,
    ai_state: tauri::State<'_, AiState>,
    app_handle: tauri::AppHandle,
) -> Result<AheadMask, String> {
    // Before any wait: opening the masking tools meanwhile starts it.
    let asked_at = crate::ai_ahead::asked_count();
    let _guard = task_id
        .as_ref()
        .map(|id| AiTaskGuard::new(&ai_state.tasks, id.clone()));
    let cancel = _guard.as_ref().map(|g| &g.token);
    let original = crate::image_loader::original_image(&state.source)
        .await
        .ok();
    let current = original.as_ref().map(|l| l.path.clone());
    if let Some(reason) = ahead_photo_skip(current.as_deref(), &path) {
        log::info!("AI {} mask: not computed ahead, {reason}", kind.name());
        // Still decoding after the wait: asked for again when the tools open.
        return Ok(if current.is_none() {
            AheadMask::Dropped
        } else {
            AheadMask::Unavailable
        });
    }
    // Made ahead only with an installed model (nothing is downloaded): no
    // wait for memory for a model that is not there.
    if !model_loaded(&ai_state, kind) && !mask_model_installed(&app_handle, kind == AutoMask::Sky) {
        log::info!(
            "AI {} mask: not computed ahead, its model is not installed",
            kind.name()
        );
        return Ok(AheadMask::Unavailable);
    }
    // Opening the masking tools while this waited for the decode (pointed
    // at the "+", then clicked) made it a request of the photographer.
    let asked = asked_by_now(asked, asked_at, task_id.as_deref());
    // Ahead of a click only with memory to spare: a run holds about 1.6 GB
    // on Core ML (and loads the model if it is not loaded); asked for by
    // opening the masking tools, as a click would (`not_ahead_now`).
    if let Some(reason) = not_ahead_now(
        asked,
        crate::memory_pressure::level_now(),
        crate::ai_processing::low_power_mode(),
    ) {
        log::info!("AI {} mask: not computed ahead, {reason}", kind.name());
        return Ok(AheadMask::Dropped);
    }
    // Ahead of a click on a new selection: the current version.
    let version = match kind {
        AutoMask::Subject => rawtonic_segment::SUBJECT_VERSION,
        AutoMask::Sky => rawtonic_segment::SKY_VERSION,
    };
    // Not beside the full-resolution decodes, and only with memory for its
    // peak (`ai_ahead`); a mask computed already needs neither. Opening the
    // masking tools (`asked`, also while it waits) makes it a request of the
    // photographer, admitted in `auto_mask` (`Origin::Tools`).
    let mut _ahead = None;
    let mut origin = asked.then_some(Origin::Tools);
    if !asked && !auto_mask_cached(&state, &ai_state, kind, &js_adjustments, version) {
        let job = match kind {
            AutoMask::Subject => crate::ai_ahead::AheadJob::Subject,
            AutoMask::Sky => crate::ai_ahead::AheadJob::Sky,
        };
        if kind == AutoMask::Subject {
            crate::ai_processing::settle_superseded_subject(&app_handle, &ai_state);
        }
        let loaded = model_loaded(&ai_state, kind);
        let need = match &original {
            // As a click on the low-peak CPU graph reserves it, measured on
            // the 14 GB Lenovo (`asked_request`; G74/BRK6), not the usual
            // graph's 4.7/3.7 GB: with 6.4 GB available that kept the
            // photos' masks from being made ahead (AIMW1).
            Some(original)
                if kind == AutoMask::Subject
                    && crate::ai_processing::subject_low_peak_ready(
                        &app_handle,
                        &ai_state,
                        false,
                    ) =>
            {
                low_peak_ahead_need(
                    loaded,
                    u64::from(original.image.width()) * u64::from(original.image.height()),
                )
            }
            _ => crate::ai_ahead::estimated_peak(
                job,
                rawtonic_onnx::models_run_on_cpu_only(),
                loaded,
            ),
        };
        // A request of the photographer that needs this job's room stops it.
        let stop: Option<Arc<dyn Fn() + Send + Sync>> = cancel.map(|token| {
            let token = Arc::clone(token);
            Arc::new(move || token.cancel()) as Arc<dyn Fn() + Send + Sync>
        });
        let admitted = crate::ai_ahead::admit_cancellable(
            &app_handle,
            job,
            || false,
            need,
            || {
                if cancel.is_some_and(|t| t.is_cancelled()) {
                    return Some("the task was cancelled");
                }
                if crate::ai_ahead::asked_since(asked_at, task_id.as_deref()) {
                    return Some(ASKED_MEANWHILE);
                }
                // Low Power Mode turned on while it waited.
                not_ahead_for_energy(false, crate::ai_processing::low_power_mode())
                    .or_else(|| ahead_photo_skip(current_photo(&state.source).as_deref(), &path))
            },
            stop,
        )
        .await;
        match admitted {
            Ok(run) => _ahead = Some(run),
            Err(crate::ai_ahead::NotStarted::GaveUp(ASKED_MEANWHILE)) => {
                origin = Some(Origin::Tools);
            }
            Err(why) => {
                log::info!("AI {} mask: not computed ahead, {why:?}", kind.name());
                return Ok(ahead_not_started(why));
            }
        }
    }
    let start = std::time::Instant::now();
    match auto_mask(
        &state,
        &ai_state,
        &app_handle,
        &js_adjustments,
        kind,
        version,
        None,
        false,
        origin,
        cancel,
    )
    .await
    {
        Ok(Some(_)) => {
            log::info!(
                "AI {} mask: background mask of {path} ready after {} ms",
                kind.name(),
                start.elapsed().as_millis()
            );
            Ok(AheadMask::Ready)
        }
        Ok(None) => Ok(AheadMask::Unavailable),
        Err(_) if cancel.is_some_and(|t| t.is_cancelled()) => {
            log::info!(
                "AI {} mask: background run of {path} cancelled after {} ms",
                kind.name(),
                start.elapsed().as_millis()
            );
            Ok(AheadMask::Unavailable)
        }
        Err(e) => {
            log::warn!("AI {} mask: ahead computation failed: {e}", kind.name());
            Err(e.into())
        }
    }
}

/// The photographer opened the masking tools. The installed model continues
/// to serve while its upgrade downloads under the existing background budget.
#[tauri::command]
pub async fn prefetch_low_peak_subject(app_handle: tauri::AppHandle) {
    crate::ai_processing::fetch_low_peak_subject_in_background(&app_handle);
}

/// Subject/Background ahead of the click (`precompute`): asked for when the
/// masking tools are open, or when a photo opens after they were used.
/// What it came to (`AheadMask`): a dropped one is asked for again when the
/// masking tools open.
#[tauri::command]
pub async fn precompute_ai_foreground_mask(
    js_adjustments: serde_json::Value,
    path: String,
    task_id: Option<String>,
    asked: Option<bool>,
    state: tauri::State<'_, AppState>,
    ai_state: tauri::State<'_, AiState>,
    app_handle: tauri::AppHandle,
) -> Result<AheadMask, String> {
    precompute(
        AutoMask::Subject,
        js_adjustments,
        path,
        task_id,
        asked == Some(true),
        state,
        ai_state,
        app_handle,
    )
    .await
}

/// Sky ahead of the click (`precompute`), asked for after Subject.
#[tauri::command]
pub async fn precompute_ai_sky_mask(
    js_adjustments: serde_json::Value,
    path: String,
    task_id: Option<String>,
    asked: Option<bool>,
    state: tauri::State<'_, AppState>,
    ai_state: tauri::State<'_, AiState>,
    app_handle: tauri::AppHandle,
) -> Result<AheadMask, String> {
    precompute(
        AutoMask::Sky,
        js_adjustments,
        path,
        task_id,
        asked == Some(true),
        state,
        ai_state,
        app_handle,
    )
    .await
}

/// `preload_ai_mask_models`: a model that waited for its start was loaded
/// meanwhile (by the photo's mask made ahead).
const LOADED_MEANWHILE: &str = "the model was loaded meanwhile";

/// The models `preload_ai_mask_models` loads: both, or on the CPU only
/// Subject. On the CPU a model's weights and the run's transient add up in
/// the app's own memory (Subject settles at about 1 GB with a 2.2-2.5 GB run
/// on top); Sky next to it was 0.2-0.33 GB of the peak (5912 against 5699
/// MB on a Mac mini), and it loads in 0.14-0.37 s on first use (AIMEM,
/// 2026-11-14).
fn preload_kinds(on_cpu: bool) -> &'static [AutoMask] {
    if on_cpu {
        &[AutoMask::Subject]
    } else {
        &[AutoMask::Subject, AutoMask::Sky]
    }
}

/// Loads the Subject and Sky models (installed ones only; nothing is
/// downloaded), asked for when Develop opens for someone who used the
/// masking tools before, so the load overlaps the photo's decoding. Not
/// while the system is short of memory (the photo's masks are then computed
/// on a click only).
///
/// No warm-up run: Core ML's first run after a load is slower (BiRefNet
/// fp16 on an M5 Pro 0.53-0.9 s in the app against 0.27-0.29 s later), but
/// one on a constant input right after the load, which makes the next run
/// fast in a tool (0.17-0.31 s), did not shorten the photo's first run in
/// the app (0.36-0.77 s after it, 2026-10-11) and cost another ~0.6 s of
/// GPU while the photo opened. The first photo of a Develop visit gets its
/// masks computed at once instead (`useAiMasking`), so that run is the
/// warm-up and its result is used (notes: reference/birefnet-fp16.md).
#[tauri::command]
pub async fn preload_ai_mask_models(
    state: tauri::State<'_, AppState>,
    ai_state: tauri::State<'_, AiState>,
    app_handle: tauri::AppHandle,
) -> Result<(), String> {
    if crate::memory_pressure::under_pressure() {
        log::info!("AI masks: models not loaded ahead, the system is short of memory");
        return Ok(());
    }
    // Never asked for (see below).
    if let Some(reason) = not_ahead_for_energy(false, crate::ai_processing::low_power_mode()) {
        log::info!("AI masks: models not loaded ahead, {reason}");
        return Ok(());
    }
    // Before any wait: an unload meanwhile (the Library) stops it. Never
    // asked for: opening the masking tools starts the photo's masks, which
    // load the model themselves.
    let generation = ai_state.lifecycle.generation();
    let _running = ai_state.lifecycle.run();
    let on_cpu = rawtonic_onnx::models_run_on_cpu_only();
    if on_cpu {
        log::info!("AI sky mask: model not loaded ahead, AI is running on the CPU");
    }
    // Asked for as Develop opens: the photo's full decode first (it waits
    // up to a few seconds; a longer decode holds the admission below).
    let _ = crate::image_loader::original_image(&state.source).await;
    for &kind in preload_kinds(on_cpu) {
        let name = kind.name();
        if model_loaded(&ai_state, kind) {
            continue;
        }
        // A model is loaded ahead for the run after it (`precompute`): not
        // beside the full-resolution decodes, and only with memory for both
        // (`ai_ahead`).
        let job = match kind {
            AutoMask::Subject => crate::ai_ahead::AheadJob::Subject,
            AutoMask::Sky => crate::ai_ahead::AheadJob::Sky,
        };
        let need = crate::ai_ahead::estimated_peak(job, on_cpu, false);
        let admitted = crate::ai_ahead::admit(
            &app_handle,
            job,
            || false,
            need,
            || {
                if ai_state.lifecycle.generation() != generation {
                    return Some("the models were unloaded");
                }
                // Low Power Mode turned on while it waited.
                if let Some(reason) =
                    not_ahead_for_energy(false, crate::ai_processing::low_power_mode())
                {
                    return Some(reason);
                }
                // The photo's mask made ahead loaded it meanwhile.
                model_loaded(&ai_state, kind).then_some(LOADED_MEANWHILE)
            },
        )
        .await;
        let _ahead = match admitted {
            Ok(run) => run,
            Err(crate::ai_ahead::NotStarted::GaveUp(LOADED_MEANWHILE)) => continue,
            Err(why) => {
                log::info!("AI {name} mask: model not loaded ahead, {why:?}");
                return Ok(());
            }
        };
        // A load nobody asked for (`AiRun::Load`): it waits for an export,
        // and an export asked for during it does not wait for it (G74/AILP1
        // (b)); the masks computed with it wait for the export.
        let _turn = crate::ai_lifecycle::turn_of(rawtonic_gpu::memory_turns::AiRun::Load).await;
        // Unloaded while it waited for its turn: nothing is loaded again.
        if ai_state.lifecycle.generation() != generation {
            log::info!("AI {name} mask: model not loaded ahead, the models were unloaded");
            return Ok(());
        }
        // Another load holds the model's loader (the photo's mask made
        // ahead or asked for loads it): not queued behind it, where an
        // unload meanwhile would go unseen until the loader runs.
        let loader = match kind {
            AutoMask::Subject => &ai_state.init_lock,
            AutoMask::Sky => &ai_state.sky_init_lock,
        };
        if loader.try_lock().is_err() {
            log::info!("AI {name} mask: model not loaded ahead, another load of it runs");
            continue;
        }
        let start = std::time::Instant::now();
        // A click meanwhile takes this load over (G74/AILPB3).
        let _load_ahead = (kind == AutoMask::Subject).then(crate::ai_ahead::subject_load_ahead);
        let loaded = network(&ai_state, &app_handle, kind, false)
            .await
            .inspect_err(|e| log::warn!("AI {name} mask: ahead model load failed: {e}"))?;
        // Unloaded while the loader waited (it reads the generation once it
        // runs, after another load of the model ended): what it kept for
        // this preload goes again.
        if ai_state.lifecycle.generation() != generation {
            if let Some(network) = &loaded
                && let Some(ai) = lock_recover(&ai_state.models).as_mut()
            {
                release_network(ai, network);
            }
            log::info!("AI {name} mask: model not kept ahead, the models were unloaded");
            return Ok(());
        }
        if loaded.is_some() {
            log::info!(
                "AI {name} mask: model ready ahead after {} ms",
                start.elapsed().as_millis()
            );
        }
    }
    Ok(())
}

/// After the background fetch installed the low-peak Subject file
/// (`ai_processing::fetch_low_peak_subject_in_background`): its optimized
/// CPU graph is built ahead as the launch's warm-up builds it
/// (`warm_up_ai_mask_models`: only once no export runs and the open
/// photo is quiet, with memory for it, as work made ahead; memory
/// pressure or an export's turn cancels it, `mask-warm-up-` task), so the
/// first Subject click after the fetch loads the saved graph instead of
/// building it (Lenovo 680M: model load 3.1-3.6 s instead of 14 s, click
/// under an export about 31 s instead of 61-67 s; notes:
/// benchmark-results/aimem8-2026-12-04, ceiling (b)). Before, only the
/// next launch built it. Local work, no network; a click that loads the
/// model first builds it itself and this finds nothing left to build.
/// Where AI runs and exports take turns (`memory_turns`), an export
/// asked for before the load starts cancels it (the warm-up's task, its
/// check right after taking the turn); one asked for during the load (it
/// cannot be stopped) does not wait for it (`AiRun::Load`): the load goes
/// on beside the export, whose photos the memory budget admits beside the
/// load's reservation, and Sky's step after it does not start beside the
/// export (G74/AILP1 (b); before, the export waited up to 13-15 s on the
/// 680M). A Subject mask computed ahead (a load and a 17 s run) is still
/// waited for.
pub(crate) fn build_fetched_low_peak_graph_ahead(app_handle: &tauri::AppHandle) {
    let app = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        let task_id = format!("mask-warm-up-low-peak-{}", uuid::Uuid::new_v4());
        let ai_state = app.state::<AiState>();
        if let Err(e) = warm_up_ai_mask_models(task_id, ai_state, app.clone()).await {
            log::warn!("AI subject mask: building the fetched low-peak graph ahead failed: {e}");
        }
    });
}

/// Builds Core ML's GPU kernels for Subject, then Sky, once per app and
/// macOS build, so the first click on Subject no longer waits for them: on
/// a fresh install Core ML compiles the program on its first load and
/// Metal its kernels on the first run (Subject 5-9 s + 14-20 s on a Mac
/// mini M4 Pro, AIMF1; Lightroom's first Subject took ~2 s). Asked for
/// once per launch (the Library or Develop, after the start's own shader
/// compile), again when a photo is ready in Develop for someone who has
/// not masked yet, and by the backend once the low-peak Subject file was
/// fetched (`build_fetched_low_peak_graph_ahead`); one at a time. Installed
/// models only, not at macOS's
/// critical memory level or in Low Power Mode, and only for a model that
/// has not run here yet (`core_ml_first_run_pending`; always false away
/// from macOS). Away from macOS the same request prepares the CPU
/// session's optimized graph of an installed model that has none saved
/// yet (`onnx_graph_pending`; a fresh install with the models, a new ONNX
/// Runtime or model file): the load alone builds and saves it, no run
/// (Subject on the 680M's CPU 8.9 + 1.6 s before the first click's run,
/// 3.6 s from the saved graph; AIMW1). Two file checks afterwards. Each model starts only while no export runs
/// and the open photo's decode and frames are quiet (a drag renders them),
/// then as work made ahead in the memory budget (`ai_ahead::admit`). The
/// run is on a constant input on a utility-QoS thread (`at_utility_qos`);
/// the model is dropped afterwards unless the masking tools were used
/// meanwhile. Cancelling `task_id` (memory pressure, an export's turn; not
/// the Library) stops it before a model's run; Core ML's run itself cannot
/// be stopped, and a click meanwhile waits for it (it would build the same
/// kernels) and its layer says so (`FirstUse`).
#[tauri::command]
pub async fn warm_up_ai_mask_models(
    task_id: String,
    ai_state: tauri::State<'_, AiState>,
    app_handle: tauri::AppHandle,
) -> Result<(), String> {
    if ai_state
        .warm_up_fell_back
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Ok(());
    }
    let guard = AiTaskGuard::new(&ai_state.tasks, task_id);
    // One at a time: asked at launch and again on a Develop visit. A second
    // request waits for the first, then builds only what it left (a first
    // one stopped for memory, AIMF1), as the checks below decide.
    let _one = WARM_UP_ONE_AT_A_TIME.lock().await;
    // Memory: the budget's admission below (room for the model's measured
    // peak, as other work made ahead); macOS's warning level alone does not
    // stop it. A busy Mac sits there for long stretches with 12-17 GB
    // available (AIMF1: the warm-up lost, the first click 17 s), and a
    // pressure event still cancels it (`ai_lifecycle`).
    let stop = || {
        if guard.token.is_cancelled() {
            Some("cancelled")
        } else if crate::memory_pressure::level_now()
            == Some(crate::memory_pressure::Level::Critical)
        {
            Some("the system is short of memory")
        } else {
            not_ahead_for_energy(false, crate::ai_processing::low_power_mode())
        }
    };
    // Asked at launch, which a cold start's display variant compile may
    // still hold.
    tauri::async_runtime::spawn_blocking(crate::gpu_processing::after_first_display_variant)
        .await
        .map_err(|e| e.to_string())?;
    // Once for both models: masking use during Subject's warm-up keeps Sky
    // too.
    let uses = ai_state.lifecycle.uses();
    let exporting = || {
        app_handle
            .state::<crate::state::export::ExportState>()
            .running()
    };
    for kind in [AutoMask::Subject, AutoMask::Sky] {
        let name = kind.name();
        let mut attempt = 0;
        // Again from the wait when an export or a frame started during the
        // load (a cold load takes 4-10 s): the run cannot be paused.
        loop {
            attempt += 1;
            let sky = kind == AutoMask::Sky;
            // Core ML's kernels (macOS), else the CPU session's optimized
            // graph (elsewhere), which the load alone prepares: no run.
            let graph_only = !crate::ai_processing::core_ml_first_run_pending(&app_handle, sky);
            if graph_only && !crate::ai_processing::onnx_graph_pending(&app_handle, sky) {
                break;
            }
            let what = if graph_only {
                "optimized CPU graph"
            } else {
                "GPU kernels"
            };
            // As the masks made ahead (`ai_ahead`): after the decodes, with
            // memory for the model and its run.
            let job = match kind {
                AutoMask::Subject => crate::ai_ahead::AheadJob::Subject,
                AutoMask::Sky => crate::ai_ahead::AheadJob::Sky,
            };
            // Lowest priority: not beside an export or the open photo's
            // decode and frames (a drag renders them).
            if let Err(why) = wait_until_quiet(
                exporting,
                crate::memory_broker::visible_busy,
                &stop,
                WARM_UP_QUIET_POLL,
            )
            .await
            {
                log::info!("AI {name} mask: {what} not built ahead, {why}");
                return Ok(());
            }
            if kind == AutoMask::Subject {
                crate::ai_processing::settle_superseded_subject(&app_handle, &ai_state);
            }
            // The low-peak graph's first session, which optimizes and saves
            // it and loads the saved one (BRK5's measured peak), needs less
            // than a load and a run.
            let need = if graph_only
                && kind == AutoMask::Subject
                && crate::ai_processing::subject_low_peak_ready(&app_handle, &ai_state, false)
            {
                LOW_PEAK_FIRST_SESSION
            } else {
                crate::ai_ahead::estimated_peak(
                    job,
                    rawtonic_onnx::models_run_on_cpu_only(),
                    model_loaded(&ai_state, kind),
                )
            };
            let _ahead = match crate::ai_ahead::admit(&app_handle, job, || false, need, &stop).await
            {
                Ok(run) => run,
                Err(why) => {
                    log::info!("AI {name} mask: {what} not built ahead, {why:?}");
                    return Ok(());
                }
            };
            // The CPU graph's load (8-15 s on the 680M) takes the turn of a
            // load nobody asked for beside idle shader compiles and exports
            // (`AiRun::Load`): it waits for a compile or an export, and what
            // stopped it meanwhile is looked at again; an export asked for
            // during the load does not wait for it (G74/AILP1 (b)), and the
            // export's turn cancels this task, so the next model is not
            // built beside the export.
            let _turn = if graph_only {
                Some(crate::ai_lifecycle::turn_of(rawtonic_gpu::memory_turns::AiRun::Load).await)
            } else {
                None
            };
            if graph_only && let Some(why) = stop().or_else(|| busy_now(exporting, || false)) {
                log::info!("AI {name} mask: {what} not built ahead, {why}");
                return Ok(());
            }
            let _running = ai_state.lifecycle.run();
            // A Subject click meanwhile waits for this load rather than run
            // its reduced plan beside it, and takes the loaded model over
            // (G74/AILPB3).
            let _load_ahead = (kind == AutoMask::Subject).then(crate::ai_ahead::subject_load_ahead);
            let outcome = warm_up_model(
                async {
                    network(&ai_state, &app_handle, kind, false)
                        .await
                        .map_err(String::from)
                },
                &stop,
                // Right before the run, which cannot be paused.
                || {
                    if graph_only {
                        return None;
                    }
                    stop().or_else(|| busy_now(exporting, crate::memory_broker::visible_busy))
                },
                async |network: Network| {
                    // The load saved the graph (`rawtonic_onnx::optimized`).
                    if graph_only {
                        return Ok(true);
                    }
                    tauri::async_runtime::spawn_blocking(move || {
                        crate::ai_processing::at_utility_qos(|| network.warm_up())
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
                },
                |network: &Network| {
                    let mut ai = lock_recover(&ai_state.models);
                    crate::ai_lifecycle::release_after_warm_up(
                        &ai_state.lifecycle,
                        &mut ai,
                        uses,
                        |ai| release_network(ai, network),
                    );
                },
            )
            .await?;
            match outcome {
                // A session whose graph could not be saved (a full or
                // read-only cache) still loads: the next session builds it.
                WarmUp::Built { load_ms, .. } if graph_only => {
                    if !crate::ai_processing::onnx_graph_saved(&app_handle, sky) {
                        log::info!(
                            "AI {name} mask: {what} not saved (the model loaded in {load_ms} ms); the next session builds it"
                        )
                    } else {
                        log::info!("AI {name} mask: {what} built ahead (load {load_ms} ms, no run)")
                    }
                }
                WarmUp::Built { load_ms, run_ms } => log::info!(
                    "AI {name} mask: {what} built ahead (load {load_ms} ms, run {run_ms} ms)"
                ),
                WarmUp::Stopped(reason) if reason == WARM_UP_BUSY && attempt < WARM_UP_ATTEMPTS => {
                    log::info!("AI {name} mask: {what} not built yet, {reason}; waiting again");
                    continue;
                }
                WarmUp::Stopped(reason) => {
                    log::info!("AI {name} mask: {what} not built ahead, {reason}");
                    return Ok(());
                }
                WarmUp::Failed(e) => log::warn!("AI {name} mask: building ahead failed: {e}"),
                WarmUp::NotInstalled => {}
                // Core ML failed and ONNX Runtime was loaded instead: no
                // first run is recorded, so nothing more is loaded for a
                // warm-up until the app starts again.
                WarmUp::NotRun => {
                    ai_state
                        .warm_up_fell_back
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                    return Ok(());
                }
            }
            break;
        }
    }
    Ok(())
}

/// Why AI work ahead of a click does not start now for want of memory
/// (`level`: `memory_pressure::level_now`): at the critical level never;
/// at the warning level only what the photographer asked for (`asked`:
/// opening the masking tools), which then reserves its peak as a click does
/// (`Origin::Tools`, G74/BRK2). A click is not held back at the warning
/// level, and a busy Mac sits there for long stretches with GBs available:
/// opening the Layers tab computed nothing ahead at 8 GB available, and
/// the Subject click 3 s later took 6.6 s instead of 0.3 s (AIMF2; the
/// warm-up's own rule, AIMF1).
fn not_ahead_for_memory(
    asked: bool,
    level: Option<crate::memory_pressure::Level>,
) -> Option<&'static str> {
    match level {
        Some(crate::memory_pressure::Level::Critical) => Some("the system is short of memory"),
        Some(crate::memory_pressure::Level::Warn) if !asked => {
            Some("the system is short of memory")
        }
        _ => None,
    }
}

/// Why AI work ahead of a click does not start now: for want of memory,
/// then for the energy it would spend (`not_ahead_for_memory`,
/// `not_ahead_for_energy`).
fn not_ahead_now(
    asked: bool,
    level: Option<crate::memory_pressure::Level>,
    low_power: bool,
) -> Option<&'static str> {
    not_ahead_for_memory(asked, level).or_else(|| not_ahead_for_energy(asked, low_power))
}

/// Whether work made ahead is a request of the photographer by now:
/// `asked` when it was asked for, or the masking tools were opened since
/// it arrived (`ai_ahead::asked_since` from `asked_at`, or `task_id`
/// itself: the "+" pointed at, then clicked while it waited for the
/// photo's decode).
fn asked_by_now(asked: bool, asked_at: u64, task_id: Option<&str>) -> bool {
    asked || crate::ai_ahead::asked_since(asked_at, task_id)
}

/// Why AI work ahead of a click does not start now for the energy it
/// would spend: in macOS's Low Power Mode (`low_power`) only what the
/// photographer asked for (`asked`: opening the masking tools) is computed
/// ahead; pointing at them, stepping to the next photo after masking, a
/// Develop visit's models loaded ahead and the kernels' warm-up wait for a
/// click (AIMF1, AIMF2).
fn not_ahead_for_energy(asked: bool, low_power: bool) -> Option<&'static str> {
    (low_power && !asked).then_some(LOW_POWER_MODE)
}

/// `not_ahead_for_energy`'s reason.
const LOW_POWER_MODE: &str = "Low Power Mode is on";

/// What a mask made ahead that was not started comes to: held too long for
/// the decodes or memory, or stopped by Low Power Mode while it waited,
/// `Dropped` (opening the masking tools asks for it again, AIMF2 review
/// r2); otherwise (the photo changed, the task was cancelled)
/// `Unavailable`.
fn ahead_not_started(why: crate::ai_ahead::NotStarted) -> AheadMask {
    match why {
        crate::ai_ahead::NotStarted::TimedOut(_)
        | crate::ai_ahead::NotStarted::GaveUp(LOW_POWER_MODE) => AheadMask::Dropped,
        crate::ai_ahead::NotStarted::GaveUp(_) => AheadMask::Unavailable,
    }
}

/// How often a warm-up waiting for an export or the open photo's frames to
/// end looks again.
const WARM_UP_QUIET_POLL: std::time::Duration = std::time::Duration::from_millis(500);

/// Why a warm-up's run did not start right after its load.
const WARM_UP_BUSY: &str = "an export or a frame of the open photo started during the load";
/// Loads of one model a warm-up tries before it gives up for this request.
const WARM_UP_ATTEMPTS: u32 = 3;

/// `WARM_UP_BUSY` while an export runs or the open photo's decode or frames
/// are under way.
fn busy_now(exporting: impl Fn() -> bool, frames: impl Fn() -> bool) -> Option<&'static str> {
    (exporting() || frames()).then_some(WARM_UP_BUSY)
}

/// Held by the warm-up that runs (`warm_up_ai_mask_models`).
static WARM_UP_ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Waits, looking every `poll`, until neither `exporting` nor `frames` (the
/// open photo's decode or frames, a drag's included) holds: `Err` with the
/// reason as soon as `stop` gives one.
async fn wait_until_quiet(
    exporting: impl Fn() -> bool,
    frames: impl Fn() -> bool,
    stop: impl Fn() -> Option<&'static str>,
    poll: std::time::Duration,
) -> Result<(), &'static str> {
    loop {
        if let Some(why) = stop() {
            return Err(why);
        }
        if !exporting() && !frames() {
            return Ok(());
        }
        tokio::time::sleep(poll).await;
    }
}

/// What `warm_up_model` did with one model.
#[derive(Debug, PartialEq)]
enum WarmUp {
    /// The model is not installed.
    NotInstalled,
    /// Stopped before the run (cancelled, short of memory).
    Stopped(&'static str),
    /// Not a model that needs it (ONNX Runtime).
    NotRun,
    Built {
        load_ms: u128,
        run_ms: u128,
    },
    Failed(String),
}

/// One model's warm-up: `load`, then its `run` unless `stop` gives a
/// reason before the load or `before_run` after it (a load takes seconds
/// on a fresh install, and the run cannot be paused). Whatever happens once
/// the model is loaded, `release` gets it afterwards.
async fn warm_up_model<M>(
    load: impl Future<Output = Result<Option<M>, String>>,
    stop: impl Fn() -> Option<&'static str>,
    before_run: impl Fn() -> Option<&'static str>,
    run: impl AsyncFnOnce(M) -> Result<bool, String>,
    release: impl FnOnce(&M),
) -> Result<WarmUp, String>
where
    M: Clone,
{
    if let Some(reason) = stop() {
        return Ok(WarmUp::Stopped(reason));
    }
    let start = std::time::Instant::now();
    let Some(model) = load.await? else {
        return Ok(WarmUp::NotInstalled);
    };
    let load_ms = start.elapsed().as_millis();
    let outcome = match before_run() {
        Some(reason) => WarmUp::Stopped(reason),
        None => match run(model.clone()).await {
            Ok(true) => WarmUp::Built {
                load_ms,
                run_ms: start.elapsed().as_millis() - load_ms,
            },
            Ok(false) => WarmUp::NotRun,
            Err(e) => WarmUp::Failed(e),
        },
    };
    release(&model);
    Ok(outcome)
}

/// Drops `network` from the state when it is the loaded one.
fn release_network(ai: &mut crate::ai_processing::AiModels, network: &Network) {
    match network {
        Network::Subject(model) => {
            if ai
                .subject_model
                .as_ref()
                .is_some_and(|m| Arc::ptr_eq(m, model))
            {
                ai.subject_model = None;
            }
        }
        Network::Sky(model) => {
            if ai.sky_model.as_ref().is_some_and(|m| Arc::ptr_eq(m, model)) {
                ai.sky_model = None;
            }
        }
    }
}

/// Analyze only on request; subsequent light edits reuse the persisted depth.
#[tauri::command]
pub async fn generate_relight_depth(
    js_adjustments: serde_json::Value,
    state: tauri::State<'_, AppState>,
    ai_state: tauri::State<'_, AiState>,
    app_handle: tauri::AppHandle,
) -> Result<serde_json::Value, CommandError> {
    // Capture the source before awaiting model initialization.
    let (source, is_raw) = crate::editor_preview::original_source(&state).await?;
    ai_state.lifecycle.touch();
    let running = ai_state.lifecycle.run();
    let _turn = crate::ai_lifecycle::turn(true).await;
    // Keeps its code: a failed model download shows the tools' one
    // sentence, a cancelled one nothing (MODELDL1).
    let model = crate::ai_processing::get_or_init_relight_model(&app_handle, &ai_state)
        .await
        .map_err(CommandError::chain)?;
    // Facial relief only refines the depth; without the face models (or if
    // they fail on this photo) the scene depth alone still lights it.
    let face_models = crate::ai_faces::models(&app_handle, true)
        .await
        .inspect_err(|e| log::warn!("Relight: continuing without face models: {e}"))
        .ok();
    let running = std::sync::Arc::new(running);
    let first = running.clone();
    let adjustments = js_adjustments.clone();
    let (depth, camera, small, faces, parse) = tauri::async_runtime::spawn_blocking(move || {
        let _running = first;
        let warped = rawtonic_engine::mask_generation::prepare_shared_warped_mask_image(
            &source,
            is_raw,
            &adjustments,
        )?;
        let (displayed, _) = rawtonic_engine::adjustment_utils::apply_spatial_transformations(
            warped.as_ref(),
            &adjustments,
        );
        let (depth, camera) = crate::ai_processing::run_relight_model(&displayed, &model, is_raw)
            .map_err(|e| e.to_string())?;
        let small = if displayed.width().max(displayed.height()) > 1600 {
            crate::image_processing::thumbnail(&displayed, 1600, 1600)
        } else {
            displayed.into_owned()
        };
        let face_input = rawtonic_faces::recipe::display_rgb8(&small, is_raw);
        let faces: Vec<Vec<[f32; 4]>> = face_models
            .as_ref()
            .and_then(|models| {
                rawtonic_faces::relight::analyze(&face_input, models)
                    .inspect_err(|e| log::warn!("Relight: face analysis failed: {e}"))
                    .ok()
            })
            .unwrap_or_default();
        // People the face detector misses (a profile) still show as skin.
        let parse = face_models.filter(|_| faces.is_empty()).and_then(|models| {
            rawtonic_faces::relight::parse_people(&face_input, &models)
                .inspect_err(|e| log::warn!("Relight: people parse failed: {e}"))
                .ok()
                .flatten()
        });
        Ok::<_, String>((depth, camera, small, faces, parse))
    })
    .await
    .map_err(|e| e.to_string())??;
    // The subject's matte separates it from its background (version five);
    // people's normals light them better than the scene depth and let a new
    // light take the photo's own lighting off them. People normals load only
    // with a subject model, and when the face analysis found faces or, if it
    // found none, the people parse found skin (people the face detector
    // misses, e.g. a profile). If the subject-model load fails or is
    // cancelled, Relight stops here: the command returns an error instead of
    // a depth result, so the editor saves no depth and the user can retry.
    // This call passes `true` (downloads on), so the loader returns a model
    // or an error, never `None`; the no-subject-model fallback is reachable
    // only when model downloads are off (then the fallback also covers a
    // missing model). The scene-depth fallback (the result carries the scene
    // depth and the detected faces, whose landmarks still refine the lighting
    // surface in `surface_textures`, and lights the photo from it) is used
    // when the matte or its analysis fails on this photo.
    let subject_model = relight_subject_load(
        crate::ai_processing::get_or_init_subject_model(&app_handle, &ai_state, true).await,
    )?;
    // Faces, or a parse with skin, and a subject to give them normals in:
    // only then is the people-normal model worth loading (449 MB).
    let maybe_people = subject_model.is_some() && (!faces.is_empty() || parse.is_some());
    let people_model = if !maybe_people {
        None
    } else {
        crate::ai_processing::get_or_init_people_normals_model(&app_handle, &ai_state)
            .await
            .inspect_err(|e| log::warn!("Relight: continuing without people normals: {e}"))
            .ok()
    };
    // The sky: a new light does not reach it.
    let sky_model = crate::ai_processing::get_or_init_sky_model(&app_handle, &ai_state, true)
        .await
        .inspect_err(|e| log::warn!("Relight: continuing without the sky model: {e}"))
        .ok()
        .flatten();
    let subject = match subject_model {
        Some(subject_model) => {
            let (small, faces, depth) = (small.clone(), faces.clone(), depth.clone());
            let parse = parse.clone();
            let second = running.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let _running = second;
                let start = std::time::Instant::now();
                // Relight's sky stays Select Sky's version 1: its analysis
                // shapes saved relights' renders, which carry no sky version.
                let sky = sky_model.as_ref().and_then(|model| {
                    crate::ai_processing::run_sky_seg_model(&small, model, is_raw, None, 1)
                        .inspect_err(|e| log::warn!("Relight: sky analysis failed: {e}"))
                        .ok()
                });
                crate::ai_processing::run_subject_model(&small, &subject_model, is_raw, None)
                    .and_then(|matte| {
                        let center = subject_center(&matte);
                        let analysis = crate::ai_processing::analyze_subject(
                            &small,
                            is_raw,
                            &matte,
                            crate::ai_processing::SubjectContext {
                                faces: &faces,
                                parse: parse.as_ref(),
                                people_model: people_model.as_deref(),
                                scene: Some((&depth, camera)),
                                sky: sky.as_ref(),
                            },
                        )?;
                        Ok((analysis.png, analysis.light, analysis.inverse, center))
                    })
                    .inspect(|(_, light, ..)| {
                        log::info!(
                            "Relight: subject analyzed in {} ms, own lighting {}",
                            start.elapsed().as_millis(),
                            if light.is_some() {
                                "fitted"
                            } else {
                                "not fitted"
                            }
                        )
                    })
                    .inspect_err(|e| log::info!("Relight: no subject: {e}"))
                    .ok()
            })
            .await
            .map_err(|e| e.to_string())?
        }
        None => None,
    };
    drop(running);
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma16(depth)
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let encode = |bytes: Vec<u8>| {
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    };
    let mut result = serde_json::json!({
        "data": encode(png.into_inner()),
        "geometry": rawtonic_engine::relight::geometry(&js_adjustments),
        "faces": faces,
        "version": 5,
        "camera": camera,
    });
    if let Some((subject, light, inverse, center)) = subject {
        result["subject"] = encode(subject).into();
        if let Some(center) = center {
            result["subjectCenter"] = serde_json::json!(center);
        }
        if let Some(light) = light {
            result["sourceLight"] = serde_json::json!(light);
        }
        if let Some(inverse) = inverse {
            result["subjectDepth"] = serde_json::json!(inverse);
        }
    }
    Ok(result)
}

fn relight_subject_load<T>(load: anyhow::Result<Option<T>>) -> Result<Option<T>, CommandError> {
    load.inspect_err(|e| log::warn!("Relight: aborting without the subject matte: {e:#}"))
        .map_err(CommandError::chain)
}

/// The centre of the subject matte's opaque part, x/y normalized to the
/// frame (where the editor places Relight presets on photos without a face).
fn subject_center(matte: &image::GrayImage) -> Option<[f32; 2]> {
    let (mut x, mut y, mut n) = (0f64, 0f64, 0f64);
    for (px, py, v) in matte.enumerate_pixels() {
        if v[0] >= 128 {
            x += f64::from(px) + 0.5;
            y += f64::from(py) + 0.5;
            n += 1.;
        }
    }
    (n > 0.).then(|| {
        [
            (x / n / f64::from(matte.width())) as f32,
            (y / n / f64::from(matte.height())) as f32,
        ]
    })
}

/// Reads an image the user chose as a Relight pattern and returns it as the
/// recipe stores it (`relight::pattern_png`, a PNG data URL). Read only.
#[tauri::command]
pub async fn load_relight_pattern(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let image = image::ImageReader::open(&path)
            .and_then(|reader| reader.with_guessed_format())
            .map_err(|e| e.to_string())?
            .decode()
            .map_err(|e| e.to_string())?;
        let png = rawtonic_engine::relight::pattern_png(&image)?;
        Ok(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::{AskedEstimate, MB, Origin, asked_request};
    use rawtonic_runtime::memory_budget::{
        Broker, Class, PENDING_WAITS_FOR_VISIBLE, Plan, Reading, Request, Wait,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// G74/AILP1: which AI mask requests start the low-peak Subject file's
    /// background fetch. A Subject request that may download (any origin,
    /// as before); a click on Sky that may download its model; never a
    /// request that may not download (work made ahead, opening the masking
    /// tools), a Sky mask made ahead or a pending Sky layer computed as a
    /// photo opens.
    #[test]
    fn the_low_peak_fetch_starts_only_on_a_request_that_may_download() {
        use super::{AutoMask, starts_low_peak_fetch as starts};
        let origins = [
            None,
            Some(Origin::Click),
            Some(Origin::Tools),
            Some(Origin::Pending),
        ];
        for origin in origins {
            assert!(starts(AutoMask::Subject, true, origin), "{origin:?}");
            assert!(!starts(AutoMask::Subject, false, origin), "{origin:?}");
            assert!(!starts(AutoMask::Sky, false, origin), "{origin:?}");
            assert_eq!(
                starts(AutoMask::Sky, true, origin),
                origin == Some(Origin::Click),
                "{origin:?}"
            );
        }
    }

    #[test]
    fn a_pending_sky_layer_does_not_prefetch_subject_but_a_direct_selection_does() {
        // The command maps the webview's pending flag through Origin::asked.
        // Both requests may download Sky; only the direct selection fetches Subject.
        let fetches_subject = |pending| {
            super::starts_low_peak_fetch(super::AutoMask::Sky, true, Some(Origin::asked(pending)))
        };
        assert!(!fetches_subject(Some(true))); // preset, paste, sync or photo open
        assert!(fetches_subject(Some(false))); // direct Sky selection
        assert!(fetches_subject(None)); // callers that omit the flag
    }

    /// A pending Subject layer of the 51 MP RAF on the Lenovo (low-peak CPU
    /// graph, model not loaded), as `generate_ai_foreground_mask` builds it
    /// from the webview's `pending: true`.
    fn pending_subject() -> Request {
        asked_request(&AskedEstimate {
            kind: AutoMask::Subject,
            origin: Origin::asked(Some(true)),
            low_peak: true,
            on_cpu: true,
            loaded: false,
            load_ahead: false,
            pixels: 8256 * 6192,
            warp_shared: false,
            frame_rebuilds: false,
        })
    }

    /// A pending layer's answer goes into its layer as a click's does, and
    /// both are held for the frame that follows (G74/BRK4: one mechanism,
    /// `memory_broker::after_answer`); the masking tools' run is not.
    #[test]
    fn pending_layers_and_clicks_are_held_after_their_answer() {
        assert!(answer_goes_into_a_layer(Origin::Pending));
        assert!(answer_goes_into_a_layer(Origin::Click));
        assert!(!answer_goes_into_a_layer(Origin::Tools));
        assert_eq!(
            asked_label(AutoMask::Subject, Origin::Pending),
            "AI subject pending layer"
        );
        assert_eq!(
            asked_label(AutoMask::Sky, Origin::Pending),
            "AI sky pending layer"
        );
    }

    #[test]
    fn a_pending_layer_is_a_request_of_the_photographer_with_a_reduced_plan() {
        assert_eq!(Origin::asked(Some(true)), Origin::Pending);
        assert_eq!(Origin::asked(None), Origin::Click);
        let r = pending_subject();
        assert_eq!(r.class, Class::Asked);
        assert!(r.exclusive);
        assert_eq!(r.label, "AI subject pending layer");
        assert_eq!(r.visible_wait, PENDING_WAITS_FOR_VISIBLE);
        // Model 1.0 GB + warped image 12 B/px (0.61 GB) + run: 2.2 GB with
        // the arena (MEM21 option A; the largest the Lenovo's available
        // memory fell, WBRK5), 1.1 GB without (option B, the largest the
        // Lenovo measured in the app, WBRK2/WBRK3).
        let warp = 8256 * 6192 * 12;
        assert_eq!(r.need, 1000 * MB + warp + 2200 * MB);
        assert_eq!(r.reduced, Some(1000 * MB + warp + 1100 * MB));
        // It starts only when a plan fits (G74/BRK2, WBRK1: granted beyond
        // the room, 16 of 16 clicks hit the watchdog).
        assert!(r.fits_only);
        // The photo's warped image cached (the new layer's frame built it):
        // the run adds none.
        let shared = asked_request(&AskedEstimate {
            warp_shared: true,
            kind: AutoMask::Subject,
            origin: Origin::Click,
            low_peak: true,
            on_cpu: true,
            loaded: false,
            load_ahead: false,
            pixels: 8256 * 6192,
            frame_rebuilds: false,
        });
        assert_eq!(shared.need, 3200 * MB);
        assert_eq!(shared.reduced, Some(2100 * MB));
        // Elsewhere (Core ML, or the usual graph): MEM18's measured peaks,
        // no reduced plan.
        let usual = asked_request(&AskedEstimate {
            kind: AutoMask::Subject,
            origin: Origin::Click,
            low_peak: false,
            on_cpu: false,
            loaded: true,
            load_ahead: false,
            pixels: 45_000_000,
            warp_shared: false,
            frame_rebuilds: false,
        });
        assert_eq!(usual.need, 4200 * MB);
        assert_eq!(usual.reduced, None);
        let sky = asked_request(&AskedEstimate {
            kind: AutoMask::Sky,
            origin: Origin::Pending,
            low_peak: true,
            on_cpu: true,
            loaded: false,
            load_ahead: false,
            pixels: 45_000_000,
            warp_shared: false,
            frame_rebuilds: false,
        });
        assert_eq!((sky.need, sky.reduced), (1200 * MB, None));
    }

    /// The frame with the new mask builds the photo's frame caches again
    /// when they were let go (an idle compile before the run): the grant
    /// covers it beside what the run keeps, the model and the warped image
    /// (WBRK2 P7000: +2.96 GB within 1 s of the answer, the watchdog).
    #[test]
    fn the_grant_covers_the_frame_after_the_answer() {
        let pixels: u64 = 8688 * 5792;
        let estimate = |frame_rebuilds, loaded, warp_shared| {
            asked_request(&AskedEstimate {
                kind: AutoMask::Subject,
                origin: Origin::Pending,
                low_peak: true,
                on_cpu: true,
                loaded,
                load_ahead: false,
                pixels,
                warp_shared,
                frame_rebuilds,
            })
        };
        let warp = pixels * 12;
        let frame = pixels * crate::memory_broker::FRAME_BYTES_PER_PIXEL;
        let kept = estimate(false, false, false);
        assert_eq!(kept.need, 1000 * MB + warp + 2200 * MB);
        let rebuilt = estimate(true, false, false);
        // 1.0 + 0.6 + 0.4 (what the run keeps at its answer) + 2.5 GB:
        // more than either plan's run.
        assert_eq!(rebuilt.need, 1000 * MB + warp + 400 * MB + frame);
        assert_eq!(rebuilt.reduced, Some(1000 * MB + warp + 400 * MB + frame));
        // With the model loaded and the warp shared the frame alone counts.
        let warm = estimate(true, true, true);
        assert_eq!((warm.need, warm.reduced), (frame, Some(frame)));
        // Elsewhere too: the larger of the run's peak and the frame.
        let sky = asked_request(&AskedEstimate {
            kind: AutoMask::Sky,
            origin: Origin::Click,
            low_peak: true,
            on_cpu: true,
            loaded: true,
            load_ahead: false,
            pixels,
            warp_shared: false,
            frame_rebuilds: true,
        });
        assert_eq!(sky.need, frame);
    }

    /// WBRK5 S4_P7000_r2 (G74/BRK6): a pending Subject layer of the 50 MP
    /// CR2 (model not loaded, frame caches gone) was granted the full plan
    /// at 5412 MB available (app 2232 MB) with 3824 MB of room for 3717 MB;
    /// in the 4 such runs of WBRK5 the available memory fell up to 3754 MB
    /// from the grant to the answer and up to 4469 MB from the grant to the
    /// frame with the mask (S4_Pmax_r1: 1988 MB kept at the answer, then
    /// the frame), and the thumbnail after it took the system below the
    /// floor. Either plan now covers those, so at that room it waits for
    /// memory instead.
    #[test]
    fn a_pending_layer_waits_where_its_run_and_its_frame_would_cross_the_floor() {
        let pixels: u64 = 8688 * 5792;
        let pending = |frame_rebuilds| {
            asked_request(&AskedEstimate {
                kind: AutoMask::Subject,
                origin: Origin::Pending,
                low_peak: true,
                on_cpu: true,
                loaded: false,
                load_ahead: false,
                pixels,
                warp_shared: false,
                frame_rebuilds,
            })
        };
        let run_only = pending(false);
        assert!(run_only.need >= 3754 * MB, "{} MB", run_only.need / MB);
        let with_frame = pending(true);
        for need in [with_frame.need, with_frame.reduced.expect("reduced")] {
            assert!(need >= 4469 * MB, "{} MB", need / MB);
        }
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let at_the_grant = Reading {
            total: 15_859 * MB,
            available: 5412 * MB,
            app: Some(2232 * MB),
        };
        assert!(matches!(
            broker.try_reserve(with_frame, &|| at_the_grant, false, Duration::ZERO, None),
            Err(Wait::Memory { .. })
        ));
    }

    /// MEMB1's failing case through the broker: 4-up Develop open on the
    /// Lenovo with a browser open, a pending Subject layer in the recipe, a
    /// neighbour's prefetch decode under way. Before BRK1 the layer's run
    /// started at once past every check.
    #[test]
    fn a_pending_layer_on_open_goes_through_the_broker() {
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        static PREFETCH_CANCELLED: AtomicUsize = AtomicUsize::new(0);
        // 4.9 GB available at the Develop click, app 2.8 GB.
        let reading = Reading {
            total: 15_859 * MB,
            available: 4900 * MB,
            app: Some(2800 * MB),
        };
        let prefetch = broker
            .try_reserve(
                Request::new(Class::Speculative, "step prefetch decode", 1200 * MB),
                &|| reading,
                false,
                Duration::ZERO,
                Some(Arc::new(|| {
                    PREFETCH_CANCELLED.fetch_add(1, Ordering::SeqCst);
                })),
            )
            .expect("room for the decode alone");
        // The photo's first frames are under way: the layer waits for them
        // (up to 15 s), not beside them.
        assert_eq!(
            broker
                .try_reserve(
                    pending_subject(),
                    &|| reading,
                    true,
                    Duration::from_secs(2),
                    None
                )
                .unwrap_err(),
            Wait::Visible
        );
        assert_eq!(PREFETCH_CANCELLED.load(Ordering::SeqCst), 0);
        // Settled: the full plan (3.0 GB) misses the 2.1 GB left beside the
        // decode's reservation; the prefetch is cancelled and the layer
        // waits for it to stop.
        assert_eq!(
            broker
                .try_reserve(
                    pending_subject(),
                    &|| reading,
                    false,
                    Duration::from_secs(3),
                    None
                )
                .unwrap_err(),
            Wait::Stopping
        );
        assert_eq!(PREFETCH_CANCELLED.load(Ordering::SeqCst), 1);
        drop(prefetch);
        // Stopped: 4.9 − 1.59 = 3.3 GB room: the full plan (3.8 GB with
        // WBRK5's measured run) misses it, the reduced plan (2.7 GB) starts.
        let granted = broker
            .try_reserve(
                pending_subject(),
                &|| reading,
                false,
                Duration::from_secs(3),
                None,
            )
            .expect("a request of the photographer is never refused");
        assert_eq!(granted.reservation.class(), Class::Asked);
        assert_eq!(granted.reservation.plan(), Plan::Reduced);
        // Speculative work waits while it runs.
        assert_eq!(
            broker
                .try_reserve(
                    Request::new(Class::Speculative, "multi-view background decode", MB),
                    &|| reading,
                    false,
                    Duration::ZERO,
                    None
                )
                .unwrap_err(),
            Wait::Asked
        );
        drop(granted);
        // 4.3 GB available (WMEM21 b10): only the reduced plan fits.
        let short = Reading {
            available: 4300 * MB,
            ..reading
        };
        let granted = broker
            .try_reserve(pending_subject(), &|| short, false, Duration::ZERO, None)
            .expect("never refused");
        assert_eq!(granted.reservation.plan(), Plan::Reduced);
    }

    /// A click that joins a run of its mask under way answers with the
    /// run's mask (also one cached as the run ends), computes it itself
    /// when the run ended without one or the click was cancelled, and does
    /// not wait when no run is under way (AIMW1).
    #[tokio::test]
    async fn a_click_joins_the_run_of_its_mask_under_way() {
        use std::cell::Cell;
        let poll = Duration::from_millis(1);
        let never = || false;
        assert_eq!(
            super::wait_for_run_under_way(|| false, || Some(1), &never, poll).await,
            super::Joined::NoRun
        );
        // The run caches its mask on its third look, then ends.
        let looks = Cell::new(0);
        let under_way = || {
            looks.set(looks.get() + 1);
            looks.get() < 4
        };
        let cached = || (looks.get() >= 3).then_some(7);
        assert!(matches!(
            super::wait_for_run_under_way(under_way, cached, &never, poll).await,
            super::Joined::Mask(7, _)
        ));
        // The mask is cached and the run has ended by the same look.
        let looks = Cell::new(0);
        let under_way = || {
            looks.set(looks.get() + 1);
            looks.get() < 2
        };
        let cached = || (looks.get() >= 2).then_some(8);
        assert!(matches!(
            super::wait_for_run_under_way(under_way, cached, &never, poll).await,
            super::Joined::Mask(8, _)
        ));
        // Stopped without a mask.
        let looks = Cell::new(0);
        let under_way = || {
            looks.set(looks.get() + 1);
            looks.get() < 3
        };
        assert!(matches!(
            super::wait_for_run_under_way(under_way, || None::<u8>, &never, poll).await,
            super::Joined::Ended(_)
        ));
        // Cancelled while the run goes on.
        assert!(matches!(
            super::wait_for_run_under_way(|| true, || None::<u8>, &|| true, poll).await,
            super::Joined::Ended(_)
        ));
    }

    /// A run is under way for its kind and key only while its entry lives.
    #[test]
    fn a_run_is_under_way_while_its_entry_lives() {
        let key = "aimw1-test-photo:geometry:v2";
        assert!(!super::run_under_way(AutoMask::Subject, key));
        let run = super::RunUnderWay::new(AutoMask::Subject, key);
        assert!(super::run_under_way(AutoMask::Subject, key));
        assert!(!super::run_under_way(AutoMask::Sky, key));
        assert!(!super::run_under_way(AutoMask::Subject, "another photo"));
        drop(run);
        assert!(!super::run_under_way(AutoMask::Subject, key));
    }

    /// A Subject mask made ahead on the low-peak CPU graph reserves a
    /// click's full plan without the frame after its answer: below the
    /// usual graph's estimate, which kept it from starting at 6.4 GB
    /// available on the 14 GB laptop (AIMW1).
    #[test]
    fn a_low_peak_subject_made_ahead_reserves_a_clicks_full_plan() {
        use crate::ai_ahead::{AheadJob, estimated_peak};
        let pixels = 8256 * 6192;
        let loaded = super::low_peak_ahead_need(true, pixels);
        assert_eq!(
            loaded,
            pixels * super::WARP_BYTES_PER_PIXEL + super::LOW_PEAK_RUN
        );
        let cold = super::low_peak_ahead_need(false, pixels);
        assert_eq!(
            cold,
            super::LOW_PEAK_MODEL + pixels * super::WARP_BYTES_PER_PIXEL + super::LOW_PEAK_RUN
        );
        assert!(cold < estimated_peak(AheadJob::Subject, true, false));
        assert!(loaded < estimated_peak(AheadJob::Subject, true, true));
        // The click's own request for the same state (no frame rebuild).
        let click = super::asked_request(&super::AskedEstimate {
            kind: AutoMask::Subject,
            origin: super::Origin::Click,
            low_peak: true,
            on_cpu: true,
            loaded: false,
            load_ahead: false,
            pixels,
            warp_shared: false,
            frame_rebuilds: false,
        });
        assert_eq!(click.need, cold);
    }

    /// G74/AILPB3: a Subject click while a load of its model made ahead runs
    /// tells the budget so (it waits for that load rather than run its
    /// reduced plan beside it); with the model loaded, or Sky, it does not.
    #[test]
    fn a_click_during_a_subject_load_made_ahead_takes_that_load_over() {
        let estimate = |kind, low_peak, loaded, load_ahead| AskedEstimate {
            kind,
            origin: Origin::Click,
            low_peak,
            on_cpu: true,
            loaded,
            load_ahead,
            pixels: 6048 * 4024,
            warp_shared: false,
            frame_rebuilds: false,
        };
        let click = asked_request(&estimate(AutoMask::Subject, true, false, true));
        assert!(click.load_ahead);
        assert!(click.reduced.is_some());
        assert!(!asked_request(&estimate(AutoMask::Subject, true, false, false)).load_ahead);
        assert!(!asked_request(&estimate(AutoMask::Subject, true, true, true)).load_ahead);
        assert!(!asked_request(&estimate(AutoMask::Sky, false, false, true)).load_ahead);
        // The marker the warm-up and the preload hold while they load.
        let before = crate::ai_ahead::subject_load_ahead_running();
        {
            let _load = crate::ai_ahead::subject_load_ahead();
            assert!(crate::ai_ahead::subject_load_ahead_running());
        }
        assert_eq!(crate::ai_ahead::subject_load_ahead_running(), before);
    }

    /// The admission `auto_mask` runs for a pending layer, on the app's
    /// broker: a reservation of the photographer's class.
    #[tokio::test]
    async fn the_pending_layer_admission_reserves_in_the_apps_broker() {
        // The machine running the test may not have 2.3 GB free: the same
        // request with a small estimate (it starts only when it fits).
        let small_pending = || Request {
            need: MB,
            reduced: Some(MB),
            ..pending_subject()
        };
        let reservation = super::admit_asked(small_pending, &|| false, &mut |_| {})
            .await
            .expect("admitted");
        assert_eq!(reservation.class(), Class::Asked);
        assert_eq!(reservation.label(), "AI subject pending layer");
        assert!(
            crate::memory_broker::BROKER
                .held()
                .iter()
                .any(|h| h.class == Class::Asked && h.exclusive)
        );
        drop(reservation);
        // A cancelled task stops waiting (here: for its turn behind another
        // asked run).
        let other = super::admit_asked(small_pending, &|| false, &mut |_| {})
            .await
            .expect("admitted");
        let stopped = super::admit_asked(small_pending, &|| true, &mut |_| {}).await;
        assert!(stopped.is_err());
        drop(other);
    }

    #[test]
    fn masks_made_ahead_tell_the_webview_which_to_ask_for_again() {
        // `useAiMasking` asks again for 'dropped' only.
        for (outcome, name) in [
            (super::AheadMask::Ready, "ready"),
            (super::AheadMask::Unavailable, "unavailable"),
            (super::AheadMask::Dropped, "dropped"),
        ] {
            assert_eq!(serde_json::to_value(outcome).unwrap(), name);
        }
    }

    #[test]
    fn ahead_masks_report_why_the_requested_photo_is_unavailable() {
        assert_eq!(
            super::ahead_photo_skip(None, "a"),
            Some("the photo is not ready")
        );
        assert_eq!(
            super::ahead_photo_skip(Some("b"), "a"),
            Some("the photo has changed")
        );
        assert_eq!(super::ahead_photo_skip(Some("a"), "a"), None);
    }

    use super::{AutoMask, WarmUp, preload_kinds, warm_up_model};
    use std::cell::{Cell, RefCell};

    #[test]
    fn cpu_preloads_only_subject() {
        assert_eq!(preload_kinds(true), &[AutoMask::Subject]);
        assert_eq!(preload_kinds(false), &[AutoMask::Subject, AutoMask::Sky]);
    }

    #[test]
    fn subject_center_is_the_opaque_matte_centroid() {
        let matte = image::GrayImage::from_fn(10, 4, |x, y| {
            image::Luma([if (6..10).contains(&x) && y < 2 {
                255
            } else {
                40
            }])
        });
        assert_eq!(super::subject_center(&matte), Some([0.8, 0.25]));
        assert_eq!(super::subject_center(&image::GrayImage::new(3, 3)), None);
    }

    /// Runs `warm_up_model` on a fake model 7: `stops` are the answers of
    /// `stop` in turn, `run` the run's result. Returns the outcome, whether
    /// it ran and what was released.
    async fn warm_up(
        stops: &[Option<&'static str>],
        installed: bool,
        run: Result<bool, String>,
    ) -> (WarmUp, bool, Vec<u32>) {
        let asked = Cell::new(0);
        let ran = Cell::new(false);
        let released = RefCell::new(Vec::new());
        let stop = || {
            asked.set(asked.get() + 1);
            stops.get(asked.get() - 1).copied().flatten()
        };
        let outcome = warm_up_model(
            async { Ok(installed.then_some(7u32)) },
            &stop,
            &stop,
            async |_model: u32| {
                ran.set(true);
                run
            },
            |model: &u32| released.borrow_mut().push(*model),
        )
        .await
        .unwrap();
        (outcome, ran.get(), released.into_inner())
    }

    /// A warm-up waits while an export runs or the open photo's frames
    /// render, then starts; a stop reason meanwhile ends the wait (AIMF1).
    #[tokio::test]
    async fn a_warm_up_waits_for_exports_and_frames_and_stops_when_told() {
        let polls = Cell::new(0);
        let tick = || {
            polls.set(polls.get() + 1);
            polls.get()
        };
        // Export for two looks, frames for one more, then quiet.
        let busy = Cell::new(0);
        let result = wait_until_quiet(
            || {
                busy.set(tick());
                busy.get() <= 2
            },
            || busy.get() == 3,
            || None,
            std::time::Duration::from_millis(1),
        )
        .await;
        assert_eq!(result, Ok(()));
        assert_eq!(polls.get(), 4);
        // Quiet at once: no wait.
        assert_eq!(
            wait_until_quiet(
                || false,
                || false,
                || None,
                std::time::Duration::from_secs(60)
            )
            .await,
            Ok(())
        );
        // Stopped while an export runs (Low Power Mode turned on, memory).
        let looks = Cell::new(0);
        let result = wait_until_quiet(
            || true,
            || false,
            || {
                looks.set(looks.get() + 1);
                (looks.get() > 2).then_some("Low Power Mode is on")
            },
            std::time::Duration::from_millis(1),
        )
        .await;
        assert_eq!(result, Err("Low Power Mode is on"));
    }

    /// An export or a frame that started during the load holds the run
    /// back (it cannot be paused once it started): the model is released
    /// and the warm-up waits again.
    #[tokio::test]
    async fn a_warm_up_does_not_run_beside_an_export_or_frames_that_started_during_the_load() {
        assert_eq!(busy_now(|| true, || false), Some(WARM_UP_BUSY));
        assert_eq!(busy_now(|| false, || true), Some(WARM_UP_BUSY));
        assert_eq!(busy_now(|| false, || false), None);
        let ran = Cell::new(false);
        let released = RefCell::new(Vec::new());
        let outcome = warm_up_model(
            async { Ok(Some(7u32)) },
            || None,
            || busy_now(|| true, || false),
            async |_model: u32| {
                ran.set(true);
                Ok(true)
            },
            |model: &u32| released.borrow_mut().push(*model),
        )
        .await
        .unwrap();
        assert_eq!(outcome, WarmUp::Stopped(WARM_UP_BUSY));
        assert!(!ran.get());
        assert_eq!(released.into_inner(), [7]);
    }

    /// In Low Power Mode only what the photographer asked for (opening the
    /// masking tools) is computed ahead; pointing at them, stepping on after
    /// masking, the models loaded on entering Develop and the warm-up wait
    /// for a click. Outside it nothing changes (AIMF2).
    #[test]
    fn low_power_mode_keeps_only_asked_work_ahead() {
        assert_eq!(
            not_ahead_for_energy(false, true),
            Some("Low Power Mode is on")
        );
        assert_eq!(not_ahead_for_energy(true, true), None);
        assert_eq!(not_ahead_for_energy(false, false), None);
        assert_eq!(not_ahead_for_energy(true, false), None);
    }

    /// Pointed at the "+" (made ahead), then clicked while the run waited
    /// for the photo's decode: the click's request counts at the gate, so
    /// Low Power Mode and the warning memory level no longer drop it
    /// (AIMF2 review r1).
    #[test]
    fn a_request_asked_for_while_it_waited_passes_the_gate() {
        use crate::memory_pressure::Level;
        let task = "subject-precompute-aimf2-hover";
        let arrived = crate::ai_ahead::asked_count();
        assert_eq!(
            not_ahead_now(false, Some(Level::Warn), true),
            Some("the system is short of memory")
        );
        assert_eq!(
            not_ahead_now(false, None, true),
            Some("Low Power Mode is on")
        );
        crate::ai_ahead::ask_now(Some(task.into()));
        let asked = asked_by_now(false, arrived, Some(task));
        assert!(asked);
        assert_eq!(not_ahead_now(asked, Some(Level::Warn), true), None);
        assert_eq!(
            not_ahead_now(asked, Some(Level::Critical), false),
            Some("the system is short of memory")
        );
    }

    /// A mask made ahead that Low Power Mode stopped while it waited is
    /// dropped, so opening the masking tools on the same photo asks for it
    /// again; one whose photo changed is not (AIMF2 review r2).
    #[test]
    fn low_power_mode_while_waiting_drops_the_mask_for_a_later_request() {
        use crate::ai_ahead::NotStarted;
        assert_eq!(
            ahead_not_started(NotStarted::GaveUp(LOW_POWER_MODE)),
            AheadMask::Dropped
        );
        assert_eq!(
            ahead_not_started(NotStarted::GaveUp("the photo has changed")),
            AheadMask::Unavailable
        );
        assert_eq!(
            ahead_not_started(NotStarted::TimedOut(
                rawtonic_runtime::memory_budget::Wait::Visible
            )),
            AheadMask::Dropped
        );
    }

    /// A 24 MP photo's warped-image build: a RAW without a geometry warp
    /// (one buffer), with one (two at once, one kept), or shared.
    fn warp_of(peak: u64, kept: u64) -> super::WarpBuild {
        let buffer = 24_000_000 * 12;
        super::WarpBuild::of(crate::mask_generation::WarpedMaskBytes {
            peak: peak * buffer,
            kept: kept * buffer,
        })
    }

    /// G74 AIOBJ1: a click or box on a photo whose encoding is cached still
    /// builds the full-resolution warped image once the caches let it go
    /// (`sam_embeddings`): it reserves that, never refused and not as a
    /// heavy run; nothing when the warped image is shared. Uncached it
    /// reserves the encoding's peak with the decoded photo's warped image.
    /// OBJW2: a RAW whose geometry warps holds its processed copy beside the
    /// warp's output, 24 B/px, which the rebuild reserves; the encoding's
    /// run outweighs that second buffer, built before it runs.
    #[test]
    fn an_object_click_reserves_the_warped_image_it_rebuilds() {
        use super::{WarpBuild, object_click_request};
        const LABEL: &str = "AI object selection";
        let (raw, geometry) = (warp_of(1, 1), warp_of(2, 1));
        let cached_rebuilt = object_click_request(LABEL, true, true, raw)
            .expect("the warped image it builds again is reserved");
        assert_eq!(cached_rebuilt.need, 288 * MB);
        assert_eq!(cached_rebuilt.class, Class::Asked);
        assert_ne!(cached_rebuilt.label, LABEL);
        assert!(!cached_rebuilt.exclusive && cached_rebuilt.fits_only);
        let with_geometry = object_click_request(LABEL, true, true, geometry).unwrap();
        assert_eq!(with_geometry.need, 576 * MB);
        assert_eq!(with_geometry.label, cached_rebuilt.label);
        assert!(!with_geometry.exclusive && with_geometry.fits_only);
        assert_eq!(
            object_click_request(LABEL, true, true, WarpBuild::SHARED),
            None
        );
        // Review r1: an encoding kept while the models were let go loads
        // them again beside the rebuild, under a label of its own.
        let models = object_click_request(LABEL, true, false, WarpBuild::SHARED).unwrap();
        assert_eq!(models.need, 400 * MB);
        assert!(!models.exclusive && models.fits_only);
        assert_ne!(models.label, cached_rebuilt.label);
        assert_ne!(models.label, LABEL);
        assert_eq!(
            object_click_request(LABEL, true, false, geometry)
                .unwrap()
                .need,
            400 * MB + 576 * MB
        );
        let encoding = object_click_request(LABEL, false, false, raw).unwrap();
        assert_eq!(encoding.need, 1800 * MB + 288 * MB);
        assert!(encoding.exclusive && encoding.fits_only);
        assert_eq!(
            object_click_request(LABEL, false, false, geometry)
                .unwrap()
                .need,
            1800 * MB + 288 * MB
        );
        assert_eq!(
            object_click_request(LABEL, false, true, WarpBuild::SHARED)
                .unwrap()
                .need,
            1400 * MB
        );
    }

    /// OBJW2: the encoding builds the warped image before its run, beside
    /// the model: a build larger than the run with the image it keeps (a
    /// 150 MP RAW with a geometry warp) sets the peak.
    #[test]
    fn an_object_encoding_counts_a_build_larger_than_its_run() {
        use super::{WarpBuild, object_encoding_peak};
        let buffer = 150_000_000 * 12;
        let build = WarpBuild::of(crate::mask_generation::WarpedMaskBytes {
            peak: 2 * buffer,
            kept: buffer,
        });
        assert_eq!(build.peak, 3600 * MB);
        assert_eq!(object_encoding_peak(true, build), 3600 * MB);
        assert_eq!(object_encoding_peak(false, build), 400 * MB + 3600 * MB);
    }

    /// OBJW2: a click's request after its grant counts only what it holds:
    /// a warped image it holds is not built again, one it does not hold is
    /// (even if the cache had one when it was granted), and so is an
    /// encoding it does not hold.
    #[test]
    fn an_object_click_counts_only_the_inputs_it_holds() {
        use super::ObjectClickInputs;
        use crate::ai_processing::ImageEmbeddings;
        use ndarray::{ArrayD, IxDyn};
        const LABEL: &str = "AI object selection";
        let image = Arc::new(image::DynamicImage::new_rgb8(2, 2));
        let zeros = || ArrayD::<f32>::zeros(IxDyn(&[1]));
        let inputs = |encoded: bool, warped: bool| ObjectClickInputs {
            image: image.clone(),
            models: None,
            embeddings: encoded.then(|| {
                Arc::new(ImageEmbeddings {
                    path_hash: "photo".into(),
                    embeddings: zeros(),
                    high_res_feats: [zeros(), zeros()],
                    original_size: (2, 2),
                })
            }),
            warped: warped.then(|| image.clone()),
        };
        let build = warp_of(2, 1);
        // Models not held (a test cannot load them): their load counts.
        assert_eq!(
            inputs(true, true).request(LABEL, build).unwrap().need,
            400 * MB
        );
        let rebuild = inputs(true, false).request(LABEL, build).unwrap();
        assert_eq!(rebuild.need, 400 * MB + 576 * MB);
        assert!(!rebuild.exclusive);
        let encoding = inputs(false, true).request(LABEL, build).unwrap();
        assert_eq!(encoding.need, 1800 * MB);
        assert!(encoding.exclusive);
    }

    /// G74 OBJW3: a click holds the kept SAM encoding itself, shared with
    /// the cache, not a copy of it (`kept_encoding`, read by
    /// `ObjectClickInputs::hold` and `sam_embeddings`); another photo's or
    /// geometry's encoding is not held.
    #[test]
    fn an_object_click_shares_the_kept_encoding() {
        use super::kept_encoding;
        use crate::ai_processing::{AiModels, ImageEmbeddings};
        use ndarray::{ArrayD, IxDyn};
        let zeros = || ArrayD::<f32>::zeros(IxDyn(&[1]));
        let kept = Arc::new(ImageEmbeddings {
            path_hash: "photo".into(),
            embeddings: zeros(),
            high_res_feats: [zeros(), zeros()],
            original_size: (64, 64),
        });
        let ai = AiModels {
            embeddings: Some(kept.clone()),
            ..Default::default()
        };
        let held = kept_encoding(Some(&ai), "photo").expect("the photo's encoding is kept");
        assert!(Arc::ptr_eq(&held, &kept), "a click holds no second copy");
        assert_eq!(Arc::strong_count(&kept), 3);
        assert!(kept_encoding(Some(&ai), "other geometry").is_none());
        assert!(kept_encoding(None, "photo").is_none());
    }

    /// OBJW1: a click or box on an object, on a 16 GB machine (floor 1.6 GB)
    /// with ~1.2 GB available, waits for memory as a Subject or Sky click
    /// (the webview tells the photographer); main's request started beyond
    /// the room. With room it starts at once, as main's.
    #[test]
    fn an_object_click_waits_for_memory_instead_of_starting_without_room() {
        use super::object_click_request;
        use rawtonic_runtime::memory_budget::{Decision, Held, Situation, decide};
        const LABEL: &str = "AI object selection";
        let situation = |available| Situation {
            held: &[] as &[Held],
            reading: Reading {
                total: 16_000 * MB,
                available,
                app: Some(3_000 * MB),
            },
            visible_busy: false,
            waited: Duration::ZERO,
            asked_waiting: false,
            reclaimable: 0,
        };
        let encoding = object_click_request(LABEL, false, false, warp_of(1, 1)).unwrap();
        let rebuild = object_click_request(LABEL, true, true, warp_of(1, 1)).unwrap();
        // ~1.2 GB available: the encoding waits; 0.1 GB: so does the
        // warped image's rebuild.
        for (request, available) in [(encoding, 1_200 * MB), (rebuild, 1_700 * MB)] {
            assert!(
                matches!(
                    decide(&request, &situation(available)),
                    Decision::Wait(Wait::Memory { .. })
                ),
                "{}",
                request.label
            );
            let main = Request {
                fits_only: false,
                ..request
            };
            assert!(matches!(
                decide(&main, &situation(available)),
                Decision::Grant { .. }
            ));
            assert!(matches!(
                decide(&request, &situation(1_600 * MB + request.need)),
                Decision::Grant {
                    plan: Plan::Full,
                    reclaim: 0
                }
            ));
        }
    }

    /// OBJW1 (AIOBJ1 should_fix): a click granted while the photo's SAM
    /// encoding was cached (only the warped image reserved) whose encoding
    /// was let go before it ran asks again for the encoder's run; one whose
    /// caches stayed, or now need less, runs on its grant. OBJW2: what it
    /// checks after the grant is what it holds and uses, read once.
    #[tokio::test]
    async fn an_object_click_asks_again_when_its_caches_were_let_go() {
        use super::{
            CommandError, WarpBuild, admit_object_click_checked, object_click_needs_more,
            object_click_request,
        };
        use std::cell::Cell;
        const LABEL: &str = "AI object selection";
        let request = |cached: bool, loaded: bool, shared: bool| {
            object_click_request(
                LABEL,
                cached,
                loaded,
                if shared {
                    WarpBuild::SHARED
                } else {
                    warp_of(1, 1)
                },
            )
        };
        let rebuild = request(true, true, false).unwrap();
        let encoding = request(false, true, false).unwrap();
        let cold = request(false, false, false).unwrap();
        assert!(object_click_needs_more(Some(&rebuild), Some(&encoding)));
        assert!(object_click_needs_more(Some(&encoding), Some(&cold)));
        assert!(!object_click_needs_more(Some(&encoding), Some(&encoding)));
        assert!(!object_click_needs_more(Some(&cold), Some(&encoding)));
        assert!(!object_click_needs_more(Some(&rebuild), None));
        assert!(object_click_needs_more(None, Some(&rebuild)));
        assert!(!object_click_needs_more(None, None));

        // (cached, models loaded) now; the admission lets the encoding go
        // the first time, as memory pressure or an idle unload would.
        let caches = Cell::new((true, true));
        let now = || request(caches.get().0, caches.get().1, false);
        // What a click holds: the caches when it looks, and the request
        // they need.
        let held = Cell::new(0);
        let hold = || {
            held.set(held.get() + 1);
            let inputs = caches.get();
            async move { (inputs, now()) }
        };
        let asked = std::cell::RefCell::new(Vec::new());
        let granted = admit_object_click_checked(
            now,
            |first| {
                asked.borrow_mut().push(first);
                let n = asked.borrow().len();
                if n == 1 {
                    caches.set((false, true));
                }
                async move { Ok(Some((n, first))) }
            },
            hold,
        )
        .await
        .unwrap();
        assert_eq!(granted, (Some(2), (false, true)));
        assert_eq!(*asked.borrow(), vec![rebuild, encoding]);
        assert_eq!(held.get(), 2);

        // Caches that stayed: one admission, inputs held once.
        asked.borrow_mut().clear();
        held.set(0);
        caches.set((true, true));
        let granted = admit_object_click_checked(
            now,
            |first| {
                asked.borrow_mut().push(first);
                let n = asked.borrow().len();
                async move { Ok(Some((n, first))) }
            },
            hold,
        )
        .await
        .unwrap();
        assert_eq!(granted, (Some(1), (true, true)));
        assert_eq!(held.get(), 1);
        // The masking tools' encoding cached the inputs while it waited: the
        // wait ends without a grant and nothing is asked again (review r1).
        asked.borrow_mut().clear();
        caches.set((false, true));
        let shared = Cell::new(false);
        let now_shared = || {
            let (cached, loaded) = caches.get();
            request(cached, loaded, shared.get())
        };
        let granted = admit_object_click_checked(
            now_shared,
            |first| {
                asked.borrow_mut().push(first);
                caches.set((true, true));
                shared.set(true);
                async move { Ok::<Option<(usize, _)>, CommandError>(None) }
            },
            || async { ((), now_shared()) },
        )
        .await
        .unwrap();
        assert_eq!(granted, (None, ()));
        assert_eq!(*asked.borrow(), vec![encoding]);
        // Nothing to reserve: no admission.
        let granted = admit_object_click_checked(
            || request(true, true, true),
            |first| async move { Ok::<_, CommandError>(Some((0, first))) },
            || async { ((), request(true, true, true)) },
        )
        .await
        .unwrap();
        assert_eq!(granted, (None, ()));

        // OBJW2: nothing to reserve, but the warped image went before the
        // click held it: it asks for the rebuild, and runs on that grant.
        let gone = Cell::new(false);
        let asked = std::cell::RefCell::new(Vec::new());
        let granted = admit_object_click_checked(
            || request(true, true, !gone.get()),
            |first| {
                asked.borrow_mut().push(first);
                async move { Ok::<_, CommandError>(Some((7, first))) }
            },
            || {
                let first = !gone.replace(true);
                async move { (first, request(true, true, !first)) }
            },
        )
        .await
        .unwrap();
        assert_eq!(granted, (Some(7), false));
        assert_eq!(*asked.borrow(), vec![rebuild]);
    }

    /// Opening the masking tools computes the photo's masks ahead at macOS's
    /// warning level, as a click would; only the critical level stops it.
    /// Work nobody asked for still waits at the warning level (AIMF2).
    /// MEMOE1: the object encoding the masking tools ask for, on a 16 GB
    /// machine (floor 1.6 GB) whose memory sits above the warning level
    /// with ~1.2 GB available (Codex r2 of AIMF2): main's request started
    /// beyond the room; this one waits for memory instead, and starts with
    /// room as at once as main's.
    #[test]
    fn the_tools_encoding_starts_only_when_it_fits() {
        use super::{object_encoding_peak, tools_encoding_request};
        use rawtonic_runtime::memory_budget::{Decision, Held, Situation, decide};
        // A 24 MP photo whose warped image the encoding builds, model not
        // loaded: the peak measured beside nothing else was up to 1.87 GB.
        let need = object_encoding_peak(false, warp_of(1, 1));
        assert_eq!(need, 1800 * MB + 288 * MB);
        assert_eq!(
            object_encoding_peak(false, super::WarpBuild::SHARED),
            1800 * MB
        );
        assert_eq!(
            object_encoding_peak(true, super::WarpBuild::SHARED),
            1400 * MB
        );
        let total = 16_000 * MB;
        let reading = |available| Reading {
            total,
            available,
            app: Some(3_000 * MB),
        };
        let situation = |held, available| Situation {
            held,
            reading: reading(available),
            visible_busy: false,
            waited: Duration::ZERO,
            asked_waiting: false,
            reclaimable: 0,
        };
        let none: [Held; 0] = [];
        let request = tools_encoding_request(need);
        assert_eq!(request.class, Class::Asked);
        assert!(request.exclusive && request.fits_only);
        // Room for it: granted at once, as main's request.
        let room = situation(&none, 1_600 * MB + need);
        assert!(matches!(
            decide(&request, &room),
            Decision::Grant {
                plan: Plan::Full,
                reclaim: 0
            }
        ));
        // ~1.2 GB available: waits for memory; main's request ran beyond the
        // room.
        let short = situation(&none, 1_200 * MB);
        assert!(matches!(
            decide(&request, &short),
            Decision::Wait(Wait::Memory { .. })
        ));
        let main = Request::new(Class::Asked, "main", need).exclusive();
        assert!(matches!(decide(&main, &short), Decision::Grant { .. }));
        // Speculative work under way stops for it first, as for a click.
        let ahead = [Held {
            id: 7,
            class: Class::Speculative,
            estimate: 600 * MB,
            app_at_start: Some(3_000 * MB),
            exclusive: true,
            cancellable: true,
            cancelled_for: None,
            answered: false,
        }];
        assert_eq!(
            decide(&request, &situation(&ahead, 1_200 * MB)),
            Decision::Cancel(vec![7])
        );
        // Caches the ledger can let go are taken when they make it fit.
        let mut reclaimable = situation(&none, 2_000 * MB);
        reclaimable.reclaimable = 1_000 * MB;
        assert!(matches!(
            decide(&request, &reclaimable),
            Decision::Wait(Wait::Memory { .. })
        ));
        reclaimable.reclaimable = 1_700 * MB;
        assert!(matches!(
            decide(&request, &reclaimable),
            Decision::Grant {
                plan: Plan::Full,
                reclaim
            } if reclaim == need - 400 * MB
        ));
    }

    /// MEMOE1: while the tools' encoding waits for memory it holds an
    /// export back (P1 waiting); once it gives up (`MemoryWaitSince`) the
    /// export starts. With room it is granted and held until dropped.
    #[test]
    fn the_tools_encoding_gives_up_without_room_and_lets_an_export_start() {
        use super::{MemoryWaitSince, TOOLS_ENCODING_MEMORY_WAIT, tools_encoding_request};
        let broker: &'static Broker = Box::leak(Box::new(Broker::new()));
        let total = 16_000 * MB;
        let short = || Reading {
            total,
            // Floor 1.6 GB: 0.5 GB of room.
            available: 1_600 * MB + 500 * MB,
            app: Some(3_000 * MB),
        };
        let need = 1_100 * MB;
        let waiting = broker.waiting_asked();
        let wait = broker
            .try_reserve(
                tools_encoding_request(need),
                &short,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap_err();
        assert!(matches!(wait, Wait::Memory { .. }));
        let export = Request::new(Class::Export, "export", 200 * MB);
        assert_eq!(
            broker
                .try_reserve(export, &short, false, Duration::ZERO, None)
                .unwrap_err(),
            Wait::Asked
        );
        // Not at once: a reservation ending a moment later still lets it
        // start; after the limit it gives up.
        let start = std::time::Instant::now();
        let mut memory = MemoryWaitSince::new(TOOLS_ENCODING_MEMORY_WAIT);
        memory.note(wait, start);
        assert!(!memory.expired(start + Duration::from_millis(1_900)));
        memory.note(wait, start + Duration::from_millis(1_000));
        assert!(memory.expired(start + TOOLS_ENCODING_MEMORY_WAIT));
        // Another reason between (the photo's frames) starts it again.
        memory.note(Wait::Visible, start + Duration::from_millis(1_500));
        assert!(!memory.expired(start + Duration::from_secs(10)));
        drop(waiting);
        let granted = broker
            .try_reserve(export, &short, false, Duration::ZERO, None)
            .unwrap();
        drop(granted);
        // Room for it: granted, and an export waits until it is released.
        let room = || Reading {
            total,
            available: 1_600 * MB + 2 * need,
            app: Some(3_000 * MB),
        };
        let encoding = broker
            .try_reserve(
                tools_encoding_request(need),
                &room,
                false,
                Duration::ZERO,
                None,
            )
            .unwrap();
        assert_eq!(encoding.reservation.class(), Class::Asked);
        assert_eq!(
            broker
                .try_reserve(export, &room, false, Duration::ZERO, None)
                .unwrap_err(),
            Wait::Asked
        );
        drop(encoding);
        assert!(
            broker
                .try_reserve(export, &room, false, Duration::ZERO, None)
                .is_ok()
        );
    }

    #[test]
    fn the_masking_tools_compute_ahead_at_the_warning_memory_level() {
        use crate::memory_pressure::Level;
        let short = Some("the system is short of memory");
        assert_eq!(not_ahead_for_memory(true, None), None);
        assert_eq!(not_ahead_for_memory(true, Some(Level::Warn)), None);
        assert_eq!(not_ahead_for_memory(true, Some(Level::Critical)), short);
        assert_eq!(not_ahead_for_memory(false, None), None);
        assert_eq!(not_ahead_for_memory(false, Some(Level::Warn)), short);
        assert_eq!(not_ahead_for_memory(false, Some(Level::Critical)), short);
    }

    /// The launch's warm-up and a Develop visit's do not run side by side:
    /// the second waits for the first.
    #[tokio::test]
    async fn one_warm_up_runs_at_a_time() {
        let first = WARM_UP_ONE_AT_A_TIME.lock().await;
        assert!(WARM_UP_ONE_AT_A_TIME.try_lock().is_err());
        drop(first);
        assert!(WARM_UP_ONE_AT_A_TIME.try_lock().is_ok());
    }

    #[tokio::test]
    async fn a_warm_up_runs_and_releases_its_model() {
        let (outcome, ran, released) = warm_up(&[None, None], true, Ok(true)).await;
        assert!(matches!(outcome, WarmUp::Built { .. }) && ran);
        assert_eq!(released, [7]);
    }

    #[tokio::test]
    async fn a_warm_up_stopped_during_the_load_does_not_run_but_releases() {
        let (outcome, ran, released) = warm_up(&[None, Some("cancelled")], true, Ok(true)).await;
        assert_eq!(outcome, WarmUp::Stopped("cancelled"));
        assert!(!ran);
        assert_eq!(released, [7]);
    }

    #[tokio::test]
    async fn a_warm_up_stopped_before_the_load_loads_nothing() {
        let (outcome, ran, released) = warm_up(&[Some("short")], true, Ok(true)).await;
        assert_eq!(outcome, WarmUp::Stopped("short"));
        assert!(!ran && released.is_empty());
    }

    #[tokio::test]
    async fn a_model_not_run_or_failing_is_released_too() {
        let (outcome, _, released) = warm_up(&[None, None], true, Ok(false)).await;
        assert_eq!(outcome, WarmUp::NotRun);
        assert_eq!(released, [7]);
        let (outcome, _, released) = warm_up(&[None, None], true, Err("gpu".into())).await;
        assert_eq!(outcome, WarmUp::Failed("gpu".into()));
        assert_eq!(released, [7]);
        let (outcome, ran, released) = warm_up(&[None, None], false, Ok(true)).await;
        assert_eq!(outcome, WarmUp::NotInstalled);
        assert!(!ran && released.is_empty());
    }

    /// A request cancelled while it waits for the encoder (another photo's
    /// encoding runs) does not start; one that was not cancelled does.
    #[tokio::test]
    async fn a_request_cancelled_while_queued_does_not_start() {
        let lock = tokio::sync::Mutex::new(());
        let running = lock.lock().await;
        let token = std::sync::Arc::new(crate::app_state::AiTaskToken::new());
        let queued = {
            let token = token.clone();
            let lock = &lock;
            async move { super::wait_turn(lock, Some(&token)).await.map(drop) }
        };
        let other = std::sync::Arc::new(crate::app_state::AiTaskToken::new());
        let kept = {
            let lock = &lock;
            let other = other.clone();
            async move { super::wait_turn(lock, Some(&other)).await.map(drop) }
        };
        let (queued, kept, ()) = tokio::join!(queued, kept, async {
            token.cancel();
            drop(running);
        });
        assert_eq!(queued, Err(task_cancelled()));
        assert_eq!(task_cancelled().code, ErrorCode::Cancelled);
        assert_eq!(kept, Ok(()));
    }

    use super::*;

    #[test]
    fn relight_subject_load_preserves_absence_and_propagates_errors() {
        assert_eq!(relight_subject_load::<()>(Ok(None)), Ok(None));
        for (error, code) in [
            (
                anyhow::Error::new(rawtonic_runtime::Cancelled::new("Stopped")),
                ErrorCode::Cancelled,
            ),
            (
                anyhow::Error::new(crate::ai_processing::DownloadFailed("offline".into())),
                ErrorCode::DownloadFailed,
            ),
        ] {
            assert_eq!(
                relight_subject_load::<()>(Err(error.context("Subject")))
                    .unwrap_err()
                    .code,
                code
            );
        }
    }

    #[test]
    fn geometry_key_follows_the_development_and_geometry_only() {
        let loaded =
            |path: &str, image: &Arc<image::DynamicImage>| crate::state::source::LoadedImage {
                path: path.into(),
                image: image.clone(),
                is_raw: true,
                decode: None,
                preview_decode: None,
                ai_denoise: None,
                decoder: None,
                measures: None,
            };
        let pixels = || Arc::new(image::DynamicImage::new_rgb8(2, 1));
        let decode = pixels();
        let x = loaded("x.raf", &decode);
        let a = serde_json::json!({"exposure": 1.0, "transformRotate": 0.0});
        let b = serde_json::json!({"exposure": 2.0, "transformRotate": 0.0});
        let c = serde_json::json!({"exposure": 1.0, "transformRotate": 5.0});
        assert_eq!(geometry_key(&x, &a), geometry_key(&x, &b));
        assert_ne!(geometry_key(&x, &a), geometry_key(&x, &c));
        // A film negative's conversion changes the AI input; switched off, not.
        let negative = |exposure: f64, enabled: bool| {
            let mut recipe = a.clone();
            recipe["negative"] = serde_json::json!({"version": 1, "enabled": enabled,
                "base": [0.8, 0.5, 0.3], "highlight": [0.1, 0.05, 0.02], "exposure": exposure});
            recipe
        };
        assert_eq!(
            geometry_key(&x, &a),
            geometry_key(&x, &negative(0.0, false))
        );
        assert_ne!(geometry_key(&x, &a), geometry_key(&x, &negative(0.0, true)));
        assert_ne!(
            geometry_key(&x, &negative(0.0, true)),
            geometry_key(&x, &negative(0.5, true))
        );
        assert_ne!(
            geometry_key(&x, &a),
            geometry_key(&loaded("y.raf", &decode), &a)
        );
        // The same development (back from the decoded-image cache): its masks.
        assert_eq!(
            geometry_key(&x, &a),
            geometry_key(&loaded("x.raf", &decode), &a)
        );
        // Developed again (AI Denoise, decode options): computed again.
        let denoised = pixels();
        assert_ne!(
            geometry_key(&x, &a),
            geometry_key(&loaded("x.raf", &denoised), &a)
        );
        // A generation is never handed to a later development.
        let first = x.source_generation();
        drop((x, decode));
        assert_ne!(loaded("x.raf", &pixels()).source_generation(), first);
    }

    #[test]
    fn a_mask_is_only_for_the_photo_asked_for() {
        assert_eq!(ensure_photo("/a.raf", "/a.raf"), Ok(()));
        assert_eq!(
            ensure_photo("/b.raf", "/a.raf"),
            Err(CommandError::new(ErrorCode::Stale, PHOTO_CHANGED))
        );
        // A virtual copy is another photo of the same file.
        assert!(ensure_photo("/a.raf?vc=1", "/a.raf").is_err());
    }
}
