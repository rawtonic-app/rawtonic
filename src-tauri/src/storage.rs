// SPDX-License-Identifier: AGPL-3.0-or-later
//! Preferences storage inventory and maintenance of explicit app-owned roots.
use crate::state::develop::{DevelopSession, Scope};
use crate::{app_state::AppState, storage_fs};
use rawtonic_fs::Canonical;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tauri::Manager;

static MAINTENANCE: Mutex<()> = Mutex::new(());
static SCANS: LazyLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = LazyLock::new(Default::default);
static SIZES: LazyLock<Mutex<HashMap<PathBuf, (Instant, storage_fs::Usage)>>> =
    LazyLock::new(Default::default);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    Thumbnails,
    Previews,
    Decoded,
    AiResults,
    Models,
    CompiledModels,
    Logs,
    Session,
    Exif,
    SystemModels,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    category: Category,
    bytes: Option<u64>,
    files: u64,
    path: Option<String>,
    incomplete: bool,
    clearable: bool,
    pending_removal: bool,
    error: bool,
}

struct OwnedDirectory {
    root: PathBuf,
    directory: PathBuf,
}

fn app_owned(app: &tauri::AppHandle, category: Category) -> Result<Option<OwnedDirectory>, String> {
    let paths = app.path();
    let cache = paths.app_cache_dir().map_err(|e| e.to_string())?;
    let data = paths.app_data_dir().map_err(|e| e.to_string())?;
    let (root, directory) = match category {
        Category::Thumbnails => (cache.clone(), cache.join("thumbnails")),
        Category::Previews => (cache.clone(), cache.join("previews")),
        Category::AiResults => (data.clone(), data.join("ai-denoise-cache")),
        Category::Models => (data.clone(), data.join("models")),
        Category::CompiledModels => (cache.clone(), cache.join("ai-first-runs")),
        Category::Exif => (cache.clone(), cache.join("exif")),
        Category::Logs => {
            let directory = paths.app_log_dir().map_err(|e| e.to_string())?;
            let root = directory.parent().ok_or("No app log parent")?.to_path_buf();
            (root, directory)
        }
        Category::Session => {
            let Some(root) = crate::session_bridge::active_library_directory() else {
                return Ok(None);
            };
            (root.clone(), root.join(".cache"))
        }
        Category::SystemModels => {
            #[cfg(target_os = "macos")]
            {
                // Core ML owns this tree; it is inventory-only.
                (cache.clone(), cache.join("com.apple.e5rt.e5bundlecache"))
            }
            #[cfg(not(target_os = "macos"))]
            {
                return Ok(None);
            }
        }
        Category::Decoded => return Ok(None),
    };
    Ok(Some(OwnedDirectory { root, directory }))
}

/// Where CPU sessions keep the models' optimized graphs (rawtonic-onnx
/// `Settings::optimized_graphs`): a subfolder of the compiled-model
/// category, so Storage counts and clears it with that category.
const OPTIMIZED_GRAPHS: &str = "onnx-graphs";

pub(crate) fn optimized_graphs_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    let owned = app_owned(app, Category::CompiledModels).ok()??;
    Some(owned.directory.join(OPTIMIZED_GRAPHS))
}

/// The open library's tiles (`file_management::tile_folders`): part of the
/// Thumbnails category wherever the library is.
fn library_thumbnails() -> Option<OwnedDirectory> {
    let root = crate::session_bridge::active_library_directory()?;
    let directory = crate::file_management::tile_folders::of_library(&root);
    // Not through a link (`TileFolders::new` keeps no tiles there).
    storage_fs::owned_directory(&root, &directory).ok()?;
    Some(OwnedDirectory { root, directory })
}

fn pinned(path: &Path) -> bool {
    // Atomic writers' staging names and entries just handed to the webview or
    // read by a worker remain protected. A later maintenance pass retries.
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        || std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|used| used.elapsed().ok())
            .is_none_or(|age| age < Duration::from_secs(60))
}

