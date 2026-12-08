// SPDX-License-Identifier: AGPL-3.0-or-later
//! AI Denoise: Nonlocal MatchFilter (or the Fast network) on the Bayer
//! mosaic, the X-Trans network on X-Trans mosaics (rawtonic-denoise).
//!
//! The recipe's `aiDenoise` (0 … 100) and `aiDenoiseVersion` decide how
//! (`ai_denoise_settings`); the decoder runs the denoiser before
//! demosaicing (rawdecode's mosaic_denoise hook), so the photograph is
//! developed again when they change. Results are
//! cached by content in `<app data>/ai-denoise-cache`, which the
//! `rawtonic` CLI uses too.

use crate::ipc::CommandError;
use crate::state::ai::AiState;
use crate::state::lock::lock_recover;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rawtonic_catalog::sensor_kind::SensorKind as StoredSensorKind;
use rawtonic_engine::image_loader::{FAST_AI_DENOISE_MODEL, XTRANS_AI_DENOISE_MODEL};
use rawtonic_rawdecode::mosaic_denoise::{MosaicDenoise, MosaicDenoiser};
use rawtonic_rawdecode::raw_processing::SensorKind;
use tauri::Manager;

/// Files of the model pack (docs/MODELS.md). On macOS the three Core ML
/// files are put back together into the package the crate loads.
#[cfg(target_os = "macos")]
const CORE_ML_FILES: [(&str, &str, &str); 3] = [
    (
        "nlmf_coreml_Manifest.json",
        "Manifest.json",
        "434aa032d34804d4de386d2e6aeee6a0cb1b37a2e244c5819e6163238141b9d3",
    ),
    (
        "nlmf_coreml_model.mlmodel",
        "Data/com.apple.CoreML/model.mlmodel",
        "92f31612c9f526395f7c6cad010d157e94663e77394c16fff755126fb176aa9b",
    ),
    (
        "nlmf_coreml_weight.bin",
        "Data/com.apple.CoreML/weights/weight.bin",
        "a5bf7b0b9d7efc24b3141f09b8c6fc7cadd61f46eea874a41326de8216a500a0",
    ),
];
/// The mixed-precision 640 px package of version 3, for macOS 13 and later
/// like the app (scripts/models/convert_nlmf_coreml.py; in the packs from
/// pack-2026-10-18).
#[cfg(target_os = "macos")]
const CORE_ML_MIXED_FILES: [(&str, &str, &str); 3] = [
    (
        "nlmf_mixed640_macos13_coreml_Manifest.json",
        "Manifest.json",
        "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    ),
    (
        "nlmf_mixed640_macos13_coreml_model.mlmodel",
        "Data/com.apple.CoreML/model.mlmodel",
        "e466563ad1dba0ee8d143b43c930dee9852b77e2cbb492f7b89cde991044c164",
    ),
    (
        "nlmf_mixed640_macos13_coreml_weight.bin",
        "Data/com.apple.CoreML/weights/weight.bin",
        "e50e91a84be8ca50f58566020eae4dc0bcd165e77c2c999bab418a4c492e3fe9",
    ),
];
#[cfg(not(target_os = "macos"))]
const ONNX_SHA256: &str = "ba788a97f247058ea03d14bbf2f289adc8f4666039f27d0d530e6f67d23dd73c";
/// The Fast network (`rawtonic_denoise::FAST_ONNX_MODEL`, CC BY-SA 4.0; in
/// the packs from pack-2026-11-25b), on ONNX Runtime on every platform.
const FAST_ONNX_SHA256: &str = "95e4e3f168d98f030b25f4f0c7d44337cc168d80d63af48227357d6f616914a6";
/// The X-Trans network (`rawtonic_denoise::XTRANS_ONNX_MODEL`, CC BY-SA
/// 4.0; in the packs from pack-2026-11-25d), on ONNX Runtime on every
/// platform.
const XTRANS_ONNX_SHA256: &str = "de33162b2fc6ac8217e3f9a7becf9d6831fed6a269a4614613300f0bd4c32e2d";

pub fn cache_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("ai-denoise-cache"))
}

/// Where `AiState::denoisers` keeps the denoiser of `model`
/// (`AiDenoiseSettings::model_for`): ONNX Runtime (Windows, Linux) has one
/// MatchFilter model for every version; the Fast and the X-Trans network
/// have their own slots.
pub fn slot(model: usize) -> usize {
    if model == FAST_AI_DENOISE_MODEL || model == XTRANS_AI_DENOISE_MODEL {
        model
    } else if cfg!(target_os = "macos") {
        model.min(1)
    } else {
        0
    }
}

/// The denoiser of AI Denoise `model` (`AiDenoiseSettings::model_for`: 0 the
/// first package, 1 the mixed-precision one, then the Fast and the X-Trans
/// network), downloading and loading it on
/// first use. No fallback between them: a version renders with its model or
/// fails, so a saved recipe never changes with the installed models.
pub async fn denoiser(
    app_handle: &tauri::AppHandle,
    model: usize,
) -> Result<Arc<dyn MosaicDenoiser>, CommandError> {
    load_denoiser(app_handle, model, crate::load_cancel::load_cancelled, true).await
}

/// `denoiser`, which an export that is cancelled stops waiting for: `None`
/// then. The load runs in a task of its own: Cancel ends its wait for the
/// initialization lock and its download (`crate::load_cancel`), but never
/// a native initialization already running, which keeps the lock until it
/// ends, so loads stay one at a time (G74/MEMUNL2 review r3).
pub async fn denoiser_unless_cancelled(
    app_handle: &tauri::AppHandle,
    model: usize,
    cancelled: impl Fn() -> bool,
) -> Option<Result<Arc<dyn MosaicDenoiser>, CommandError>> {
    let app_handle = app_handle.clone();
    crate::load_cancel::detached(cancelled, crate::load_cancel::POLL, async move {
        load_denoiser(&app_handle, model, crate::load_cancel::load_cancelled, true).await
    })
    .await
}

async fn load_denoiser(
    app_handle: &tauri::AppHandle,
    model: usize,
    cancelled: fn() -> bool,
    download: bool,
) -> Result<Arc<dyn MosaicDenoiser>, CommandError> {
    let ai_state = app_handle.state::<AiState>();
    let slot = slot(model);
    if let Some(denoiser) = loaded(&ai_state, slot, Instant::now()) {
        return Ok(denoiser);
    }
    let initialised = crate::load_cancel::serialised(
        &ai_state.init_lock,
        cancelled,
        crate::load_cancel::POLL,
        async {
            if let Some(denoiser) = loaded(&ai_state, slot, Instant::now()) {
                return Ok(denoiser);
            }
            initialise(app_handle, &ai_state, slot, download).await
        },
    )
    .await;
    initialised.unwrap_or_else(|| Err("the export was cancelled".to_string().into()))
}

