//! Library listings: folder contents, image metadata workers, groups, EXIF updates and disk detection.
//! Part of `file_management`, split by concern (ADR 0009).
use super::read_file_mapped;
use super::resolve_xmp_path;
use super::xmp_sync::load_sidecar_with_xmp;
use crate::AppSettings;
use crate::formats::is_supported_image_file;
use crate::image_processing::ImageMetadata;
use crate::state::library::{LibraryState, PendingMetadata};
use crate::state::lock::lock_recover;
use crate::state::thumbnails::ThumbnailState;
use rawtonic_fs::Canonical;
use rawtonic_metadata::photo_ref::{self, CopyId, PhotoRef};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;
use sysinfo::Disks;
use tauri::AppHandle;
use tauri::{Emitter, Manager};

/// Whether `path` is an evicted cloud file (`rawtonic_fs::is_cloud_placeholder`),
/// without opening it. Tests simulate one with `simulate_cloud_placeholder`.
pub fn is_cloud_placeholder(path: &Path) -> bool {
    #[cfg(test)]
    if simulated_placeholders()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(path)
    {
        return true;
    }
    rawtonic_fs::is_cloud_placeholder(path)
}

#[cfg(test)]
fn simulated_placeholders() -> &'static std::sync::Mutex<std::collections::HashSet<PathBuf>> {
    static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
        std::sync::OnceLock::new();
    SET.get_or_init(Default::default)
}