fn touch_thumbnails_at(root: &Path, keys: &[String]) -> std::io::Result<()> {
    if keys.len() > 500
        || keys
            .iter()
            .any(|key| key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid thumbnail cache keys",
        ));
    }
    let directory = root.join("thumbnails");
    if !directory.exists() {
        return Ok(());
    }
    let directory = storage_fs::owned_directory(root, &directory)?;
    for key in keys {
        for size in ["small", "medium"] {
            let path = directory.join(format!("{}_{}.jpg", key.to_ascii_lowercase(), size));
            let _pin = storage_fs::pin_file(&path);
            storage_fs::mark_used(&path);
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn storage_touch_thumbnails(
    app: tauri::AppHandle,
    keys: Vec<String>,
) -> Result<(), String> {
    let root = app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        // A library on the app's volume shows its own tiles; one elsewhere
        // is shown from the app's folder.
        if let Some(library) = library_thumbnails()
            && crate::file_management::tile_folders::beside_app_cache(
                &library.root,
                &root.join("thumbnails"),
            )
            && let Err(error) = touch_thumbnails_at(&library.root.join(".cache"), &keys)
        {
            log::debug!("Library thumbnails not marked used: {error}");
        }
        touch_thumbnails_at(&root, &keys).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn storage_cancel_scan(request_id: String) {
    if let Some(cancel) = SCANS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&request_id)
    {
        cancel.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub async fn storage_usage(
    app: tauri::AppHandle,
    request_id: String,
) -> Result<Vec<Entry>, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut scans = SCANS.lock().unwrap_or_else(|e| e.into_inner());
        if scans.len() >= 8 || scans.contains_key(&request_id) {
            return Err("Storage scan already running".into());
        }
        scans.insert(request_id.clone(), cancel.clone());
    }
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut entries = Vec::new();
        for category in [
            Category::Thumbnails,
            Category::Previews,
            Category::Decoded,
            Category::AiResults,
            Category::Models,
            Category::CompiledModels,
            Category::Logs,
            Category::Exif,
            Category::Session,
            Category::SystemModels,
        ] {
            if cancel.load(Ordering::Relaxed) {
                return Err("Storage scan cancelled".into());
            }
            if category == Category::Decoded {
                let bytes = crate::state::lock::lock_recover(
                    &app.state::<DevelopSession>().decoded_image_cache,
                )
                .retained_bytes() as u64;
                entries.push(Entry {
                    category,
                    bytes: Some(bytes),
                    files: 0,
                    path: None,
                    incomplete: false,
                    clearable: true,
                    pending_removal: false,
                    error: false,
                });
                continue;
            }
            let Some(owned) = app_owned(&app, category)? else {
                continue;
            };
            let cached = SIZES
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&owned.directory)
                .filter(|(when, _)| when.elapsed() < Duration::from_secs(5))
                .cloned();
            let mut measured = if let Some((_, usage)) = cached {
                Ok(usage)
            } else {
                let result = if owned.directory.exists() {
                    storage_fs::owned_directory(&owned.root, &owned.directory)
                        .and_then(|dir| storage_fs::usage(&dir, &cancel, Duration::from_secs(2)))
                } else {
                    Ok(storage_fs::Usage::default())
                };
                if let Ok(ref usage) = result {
                    let mut sizes = SIZES.lock().unwrap_or_else(|e| e.into_inner());
                    if sizes.len() >= 32 {
                        sizes.clear();
                    }
                    sizes.insert(owned.directory.clone(), (Instant::now(), usage.clone()));
                }
                result
            };
            // The open library's tiles count as thumbnails, not a second
            // time as its cache.
            if let Ok(usage) = &mut measured
                && matches!(category, Category::Thumbnails | Category::Session)
                && let Some(library) = library_thumbnails()
                && let Ok(tiles) = storage_fs::owned_directory(&library.root, &library.directory)
                    .and_then(|dir| storage_fs::usage(&dir, &cancel, Duration::from_secs(2)))
            {
                if category == Category::Thumbnails {
                    usage.bytes = usage.bytes.saturating_add(tiles.bytes);
                    usage.files = usage.files.saturating_add(tiles.files);
                    usage.incomplete |= tiles.incomplete;
                } else {
                    usage.bytes = usage.bytes.saturating_sub(tiles.bytes);
                    usage.files = usage.files.saturating_sub(tiles.files);
                }
            }
            let error = measured.is_err();
            let usage = measured.unwrap_or_default();
            entries.push(Entry {
                category,
                bytes: (!error).then_some(usage.bytes),
                files: usage.files,
                path: Some(owned.directory.to_string_lossy().into_owned()),
                incomplete: usage.incomplete,
                clearable: category != Category::SystemModels && !error && cfg!(any(unix, windows)),
                pending_removal: category == Category::Models && removal_marker(&app)?.is_file(),
                error,
            });
        }
        Ok(entries)
    })
    .await
    .map_err(|e| e.to_string());
    SCANS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&request_id);
    result?
}