/// Downloads (when `download` is true) and loads the network of `slot`, with
/// `init_lock` held.
async fn initialise(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    slot: usize,
    download: bool,
) -> Result<Arc<dyn MosaicDenoiser>, CommandError> {
    let models = crate::ai_processing::models_dir(app_handle).map_err(|e| e.to_string())?;
    let cache = cache_dir(app_handle)?;
    let denoiser: Arc<dyn MosaicDenoiser> = if slot == FAST_AI_DENOISE_MODEL {
        Arc::new(load_fast(app_handle, &models, cache, download).await?)
    } else if slot == XTRANS_AI_DENOISE_MODEL {
        Arc::new(load_xtrans(app_handle, &models, cache, download).await?)
    } else {
        #[cfg(target_os = "macos")]
        let denoiser: Arc<dyn MosaicDenoiser> = if slot == 0 {
            Arc::new(load(app_handle, &models, cache, download).await?)
        } else {
            Arc::new(load_mixed(app_handle, &models, cache, download).await?)
        };
        #[cfg(not(target_os = "macos"))]
        let denoiser: Arc<dyn MosaicDenoiser> =
            Arc::new(load(app_handle, &models, cache, download).await?);
        denoiser
    };
    let mut usage = lock_recover(&ai_state.denoiser_use);
    lock_recover(&ai_state.denoisers)[slot] = Some(denoiser.clone());
    usage.touch(Instant::now());
    Ok(denoiser)
}

/// The denoiser in `slot`, if one is loaded or one an unload released is
/// still alive (a decode holds it): that one goes back into its slot, so
/// a second caller shares it instead of loading another instance of
/// several GB beside it. Counts as a use.
fn loaded(ai_state: &AiState, slot: usize, now: Instant) -> Option<Arc<dyn MosaicDenoiser>> {
    let mut usage = lock_recover(&ai_state.denoiser_use);
    usage.touch(now);
    let mut denoisers = lock_recover(&ai_state.denoisers);
    if let Some(denoiser) = denoisers[slot].clone() {
        return Some(denoiser);
    }
    let alive = usage.released[slot].take()?.upgrade()?;
    denoisers[slot] = Some(alive.clone());
    Some(alive)
}

/// Loaded denoisers unused this long are dropped (`unload`). A network's
/// working memory stays with its loaded denoiser after it ran. Measured
/// for the Full network on Core ML (macOS, Mac mini M4 Pro, model level,
/// a synthetic 24 MP mosaic; G74/MEMUNL1, notes:
/// benchmark-results/memunl1-2026-11-30): ≈ 7.4 GB while loaded, all but
/// ≈ 0.45 GB given back by the drop, a reload in 0.2 s with the same
/// result bit for bit and no slower first run. Fast and X-Trans (ONNX
/// Runtime) and other platforms were not measured. Holding it longer than
/// the gap between two photos buys nothing there, so this is shorter than
/// the masking models' `ai_lifecycle::IDLE_UNLOAD` (a reload costs those
/// seconds).
pub const IDLE_UNLOAD: Duration = Duration::from_secs(60);

type Slots<T> = [T; rawtonic_engine::image_loader::AI_DENOISE_MODELS];

/// When AI Denoise's denoisers were last used, which slots exports keep
/// (`keep`), and the instances an unload released while a decode still
/// held them.
#[derive(Default)]
pub struct DenoiserUse {
    /// The last load, use or kept export's end; `None` after an unload.
    last_use: Option<Instant>,
    /// Per slot, the exports (and collages) running with it.
    kept: Slots<usize>,
    /// Per slot, the instance an unload took while others held it: found
    /// again by `loaded` until its last holder ends.
    released: Slots<Option<std::sync::Weak<dyn MosaicDenoiser>>>,
}

impl DenoiserUse {
    fn touch(&mut self, now: Instant) {
        self.last_use = Some(now);
    }

    /// Whether the unkept denoisers may go: with `idle` none was loaded
    /// or used for that long (memory pressure passes `None`: at once).
    fn idle_for(&self, now: Instant, idle: Option<Duration>) -> bool {
        idle.is_none_or(|idle| {
            self.last_use
                .is_some_and(|t| now.saturating_duration_since(t) >= idle)
        })
    }
}

/// Keeps the denoisers of its slots while it lives: an export loads them
/// once (`export_processing::prepare_ai_denoise`) and each photo takes its
/// denoiser from `AiState::denoisers`, so they must not go in between.
/// Its end restarts the idle time.
pub struct Keep {
    usage: Arc<std::sync::Mutex<DenoiserUse>>,
    slots: Vec<usize>,
}

impl Drop for Keep {
    fn drop(&mut self) {
        if self.slots.is_empty() {
            return;
        }
        let mut usage = lock_recover(&self.usage);
        for &slot in &self.slots {
            usage.kept[slot] = usage.kept[slot].saturating_sub(1);
        }
        usage.touch(Instant::now());
    }
}

/// Keeps the denoisers of `models` (`slot` of each) until the guard
/// drops; take it before loading them. Other slots stay free to unload.
pub fn keep(ai_state: &AiState, models: impl IntoIterator<Item = usize>) -> Keep {
    let mut slots: Vec<usize> = models.into_iter().map(slot).collect();
    slots.sort_unstable();
    slots.dedup();
    let mut usage = lock_recover(&ai_state.denoiser_use);
    for &slot in &slots {
        usage.kept[slot] += 1;
    }
    if !slots.is_empty() {
        usage.touch(Instant::now());
    }
    Keep {
        usage: Arc::clone(&ai_state.denoiser_use),
        slots,
    }
}

/// Keeps the denoisers of one export photo's `models` while the guard
/// lives (from before its estimate to its last file), so a run holds only
/// the models of photos still in progress, not those of photos already
/// done. Returns the models whose denoiser is no longer loaded (an unload
/// since the run loaded them): the caller loads those again.
pub fn keep_for_photo(
    ai_state: &AiState,
    models: &std::collections::BTreeSet<usize>,
) -> (Keep, Vec<usize>) {
    let kept = keep(ai_state, models.iter().copied());
    let now = Instant::now();
    let missing = models
        .iter()
        .copied()
        .filter(|&model| loaded(ai_state, slot(model), now).is_none())
        .collect();
    (kept, missing)
}