/// Test hook: `path` counts as an evicted cloud file from now on (use unique
/// temporary paths; the set is shared by parallel tests).
#[cfg(test)]
pub(crate) fn simulate_cloud_placeholder(path: &Path) {
    simulated_placeholders()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(path.to_path_buf());
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ImageFileMetadata {
    pub(crate) is_edited: bool,
    pub(crate) tags: Option<Vec<String>>,
    pub(crate) rating: u8,
    pub(crate) is_raw: bool,
}

pub(crate) fn resolve_image_metadata(
    image_path: &Path,
    sidecar_path: &Path,
    enable_xmp_sync: bool,
    settings: &AppSettings,
) -> ImageFileMetadata {
    // Read from the file and kept by its stamp for the grid's lookup and
    // tile render that follow (GRD1: each open is a round trip on a share).
    let metadata = rawtonic_export::sidecars::with_sidecars_read_fresh(|| {
        load_sidecar_with_xmp(image_path, sidecar_path, enable_xmp_sync)
    });
    image_file_metadata(image_path, metadata, settings)
}

pub(crate) fn image_file_metadata(
    image_path: &Path,
    metadata: ImageMetadata,
    settings: &AppSettings,
) -> ImageFileMetadata {
    let is_raw = crate::formats::is_raw_file(image_path);
    let tm_override = crate::image_processing::resolve_tonemapper_override(settings, is_raw);
    let is_edited =
        crate::image_processing::is_image_edited(&metadata.adjustments, is_raw, tm_override);
    ImageFileMetadata {
        is_edited,
        tags: metadata.tags,
        rating: metadata.rating,
        is_raw,
    }
}

pub(crate) fn listing_metadata_snapshot(
    sources: &[PathBuf],
    settings: &AppSettings,
) -> HashMap<PathBuf, ImageFileMetadata> {
    let mut snapshot = HashMap::new();
    crate::session_bridge::visit_editor_sidecars(sources, |source, sidecar, state| {
        if is_cloud_placeholder(sidecar) {
            return;
        }
        let metadata = state
            .filter(|value| value.is_object())
            .map(|value| rawtonic_export::sidecars::deserialize_editor_state(&value))
            .unwrap_or_else(|| {
                rawtonic_export::sidecars::with_sidecars_read_fresh(|| {
                    crate::exif_processing::load_sidecar_file(sidecar)
                })
            });
        // Managed sources deliberately do not import external XMP here; the
        // existing resolve_image_metadata path applies that same authority rule.
        snapshot.insert(
            sidecar.to_owned(),
            image_file_metadata(source, metadata, settings),
        );
    });
    snapshot
}

pub(crate) fn emit_image_metadata_loaded(
    app_handle: &AppHandle,
    path: &str,
    rating: u8,
    is_edited: bool,
    tags: &Option<Vec<String>>,
) {
    let _ = app_handle.emit(
        "image-metadata-loaded",
        serde_json::json!({ "path": path, "rating": rating, "is_edited": is_edited, "tags": tags }),
    );
}

pub(crate) fn enqueue_metadata(
    app_handle: &AppHandle,
    virtual_path: String,
    image_path: PathBuf,
    sidecar_path: PathBuf,
) {
    let state = app_handle.state::<LibraryState>();
    let manager = &state.metadata_manager;

    let mut pending = lock_recover(&manager.pending);
    if !pending.insert(sidecar_path.clone()) {
        return;
    }
    drop(pending);

    lock_recover(&manager.queue).push_back(PendingMetadata {
        virtual_path,
        image_path,
        sidecar_path,
    });
    manager.cvar.notify_one();
}

pub(crate) const METADATA_WORKER_THREADS: usize = 4;

pub fn start_metadata_workers(app_handle: tauri::AppHandle) {
    let state = app_handle.state::<LibraryState>();
    let manager = state.metadata_manager.clone();

    for _ in 0..METADATA_WORKER_THREADS {
        let app_clone = app_handle.clone();
        let manager_clone = manager.clone();

        std::thread::spawn(move || {
            loop {
                let item = {
                    let mut queue = lock_recover(&manager_clone.queue);
                    while queue.is_empty() {
                        queue = manager_clone
                            .cvar
                            .wait(queue)
                            .unwrap_or_else(|e| e.into_inner());
                    }
                    queue.pop_front().unwrap()
                };

                let settings = crate::state::settings::current(&app_clone);
                let enable_xmp_sync = settings.enable_xmp_sync.unwrap_or(false);

                let metadata = resolve_image_metadata(
                    &item.image_path,
                    &item.sidecar_path,
                    enable_xmp_sync,
                    &settings,
                );

                emit_image_metadata_loaded(
                    &app_clone,
                    &item.virtual_path,
                    metadata.rating,
                    metadata.is_edited,
                    &metadata.tags,
                );

                lock_recover(&manager_clone.pending).remove(&item.sidecar_path);
            }
        });
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ImageFile {
    #[serde(default)]
    pub(crate) content_type: Option<String>,
    pub path: String,
    pub(crate) modified: u64,
    pub(crate) is_edited: bool,
    pub(crate) rating: u8,
    pub(crate) tags: Option<Vec<String>>,
    pub(crate) exif: Option<HashMap<String, String>>,
    pub(crate) is_virtual_copy: bool,
    pub(crate) is_cloud_placeholder: bool,
    pub(crate) is_raw: bool,
    pub(crate) group_id: Option<String>,
    /// The file is missing or on a disconnected drive; the library still
    /// holds the photograph (it opens on its previews).
    #[serde(default)]
    pub(crate) is_offline: bool,
    /// The disconnected drive the file is on.
    #[serde(default)]
    pub(crate) offline_volume: Option<String>,
}

/// List entries for photographs a library holds whose file is offline: their
/// rating, tags and edit state come from the library.
pub(crate) fn offline_image_files(
    entries: Vec<crate::session_bridge::OfflineEntry>,
    settings: &AppSettings,
) -> Vec<ImageFile> {
    let sources: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
    let snapshot = listing_metadata_snapshot(&sources, settings);
    let unedited = |path: &Path| ImageFileMetadata {
        is_edited: false,
        tags: None,
        rating: 0,
        is_raw: crate::formats::is_raw_file(path),
    };
    entries
        .into_iter()
        .flat_map(|entry| {
            let sidecar = entry
                .path
                .with_file_name(photo_ref::sidecar_name(&entry.path, None));
            let metadata = snapshot
                .get(&sidecar)
                .cloned()
                .unwrap_or_else(|| unedited(&entry.path));
            let file =
                |path: String, is_virtual_copy: bool, metadata: ImageFileMetadata| ImageFile {
                    content_type: None,
                    path,
                    modified: entry.mtime,
                    is_edited: metadata.is_edited,
                    rating: metadata.rating,
                    tags: metadata.tags,
                    exif: None,
                    is_virtual_copy,
                    is_cloud_placeholder: false,
                    is_raw: metadata.is_raw,
                    group_id: None,
                    is_offline: true,
                    offline_volume: entry.volume.clone(),
                };
            let source = entry.path.to_string_lossy().into_owned();
            // Its virtual copies, as the library keeps them, offline as well.
            let copies: Vec<ImageFile> = entry
                .copies
                .iter()
                .map(|copy| {
                    let sidecar = entry
                        .path
                        .with_file_name(photo_ref::sidecar_name(&entry.path, Some(copy)));
                    let metadata = crate::session_bridge::read_editor_sidecar(&sidecar)
                        .and_then(|state| serde_json::from_value::<ImageMetadata>(state).ok())
                        .map(|state| image_file_metadata(&entry.path, state, settings))
                        .unwrap_or_else(|| unedited(&entry.path));
                    file(
                        PhotoRef::new(source.as_str(), Some(CopyId::new(copy.as_str()))).format(),
                        true,
                        metadata,
                    )
                })
                .collect();
            std::iter::once(file(source.clone(), false, metadata)).chain(copies)
        })
        .collect()
}

/// The virtual copies among listed photographs (`(photograph, copy id,
/// sidecar)`), which the library then keeps (`adopt_virtual_copies`).
fn listed_copies<'a>(
    listed: impl Iterator<Item = (&'a PathBuf, &'a Vec<Option<String>>)>,
) -> Vec<(PathBuf, String, PathBuf)> {
    listed
        .flat_map(|(path, sidecars)| {
            sidecars.iter().flatten().map(move |copy| {
                (
                    path.clone(),
                    copy.clone(),
                    path.with_file_name(photo_ref::sidecar_name(path, Some(copy))),
                )
            })
        })
        .collect()
}

pub(crate) fn make_group_key(source_path: &Path) -> String {
    let parent = source_path.parent().unwrap_or(Path::new(""));
    let stem = source_path.file_stem().unwrap_or_default();
    format!("{}/{}", parent.to_string_lossy(), stem.to_string_lossy())
}

pub(crate) fn assign_group_ids(
    files: &mut [ImageFile],
    settings: &crate::app_settings::AppSettings,
) {
    let require_matching_exif = settings.require_matching_exif.unwrap_or(false);
    let group_edited_files = settings.group_edited_files.unwrap_or(true);

    #[derive(Clone)]
    struct Candidate {
        index: usize,
        source_path: PathBuf,
        key: String,
    }

    let candidates: Vec<Candidate> = files
        .iter()
        .enumerate()
        .filter(|(_, file)| !file.is_virtual_copy && (group_edited_files || !file.is_edited))
        .map(|(index, file)| {
            let (source_path, _) = parse_virtual_path(&file.path);
            let key = make_group_key(&source_path);
            Candidate {
                index,
                source_path,
                key,
            }
        })
        .collect();

    let mut stem_groups: HashMap<String, Vec<Candidate>> = HashMap::new();
    for candidate in candidates {
        stem_groups
            .entry(candidate.key.clone())
            .or_default()
            .push(candidate);
    }

    if require_matching_exif {
        let groupable_paths: Vec<PathBuf> = stem_groups
            .values()
            .filter(|candidates| candidates.len() >= 2)
            .flat_map(|candidates| candidates.iter().map(|c| c.source_path.clone()))
            .collect();
        let exif_dates: HashMap<PathBuf, Option<jiff::Timestamp>> = groupable_paths
            .par_iter()
            .map(|p| {
                (
                    p.clone(),
                    crate::exif_processing::try_get_exif_creation_date(p),
                )
            })
            .collect();

        stem_groups.retain(|_, candidates| {
            if candidates.len() < 2 {
                return false;
            }
            let first = exif_dates
                .get(&candidates[0].source_path)
                .copied()
                .flatten();
            if first.is_none() {
                return false;
            }
            candidates
                .iter()
                .skip(1)
                .all(|c| exif_dates.get(&c.source_path).copied().flatten() == first)
        });
    } else {
        stem_groups.retain(|_, candidates| candidates.len() >= 2);
    }

    for (key, candidates) in stem_groups {
        for candidate in candidates {
            files[candidate.index].group_id = Some(key.clone());
        }
    }
}

pub use rawtonic_export::sidecars::parse_virtual_path;

#[tauri::command]
pub async fn read_exif_for_paths(
    paths: Vec<String>,
    thumbnails: tauri::State<'_, ThumbnailState>,
) -> Result<HashMap<String, HashMap<String, String>>, String> {
    let is_hdd = thumbnails.manager.rotational_disk.load(Ordering::Relaxed);

    tauri::async_runtime::spawn_blocking(move || read_exif_batch(&paths, is_hdd))
        .await
        .map_err(|e| format!("Task failed: {e}"))
}

fn read_exif_batch(paths: &[String], is_hdd: bool) -> HashMap<String, HashMap<String, String>> {
    // Use the catalog's primary recipes and capture corrections. Camera
    // facts alone lose EXIF edits, deletions and the original tag spellings.
    let sources: Vec<_> = paths
        .iter()
        .map(|path| parse_virtual_path(path).0)
        .filter(|source| {
            source
                .with_file_name(photo_ref::sidecar_name(source, None))
                .exists()
        })
        .collect();
    let mut catalog = HashMap::new();
    crate::session_bridge::visit_editor_sidecars(&sources, |source, _, state| {
        let metadata = state.filter(|v| v.is_object()).map(|value| {
            let mut meta = rawtonic_export::sidecars::deserialize_editor_state(&value);
            meta.adjustments = serde_json::Value::Null;
            meta
        });
        catalog.insert(source.to_owned(), metadata);
    });
    let process_path = |virtual_path: &String| {
        let (source, _) = parse_virtual_path(virtual_path);
        let map = crate::exif_processing::read_listing_exif(&source, catalog.get(&source))
            .unwrap_or_else(|| {
                if is_cloud_placeholder(&source) {
                    return HashMap::new();
                }
                let name = source.to_string_lossy();
                let map = if let Ok(file) = read_file_mapped(&source) {
                    crate::exif_processing::read_exif_data_from_shared(
                        &name,
                        std::sync::Arc::new(file),
                    )
                } else if let Ok(bytes) = fs::read(&source) {
                    crate::exif_processing::read_exif_data_from_bytes(&name, &bytes)
                } else {
                    return HashMap::new();
                };
                if !map.is_empty() {
                    crate::exif_processing::save_exif_to_rrcache(&source, map.clone());
                }
                map
            });
        (!map.is_empty()).then(|| (virtual_path.clone(), map))
    };
    if is_hdd {
        paths.iter().filter_map(process_path).collect()
    } else {
        paths.par_iter().filter_map(process_path).collect()
    }
}

/// The size in bytes of a photograph's file (a virtual copy's is its
/// original's), for the Metadata tool's file details. Reads only.
#[tauri::command]
pub async fn file_size(path: String) -> Result<u64, String> {
    let (source_path, _) = parse_virtual_path(&path);
    tauri::async_runtime::spawn_blocking(move || {
        fs::metadata(&source_path)
            .map(|metadata| metadata.len())
            .map_err(|e| format!("{}: {}", source_path.display(), e))
    })
    .await
    .map_err(|e| format!("Task failed: {}", e))?
}

#[tauri::command]
pub async fn update_exif_fields(
    paths: Vec<String>,
    updates: HashMap<String, String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let failures: Vec<String> = paths
            .par_iter()
            .filter_map(|path| update_exif_of(path, &updates).err())
            .collect();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    })
    .await
    .map_err(|e| format!("Task failed: {}", e))?
}