/// Pending model removal is processed before any model can be loaded on the
/// next launch. This also keeps mmap/OS model readers safe on every platform.
fn removal_marker(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("remove-models-on-start"))
}

fn schedule_model_removal(marker: &Path, confirmed: bool) -> Result<(), String> {
    if !confirmed {
        return Err("Model removal requires confirmation".into());
    }
    std::fs::create_dir_all(marker.parent().ok_or("No cache root")?).map_err(|e| e.to_string())?;
    rawtonic_fs::atomic_write(marker, b"remove at next startup").map_err(|e| e.to_string())
}

fn remove_pending_models(marker: &Path, owned: &OwnedDirectory) -> Result<(), String> {
    if !marker.is_file() {
        return Ok(());
    }
    if owned.directory.exists() {
        storage_fs::clear_tree(&owned.root, &owned.directory, &|path| {
            [
                rawtonic_onnx::Provider::Cuda,
                rawtonic_onnx::Provider::WebGpu,
            ]
            .iter()
            .filter_map(|provider| provider.library_file())
            .any(|name| path.file_name().is_some_and(|file| file == name))
        })
        .map_err(|e| e.to_string())?;
    }
    std::fs::remove_file(marker).map_err(|e| e.to_string())
}

pub(crate) fn remove_models_on_start(app: &tauri::AppHandle) -> Result<(), String> {
    let marker = removal_marker(app)?;
    let owned = app_owned(app, Category::Models)?.ok_or("No models directory")?;
    remove_pending_models(&marker, &owned)
}

fn clear_owned_cache(
    owned: &OwnedDirectory,
    category: Category,
    full_only: bool,
) -> std::io::Result<()> {
    let directory = if full_only && category == Category::Session {
        owned.directory.join("previews")
    } else {
        owned.directory.clone()
    };
    if !directory.exists() {
        return Ok(());
    }
    let tiles = storage_fs::owned_directory(&owned.root, &owned.directory)?.join("thumbnails");
    storage_fs::clear_tree(&owned.root, &directory, &|path| {
        (category == Category::Logs && path.file_name().is_some_and(|name| name == "app.log"))
            || (full_only
                && !path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().ends_with(".full.rtpx")))
            // The library's tiles are cleared with the Thumbnails category.
            || (category == Category::Session
                && path.parent() == Some(tiles.as_path()))
            || pinned(path)
    })
}