/// Drops the loaded denoisers no export keeps: after `IDLE_UNLOAD` without
/// use (`idle`, the idle check; it leaves them while a decode holds one) or
/// at once (`None`, memory pressure). A decode that holds one finishes with
/// it, and it is freed then; until then a new caller finds it (`loaded`).
/// The next use after that loads it again. Returns how many were dropped.
pub fn unload(ai_state: &AiState, idle: Option<Duration>) -> usize {
    unload_at(ai_state, Instant::now(), idle)
}

fn unload_at(ai_state: &AiState, now: Instant, idle: Option<Duration>) -> usize {
    let taken: Vec<_> = {
        let mut usage = lock_recover(&ai_state.denoiser_use);
        let mut denoisers = lock_recover(&ai_state.denoisers);
        if !denoisers.iter().any(Option::is_some) {
            if usage.kept.iter().all(|&kept| kept == 0) {
                usage.last_use = None;
            }
            return 0;
        }
        // A decode running with one (the slot is not its only owner).
        if idle.is_some()
            && denoisers
                .iter()
                .flatten()
                .any(|denoiser| Arc::strong_count(denoiser) > 1)
        {
            usage.touch(now);
            return 0;
        }
        if !usage.idle_for(now, idle) {
            return 0;
        }
        let mut taken = Vec::new();
        for slot in 0..denoisers.len() {
            if usage.kept[slot] > 0 {
                continue;
            }
            if let Some(denoiser) = denoisers[slot].take() {
                usage.released[slot] =
                    (Arc::strong_count(&denoiser) > 1).then(|| Arc::downgrade(&denoiser));
                taken.push(denoiser);
            }
        }
        if !denoisers.iter().any(Option::is_some) {
            usage.last_use = None;
        }
        taken
    };
    // Freed here, outside the locks.
    let dropped = taken.len();
    drop(taken);
    if dropped > 0 {
        rawtonic_runtime::allocator::release_freed_memory();
    }
    dropped
}