/// Applies `updates` to one photo's EXIF fields in its sidecar (an empty value
/// removes the field). Takes its turn with the other sidecar field edits, so a
/// rating or recipe saved meanwhile is not overwritten. The sidecar keeps
/// only the user's own EXIF (`exifOverrides`): text as typed, a capture time
/// while it differs from the file's (`capture_edit`); never the map read
/// from the file (SCW1).
pub(crate) fn update_exif_of(path: &str, updates: &HashMap<String, String>) -> Result<(), String> {
    use rawtonic_export::exif_processing::CAPTURE_TIME_FIELDS;
    let original_path = Path::new(path);
    let primary_path = crate::exif_processing::get_primary_sidecar_path(original_path);
    let turn = super::sidecar_field_edit();
    let (mut metadata, base) = crate::exif_processing::load_sidecar_to_change(&primary_path)
        .map_err(|e| format!("{path}: {e}"))?;
    crate::exif_processing::keep_own_exif(&mut metadata, original_path);
    let is_capture = |key: &str| CAPTURE_TIME_FIELDS.contains(&key);

    if let Some(copy) = metadata.exif.as_mut() {
        // An older copy of the read map kept while the original cannot be
        // read: updated as it is (a field absent from it is removed).
        for (k, v) in updates {
            match v.trim() {
                "" => copy.remove(k),
                text => copy.insert(k.clone(), text.to_string()),
            };
        }
    } else {
        let mut overrides = metadata.exif_overrides.take().unwrap_or_default();
        for (k, v) in updates.iter().filter(|(k, _)| !is_capture(k)) {
            overrides.insert(k.clone(), v.trim().to_string());
        }
        if updates.keys().any(|k| is_capture(k)) {
            let own = crate::exif_processing::original_exif(original_path);
            let mut shown = crate::exif_processing::with_exif_overrides(
                &overrides,
                own.as_ref().unwrap_or(&HashMap::new()),
            );
            for key in CAPTURE_TIME_FIELDS {
                overrides.remove(key);
                match updates.get(key).map(|v| v.trim()) {
                    Some("") => shown.remove(key),
                    Some(text) => shown.insert(key.to_string(), text.to_string()),
                    None => None,
                };
            }
            let fields = match &own {
                // Kept while it differs from the file's own time.
                Some(own) => crate::exif_processing::capture_edit(&shown, own)
                    .map(|fields| fields.map(|(key, value)| (key, value.unwrap_or_default()))),
                // An original that cannot be read: as given.
                None => Some(
                    CAPTURE_TIME_FIELDS
                        .map(|key| (key, shown.get(key).cloned().unwrap_or_default())),
                ),
            };
            for (key, value) in fields.into_iter().flatten() {
                overrides.insert(key.to_string(), value);
            }
        }
        metadata.exif_overrides = (!overrides.is_empty()).then_some(overrides);
    }

    let json = serde_json::to_string_pretty(&metadata).map_err(|e| format!("{path}: {e}"))?;
    crate::session_bridge::write_editor_sidecar_from(&primary_path, json, &base)
        .map_err(|e| format!("{path}: {e}"))?;
    drop(turn);
    // A photograph a library manages says its creator and copyright there
    // (G42): the library takes this edit, a clear included.
    crate::session_bridge::write_exif_rights(
        original_path,
        updates.get("Artist").map(String::as_str),
        updates.get("Copyright").map(String::as_str),
    )
    .map_err(|e| format!("{path}: {e}"))
}