#[tauri::command]
pub async fn storage_clear(
    app: tauri::AppHandle,
    category: Category,
    confirmed: bool,
    session_directory: Option<String>,
    full_only: Option<bool>,
) -> Result<(), String> {
    let full_only = full_only.unwrap_or(false);
    if full_only && !matches!(category, Category::Previews | Category::Session) {
        return Err("This category has no 1:1 previews".into());
    }
    if matches!(category, Category::Previews | Category::Session) && !confirmed {
        return Err("Preview clearing requires confirmation".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = MAINTENANCE.lock().unwrap_or_else(|e| e.into_inner());
        if category == Category::Decoded {
            app.state::<DevelopSession>()
                .invalidate(Scope::DecodedCache);
            return Ok(());
        }
        if category == Category::SystemModels {
            return Err("System-managed cache is read-only".into());
        }
        if category == Category::Models {
            return schedule_model_removal(&removal_marker(&app)?, confirmed);
        }
        let owned = app_owned(&app, category)?.ok_or("No owned cache directory")?;
        if category == Category::Session {
            let expected = session_directory
                .as_deref()
                .ok_or("No expected library directory")?;
            let current = &owned.root;
            if Path::new(expected).canonical().map_err(|e| e.to_string())?
                != current.canonical().map_err(|e| e.to_string())?
            {
                return Err("The open library changed; refresh Storage before clearing".into());
            }
        }
        clear_owned_cache(&owned, category, full_only).map_err(|error| error.to_string())?;
        if category == Category::Thumbnails
            && let Some(library) = library_thumbnails()
        {
            clear_owned_cache(&library, category, false).map_err(|error| error.to_string())?;
        }
        SIZES.lock().unwrap_or_else(|e| e.into_inner()).clear();
        if !full_only && matches!(category, Category::Previews | Category::Session) {
            *app.state::<AppState>()
                .source
                .proxy_memory
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Default::default();
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn eligible_for_limit(path: &Path, category: Category, extension: &str) -> bool {
    path.extension().is_some_and(|ext| {
        ext == extension || (category == Category::Thumbnails && ext == "latest")
    })
}

pub(crate) fn apply_limits(app: &tauri::AppHandle) -> Result<(), String> {
    let settings = crate::state::settings::try_current(app)?;
    let _guard = MAINTENANCE.lock().unwrap_or_else(|e| e.into_inner());
    for (category, gb, extension) in [
        (
            Category::Thumbnails,
            settings.thumbnail_cache_limit_gb.unwrap_or(2),
            "jpg",
        ),
        (
            Category::AiResults,
            settings.ai_cache_limit_gb.unwrap_or(5),
            "f16",
        ),
    ] {
        if gb == 0 {
            continue;
        }
        let Some(owned) = app_owned(app, category)? else {
            continue;
        };
        if !owned.directory.exists() {
            continue;
        }
        storage_fs::evict(
            &owned.root,
            &owned.directory,
            u64::from(gb) * 1_000_000_000,
            |p| eligible_for_limit(p, category, extension),
            pinned,
        )
        .map_err(|e| e.to_string())?;
    }
    limit_library_thumbnails(settings.thumbnail_cache_limit_gb.unwrap_or(2));
    // The optimized graphs (about 1 GB for the Subject model) are rebuilt
    // on the next use: kept within the AI cache limit as an allowance of
    // their own (Storage says so), least recently used first. Not one
    // shared budget: denoised results filling it would evict the graphs,
    // and each model's next session would save its graph again for
    // nothing. Removing one file of an entry makes the next use rebuild it.
    let ai_gb = settings.ai_cache_limit_gb.unwrap_or(5);
    if ai_gb > 0
        && let Some(owned) = app_owned(app, Category::CompiledModels)?
    {
        let directory = owned.directory.join(OPTIMIZED_GRAPHS);
        if directory.exists() {
            storage_fs::evict(
                &owned.root,
                &directory,
                u64::from(ai_gb) * 1_000_000_000,
                optimized_graph_file,
                pinned,
            )
            .map_err(|e| e.to_string())?;
        }
    }
    SIZES.lock().unwrap_or_else(|e| e.into_inner()).clear();
    Ok(())
}

/// Keeps the open library's tiles within the thumbnail limit too, as an
/// allowance of its own (previews have theirs per library as well). Its
/// folder may be on a slow drive, so it is listed when the library opened
/// and every ten minutes, not every minute.
fn limit_library_thumbnails(gb: u32) {
    static LAST: Mutex<Option<(PathBuf, u32, Instant)>> = Mutex::new(None);
    let Some(library) = library_thumbnails().filter(|_| gb > 0) else {
        return;
    };
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref().is_some_and(|(directory, limit, at)| {
            *directory == library.directory
                && *limit == gb
                && at.elapsed() < Duration::from_secs(600)
        }) {
            return;
        }
        *last = Some((library.directory.clone(), gb, Instant::now()));
    }
    if let Err(error) = storage_fs::evict(
        &library.root,
        &library.directory,
        u64::from(gb) * 1_000_000_000,
        |p| eligible_for_limit(p, Category::Thumbnails, "jpg"),
        pinned,
    ) {
        log::debug!("Library thumbnails limit: {error}");
    }
}

fn optimized_graph_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| rawtonic_onnx::OPTIMIZED_GRAPH_EXTENSIONS.contains(&ext))
}

#[tauri::command]
pub async fn storage_apply_limits(app: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || apply_limits(&app))
        .await
        .map_err(|e| e.to_string())?
}