/// Downloads the files of a Core ML package from the pack and puts the
/// package back together in the model folder, each file checked by its
/// SHA-256 (`ai_processing::assemble_package`).
#[cfg(target_os = "macos")]
async fn assemble_package(
    app_handle: &tauri::AppHandle,
    models: &Path,
    package: &Path,
    files: &[(&str, &str, &str)],
    download: bool,
) -> Result<(), String> {
    let ready = crate::ai_processing::assemble_package(
        app_handle,
        models,
        package,
        files,
        download,
        "AI Denoise model",
        None,
    )
    .await
    .map_err(|e| e.to_string())?;
    if !ready {
        return Err(
            "AI Denoise model is not installed locally; open the photo in Develop first"
                .to_string(),
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
async fn load_mixed(
    app_handle: &tauri::AppHandle,
    models: &Path,
    cache: PathBuf,
    download: bool,
) -> Result<rawtonic_denoise::MatchFilter, String> {
    let package = models.join(rawtonic_denoise::CORE_ML_MIXED_PACKAGE);
    assemble_package(app_handle, models, &package, &CORE_ML_MIXED_FILES, download).await?;
    tokio::task::spawn_blocking(move || {
        rawtonic_denoise::MatchFilter::core_ml_mixed(&package, Some(cache))
            .map(|filter| {
                filter
                    .with_cache_use_observer(crate::storage_fs::mark_used)
                    .with_cache_access(|path| Box::new(crate::storage_fs::pin_file(path)))
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(target_os = "macos")]
async fn load(
    app_handle: &tauri::AppHandle,
    models: &Path,
    cache: PathBuf,
    download: bool,
) -> Result<rawtonic_denoise::MatchFilter, String> {
    let package = models.join(rawtonic_denoise::CORE_ML_PACKAGE);
    assemble_package(app_handle, models, &package, &CORE_ML_FILES, download).await?;
    tokio::task::spawn_blocking(move || {
        rawtonic_denoise::MatchFilter::core_ml(&package, Some(cache))
            .map(|filter| {
                filter
                    .with_cache_use_observer(crate::storage_fs::mark_used)
                    .with_cache_access(|path| Box::new(crate::storage_fs::pin_file(path)))
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn ensure_onnx_file(
    app_handle: &tauri::AppHandle,
    models: &Path,
    file: &str,
    sha256: &'static str,
    label: &str,
    download: bool,
) -> Result<(), CommandError> {
    if download {
        crate::ai_processing::download_verified(app_handle, models, file, sha256, label)
            .await
            .map_err(|e| CommandError::from(e.to_string()))?;
    } else {
        let path = models.join(file);
        let ok = tokio::task::spawn_blocking(move || {
            crate::ai_processing::verify_sha256(&path, sha256).unwrap_or(false)
        })
        .await
        .unwrap_or(false);
        if !ok {
            return Err(
                "AI Denoise model is not installed locally; open the photo in Develop first"
                    .to_string()
                    .into(),
            );
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
async fn load(
    app_handle: &tauri::AppHandle,
    models: &Path,
    cache: PathBuf,
    download: bool,
) -> Result<rawtonic_denoise::MatchFilter, CommandError> {
    let file = rawtonic_denoise::ONNX_MODEL;
    ensure_onnx_file(
        app_handle,
        models,
        file,
        ONNX_SHA256,
        "AI Denoise model",
        download,
    )
    .await?;
    // Reserved as the Fast network's load is (`load_fast`, G74/AIMEM10):
    // once the file is there, by the policy alone, held to the end of the
    // load, ONNX Runtime's own start inside the grant (WINMEM1).
    // A GPU not checked yet is checked inside the load, before the first
    // run (GPUCHK1): the load reserves the check's memory too. An unchecked
    // provider reached after a load failure gets a grant at the check itself.
    let cpu_only = rawtonic_onnx::models_run_on_cpu_only();
    let check_first = !cpu_only && {
        let path = models.join(file);
        tokio::task::spawn_blocking(move || {
            rawtonic_onnx::Model::gpu_check_pending(&path, rawtonic_onnx::ModelKind::Denoise)
        })
        .await
        .unwrap_or(false)
    };
    let load_memory = crate::memory_broker::reserve_denoise_load(
        if check_first {
            crate::memory_broker::DenoiseLoad::FullChecked
        } else {
            crate::memory_broker::DenoiseLoad::Full
        },
        cpu_only,
        || crate::load_cancel::load_cancelled().then_some("cancelled"),
    )
    .await;
    let Some(load_memory) = load_memory else {
        return Err(CommandError::from("the export was cancelled".to_string()));
    };
    crate::ai_processing::ensure_runtime()?;
    let model = models.join(file);
    tokio::task::spawn_blocking(move || {
        let load_memory = Arc::new(load_memory);
        let check_memory =
            check_first.then(|| load_memory.clone() as rawtonic_onnx::CheckReservation);
        rawtonic_denoise::MatchFilter::onnx_reserved(&model, Some(cache), check_memory)
            .map(|filter| {
                filter
                    .with_cache_use_observer(crate::storage_fs::mark_used)
                    .with_cache_access(|path| Box::new(crate::storage_fs::pin_file(path)))
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(CommandError::from)
}

/// The Fast network on ONNX Runtime (every platform), downloaded from the
/// pack and checked by its SHA-256 on first use.
async fn load_fast(
    app_handle: &tauri::AppHandle,
    models: &Path,
    cache: PathBuf,
    download: bool,
) -> Result<rawtonic_denoise::MatchFilter, CommandError> {
    let file = rawtonic_denoise::FAST_ONNX_MODEL;
    ensure_onnx_file(
        app_handle,
        models,
        file,
        FAST_ONNX_SHA256,
        "AI Denoise model (Fast)",
        download,
    )
    .await?;
    // The cold load grew the app by 114–624 MB (G74/AIMEM10, from AIMEM9).
    // Reserved once the file is there, so a download holds no grant, and by
    // the policy alone: asking whether a GPU runs it would start ONNX
    // Runtime and the provider first, which the figure includes. Held to the
    // end of the load.
    let _load_memory = crate::memory_broker::reserve_denoise_load(
        crate::memory_broker::DenoiseLoad::Fast,
        rawtonic_onnx::models_run_on_cpu_only(),
        || crate::load_cancel::load_cancelled().then_some("cancelled"),
    )
    .await;
    // No grant because the wait was cancelled: the load does not start
    // (macOS has none to take and goes on).
    if _load_memory.is_none() && !cfg!(target_os = "macos") {
        return Err(CommandError::from("the export was cancelled".to_string()));
    }
    // After the grant: ONNX Runtime's own start is part of the measured load.
    crate::ai_processing::ensure_runtime()?;
    let model = models.join(file);
    tokio::task::spawn_blocking(move || {
        rawtonic_denoise::MatchFilter::fast_onnx(&model, Some(cache))
            .map(|filter| {
                filter
                    .with_cache_use_observer(crate::storage_fs::mark_used)
                    .with_cache_access(|path| Box::new(crate::storage_fs::pin_file(path)))
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(CommandError::from)
}

/// The X-Trans network on ONNX Runtime (every platform), downloaded from
/// the pack and checked by its SHA-256 on first use.
async fn load_xtrans(
    app_handle: &tauri::AppHandle,
    models: &Path,
    cache: PathBuf,
    download: bool,
) -> Result<rawtonic_denoise::XTransNet, CommandError> {
    let file = rawtonic_denoise::XTRANS_ONNX_MODEL;
    ensure_onnx_file(
        app_handle,
        models,
        file,
        XTRANS_ONNX_SHA256,
        "AI Denoise model (X-Trans)",
        download,
    )
    .await?;
    // Reserved as the Fast network's load is (`load_fast`; WINMEM1C: 137 MB
    // on the CPU, 642 MB with CUDA), ONNX Runtime's own start inside it.
    let _load_memory = crate::memory_broker::reserve_denoise_load(
        crate::memory_broker::DenoiseLoad::XTrans,
        rawtonic_onnx::models_run_on_cpu_only(),
        || crate::load_cancel::load_cancelled().then_some("cancelled"),
    )
    .await;
    if _load_memory.is_none() && !cfg!(target_os = "macos") {
        return Err(CommandError::from("the export was cancelled".to_string()));
    }
    crate::ai_processing::ensure_runtime()?;
    let model = models.join(file);
    tokio::task::spawn_blocking(move || {
        rawtonic_denoise::XTransNet::onnx(&model, Some(cache))
            .map(|net| {
                net.with_cache_use_observer(crate::storage_fs::mark_used)
                    .with_cache_access(|path| Box::new(crate::storage_fs::pin_file(path)))
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(CommandError::from)
}

/// The AI Denoise quality (`aiDenoiseQuality`) a photo gets when AI Denoise
/// is first turned on, by the preference (`ai_denoise_default_quality`):
/// "full" or "fast" as chosen; otherwise Fast where MatchFilter would run
/// on the processor (`matchfilter_on_cpu`; its denoising took 664 s of a
/// 24 MP export on a loaded 6-core desktop against 43–51 s with Fast, and a
/// Radeon 680M laptop exports in 19–25 min, about 1.3 min with Fast
/// projected; notes: benchmark-results/dst1-2026-11-25, dst2-2026-11-25),
/// else Full. The choice is stored in the recipe, so every machine exports
/// the photo with the same network.
pub fn default_quality(
    preference: Option<&str>,
    matchfilter_on_cpu: impl FnOnce() -> bool,
) -> &'static str {
    use rawtonic_engine::recipe_versions::{AI_DENOISE_FAST, AI_DENOISE_FULL};
    match preference {
        Some(AI_DENOISE_FAST) => AI_DENOISE_FAST,
        Some(AI_DENOISE_FULL) => AI_DENOISE_FULL,
        _ if matchfilter_on_cpu() => AI_DENOISE_FAST,
        _ => AI_DENOISE_FULL,
    }
}

/// Whether MatchFilter (`models/nlmf.onnx`) runs on the processor in this
/// process: never on macOS (Core ML, on the GPU); elsewhere when every
/// model stays on the CPU (`keep_models_on_cpu`, GPU AI off, a forced CPU)
/// or it would not run on a GPU (`rawtonic_onnx::runs_on_gpu`: no GPU
/// provider offers a device, or MatchFilter's check there rejected it).
fn matchfilter_on_cpu(models: &Path) -> bool {
    on_cpu_of(
        cfg!(target_os = "macos"),
        rawtonic_onnx::models_run_on_cpu_only(),
        || {
            rawtonic_onnx::runs_on_gpu(
                &models.join(rawtonic_denoise::ONNX_MODEL),
                rawtonic_onnx::ModelKind::Denoise,
            )
        },
    )
}

/// `matchfilter_on_cpu` from its parts: models kept on the CPU by policy
/// (`keep_models_on_cpu`, e.g. a Radeon 680M under Windows; GPU AI off; a
/// forced CPU) answer at once, without asking for a GPU or a check that
/// never runs there.
fn on_cpu_of(macos: bool, models_on_cpu: bool, runs_on_gpu: impl FnOnce() -> bool) -> bool {
    if macos {
        return false;
    }
    models_on_cpu || !runs_on_gpu()
}

/// `default_quality` of Automatic on this machine. The editor resolves a
/// chosen preference itself (it holds the choice before it is saved).
#[tauri::command]
pub async fn ai_denoise_default_quality(app_handle: tauri::AppHandle) -> Result<String, String> {
    let models = crate::ai_processing::models_dir(&app_handle).map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        default_quality(None, || matchfilter_on_cpu(&models)).to_string()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Whether AI Denoise at Full quality runs on the processor on this computer
/// (`matchfilter_on_cpu`): told beside the quality choice, since a 24 MP
/// photo then takes minutes (515 s on a 6-core desktop; Fast about a
/// minute). A GPU whose check has not run yet does not count as the
/// processor: the first Full run checks it first (GPUCHK1).
#[tauri::command]
pub async fn ai_denoise_full_on_cpu(app_handle: tauri::AppHandle) -> Result<bool, String> {
    let models = crate::ai_processing::models_dir(&app_handle).map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || matchfilter_on_cpu(&models))
        .await
        .map_err(|e| e.to_string())
}

/// What AI Denoise at Full quality needs while it runs on a photo in
/// Develop, beside the memory free now: told to the photographer only when
/// it is more (`ai_denoise_full_memory`). The run itself is not stopped or
/// changed: the recipe's quality renders on every machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FullDenoiseMemory {
    pub need_mb: u64,
    pub available_mb: u64,
}

/// The note for a Full run that needs `need` bytes with `available` free:
/// None when it fits.
fn full_memory_short(need: u64, available: u64) -> Option<FullDenoiseMemory> {
    (need > available).then_some(FullDenoiseMemory {
        need_mb: need / 1_000_000,
        available_mb: available / 1_000_000,
    })
}

/// The slot of the Full network a recipe of AI Denoise `version` runs
/// (`AiDenoiseSettings::model`: on macOS version 3 and later the
/// mixed-precision package, else the first one; one ONNX model elsewhere).
fn full_slot(version: u8) -> usize {
    let version = rawtonic_engine::recipe_versions::AiDenoiseVersion::of(
        &serde_json::json!({ "aiDenoiseVersion": version }),
    );
    slot(usize::from(version.mixed_precision()))
}

/// The Full memory estimate uses the loaded provider when known and the
/// first-run plan otherwise.
fn full_memory_plan(ai_state: &AiState, version: u8) -> (crate::memory_broker::Network, bool) {
    use crate::memory_broker::{Network, denoiser_ran};
    let denoisers = lock_recover(&ai_state.denoisers);
    match denoisers[full_slot(version)].as_ref() {
        Some(denoiser) if denoiser.uses_cuda() => (Network::FullCuda, false),
        Some(denoiser) => (Network::Full, denoiser_ran(denoiser)),
        None => (Network::Full, false),
    }
}

/// Whether AI Denoise at Full quality would need more memory for the photo
/// at `path` than is free now (WINMEM1: on a 15 GB Windows laptop a 24 MP
/// Full run took the app to 5.9 GiB for 9 minutes without a word): the
/// estimate Develop's decode holds (`memory_broker::hold_ai_denoise_decode`)
/// against the system's available memory. `version` is the recipe's AI
/// Denoise version (the one a new edit gets when it has none), which picks
/// the network on macOS. None when it fits or the photo's size is unknown.
/// The editor shows it beside the quality choice, whichever is chosen, so
/// the photographer can pick Fast before choosing Full starts the run.
#[tauri::command]
pub async fn ai_denoise_full_memory(
    path: String,
    version: u8,
    app_handle: tauri::AppHandle,
) -> Option<FullDenoiseMemory> {
    let (network, warm) = full_memory_plan(&app_handle.state::<AiState>(), version);
    // A virtual copy reads its original's header.
    let (source, _) = crate::file_management::parse_virtual_path(&path);
    let pixels = tokio::task::spawn_blocking(move || crate::memory_broker::photo_pixels(&source))
        .await
        .ok()??;
    let need = crate::memory_broker::ai_denoise_decode_bytes(pixels, network, warm);
    full_memory_short(need, crate::memory_pressure::reading().available)
}

/// Like [`option_for`], but never downloads missing models (PRIVACY.md): used
/// by background scope reference renders so pinning a photo never starts an
/// undisclosed model download. Returns an error when the recipe requires a
/// model that is not installed locally.
pub async fn option_for_installed(
    app_handle: &tauri::AppHandle,
    adjustments: &serde_json::Value,
    source: &Path,
) -> Result<Option<MosaicDenoise>, CommandError> {
    option_for_with(app_handle, adjustments, source, false).await
}

/// Prepare the denoiser for this recipe. With an unknown sensor, the full
/// decode will choose which of the two models it needs.
pub async fn option_for(
    app_handle: &tauri::AppHandle,
    adjustments: &serde_json::Value,
    source: &Path,
) -> Result<Option<MosaicDenoise>, CommandError> {
    option_for_with(app_handle, adjustments, source, true).await
}

async fn option_for_with(
    app_handle: &tauri::AppHandle,
    adjustments: &serde_json::Value,
    source: &Path,
    download: bool,
) -> Result<Option<MosaicDenoise>, CommandError> {
    let Some(ai) = rawtonic_engine::image_loader::ai_denoise_settings(adjustments) else {
        return Ok(None);
    };
    let sensor = if ai.denoises_xtrans() {
        sensor_kind(source).await
    } else {
        SensorKind::Unknown
    };
    let mut models = std::collections::BTreeMap::new();
    let mut error = None;
    for model in ai.models_for_sensor(sensor).into_iter().flatten() {
        let loaded = if download {
            denoiser(app_handle, model).await
        } else {
            load_denoiser(app_handle, model, crate::load_cancel::load_cancelled, false).await
        };
        match loaded {
            Ok(denoiser) => {
                models.insert(model, denoiser);
            }
            Err(e) => {
                error.get_or_insert(e);
            }
        }
    }
    match ai.mosaic_denoise_for(sensor, |model| models.remove(&model)) {
        Some(denoise) => Ok(Some(denoise)),
        None => Err(error.unwrap_or_else(|| "AI Denoise model is not available".into())),
    }
}

/// Probe the sensor of a photo, including virtual copies of it, for
/// Develop's controls. A readable file is read, and its session or catalog
/// remembers the answer (in the background, so the answer does not wait for
/// the write); an offline file is not read, and the kind remembered for it
/// answers (Unknown without one). Renders and exports never use the
/// remembered kind (`sensor_kind`).
#[tauri::command]
pub async fn raw_sensor_kind(path: String) -> SensorKind {
    let (source, _) = crate::file_management::parse_virtual_path(&path);
    tokio::task::spawn_blocking(move || {
        let probe = rawtonic_rawdecode::raw_processing::sensor_kind_at;
        let library = crate::session_bridge::library_dir_for(&source);
        if !crate::preview_proxy::source_available(&source) {
            return library.map_or(SensorKind::Unknown, |library| {
                remembered_sensor_kind(&library, &source)
            });
        }
        // A photograph no library manages is read once, with nothing to
        // remember (no fingerprint reads).
        let Some(library) = library.filter(|library| registered(library, &source)) else {
            return probe(&source);
        };
        let (kind, read) = read_sensor_kind(&source, probe);
        if let Some(read) = read {
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(e) = remember_sensor_kind(&library, &source, kind, &read) {
                    log::warn!("Sensor of {}: not remembered: {e}", source.display());
                }
            });
        }
        kind
    })
    .await
    .unwrap_or(SensorKind::Unknown)
}

/// Whether the library at `library` has a photograph at `source`.
fn registered(library: &Path, source: &Path) -> bool {
    rawtonic_catalog::Library::open(library)
        .ok()
        .is_some_and(|lib| matches!(lib.asset_at(source), Ok(Some(_))))
}

/// A sensor read to remember: the fingerprint of the file it read, and its
/// place among the reads of that file (a later read wins, whichever of
/// their background writes runs first).
struct SensorRead {
    fingerprint: String,
    ticket: u64,
}

/// The newest sensor read of each file read this run (one number per file).
static NEWEST_SENSOR_READS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, u64>>,
> = std::sync::LazyLock::new(Default::default);

/// `probe`'s answer for the file at `source`, with what is needed to
/// remember it when the file was the same before and after the read (else
/// the answer is not remembered).
fn read_sensor_kind(
    source: &Path,
    probe: impl FnOnce(&Path) -> SensorKind,
) -> (SensorKind, Option<SensorRead>) {
    static TICKETS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ticket = TICKETS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    lock_recover(&NEWEST_SENSOR_READS).insert(source.to_path_buf(), ticket);
    let before = rawtonic_catalog::fingerprint(source).ok();
    let kind = probe(source);
    let read = before
        .filter(|before| rawtonic_catalog::fingerprint(source).ok().as_ref() == Some(before))
        .map(|fingerprint| SensorRead {
            fingerprint,
            ticket,
        });
    (kind, read)
}

/// Records what a read of the photograph at `source` gave, from the file
/// `read` names, in the library at `library`: a Bayer or X-Trans answer
/// replaces the recorded one; an Unknown answer keeps a kind read from the
/// same file (the read failed this time) and forgets one of another file.
/// Writes nothing when nothing changes (a photo opened again) or when a
/// later read of the file was made meanwhile (its own write decides).
/// Runs in the background, after the answer went to Develop.
fn remember_sensor_kind(
    library: &Path,
    source: &Path,
    kind: SensorKind,
    read: &SensorRead,
) -> Result<(), String> {
    let fingerprint = read.fingerprint.as_str();
    let verified = match kind {
        SensorKind::Bayer => Some(StoredSensorKind::Bayer),
        SensorKind::XTrans => Some(StoredSensorKind::XTrans),
        SensorKind::Unknown => None,
    };
    let unchanged = |lib: &rawtonic_catalog::Library| -> Result<Option<String>, String> {
        let Some(asset) = lib.asset_at(source).map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let recorded = lib.sensor_read(&asset.id).map_err(|e| e.to_string())?;
        let same_file = recorded
            .as_ref()
            .is_some_and(|(_, read)| read == fingerprint);
        let done = match verified {
            Some(kind) => same_file && recorded.is_some_and(|(stored, _)| stored == kind),
            None => recorded.is_none() || same_file,
        };
        Ok((!done).then_some(asset.id))
    };
    // Whether no later read of the file was made meanwhile.
    let newest = || lock_recover(&NEWEST_SENSOR_READS).get(source) == Some(&read.ticket);
    // The whole decision under the write lock, so no later read can pass
    // between this read's check and its write (the photo's answer never
    // waits for this).
    crate::session_bridge::with_library_blocking(library, |lib| {
        if !newest() {
            return Ok(());
        }
        let Some(id) = unchanged(lib)? else {
            return Ok(());
        };
        match verified {
            Some(kind) => lib.record_sensor_kind(&id, kind, fingerprint).map(drop),
            None => lib.forget_sensor_kind(&id),
        }
        .map_err(|e| e.to_string())
    })
}

/// The kind the library at `library` remembered for the photograph at
/// `source`, as the frontend reads it (Unknown without one).
fn remembered_sensor_kind(library: &Path, source: &Path) -> SensorKind {
    let stored = rawtonic_catalog::Library::open(library)
        .ok()
        .and_then(|lib| lib.sensor_kind(&lib.asset_at(source).ok()??.id).ok()?);
    match stored {
        Some(StoredSensorKind::Bayer) => SensorKind::Bayer,
        Some(StoredSensorKind::XTrans) => SensorKind::XTrans,
        None => SensorKind::Unknown,
    }
}

/// Run the sensor read off the async workers.
pub async fn sensor_kind(source: &Path) -> SensorKind {
    let source = source.to_path_buf();
    tokio::task::spawn_blocking(move || rawtonic_rawdecode::raw_processing::sensor_kind_at(&source))
        .await
        .unwrap_or(SensorKind::Unknown)
}

#[cfg(test)]
mod tests {
    use super::{
        FullDenoiseMemory, IDLE_UNLOAD, full_memory_short, keep, keep_for_photo, loaded, unload_at,
    };
    use crate::state::ai::AiState;
    use crate::state::lock::lock_recover;
    use rawtonic_engine::image_loader::{
        FAST_AI_DENOISE_MODEL as FAST, XTRANS_AI_DENOISE_MODEL as XTRANS,
    };
    use rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    struct Network;
    impl MosaicDenoiser for Network {
        fn result_identity(&self) -> String {
            "network".into()
        }

        fn denoise(&self, m: &[f32], _: usize, _: usize, _: [u8; 4]) -> anyhow::Result<Vec<f32>> {
            Ok(m.to_vec())
        }
    }

    /// Puts a fresh denoiser into `model`'s slot, as a load does.
    fn load(ai: &AiState, model: usize) {
        let network: Arc<dyn MosaicDenoiser> = Arc::new(Network);
        lock_recover(&ai.denoisers)[super::slot(model)] = Some(network);
        lock_recover(&ai.denoiser_use).touch(Instant::now());
    }

    fn count(ai: &AiState) -> usize {
        lock_recover(&ai.denoisers).iter().flatten().count()
    }

    fn later(by: Duration) -> Instant {
        Instant::now() + by
    }

    /// Loaded denoisers go after `IDLE_UNLOAD` unused or at once on memory
    /// pressure, never while an export keeps them; the idle check leaves
    /// them while a decode holds one (G74/MEMUNL1).
    #[test]
    fn denoisers_go_when_idle_or_short_of_memory_but_not_under_an_export() {
        let ai = AiState::default();
        let idle = Some(IDLE_UNLOAD);
        // Nothing loaded: nothing to do.
        assert_eq!(unload_at(&ai, later(IDLE_UNLOAD), idle), 0);
        load(&ai, FAST);
        load(&ai, XTRANS);
        // Used just now: stays.
        assert_eq!(unload_at(&ai, Instant::now(), idle), 0);
        // Unused for the idle time: both go.
        assert_eq!(unload_at(&ai, later(IDLE_UNLOAD), idle), 2);
        assert_eq!(count(&ai), 0);

        // An export keeps its denoiser, past the idle time and on memory
        // pressure.
        let kept = keep(&ai, [FAST]);
        load(&ai, FAST);
        assert_eq!(unload_at(&ai, later(IDLE_UNLOAD * 3), idle), 0);
        assert_eq!(unload_at(&ai, Instant::now(), None), 0);
        assert_eq!(count(&ai), 1);
        // Its end restarts the idle time.
        drop(kept);
        assert_eq!(unload_at(&ai, later(IDLE_UNLOAD / 2), idle), 0);
        assert_eq!(unload_at(&ai, later(IDLE_UNLOAD * 2), idle), 1);

        // A decode holding one: the idle check leaves it and restarts the
        // idle time; memory pressure drops the app's reference (the decode
        // finishes with it and frees it).
        load(&ai, FAST);
        let decoding = lock_recover(&ai.denoisers)[super::slot(FAST)]
            .clone()
            .unwrap();
        assert_eq!(unload_at(&ai, later(IDLE_UNLOAD * 2), idle), 0);
        assert_eq!(count(&ai), 1);
        assert_eq!(unload_at(&ai, Instant::now(), None), 1);
        assert_eq!(count(&ai), 0);
        assert_eq!(Arc::strong_count(&decoding), 1);
    }

    /// An export keeps only the denoisers it uses: one without AI Denoise
    /// keeps none, and the others go as usual (review r1).
    #[test]
    fn an_export_keeps_only_the_denoisers_it_uses() {
        let ai = AiState::default();
        load(&ai, FAST);
        load(&ai, XTRANS);
        let without = keep(&ai, []);
        assert_eq!(unload_at(&ai, Instant::now(), None), 2);
        drop(without);

        load(&ai, FAST);
        load(&ai, XTRANS);
        let with_fast = keep(&ai, [FAST, FAST]);
        assert_eq!(unload_at(&ai, Instant::now(), None), 1);
        assert!(lock_recover(&ai.denoisers)[super::slot(FAST)].is_some());
        assert!(lock_recover(&ai.denoisers)[super::slot(XTRANS)].is_none());
        // Kept twice over by one export: one release frees it.
        drop(with_fast);
        assert_eq!(unload_at(&ai, Instant::now(), None), 1);
    }

    /// Memory pressure while a decode holds a denoiser: the next caller
    /// gets that same instance, not a second one beside it; once the last
    /// holder is gone, it is loaded afresh (review r1).
    #[test]
    fn a_released_denoiser_in_use_is_shared_until_its_decode_ends() {
        let ai = AiState::default();
        load(&ai, FAST);
        let decoding = lock_recover(&ai.denoisers)[super::slot(FAST)]
            .clone()
            .unwrap();
        assert_eq!(unload_at(&ai, Instant::now(), None), 1);
        assert_eq!(count(&ai), 0);
        // A second decode finds the living instance, back in its slot.
        let second = loaded(&ai, super::slot(FAST), Instant::now()).unwrap();
        assert!(Arc::ptr_eq(&second, &decoding));
        assert_eq!(count(&ai), 1);
        drop(second);
        // Released again; once its decode ends nothing is left to find.
        assert_eq!(unload_at(&ai, Instant::now(), None), 1);
        drop(decoding);
        assert!(loaded(&ai, super::slot(FAST), Instant::now()).is_none());
        assert_eq!(count(&ai), 0);
    }

    /// An export run keeps only the models of the photos it still
    /// exports: once the photos that used a model are done, it may go while
    /// later photos without it run, and a later photo that needs it again
    /// is told to load it (review r2).
    #[test]
    fn an_export_run_keeps_only_the_models_of_photos_in_progress() {
        let ai = AiState::default();
        load(&ai, FAST);
        let (photo_a, missing) = keep_for_photo(&ai, &[FAST].into());
        assert!(missing.is_empty());
        let (photo_b, missing) = keep_for_photo(&ai, &Default::default());
        assert!(missing.is_empty());
        // While photo A runs its model stays.
        assert_eq!(unload_at(&ai, Instant::now(), None), 0);
        drop(photo_a);
        // Photo A is done; photo B (no AI Denoise) does not keep it.
        assert_eq!(unload_at(&ai, Instant::now(), None), 1);
        drop(photo_b);
        // Photo C needs it again: it is to be loaded, and kept once loaded.
        let (photo_c, missing) = keep_for_photo(&ai, &[FAST].into());
        assert_eq!(missing, [FAST]);
        load(&ai, FAST);
        assert_eq!(unload_at(&ai, Instant::now(), None), 0);
        drop(photo_c);
    }

    #[test]
    fn a_verified_read_is_remembered_for_the_photo_offline_and_a_failed_one_is_not() {
        use super::{SensorKind, read_sensor_kind, remember_sensor_kind, remembered_sensor_kind};
        use rawtonic_catalog::{Library, Mode};
        let d = tempfile::tempdir().unwrap();
        let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
        let capture = lib.directory.join("Capture");
        std::fs::create_dir_all(&capture).unwrap();
        let (xtrans, bayer, unread, replaced) = (
            capture.join("A.RAF"),
            capture.join("B.NEF"),
            capture.join("C.RAF"),
            capture.join("D.DNG"),
        );
        for path in [&xtrans, &bayer, &unread, &replaced] {
            std::fs::write(path, path.to_string_lossy().as_bytes()).unwrap();
            lib.add_asset(path).unwrap();
        }
        let directory = lib.directory.clone();
        drop(lib);
        let read = |path: &std::path::Path, answer: SensorKind| {
            let (kind, read) = read_sensor_kind(path, |_| answer);
            assert_eq!(kind, answer);
            remember_sensor_kind(&directory, path, kind, &read.unwrap()).unwrap();
        };
        read(&xtrans, SensorKind::XTrans);
        read(&bayer, SensorKind::Bayer);
        read(&unread, SensorKind::Unknown);
        read(&replaced, SensorKind::XTrans);
        // A failed read of the same file keeps what was read before.
        read(&xtrans, SensorKind::Unknown);
        // The file replaced in place (the library has not registered it):
        // its own read counts, and one that cannot tell forgets the old kind.
        std::fs::write(&bayer, b"edited elsewhere, now X-Trans").unwrap();
        read(&bayer, SensorKind::XTrans);
        std::fs::write(&replaced, b"replaced by an unreadable file").unwrap();
        read(&replaced, SensorKind::Unknown);
        // A read during which the file changed is not remembered.
        let (_, changed) = read_sensor_kind(&unread, |path| {
            std::fs::write(path, b"replaced while it was read").unwrap();
            SensorKind::Bayer
        });
        assert!(changed.is_none());
        // Two reads across a replacement: the later one wins although the
        // earlier one's write runs last.
        let (first, earlier) = read_sensor_kind(&xtrans, |_| SensorKind::XTrans);
        std::fs::write(&xtrans, b"now a Bayer file").unwrap();
        let (second, later) = read_sensor_kind(&xtrans, |_| SensorKind::Bayer);
        remember_sensor_kind(&directory, &xtrans, second, &later.unwrap()).unwrap();
        remember_sensor_kind(&directory, &xtrans, first, &earlier.unwrap()).unwrap();
        assert_eq!(
            remembered_sensor_kind(&directory, &xtrans),
            SensorKind::Bayer
        );
        std::fs::write(&xtrans, b"back to X-Trans").unwrap();
        read(&xtrans, SensorKind::XTrans);
        // Offline: the files are gone, the library answers.
        for path in [&xtrans, &bayer, &unread, &replaced] {
            std::fs::remove_file(path).unwrap();
        }
        let offline = |path: &std::path::Path| remembered_sensor_kind(&directory, path);
        assert_eq!(offline(&xtrans), SensorKind::XTrans);
        assert_eq!(offline(&bayer), SensorKind::XTrans);
        assert_eq!(offline(&unread), SensorKind::Unknown);
        assert_eq!(offline(&replaced), SensorKind::Unknown);
        assert_eq!(
            offline(&capture.join("unregistered.RAF")),
            SensorKind::Unknown
        );
        // The answer reaches the frontend in its contract's shape.
        let wire: Vec<String> =
            serde_json::from_str(include_str!("../../src/contracts/rawSensorKind.json")).unwrap();
        assert_eq!(serde_json::to_value(offline(&xtrans)).unwrap(), wire[1]);
    }

    #[test]
    fn raw_sensor_kind_matches_the_frontend_contract() {
        use super::SensorKind;
        let wire: [serde_json::Value; 3] =
            serde_json::from_str(include_str!("../../src/contracts/rawSensorKind.json")).unwrap();
        let kinds = [SensorKind::Bayer, SensorKind::XTrans, SensorKind::Unknown];
        for (value, kind) in wire.into_iter().zip(kinds) {
            assert_eq!(
                serde_json::from_value::<SensorKind>(value.clone()).unwrap(),
                kind
            );
            assert_eq!(serde_json::to_value(kind).unwrap(), value);
        }
    }

    #[test]
    fn new_edits_get_fast_where_matchfilter_runs_on_the_cpu_unless_chosen() {
        use super::default_quality;
        assert_eq!(default_quality(None, || true), "fast");
        assert_eq!(default_quality(None, || false), "full");
        assert_eq!(default_quality(Some("auto"), || true), "fast");
        // A chosen quality wins and never asks for the machine.
        let unasked = || panic!("the machine is not asked");
        assert_eq!(default_quality(Some("full"), unasked), "full");
        assert_eq!(default_quality(Some("fast"), unasked), "fast");
    }

    #[test]
    fn models_kept_on_the_cpu_resolve_automatic_to_fast_at_once() {
        use super::{default_quality, on_cpu_of};
        let unasked = || -> bool { panic!("no GPU and no check is asked for") };
        // keep_models_on_cpu (Radeon 680M under Windows), GPU AI off, forced CPU.
        assert!(on_cpu_of(false, true, unasked));
        assert_eq!(
            default_quality(None, || on_cpu_of(false, true, unasked)),
            "fast"
        );
        // A usable GPU, verdict unknown or passed: Full; no GPU or a rejected check: Fast.
        assert_eq!(
            default_quality(None, || on_cpu_of(false, false, || true)),
            "full"
        );
        assert_eq!(
            default_quality(None, || on_cpu_of(false, false, || false)),
            "fast"
        );
        // macOS runs MatchFilter on Core ML.
        assert_eq!(
            default_quality(None, || on_cpu_of(true, true, unasked)),
            "full"
        );
    }

    /// WINMEM1: a Full run is told only when its estimate is more than the
    /// memory free, in decimal MB; one that fits says nothing.
    #[test]
    fn a_full_run_is_told_only_when_it_needs_more_than_is_free() {
        let gb = 1_000_000_000;
        assert_eq!(full_memory_short(4 * gb, 9 * gb), None);
        assert_eq!(full_memory_short(4 * gb, 4 * gb), None);
        assert_eq!(
            full_memory_short(8 * gb + 480_000_000, 5 * gb + 590_000_000),
            Some(FullDenoiseMemory {
                need_mb: 8_480,
                available_mb: 5_590
            })
        );
    }

    /// WINMEM1 review r1: the memory note checks the Full network the
    /// recipe's version runs, not any Full network loaded (macOS keeps two).
    #[test]
    fn the_memory_note_checks_the_full_network_of_the_recipe_version() {
        let mixed = usize::from(cfg!(target_os = "macos"));
        assert_eq!(super::full_slot(1), 0);
        assert_eq!(super::full_slot(2), 0);
        assert_eq!(super::full_slot(3), mixed);
        assert_eq!(super::full_slot(6), mixed);
    }

    #[test]
    fn every_model_has_a_slot_and_onnx_shares_one() {
        assert_eq!(super::slot(0), 0);
        let mixed = super::slot(1);
        assert_eq!(mixed, if cfg!(target_os = "macos") { 1 } else { 0 });
        assert!(super::slot(7) < 2);
        let fast = rawtonic_engine::image_loader::FAST_AI_DENOISE_MODEL;
        assert_eq!(super::slot(fast), fast, "the Fast network has its own slot");
        assert!(fast < rawtonic_engine::image_loader::AI_DENOISE_MODELS);
        let xtrans = rawtonic_engine::image_loader::XTRANS_AI_DENOISE_MODEL;
        assert_eq!(super::slot(xtrans), xtrans, "so has the X-Trans network");
        assert!(xtrans < rawtonic_engine::image_loader::AI_DENOISE_MODELS);
    }
}