pub(crate) fn match_disk_kind(disks: &Disks, canonical: &Path) -> Option<bool> {
    let mut best_match: Option<(&Path, bool)> = None;

    for disk in disks.list() {
        let mount_point = disk.mount_point();
        if canonical.starts_with(mount_point) {
            let is_longer_match = best_match
                .map(|(current, _)| mount_point.as_os_str().len() > current.as_os_str().len())
                .unwrap_or(true);
            if is_longer_match {
                best_match = Some((mount_point, disk.kind() == sysinfo::DiskKind::HDD));
            }
        }
    }

    best_match.map(|(_, is_hdd)| is_hdd)
}

pub(crate) fn update_rotational_disk_flag(path: &str, app_handle: &AppHandle) {
    let state = app_handle.state::<LibraryState>();
    let Ok(canonical) = Path::new(path).canonical() else {
        return;
    };

    let cached_match = {
        let cache = lock_recover(&state.disks_cache);
        cache
            .as_ref()
            .and_then(|disks| match_disk_kind(disks, &canonical))
    };

    match cached_match {
        Some(is_hdd) => {
            app_handle
                .state::<ThumbnailState>()
                .manager
                .rotational_disk
                .store(is_hdd, Ordering::Relaxed);
        }
        None => {
            if !state.disks_cache_refreshing.swap(true, Ordering::Relaxed) {
                let refresh_app_handle = app_handle.clone();
                thread::spawn(move || {
                    let disks = Disks::new_with_refreshed_list();
                    let state = refresh_app_handle.state::<LibraryState>();
                    *lock_recover(&state.disks_cache) = Some(disks);
                    state.disks_cache_refreshing.store(false, Ordering::Relaxed);
                });
            }
        }
    }
}