pub(crate) fn start_maintenance(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let app = app.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                if let Err(error) = apply_limits(&app) {
                    log::debug!("Cache limits: {error}");
                }
            })
            .await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn thumbnail_budget_evicts_predecessor_indexes_too() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("thumbnails");
        std::fs::create_dir(&cache).unwrap();
        for name in ["photo_small.jpg", "photo.latest", "unrelated.txt"] {
            std::fs::write(cache.join(name), b"cache entry").unwrap();
        }
        super::storage_fs::evict(
            root.path(),
            &cache,
            0,
            |p| super::eligible_for_limit(p, super::Category::Thumbnails, "jpg"),
            |_| false,
        )
        .unwrap();
        assert!(!cache.join("photo_small.jpg").exists());
        assert!(!cache.join("photo.latest").exists());
        assert!(cache.join("unrelated.txt").exists());
    }

    #[test]
    fn webview_reads_refresh_lru_and_cannot_touch_an_original() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonical().unwrap();
        let cache = root.join("thumbnails");
        fs::create_dir(&cache).unwrap();
        let key = "a".repeat(64);
        let thumbnail = cache.join(format!("{key}_small.jpg"));
        fs::write(&thumbnail, b"thumbnail").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&thumbnail)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))
            .unwrap();
        touch_thumbnails_at(&root, &[key]).unwrap();
        assert!(fs::metadata(&thumbnail).unwrap().modified().unwrap() > std::time::UNIX_EPOCH);
        let original = root.join("original.RAW");
        fs::write(&original, b"original").unwrap();
        let before = fs::metadata(&original).unwrap().modified().unwrap();
        assert!(touch_thumbnails_at(&root, &["../original.RAW".into()]).is_err());
        assert_eq!(fs::metadata(original).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn full_preview_clearing_preserves_standard_previews_and_other_session_data() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonical().unwrap();
        let cache = root.join(".cache");
        fs::create_dir_all(cache.join("previews")).unwrap();
        let standard = cache.join("previews/a.rtpx");
        let full = cache.join("previews/a.full.rtpx");
        let analysis = cache.join("analysis.bin");
        let tile = cache.join("thumbnails/a_small.jpg");
        fs::create_dir_all(cache.join("thumbnails")).unwrap();
        for path in [&standard, &full, &analysis, &tile] {
            fs::write(path, b"cache").unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))
                .unwrap();
        }
        let protected = [
            "Capture/original.RAW",
            "Output/export.jpg",
            "Trash/kept.RAW",
            "masks/mask.bin",
            "session.sqlite",
            "photo.xmp",
        ];
        for path in protected {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"original data").unwrap();
        }
        let owned = OwnedDirectory {
            root: root.clone(),
            directory: cache,
        };
        clear_owned_cache(&owned, Category::Session, true).unwrap();
        assert!(!full.exists());
        assert!(standard.exists());
        assert!(analysis.exists());
        clear_owned_cache(&owned, Category::Session, false).unwrap();
        assert!(!standard.exists());
        assert!(!analysis.exists());
        assert!(tile.exists(), "tiles are cleared as Thumbnails");
        for path in protected {
            assert_eq!(fs::read(root.join(path)).unwrap(), b"original data");
        }
    }

    #[test]
    fn models_need_confirmation_and_are_removed_only_on_the_next_start() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonical().unwrap();
        let models = root.join("models");
        fs::create_dir_all(models.join("compiled/weights")).unwrap();
        fs::write(models.join("network.onnx"), b"weights").unwrap();
        let provider = rawtonic_onnx::Provider::Cuda.library_file().unwrap();
        fs::write(models.join(provider), b"installed plugin").unwrap();
        fs::write(models.join("compiled/weights/bin"), b"compiled").unwrap();
        let photo = root.join("original.RAW");
        fs::write(&photo, b"original").unwrap();
        let marker = root.join("cache/remove-models-on-start");
        assert!(schedule_model_removal(&marker, false).is_err());
        assert!(!marker.exists());
        let owned = OwnedDirectory {
            root,
            directory: models.clone(),
        };
        remove_pending_models(&marker, &owned).unwrap();
        assert!(models.join("network.onnx").exists());
        schedule_model_removal(&marker, true).unwrap();
        assert!(
            models.join("network.onnx").exists(),
            "confirmation schedules, it does not unlink a loaded model"
        );
        remove_pending_models(&marker, &owned).unwrap();
        assert!(!models.join("network.onnx").exists());
        assert!(!models.join("compiled/weights/bin").exists());
        assert_eq!(
            fs::read(models.join(provider)).unwrap(),
            b"installed plugin"
        );
        assert!(!marker.exists());
        assert_eq!(fs::read(photo).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[test]
    fn redirected_model_root_is_refused_and_pending_removal_is_preserved() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonical().unwrap();
        let photographs = root.join("photographs");
        fs::create_dir(&photographs).unwrap();
        fs::write(photographs.join("original.RAW"), b"original").unwrap();
        let models = root.join("models");
        symlink(&photographs, &models).unwrap();
        let marker = root.join("cache/remove-models-on-start");
        schedule_model_removal(&marker, true).unwrap();
        assert!(
            remove_pending_models(
                &marker,
                &OwnedDirectory {
                    root,
                    directory: models
                }
            )
            .is_err()
        );
        assert!(marker.exists());
        assert_eq!(
            fs::read(photographs.join("original.RAW")).unwrap(),
            b"original"
        );
    }
}