pub fn list_images_in_dir(path: String, app_handle: AppHandle) -> Result<Vec<ImageFile>, String> {
    #[cfg(feature = "performance-profiling")]
    let performance_start = std::time::Instant::now();
    let settings = crate::state::settings::current(&app_handle);
    let enable_xmp_sync = settings.enable_xmp_sync.unwrap_or(false);

    update_rotational_disk_flag(&path, &app_handle);

    // Photographs the library holds here whose file is gone (or whose
    // drive is disconnected) stay listed.
    let offline = crate::session_bridge::offline_in_folder(Path::new(&path), false);
    let entries = match fs::read_dir(&path) {
        Ok(entries) => entries,
        Err(_) if !offline.is_empty() => return Ok(offline_image_files(offline, &settings)),
        Err(e) => return Err(e.to_string()),
    };
    let mut images = Vec::new();
    let mut sidecars_by_filename: HashMap<String, Vec<Option<String>>> = HashMap::new();

    for entry in entries.filter_map(Result::ok) {
        let entry_path = entry.path();
        let file_name = entry
            .file_name()
            .into_string()
            .unwrap_or_else(|os| os.to_string_lossy().into_owned());

        if let Some((source_filename, copy_id)) = photo_ref::sidecar_name_parts(&file_name) {
            sidecars_by_filename
                .entry(source_filename.to_string())
                .or_default()
                .push(copy_id.map(str::to_string));
        } else if is_supported_image_file(&file_name) {
            images.push((file_name, entry_path));
        }
    }
    // A RAW's companion JPEG is part of the RAW's photograph.
    let companions = crate::session_bridge::companions_in_folder(Path::new(&path));
    images.retain(|(_, path)| !companions.contains(path));
    // Photographs removed from the library (files kept) are not listed.
    let removed = crate::session_bridge::removed_in_folder(Path::new(&path));
    images.retain(|(_, path)| !removed.contains(path));

    let metadata_snapshot = listing_metadata_snapshot(
        &images
            .iter()
            .map(|(_, path)| path.clone())
            .collect::<Vec<_>>(),
        &settings,
    );
    let tasks: Vec<_> = images
        .into_iter()
        .map(|(file_name, path_buf)| {
            let sidecars = rawtonic_export::sidecars::with_original(
                sidecars_by_filename.remove(&file_name).unwrap_or_default(),
            );
            let path_str = path_buf.to_string_lossy().into_owned();
            (path_str, path_buf, sidecars)
        })
        .collect();
    crate::session_bridge::adopt_virtual_copies(&listed_copies(
        tasks.iter().map(|(_, path, sidecars)| (path, sidecars)),
    ));

    let mut result_list: Vec<ImageFile> = tasks
        .into_par_iter()
        .flat_map(|(path_str, path_buf, sidecars)| {
            let modified = fs::metadata(&path_buf)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);

            let is_cloud_placeholder = is_cloud_placeholder(&path_buf);

            let mut file_results = Vec::with_capacity(sidecars.len());

            for copy_id_opt in sidecars {
                // Both named from the path: a file name that is not UTF-8
                // is kept in the sidecar's.
                let sidecar_path = path_buf
                    .with_file_name(photo_ref::sidecar_name(&path_buf, copy_id_opt.as_deref()));
                let (virtual_path, is_virtual_copy) = match &copy_id_opt {
                    Some(id) => (
                        PhotoRef::new(path_str.as_str(), Some(CopyId::new(id.as_str()))).format(),
                        true,
                    ),
                    None => (path_str.clone(), false),
                };

                let xmp_is_placeholder = enable_xmp_sync
                    && resolve_xmp_path(&path_buf)
                        .is_some_and(|p| crate::file_management::is_cloud_placeholder(&p));

                let metadata = if crate::file_management::is_cloud_placeholder(&sidecar_path)
                    || xmp_is_placeholder
                {
                    enqueue_metadata(
                        &app_handle,
                        virtual_path.clone(),
                        path_buf.clone(),
                        sidecar_path.clone(),
                    );
                    ImageFileMetadata {
                        is_edited: false,
                        tags: None,
                        rating: 0,
                        is_raw: crate::formats::is_raw_file(&path_buf),
                    }
                } else if let Some(metadata) = metadata_snapshot.get(&sidecar_path) {
                    metadata.clone()
                } else {
                    resolve_image_metadata(&path_buf, &sidecar_path, enable_xmp_sync, &settings)
                };

                file_results.push(ImageFile {
                    content_type: crate::formats::raster_content_type(&path_buf).map(str::to_owned),
                    path: virtual_path,
                    modified,
                    is_edited: metadata.is_edited,
                    tags: metadata.tags,
                    exif: None,
                    is_virtual_copy,
                    is_raw: metadata.is_raw,
                    group_id: None,
                    rating: metadata.rating,
                    is_cloud_placeholder,
                    is_offline: false,
                    offline_volume: None,
                });
            }

            file_results
        })
        .collect();

    result_list.extend(offline_image_files(offline, &settings));
    assign_group_ids(&mut result_list, &settings);
    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({
            "stage": "list_images", "ms": performance_start.elapsed().as_secs_f64() * 1000.0,
            "assets": result_list.len()
        })
    );
    Ok(result_list)
}

pub fn list_images_recursive(
    path: String,
    app_handle: AppHandle,
) -> Result<Vec<ImageFile>, String> {
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("list_images_recursive");
    let settings = crate::state::settings::current(&app_handle);
    let enable_xmp_sync = settings.enable_xmp_sync.unwrap_or(false);

    update_rotational_disk_flag(&path, &app_handle);

    let root = Path::new(&path);
    let sources = rawtonic_export::sidecars::sources_with_copies(root);
    let excluded = super::folders::session_root_exclusion(root);
    // A RAW's companion JPEG is part of the RAW's photograph.
    let companions = crate::session_bridge::companions_in_folder(Path::new(&path));
    // Photographs removed from the library (files kept) are not listed.
    let removed = crate::session_bridge::removed_in_folder(Path::new(&path));
    let images: Vec<PathBuf> = sources
        .iter()
        .map(|(image, _)| image.clone())
        .filter(|image| !companions.contains(image) && !removed.contains(image) && !excluded(image))
        .collect();
    let mut sidecars_by_path: HashMap<PathBuf, Vec<Option<String>>> = sources.into_iter().collect();

    let metadata_snapshot = listing_metadata_snapshot(&images, &settings);
    let tasks: Vec<_> = images
        .into_iter()
        .map(|path_buf| {
            let sidecars = rawtonic_export::sidecars::with_original(
                sidecars_by_path.remove(&path_buf).unwrap_or_default(),
            );
            let path_str = path_buf.to_string_lossy().into_owned();
            (path_str, path_buf, sidecars)
        })
        .collect();
    crate::session_bridge::adopt_virtual_copies(&listed_copies(
        tasks.iter().map(|(_, path, sidecars)| (path, sidecars)),
    ));

    let mut result_list: Vec<ImageFile> = tasks
        .into_par_iter()
        .flat_map(|(path_str, path_buf, sidecars)| {
            let modified = fs::metadata(&path_buf)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);

            let is_cloud_placeholder = is_cloud_placeholder(&path_buf);

            let mut file_results = Vec::with_capacity(sidecars.len());

            for copy_id_opt in sidecars {
                // Both named from the path: a file name that is not UTF-8
                // is kept in the sidecar's.
                let sidecar_path = path_buf
                    .with_file_name(photo_ref::sidecar_name(&path_buf, copy_id_opt.as_deref()));
                let (virtual_path, is_virtual_copy) = match &copy_id_opt {
                    Some(id) => (
                        PhotoRef::new(path_str.as_str(), Some(CopyId::new(id.as_str()))).format(),
                        true,
                    ),
                    None => (path_str.clone(), false),
                };

                let xmp_is_placeholder = enable_xmp_sync
                    && resolve_xmp_path(&path_buf)
                        .is_some_and(|p| crate::file_management::is_cloud_placeholder(&p));

                let metadata = if crate::file_management::is_cloud_placeholder(&sidecar_path)
                    || xmp_is_placeholder
                {
                    enqueue_metadata(
                        &app_handle,
                        virtual_path.clone(),
                        path_buf.clone(),
                        sidecar_path.clone(),
                    );
                    ImageFileMetadata {
                        is_edited: false,
                        tags: None,
                        rating: 0,
                        is_raw: crate::formats::is_raw_file(&path_buf),
                    }
                } else if let Some(metadata) = metadata_snapshot.get(&sidecar_path) {
                    metadata.clone()
                } else {
                    resolve_image_metadata(&path_buf, &sidecar_path, enable_xmp_sync, &settings)
                };

                file_results.push(ImageFile {
                    content_type: crate::formats::raster_content_type(&path_buf).map(str::to_owned),
                    path: virtual_path,
                    modified,
                    is_edited: metadata.is_edited,
                    tags: metadata.tags,
                    exif: None,
                    is_virtual_copy,
                    is_raw: metadata.is_raw,
                    group_id: None,
                    rating: metadata.rating,
                    is_cloud_placeholder,
                    is_offline: false,
                    offline_volume: None,
                });
            }

            file_results
        })
        .collect();

    result_list.extend(offline_image_files(
        crate::session_bridge::offline_in_folder(root, true)
            .into_iter()
            .filter(|entry| !excluded(&entry.path))
            .collect(),
        &settings,
    ));
    assign_group_ids(&mut result_list, &settings);
    Ok(result_list)
}

#[cfg(test)]
mod listing_metadata_tests {
    use super::*;
    use rawtonic_catalog::{Library, Mode};

    fn write_sidecar(source: &Path, rating: u8) -> PathBuf {
        let sidecar = source.with_file_name(photo_ref::sidecar_name(source, None));
        fs::write(
            &sidecar,
            serde_json::to_vec(&serde_json::json!({
                "version":1,"rating":rating,"tags":["physical"],"adjustments":{}
            }))
            .unwrap(),
        )
        .unwrap();
        sidecar
    }

    #[test]
    fn exif_field_edits_are_saved_and_a_failed_save_is_reported() {
        let temp = tempfile::tempdir().unwrap();
        let photo = temp.path().join("a.jpg");
        let sidecar = write_sidecar(&photo, 3);
        let updates = HashMap::from([("Artist".to_string(), " Ana ".to_string())]);
        tauri::async_runtime::block_on(update_exif_fields(
            vec![photo.to_string_lossy().into()],
            updates.clone(),
        ))
        .unwrap();
        let saved = crate::exif_processing::load_sidecar(&sidecar);
        assert_eq!(saved.exif_overrides.unwrap()["Artist"], "Ana");
        assert_eq!(saved.rating, 3);

        // The sidecar cannot be written into a folder that does not exist.
        let missing = temp.path().join("gone").join("b.jpg");
        let result = tauri::async_runtime::block_on(update_exif_fields(
            vec![missing.to_string_lossy().into()],
            updates,
        ));
        assert!(result.is_err(), "{result:?}");
    }

    /// G42: an edit of Artist or Copyright for a photograph a library
    /// manages is written to the library, a clear of a field the library
    /// never held included, so it wins over the camera's value and over an
    /// older edit.
    #[test]
    fn an_exif_artist_edit_of_a_managed_photo_goes_to_the_library() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Rights", Mode::Session).unwrap();
        let photo = lib.directory.join("Capture/managed.arw");
        fs::write(&photo, b"fixture original").unwrap();
        let id = lib.add_asset(&photo).unwrap().id;
        let path = photo.to_string_lossy().to_string();
        let edit = |updates: &[(&str, &str)]| {
            let updates: HashMap<String, String> = updates
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect();
            update_exif_of(&path, &updates).unwrap();
            lib.metadata(&id).unwrap()
        };
        let meta = edit(&[("Artist", " Ana ")]);
        assert_eq!(meta.creator, "Ana");
        assert!(meta.rights_cleared.is_none());
        // Emptied in the EXIF field: the library clears it (it held text).
        let meta = edit(&[("Artist", "")]);
        assert_eq!(meta.creator, "");
        assert!(meta.rights_cleared.creator);
        // Emptying a field the library never held clears it too: the EXIF
        // field showed the camera's value.
        let meta = edit(&[("Copyright", "")]);
        assert!(meta.rights_cleared.copyright && meta.copyright.is_empty());
        // Text again sets the field and forgets the clear.
        let meta = edit(&[("Copyright", "© Ana"), ("UserComment", "x")]);
        assert_eq!(meta.copyright, "© Ana");
        assert!(!meta.rights_cleared.copyright && meta.rights_cleared.creator);
        // A photograph in no library keeps its edit as an EXIF override only.
        let loose = temp.path().join("loose.jpg");
        write_sidecar(&loose, 1);
        update_exif_of(
            &loose.to_string_lossy(),
            &HashMap::from([("Artist".to_string(), "Ben".to_string())]),
        )
        .unwrap();
        assert_eq!(lib.assets(None).unwrap().len(), 1);
    }

    #[test]
    fn exif_batch_matches_individual_reads_including_time_corrections() {
        use rawtonic_catalog::capture_time::{CaptureChange, CaptureTime};
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::create(tmp.path(), "Time", Mode::Session).unwrap();
        let mut paths = vec![];
        for (name, day) in [("first", "03"), ("second", "02"), ("third", "01")] {
            let path = lib.directory.join(format!("Capture/{name}.arw"));
            rawtonic_fs::atomic_write(&path, b"synthetic").unwrap();
            let asset = lib.add_asset(&path).unwrap();
            write_sidecar(&path, 2);
            lib.save_editor_state(&asset.id, &serde_json::json!({
                "version":1,"rating":3,"adjustments":{"mask":"x".repeat(65536)},
                "exif":{"DateTimeOriginal":format!("2026-01-{day} 12:00:00"), "SubSecTimeOriginal":"20"}
            })).unwrap();
            if name == "first" {
                lib.set_capture_times(&[CaptureChange {
                    asset_id: asset.id,
                    expected: None,
                    new: Some(CaptureTime::new("2026-01-01 12:00:00", Some("10"), None).unwrap()),
                }])
                .unwrap();
            }
            paths.push(path.to_string_lossy().into_owned());
        }
        let individual: HashMap<_, _> = paths
            .iter()
            .map(|path| {
                (
                    path.clone(),
                    crate::exif_processing::read_rrexif_sidecar(Path::new(path)).unwrap(),
                )
            })
            .collect();
        for hdd in [true, false] {
            let batch = read_exif_batch(&paths, hdd);
            assert_eq!(batch, individual);
            let mut order = paths.clone();
            order.sort_by_key(|p| {
                (
                    &batch[p]["DateTimeOriginal"],
                    &batch[p]["SubSecTimeOriginal"],
                )
            });
            assert_eq!(
                order,
                [paths[0].clone(), paths[2].clone(), paths[1].clone()]
            );
        }
    }

    #[test]
    fn listing_snapshot_preserves_db_clears_virtual_sidecars_and_real_fallbacks() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Listing", Mode::Session).unwrap();
        let settings = AppSettings::default();
        let mut sources = Vec::new();
        for name in ["edited", "fallback", "unregistered", "neutral"] {
            let path = lib.directory.join(format!("Capture/{name}.arw"));
            fs::write(&path, b"fixture original").unwrap();
            if name != "unregistered" {
                lib.add_asset(&path).unwrap();
            }
            sources.push(path);
        }
        let edited = lib.asset_at(&sources[0]).unwrap().unwrap();
        lib.save_editor_state(
            &edited.id,
            &serde_json::json!({
                "version":1,"rating":4,"tags":["old"],"adjustments":{"exposure":0.5}
            }),
        )
        .unwrap();
        lib.set_metadata(&edited.id, &Default::default()).unwrap();
        let primary = write_sidecar(&sources[0], 5);
        let fallback = write_sidecar(&sources[1], 3);
        let unregistered = write_sidecar(&sources[2], 2);
        let virtual_sidecar = sources[0].with_file_name("edited.arw.abcdef.rrdata");
        fs::write(
            &virtual_sidecar,
            serde_json::to_vec(&serde_json::json!({
                "version":1,"rating":1,"tags":["virtual"],"adjustments":{}
            }))
            .unwrap(),
        )
        .unwrap();
        let before = fs::read(&primary).unwrap();
        let snapshot = listing_metadata_snapshot(&sources, &settings);
        assert_eq!(snapshot.len(), sources.len());
        for (source, sidecar) in sources[..3]
            .iter()
            .zip([&primary, &fallback, &unregistered])
        {
            assert_eq!(
                snapshot[sidecar],
                resolve_image_metadata(source, sidecar, true, &settings)
            );
        }
        assert_eq!(snapshot[&primary].rating, 0);
        assert_eq!(snapshot[&primary].tags, Some(Vec::new()));
        assert!(snapshot[&primary].is_edited);
        assert_eq!(snapshot[&fallback].rating, 3);
        assert_eq!(snapshot[&unregistered].rating, 2);
        assert!(!snapshot.contains_key(&virtual_sidecar));
        assert_eq!(
            resolve_image_metadata(&sources[0], &virtual_sidecar, true, &settings).rating,
            1
        );
        assert_eq!(fs::read(primary).unwrap(), before);
        for source in sources {
            assert_eq!(fs::read(source).unwrap(), b"fixture original");
        }
    }

    #[test]
    fn listing_snapshot_resolves_nested_sessions_and_leaves_standalone_fallbacks() {
        let temp = tempfile::tempdir().unwrap();
        let outer = Library::create(&temp.path().join("outer"), "Outer", Mode::Session).unwrap();
        let nested = Library::create(
            &outer.directory.join("Capture/nested"),
            "Nested",
            Mode::Session,
        )
        .unwrap();
        let mut sources = Vec::new();
        for (lib, rating) in [(&outer, 2), (&nested, 4)] {
            let path = lib.directory.join("Capture/same.arw");
            fs::write(&path, b"fixture").unwrap();
            let asset = lib.add_asset(&path).unwrap();
            lib.save_editor_state(
                &asset.id,
                &serde_json::json!({
                    "version":1,"rating":rating,"adjustments":{}
                }),
            )
            .unwrap();
            sources.push(path);
        }
        let standalone = temp.path().join("standalone.arw");
        fs::write(&standalone, b"fixture").unwrap();
        let standalone_sidecar = write_sidecar(&standalone, 5);
        sources.push(standalone.clone());
        let settings = AppSettings::default();
        let snapshot = listing_metadata_snapshot(&sources, &settings);
        assert_eq!(snapshot.len(), 2);
        for (source, rating) in sources[..2].iter().zip([2, 4]) {
            let sidecar = source.with_file_name("same.arw.rrdata");
            assert_eq!(snapshot[&sidecar].rating, rating);
            assert_eq!(
                snapshot[&sidecar],
                resolve_image_metadata(source, &sidecar, false, &settings)
            );
        }
        assert!(!snapshot.contains_key(&standalone_sidecar));
        assert_eq!(
            resolve_image_metadata(&standalone, &standalone_sidecar, false, &settings).rating,
            5
        );
    }
}
